use futures_util::{SinkExt, StreamExt};
use oarchat_server::models::{AuthResponse, ChannelDto, MessagePageDto, WsServerEvent};
use oarchat_server::oauth::OAuthConfig;
use oarchat_server::state::AppState;
use oarchat_server::storage::{LocalStorage, Storage};
use oarchat_server::test_db::TestDb;
use oarchat_server::{api, email_tokens, realtime};
use redis::aio::ConnectionManager;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};
use uuid::Uuid;

const TEST_JWT_SECRET: &str = "comm-integration-jwt-secret-at-least-32-bytes!!";

// ============================================================================
// In-Process RESP2 Broker (Pub/Sub + KV + Sorted-Set Presence + Token Bucket)
// Enables deterministic Dual-Node Pub/Sub & Redis-outage chaos testing on any
// OS without requiring an external Redis daemon.
// ============================================================================

#[derive(Default)]
struct RespState {
    strings: HashMap<String, String>,
    zsets: HashMap<String, BTreeMap<String, f64>>,
    buckets: HashMap<String, (f64, std::time::Instant)>,
}

struct MiniRespBroker {
    pub url: String,
    drop_subs_tx: broadcast::Sender<()>,
    stop_tx: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl MiniRespBroker {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (pubsub_tx, _) = broadcast::channel::<(String, String)>(512);
        let (drop_subs_tx, _) = broadcast::channel::<()>(16);
        let (stop_tx, mut stop_rx) = watch::channel(false);
        let state = Arc::new(Mutex::new(RespState::default()));

        let drop_for_loop = drop_subs_tx.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop_rx.changed() => break,
                    accepted = listener.accept() => {
                        let Ok((socket, _)) = accepted else { break };
                        let pubsub = pubsub_tx.clone();
                        let drop_rx = drop_for_loop.subscribe();
                        let st = state.clone();
                        let stop_conn = stop_rx.clone();
                        tokio::spawn(async move {
                            handle_resp_conn(socket, st, pubsub, drop_rx, stop_conn).await;
                        });
                    }
                }
            }
        });

        Self {
            url: format!("redis://{addr}"),
            drop_subs_tx,
            stop_tx,
            task,
        }
    }

    /// Severs all active SUBSCRIBE sockets to simulate a Redis Pub/Sub outage.
    fn drop_all_subscribers(&self) {
        let _ = self.drop_subs_tx.send(());
    }
}

impl Drop for MiniRespBroker {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(true);
        self.task.abort();
    }
}

fn parse_resp_frame(buf: &[u8]) -> Option<(Vec<String>, usize)> {
    if buf.is_empty() {
        return None;
    }
    if buf[0] != b'*' {
        let end = buf.windows(2).position(|w| w == b"\r\n")?;
        let line = String::from_utf8_lossy(&buf[..end]);
        let parts = line.split_whitespace().map(str::to_string).collect();
        return Some((parts, end + 2));
    }
    let line_end = buf.windows(2).position(|w| w == b"\r\n")?;
    let count: usize = std::str::from_utf8(&buf[1..line_end]).ok()?.parse().ok()?;
    let mut pos = line_end + 2;
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        if pos >= buf.len() || buf[pos] != b'$' {
            return None;
        }
        let len_end = buf[pos..].windows(2).position(|w| w == b"\r\n")? + pos;
        let bulk_len: usize = std::str::from_utf8(&buf[pos + 1..len_end])
            .ok()?
            .parse()
            .ok()?;
        let data_start = len_end + 2;
        let data_end = data_start + bulk_len;
        if data_end + 2 > buf.len() {
            return None;
        }
        items.push(String::from_utf8_lossy(&buf[data_start..data_end]).to_string());
        pos = data_end + 2;
    }
    Some((items, pos))
}

fn encode_bulk(s: &str) -> Vec<u8> {
    let mut out = format!("${}\r\n", s.len()).into_bytes();
    out.extend_from_slice(s.as_bytes());
    out.extend_from_slice(b"\r\n");
    out
}

async fn handle_resp_conn(
    mut socket: TcpStream,
    state: Arc<Mutex<RespState>>,
    pubsub_tx: broadcast::Sender<(String, String)>,
    mut drop_rx: broadcast::Receiver<()>,
    mut stop_rx: watch::Receiver<bool>,
) {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let mut pubsub_rx: Option<broadcast::Receiver<(String, String)>> = None;
    let mut subscribed_channel = String::new();

    loop {
        if let Some(ref mut rx) = pubsub_rx {
            tokio::select! {
                _ = stop_rx.changed() => return,
                _ = drop_rx.recv() => {
                    // Abruptly drop subscriber TCP connection to trigger server.resync!
                    return;
                }
                msg = rx.recv() => {
                    if let Ok((ch, payload)) = msg
                        && ch == subscribed_channel
                    {
                        let mut frame = b"*3\r\n$7\r\nmessage\r\n".to_vec();
                        frame.extend_from_slice(&encode_bulk(&ch));
                        frame.extend_from_slice(&encode_bulk(&payload));
                        if socket.write_all(&frame).await.is_err() {
                            return;
                        }
                    }
                }
                read_res = socket.read(&mut tmp) => {
                    let Ok(n) = read_res else { return };
                    if n == 0 { return; }
                    buf.extend_from_slice(&tmp[..n]);
                    while let Some((args, consumed)) = parse_resp_frame(&buf) {
                        buf.drain(..consumed);
                        if args.is_empty() { continue; }
                        let cmd = args[0].to_ascii_uppercase();
                        let reply = match cmd.as_str() {
                            "SUBSCRIBE" => {
                                let ch = args.get(1).cloned().unwrap_or_default();
                                subscribed_channel = ch.clone();
                                let mut ack = b"*3\r\n$9\r\nsubscribe\r\n".to_vec();
                                ack.extend_from_slice(&encode_bulk(&ch));
                                ack.extend_from_slice(b":1\r\n");
                                ack
                            }
                            "PING" => b"+PONG\r\n".to_vec(),
                            _ => b"+OK\r\n".to_vec(),
                        };
                        if socket.write_all(&reply).await.is_err() {
                            return;
                        }
                    }
                }
            }
            continue;
        }

        tokio::select! {
            _ = stop_rx.changed() => return,
            read_res = socket.read(&mut tmp) => {
                let Ok(n) = read_res else { return };
                if n == 0 { return; }
                buf.extend_from_slice(&tmp[..n]);
            }
        }

        while let Some((args, consumed)) = parse_resp_frame(&buf) {
            buf.drain(..consumed);
            if args.is_empty() {
                continue;
            }
            let cmd = args[0].to_ascii_uppercase();
            if cmd == "SUBSCRIBE" {
                let ch = args.get(1).cloned().unwrap_or_default();
                subscribed_channel = ch.clone();
                pubsub_rx = Some(pubsub_tx.subscribe());
                let mut ack = b"*3\r\n$9\r\nsubscribe\r\n".to_vec();
                ack.extend_from_slice(&encode_bulk(&ch));
                ack.extend_from_slice(b":1\r\n");
                if socket.write_all(&ack).await.is_err() {
                    return;
                }
                continue;
            }

            let response = execute_resp_command(&cmd, &args[1..], &state, &pubsub_tx);
            if socket.write_all(&response).await.is_err() {
                return;
            }
        }
    }
}

fn execute_resp_command(
    cmd: &str,
    args: &[String],
    state: &Mutex<RespState>,
    pubsub_tx: &broadcast::Sender<(String, String)>,
) -> Vec<u8> {
    match cmd {
        "PING" => b"+PONG\r\n".to_vec(),
        "CLIENT" | "AUTH" | "SELECT" => b"+OK\r\n".to_vec(),
        "PUBLISH" => {
            let ch = args.first().cloned().unwrap_or_default();
            let payload = args.get(1).cloned().unwrap_or_default();
            let receivers = pubsub_tx.send((ch, payload)).unwrap_or(0);
            format!(":{receivers}\r\n").into_bytes()
        }
        "SET" => {
            if args.len() >= 2 {
                state
                    .lock()
                    .unwrap()
                    .strings
                    .insert(args[0].clone(), args[1].clone());
            }
            b"+OK\r\n".to_vec()
        }
        "SETEX" => {
            if args.len() >= 3 {
                state
                    .lock()
                    .unwrap()
                    .strings
                    .insert(args[0].clone(), args[2].clone());
            }
            b"+OK\r\n".to_vec()
        }
        "GET" => {
            let val = args
                .first()
                .and_then(|k| state.lock().unwrap().strings.get(k).cloned());
            match val {
                Some(v) => encode_bulk(&v),
                None => b"$-1\r\n".to_vec(),
            }
        }
        "EXISTS" => {
            let exists = args
                .first()
                .map(|k| state.lock().unwrap().strings.contains_key(k))
                .unwrap_or(false);
            if exists {
                b":1\r\n".to_vec()
            } else {
                b":0\r\n".to_vec()
            }
        }
        "DEL" => {
            let mut st = state.lock().unwrap();
            let mut removed = 0;
            for k in args {
                if st.strings.remove(k).is_some() || st.zsets.remove(k).is_some() {
                    removed += 1;
                }
            }
            format!(":{removed}\r\n").into_bytes()
        }
        "EXPIRE" => b":1\r\n".to_vec(),
        "ZADD" => {
            if args.len() >= 3 {
                let score: f64 = args[1].parse().unwrap_or(0.0);
                state
                    .lock()
                    .unwrap()
                    .zsets
                    .entry(args[0].clone())
                    .or_default()
                    .insert(args[2].clone(), score);
            }
            b":1\r\n".to_vec()
        }
        "ZREM" => {
            let mut removed = 0;
            if args.len() >= 2
                && let Some(set) = state.lock().unwrap().zsets.get_mut(&args[0])
                && set.remove(&args[1]).is_some()
            {
                removed = 1;
            }
            format!(":{removed}\r\n").into_bytes()
        }
        "ZREMRANGEBYSCORE" => {
            if args.len() >= 3 {
                let max_score: f64 = args[2].parse().unwrap_or(0.0);
                let mut st = state.lock().unwrap();
                if let Some(set) = st.zsets.get_mut(&args[0]) {
                    set.retain(|_, &mut score| score > max_score);
                }
            }
            b":0\r\n".to_vec()
        }
        "ZCARD" => {
            let count = args
                .first()
                .and_then(|k| state.lock().unwrap().zsets.get(k).map(BTreeMap::len))
                .unwrap_or(0);
            format!(":{count}\r\n").into_bytes()
        }
        "EVAL" | "EVALSHA" => {
            // Token bucket: KEYS[1]=args[2], capacity=args[3], refill=args[4], cost=args[5]
            let key = args.get(2).cloned().unwrap_or_default();
            let capacity: f64 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(30.0);
            let refill: f64 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(0.5);
            let cost: f64 = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(1.0);
            let now = std::time::Instant::now();
            let mut st = state.lock().unwrap();
            let entry = st.buckets.entry(key).or_insert((capacity, now));
            let elapsed = now.saturating_duration_since(entry.1).as_secs_f64();
            entry.0 = (entry.0 + elapsed * refill).min(capacity);
            entry.1 = now;
            let allowed = if entry.0 >= cost {
                entry.0 -= cost;
                1
            } else {
                0
            };
            let tok_str = format!("{:.4}", entry.0);
            let mut out = format!("*2\r\n:{allowed}\r\n").into_bytes();
            out.extend_from_slice(&encode_bulk(&tok_str));
            out
        }
        _ => b"+OK\r\n".to_vec(),
    }
}

// ============================================================================
// In-Process Fault TCP Proxy (simulates network cuts & half-open blackholes)
// ============================================================================

struct FaultTcpProxy {
    pub addr: SocketAddr,
    blackhole: Arc<AtomicBool>,
    sever_tx: broadcast::Sender<()>,
    stop_tx: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl FaultTcpProxy {
    async fn start(upstream: SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let blackhole = Arc::new(AtomicBool::new(false));
        let (sever_tx, _) = broadcast::channel::<()>(16);
        let (stop_tx, mut stop_rx) = watch::channel(false);

        let bh_loop = blackhole.clone();
        let sever_loop = sever_tx.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop_rx.changed() => break,
                    accepted = listener.accept() => {
                        let Ok((client, _)) = accepted else { break };
                        let Ok(server) = TcpStream::connect(upstream).await else { continue };
                        let bh = bh_loop.clone();
                        let mut sever_rx = sever_loop.subscribe();
                        tokio::spawn(async move {
                            let (mut cr, mut cw) = client.into_split();
                            let (mut sr, mut sw) = server.into_split();
                            let bh_up = bh.clone();
                            let bh_down = bh;
                            let c2s = async move {
                                let mut buf = [0u8; 8192];
                                while let Ok(n) = cr.read(&mut buf).await {
                                    if n == 0 {
                                        break;
                                    }
                                    if !bh_up.load(Ordering::Relaxed)
                                        && sw.write_all(&buf[..n]).await.is_err()
                                    {
                                        break;
                                    }
                                }
                            };
                            let s2c = async move {
                                let mut buf = [0u8; 8192];
                                while let Ok(n) = sr.read(&mut buf).await {
                                    if n == 0 {
                                        break;
                                    }
                                    if !bh_down.load(Ordering::Relaxed)
                                        && cw.write_all(&buf[..n]).await.is_err()
                                    {
                                        break;
                                    }
                                }
                            };
                            tokio::select! {
                                _ = sever_rx.recv() => {}
                                _ = c2s => {}
                                _ = s2c => {}
                            }
                        });
                    }
                }
            }
        });

        Self {
            addr,
            blackhole,
            sever_tx,
            stop_tx,
            task,
        }
    }

    fn sever_all(&self) {
        let _ = self.sever_tx.send(());
    }

    fn set_blackhole(&self, enabled: bool) {
        self.blackhole.store(enabled, Ordering::Relaxed);
    }
}

impl Drop for FaultTcpProxy {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(true);
        self.task.abort();
    }
}

// ============================================================================
// Multi-Node TestCluster & Strongly-Typed TestActor Harness
// ============================================================================

struct TestNode {
    pub addr: SocketAddr,
    pub base_url: String,
    pub ws_base_url: String,
    pub pool: sqlx::PgPool,
    pub state: AppState,
    shutdown_tx: watch::Sender<bool>,
    server_task: JoinHandle<()>,
    _files_dir: TempDir,
}

impl TestNode {
    async fn boot(db: &TestDb, redis_url: Option<String>) -> Self {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (hub, _) = broadcast::channel(512);
        let redis = if let Some(url) = redis_url {
            let client = redis::Client::open(url.clone()).unwrap();
            let manager = ConnectionManager::new(client).await.unwrap();
            realtime::spawn_redis_subscriber_with_shutdown(url, hub.clone(), shutdown_rx.clone());
            tokio::time::sleep(Duration::from_millis(40)).await;
            Some(manager)
        } else {
            None
        };

        let files_dir = tempfile::tempdir().unwrap();
        let storage: Arc<dyn Storage> = Arc::new(LocalStorage::new(files_dir.path().to_path_buf()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base_url = format!("http://{addr}");
        let ws_base_url = format!("ws://{addr}");

        let state = AppState::with_optional_redis(
            db.pool.clone(),
            redis,
            TEST_JWT_SECRET.to_string(),
            hub,
            storage,
            base_url.clone(),
            false,
            OAuthConfig::default(),
            shutdown_rx,
        );
        let router = api::router(state.clone());
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });

        Self {
            addr,
            base_url,
            ws_base_url,
            pool: db.pool.clone(),
            state,
            shutdown_tx,
            server_task,
            _files_dir: files_dir,
        }
    }
}

impl Drop for TestNode {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        self.server_task.abort();
    }
}

struct TestCluster {
    _db: TestDb,
    pub nodes: Vec<TestNode>,
    pub broker: Option<MiniRespBroker>,
}

impl TestCluster {
    async fn single_node() -> Self {
        let db = TestDb::new().await;
        let node = TestNode::boot(&db, None).await;
        Self {
            _db: db,
            nodes: vec![node],
            broker: None,
        }
    }

    async fn dual_node_pubsub() -> Self {
        let db = TestDb::new().await;
        let broker = MiniRespBroker::start().await;
        let node_a = TestNode::boot(&db, Some(broker.url.clone())).await;
        let node_b = TestNode::boot(&db, Some(broker.url.clone())).await;
        Self {
            _db: db,
            nodes: vec![node_a, node_b],
            broker: Some(broker),
        }
    }

    fn node(&self, idx: usize) -> &TestNode {
        &self.nodes[idx]
    }
}

struct WsClientConn {
    stream: WebSocketStream<MaybeTlsStream<TcpStream>>,
    pub hello_channels: Vec<Uuid>,
}

impl WsClientConn {
    async fn connect(ws_base: &str, token: &str) -> Self {
        Self::connect_with_query(ws_base, token, None).await
    }

    async fn connect_v2(ws_base: &str, token: &str) -> Self {
        Self::connect_with_query(ws_base, token, Some(2)).await
    }

    async fn connect_with_query(ws_base: &str, token: &str, version: Option<u8>) -> Self {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
        let url = match version {
            Some(v) => format!("{ws_base}/v1/ws?v={v}"),
            None => format!("{ws_base}/v1/ws"),
        };
        let mut req = url.into_client_request().expect("valid ws url");
        req.headers_mut().insert(
            "authorization",
            format!("Bearer {token}")
                .parse()
                .expect("valid auth header"),
        );
        let (mut stream, _) = tokio::time::timeout(Duration::from_secs(5), connect_async(req))
            .await
            .expect("ws connect timeout")
            .expect("ws handshake failed");
        let first = Self::read_validated_event(&mut stream).await;
        let WsServerEvent::Hello { channels, .. } = first else {
            panic!("first WS event must be hello, got {first:?}");
        };
        Self {
            stream,
            hello_channels: channels,
        }
    }

    /// Reads the next text frame and strictly validates it against `WsServerEvent`
    /// (Zulip-style server event schema gate on every test frame!).
    async fn read_validated_event(
        stream: &mut WebSocketStream<MaybeTlsStream<TcpStream>>,
    ) -> WsServerEvent {
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(3), stream.next())
                .await
                .expect("timed out waiting for WS frame")
                .expect("WS stream closed unexpectedly")
                .expect("WS transport error");
            if let WsMsg::Text(raw) = msg {
                return serde_json::from_str::<WsServerEvent>(&raw).unwrap_or_else(|err| {
                    panic!("Server emitted WS frame violating WsServerEvent contract: {err}\nRaw: {raw}")
                });
            }
        }
    }

    async fn send_json(&mut self, value: &Value) {
        self.stream
            .send(WsMsg::Text(value.to_string().into()))
            .await
            .expect("failed to send WS frame");
    }

    async fn expect_event<F>(&mut self, description: &str, mut pred: F) -> WsServerEvent
    where
        F: FnMut(&WsServerEvent) -> bool,
    {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        let mut seen = Vec::new();
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(500), self.stream.next()).await {
                Ok(Some(Ok(WsMsg::Text(raw)))) => {
                    let event = serde_json::from_str::<WsServerEvent>(&raw).unwrap_or_else(|err| {
                        panic!("WS contract violation while waiting for {description}: {err}\nRaw: {raw}")
                    });
                    if pred(&event) {
                        return event;
                    }
                    seen.push(event);
                }
                Ok(Some(Ok(WsMsg::Close(_)))) | Ok(None) => {
                    panic!("WS closed before receiving `{description}`; seen={seen:?}");
                }
                Ok(Some(Ok(_))) => continue,
                Ok(Some(Err(err))) => {
                    panic!("WS error before receiving `{description}`: {err}; seen={seen:?}");
                }
                Err(_) => continue,
            }
        }
        panic!("Timed out waiting for `{description}`; seen={seen:?}");
    }

    async fn assert_no_matching_event<F>(&mut self, wait: Duration, mut pred: F, reason: &str)
    where
        F: FnMut(&WsServerEvent) -> bool,
    {
        let deadline = tokio::time::Instant::now() + wait;
        while let Ok(remaining) = deadline
            .checked_duration_since(tokio::time::Instant::now())
            .ok_or(())
        {
            match tokio::time::timeout(remaining, self.stream.next()).await {
                Ok(Some(Ok(WsMsg::Text(raw)))) => {
                    let event: WsServerEvent = serde_json::from_str(&raw).unwrap();
                    assert!(
                        !pred(&event),
                        "Forbidden event received ({reason}): {event:?}"
                    );
                }
                _ => break,
            }
        }
    }

    async fn close(mut self) {
        let _ = self.stream.close(None).await;
    }
}

struct TestActor {
    pub http: reqwest::Client,
    pub base_url: String,
    pub ws_base_url: String,
    pub token: String,
    pub user_id: Uuid,
    pub workspace_id: Uuid,
    pub default_channel_id: Uuid,
    pub email: String,
}

impl TestActor {
    async fn register(node: &TestNode, email: &str, password: &str, name: &str) -> Self {
        struct CapturingOtpMailer(Mutex<Option<String>>);
        #[async_trait::async_trait]
        impl email_tokens::Mailer for CapturingOtpMailer {
            async fn send(&self, _to: &str, _subject: &str, body: &str) -> anyhow::Result<()> {
                let code = body
                    .split(|c: char| !c.is_ascii_digit())
                    .find(|s| s.len() == 6)
                    .map(str::to_string);
                *self.0.lock().unwrap() = code;
                Ok(())
            }
        }
        let mailer = CapturingOtpMailer(Mutex::new(None));
        email_tokens::request_register_code(&node.pool, &mailer, email)
            .await
            .expect("issue registration OTP for comm_integration test");
        let verification_code = mailer
            .0
            .lock()
            .unwrap()
            .clone()
            .expect("6-digit registration OTP captured");

        let http = reqwest::Client::new();
        let resp = http
            .post(format!("{}/v1/auth/register", node.base_url))
            .json(&json!({
                "email": email,
                "password": password,
                "display_name": name,
                "verification_code": verification_code,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 201, "register failed for {email}");
        let auth: AuthResponse = resp.json().await.unwrap();
        let workspace_id = auth.workspaces[0].id;

        let channels: Vec<ChannelDto> = http
            .get(format!(
                "{}/v1/workspaces/{workspace_id}/channels",
                node.base_url
            ))
            .bearer_auth(&auth.token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();

        Self {
            http,
            base_url: node.base_url.clone(),
            ws_base_url: node.ws_base_url.clone(),
            token: auth.token,
            user_id: auth.user.id,
            workspace_id,
            default_channel_id: channels[0].id,
            email: email.to_string(),
        }
    }

    async fn connect_ws(&self) -> WsClientConn {
        WsClientConn::connect(&self.ws_base_url, &self.token).await
    }

    async fn connect_ws_on(&self, node: &TestNode) -> WsClientConn {
        WsClientConn::connect(&node.ws_base_url, &self.token).await
    }

    async fn login_new_session(&self, password: &str) -> String {
        let resp = self
            .http
            .post(format!("{}/v1/auth/login", self.base_url))
            .json(&json!({ "email": self.email, "password": password }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        let auth: AuthResponse = resp.json().await.unwrap();
        auth.token
    }

    async fn invite_into_workspace_and_channel(&self, peer: &TestActor, channel_id: Uuid) {
        let add_ws = self
            .http
            .post(format!(
                "{}/v1/workspaces/{}/members/{}",
                self.base_url, self.workspace_id, peer.user_id
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        assert!(add_ws.status().is_success());

        let add_ch = self
            .http
            .post(format!(
                "{}/v1/channels/{channel_id}/members/{}",
                self.base_url, peer.user_id
            ))
            .bearer_auth(&self.token)
            .send()
            .await
            .unwrap();
        assert!(add_ch.status().is_success());
    }
}

// ============================================================================
// Suite 1..9: Comprehensive Backend Communication Integration Matrix
// ============================================================================

#[tokio::test]
async fn comm_01_rest_ws_idempotency_race_gapless_seq_and_full_message_lifecycle() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice@test.local", "password123", "Alice").await;
    let bob = TestActor::register(node, "bob@test.local", "password123", "Bob").await;
    let ch = alice.default_channel_id;
    alice.invite_into_workspace_and_channel(&bob, ch).await;

    let mut ws_alice = alice.connect_ws().await;
    let mut ws_bob = bob.connect_ws().await;

    // 1. Concurrent REST + WS send with identical `client_msg_id` must produce exactly 1 message & 1 fanout.
    let shared_client_id = Uuid::new_v4();
    let http_client = alice.http.clone();
    let rest_url = format!("{}/v1/channels/{ch}/messages", alice.base_url);
    let alice_tok = alice.token.clone();
    let rest_fut = tokio::spawn(async move {
        http_client
            .post(rest_url)
            .bearer_auth(alice_tok)
            .json(&json!({
                "text": "idempotent race payload",
                "client_msg_id": shared_client_id,
            }))
            .send()
            .await
            .unwrap()
    });
    ws_alice
        .send_json(&json!({
            "type": "message.send",
            "client_msg_id": shared_client_id,
            "channel_id": ch,
            "body": { "text": "idempotent race payload" }
        }))
        .await;
    let rest_resp = rest_fut.await.unwrap();
    assert!(rest_resp.status().is_success());

    let ack = ws_alice
        .expect_event("message.ack for race", |ev| {
            matches!(ev, WsServerEvent::MessageAck { client_msg_id, seq: 1, .. } if *client_msg_id == shared_client_id)
        })
        .await;
    let WsServerEvent::MessageAck {
        message_id: msg1_id,
        ..
    } = ack
    else {
        unreachable!()
    };

    ws_bob
        .expect_event("single message.created for Bob", |ev| {
            matches!(ev, WsServerEvent::MessageCreated { message, .. } if message.id == msg1_id && message.seq == 1)
        })
        .await;
    ws_bob
        .assert_no_matching_event(
            Duration::from_millis(150),
            |ev| matches!(ev, WsServerEvent::MessageCreated { message, .. } if message.id == msg1_id),
            "duplicate idempotent send must not broadcast twice",
        )
        .await;

    // 2. Typing, Ping/Pong, Edit, Reaction, Thread Reply, Read Cursor, Delete over live WS.
    ws_alice
        .send_json(&json!({ "type": "typing.start", "channel_id": ch }))
        .await;
    ws_bob
        .expect_event("typing indicator", |ev| {
            matches!(ev, WsServerEvent::Typing { channel_id, user_name, .. } if *channel_id == ch && user_name == "Alice")
        })
        .await;

    ws_alice.send_json(&json!({ "type": "ping" })).await;
    ws_alice
        .expect_event("pong reply", |ev| matches!(ev, WsServerEvent::Pong))
        .await;

    let edit_resp = alice
        .http
        .patch(format!("{}/v1/messages/{msg1_id}", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({ "text": "edited over http" }))
        .send()
        .await
        .unwrap();
    assert_eq!(edit_resp.status(), 200);
    ws_bob
        .expect_event("message.updated", |ev| {
            matches!(ev, WsServerEvent::MessageUpdated { message, .. } if message.id == msg1_id && message.body["text"] == "edited over http")
        })
        .await;

    let react_resp = bob
        .http
        .post(format!("{}/v1/messages/{msg1_id}/reactions", bob.base_url))
        .bearer_auth(&bob.token)
        .json(&json!({ "emoji": "🚀" }))
        .send()
        .await
        .unwrap();
    assert_eq!(react_resp.status(), 200);
    ws_alice
        .expect_event("reaction.updated", |ev| {
            matches!(ev, WsServerEvent::ReactionUpdated { message_id, emoji, active: true, .. } if *message_id == msg1_id && emoji == "🚀")
        })
        .await;

    let reply_resp = bob
        .http
        .post(format!("{}/v1/messages/{msg1_id}/replies", bob.base_url))
        .bearer_auth(&bob.token)
        .json(&json!({ "text": "@Alice 话题串回复", "client_msg_id": Uuid::new_v4() }))
        .send()
        .await
        .unwrap();
    assert_eq!(reply_resp.status(), 201);
    ws_alice
        .expect_event("thread reply message.created", |ev| {
            matches!(ev, WsServerEvent::MessageCreated { message, .. } if message.parent_id == Some(msg1_id) && message.seq == 2)
        })
        .await;

    let read_resp = bob
        .http
        .put(format!("{}/v1/channels/{ch}/read", bob.base_url))
        .bearer_auth(&bob.token)
        .json(&json!({ "seq": 2 }))
        .send()
        .await
        .unwrap();
    assert_eq!(read_resp.status(), 200);
    ws_bob
        .expect_event("channel.read sync", |ev| {
            matches!(ev, WsServerEvent::ChannelRead { channel_id, last_read_seq: 2, .. } if *channel_id == ch)
        })
        .await;

    let del_resp = alice
        .http
        .delete(format!("{}/v1/messages/{msg1_id}", alice.base_url))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_resp.status(), 200);
    ws_bob
        .expect_event("message.deleted", |ev| {
            matches!(ev, WsServerEvent::MessageDeleted { message_id, .. } if *message_id == msg1_id)
        })
        .await;

    ws_alice.close().await;
    ws_bob.close().await;
}

#[tokio::test]
async fn comm_02_dynamic_permission_grant_kick_and_deactivation_cut_off_ws_immediately() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice@test.local", "password123", "Alice").await;
    let bob = TestActor::register(node, "bob@test.local", "password123", "Bob").await;
    alice
        .invite_into_workspace_and_channel(&bob, alice.default_channel_id)
        .await;

    // Connect Bob's WS BEFORE private channel exists.
    let mut ws_bob = bob.connect_ws().await;

    // Alice creates a private channel and invites Bob -> Bob's live WS gets `channel.granted`.
    let priv_ch: ChannelDto = alice
        .http
        .post(format!(
            "{}/v1/workspaces/{}/channels",
            alice.base_url, alice.workspace_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "sec-ops", "topic": "confidential", "kind": "private" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    alice
        .http
        .post(format!(
            "{}/v1/channels/{}/members/{}",
            alice.base_url, priv_ch.id, bob.user_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();

    ws_bob
        .expect_event("channel.granted on invite", |ev| {
            matches!(ev, WsServerEvent::ChannelGranted { channel_id: Some(cid), .. } if *cid == priv_ch.id)
        })
        .await;

    ws_bob.send_json(&json!({ "type": "channels.sync" })).await;
    ws_bob
        .expect_event("channels.synced includes sec-ops", |ev| {
            matches!(ev, WsServerEvent::ChannelsSynced { channels } if channels.contains(&priv_ch.id))
        })
        .await;

    // Bob can send over WS into sec-ops now.
    let pre_kick_id = Uuid::new_v4();
    ws_bob
        .send_json(&json!({
            "type": "message.send",
            "client_msg_id": pre_kick_id,
            "channel_id": priv_ch.id,
            "body": { "text": "joined sec-ops" }
        }))
        .await;
    ws_bob
        .expect_event("ack in sec-ops", |ev| {
            matches!(ev, WsServerEvent::MessageAck { client_msg_id, .. } if *client_msg_id == pre_kick_id)
        })
        .await;

    // Alice kicks Bob from sec-ops -> Bob gets channel.revoked and MUST NOT see subsequent messages!
    let kick = alice
        .http
        .delete(format!(
            "{}/v1/channels/{}/members/{}",
            alice.base_url, priv_ch.id, bob.user_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    assert_eq!(kick.status(), 200);

    ws_bob
        .expect_event("channel.revoked on kick", |ev| {
            matches!(ev, WsServerEvent::ChannelRevoked { channel_id, .. } if *channel_id == priv_ch.id)
        })
        .await;

    // Alice posts top-secret message in sec-ops; Bob must receive nothing!
    let secret_send = alice
        .http
        .post(format!(
            "{}/v1/channels/{}/messages",
            alice.base_url, priv_ch.id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "text": "TOP SECRET AFTER KICK", "client_msg_id": Uuid::new_v4() }))
        .send()
        .await
        .unwrap();
    assert_eq!(secret_send.status(), 201);

    ws_bob
        .assert_no_matching_event(
            Duration::from_millis(200),
            |ev| matches!(ev, WsServerEvent::MessageCreated { channel_id, .. } if *channel_id == priv_ch.id),
            "kicked member must never receive post-revocation channel messages",
        )
        .await;

    // Bob trying to send over the existing WS into sec-ops must receive `not_channel_member` error frame.
    let denied_id = Uuid::new_v4();
    ws_bob
        .send_json(&json!({
            "type": "message.send",
            "client_msg_id": denied_id,
            "channel_id": priv_ch.id,
            "body": { "text": "attempt after kick" }
        }))
        .await;
    ws_bob
        .expect_event("not_channel_member ws error", |ev| {
            matches!(ev, WsServerEvent::Error { code, client_msg_id: Some(cid), .. } if code == "not_channel_member" && *cid == denied_id)
        })
        .await;

    ws_bob.close().await;
}

#[tokio::test]
async fn comm_03_multi_device_logout_vs_password_change_session_revocation_matrix() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice@test.local", "password123", "Alice").await;

    // Delay 1s or use distinct tokens: `token_hash` differs if issued at different `iat`,
    // or let's wait 1100ms so `iat` (and JWT string / SHA-256 hash) is guaranteed distinct!
    let token_desktop = alice.token.clone();
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let token_mobile = alice.login_new_session("password123").await;
    assert_ne!(token_desktop, token_mobile);

    let mut ws_desktop = WsClientConn::connect(&node.ws_base_url, &token_desktop).await;
    let mut ws_mobile = WsClientConn::connect(&node.ws_base_url, &token_mobile).await;

    // 1. Logout on Desktop revokes ONLY `token_desktop`, leaving `ws_mobile` alive!
    let logout_resp = alice
        .http
        .post(format!("{}/v1/auth/logout", alice.base_url))
        .bearer_auth(&token_desktop)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(logout_resp.status(), 200);

    ws_desktop
        .expect_event("desktop session.revoked on logout", |ev| {
            matches!(ev, WsServerEvent::SessionRevoked { reason, .. } if reason == "logged_out")
        })
        .await;

    ws_mobile
        .assert_no_matching_event(
            Duration::from_millis(200),
            |ev| matches!(ev, WsServerEvent::SessionRevoked { .. }),
            "mobile session must stay alive when desktop logs out",
        )
        .await;

    // Mobile WS can still send and receive Pong!
    ws_mobile.send_json(&json!({ "type": "ping" })).await;
    ws_mobile
        .expect_event("mobile still alive", |ev| matches!(ev, WsServerEvent::Pong))
        .await;

    // 2. Password change requires verified email + 6-digit email OTP, then bumps `token_version` -> revokes `ws_mobile` (tv=0), while new token (tv=1) WS stays alive!
    // Simulate a legacy/unverified account before testing the `email_not_verified` guard.
    sqlx::query("UPDATE users SET email_verified = false WHERE id = $1")
        .bind(alice.user_id)
        .execute(&cluster._db.pool)
        .await
        .unwrap();
    let unverified_resp = alice
        .http
        .post(format!("{}/v1/me/password", alice.base_url))
        .bearer_auth(&token_mobile)
        .json(&json!({
            "current_password": "password123",
            "new_password": "new-password-456",
            "verification_code": "482916"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(unverified_resp.status(), 400);
    let unverified_body: Value = unverified_resp.json().await.unwrap();
    assert_eq!(unverified_body["code"], "email_not_verified");

    sqlx::query("UPDATE users SET email_verified = true WHERE id = $1")
        .bind(alice.user_id)
        .execute(&cluster._db.pool)
        .await
        .unwrap();
    oarchat_server::email_tokens::insert_password_change_otp_for_test(
        &cluster._db.pool,
        alice.user_id,
        "482916",
    )
    .await
    .unwrap();

    let pw_resp: Value = alice
        .http
        .post(format!("{}/v1/me/password", alice.base_url))
        .bearer_auth(&token_mobile)
        .json(&json!({
            "current_password": "password123",
            "new_password": "new-password-456",
            "verification_code": "482916"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let new_token = pw_resp["token"].as_str().unwrap();

    ws_mobile
        .expect_event("old tv=0 mobile session revoked", |ev| {
            matches!(ev, WsServerEvent::SessionRevoked { reason, .. } if reason == "password_changed")
        })
        .await;

    let mut ws_new = WsClientConn::connect(&node.ws_base_url, new_token).await;
    ws_new.send_json(&json!({ "type": "ping" })).await;
    ws_new
        .expect_event("new tv=1 session healthy", |ev| {
            matches!(ev, WsServerEvent::Pong)
        })
        .await;
    ws_new.close().await;
}

#[tokio::test]
async fn comm_04_multi_connection_presence_refcounting_across_devices() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice@test.local", "password123", "Alice").await;
    let bob = TestActor::register(node, "bob@test.local", "password123", "Bob").await;
    alice
        .invite_into_workspace_and_channel(&bob, alice.default_channel_id)
        .await;

    let mut ws_bob = bob.connect_ws().await;

    // Alice opens Device 1 -> Bob receives `online`.
    let ws_alice_1 = alice.connect_ws().await;
    ws_bob
        .expect_event("Alice online on first connect", |ev| {
            matches!(ev, WsServerEvent::PresenceUpdate { user_id, status, workspace_id, .. }
                if *user_id == alice.user_id && status == "online" && *workspace_id == alice.workspace_id)
        })
        .await;

    // Alice opens Device 2, then closes Device 1 -> Alice MUST remain `online` (no `offline` broadcast!).
    let ws_alice_2 = alice.connect_ws().await;
    ws_alice_1.close().await;

    ws_bob
        .assert_no_matching_event(
            Duration::from_millis(250),
            |ev| {
                matches!(ev, WsServerEvent::PresenceUpdate { user_id, status, .. }
                    if *user_id == alice.user_id && status == "offline")
            },
            "closing 1 of 2 active WS connections must not mark user offline",
        )
        .await;

    // Closing Device 2 (last connection) -> Bob immediately receives `offline`!
    ws_alice_2.close().await;
    ws_bob
        .expect_event("Alice offline after last WS closes", |ev| {
            matches!(ev, WsServerEvent::PresenceUpdate { user_id, status, workspace_id, .. }
                if *user_id == alice.user_id && status == "offline" && *workspace_id == alice.workspace_id)
        })
        .await;

    ws_bob.close().await;
}

#[tokio::test]
async fn comm_05_group_dm_rename_and_normal_channel_update_broadcast_channels_sync() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice@test.local", "password123", "Alice").await;
    let bob = TestActor::register(node, "bob@test.local", "password123", "Bob").await;
    let charlie = TestActor::register(node, "charlie@test.local", "password123", "Charlie").await;
    alice
        .invite_into_workspace_and_channel(&bob, alice.default_channel_id)
        .await;
    alice
        .invite_into_workspace_and_channel(&charlie, alice.default_channel_id)
        .await;

    let mut ws_bob = bob.connect_ws().await;

    // 1. Normal public channel rename/topic update broadcasts `channels.sync` to members!
    let normal_ch: ChannelDto = alice
        .http
        .post(format!(
            "{}/v1/workspaces/{}/channels",
            alice.base_url, alice.workspace_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({
            "name": "eng-sync",
            "topic": "初始研发同步",
            "kind": "public"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    alice
        .http
        .post(format!(
            "{}/v1/channels/{}/members/{}",
            alice.base_url, normal_ch.id, bob.user_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    ws_bob
        .expect_event("channel.granted for eng-sync", |ev| {
            matches!(ev, WsServerEvent::ChannelGranted { channel_id: Some(cid), .. } if *cid == normal_ch.id)
        })
        .await;

    let patch_ch = alice
        .http
        .patch(format!("{}/v1/channels/{}", alice.base_url, normal_ch.id))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "eng-announcements", "topic": "全员研发同步" }))
        .send()
        .await
        .unwrap();
    assert_eq!(patch_ch.status(), 200);

    ws_bob
        .expect_event("channels.sync on normal channel update", |ev| {
            matches!(ev, WsServerEvent::ChannelsSync { workspace_id, target_user_id }
                if *workspace_id == alice.workspace_id && *target_user_id == bob.user_id)
        })
        .await;

    // 2. 3-person Group DM creation + rename broadcasts `channel.granted` then `channels.sync`!
    let group_dm: ChannelDto = alice
        .http
        .post(format!("{}/v1/channels/direct", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "user_ids": [bob.user_id, charlie.user_id]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    ws_bob
        .expect_event("channel.granted on group DM creation", |ev| {
            matches!(ev, WsServerEvent::ChannelGranted { channel_id: Some(cid), .. } if *cid == group_dm.id)
        })
        .await;

    let rename_dm = alice
        .http
        .patch(format!("{}/v1/channels/{}", alice.base_url, group_dm.id))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "发布作战室" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rename_dm.status(), 200);

    ws_bob
        .expect_event("channels.sync on group DM rename", |ev| {
            matches!(ev, WsServerEvent::ChannelsSync { workspace_id, target_user_id }
                if *workspace_id == alice.workspace_id && *target_user_id == bob.user_id)
        })
        .await;

    ws_bob.close().await;
}

#[tokio::test]
async fn comm_06_ws_rate_limiting_and_malformed_frame_resilience() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice@test.local", "password123", "Alice").await;
    let ch = alice.default_channel_id;
    let mut ws = alice.connect_ws().await;

    // 1. Malformed frame yields `invalid_ws_message` error without dropping the socket.
    ws.send_json(&json!({ "type": "unknown.command" })).await;
    ws.expect_event(
        "invalid_ws_message error",
        |ev| matches!(ev, WsServerEvent::Error { code, .. } if code == "invalid_ws_message"),
    )
    .await;

    // 2. Burst 38 messages (per-user limit is 30/min = 0.5 tokens/sec) -> even if CI CPU load
    //    refills 1..=3 tokens during serial dispatch, the burst exhausts the bucket and triggers
    //    `rate_limited` carrying the rejected message's `client_msg_id`!
    let mut sent_cids = std::collections::HashSet::with_capacity(38);
    for i in 0..38 {
        let cid = Uuid::new_v4();
        sent_cids.insert(cid);
        ws.send_json(&json!({
            "type": "message.send",
            "client_msg_id": cid,
            "channel_id": ch,
            "body": { "text": format!("msg {i}") }
        }))
        .await;
    }

    ws.expect_event("rate_limited error with client_msg_id", |ev| {
        matches!(ev, WsServerEvent::Error { code, client_msg_id: Some(cid), .. }
            if code == "rate_limited" && sent_cids.contains(cid))
    })
    .await;

    // REST fallback also returns HTTP 429 + Retry-After!
    let rest_429 = alice
        .http
        .post(format!("{}/v1/channels/{ch}/messages", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({ "text": "rest burst", "client_msg_id": Uuid::new_v4() }))
        .send()
        .await
        .unwrap();
    assert_eq!(rest_429.status(), 429);
    assert!(rest_429.headers().contains_key("retry-after"));

    ws.close().await;
}

#[tokio::test]
async fn comm_07_binary_file_upload_checksum_ws_attachment_and_permission_boundary() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice@test.local", "password123", "Alice").await;
    let bob = TestActor::register(node, "bob@test.local", "password123", "Bob").await;
    let outsider =
        TestActor::register(node, "outsider@test.local", "password123", "Outsider").await;

    let priv_ch: ChannelDto = alice
        .http
        .post(format!(
            "{}/v1/workspaces/{}/channels",
            alice.base_url, alice.workspace_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "design-files", "topic": "", "kind": "private" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    alice
        .invite_into_workspace_and_channel(&bob, priv_ch.id)
        .await;
    // Outsider is in the workspace, NOT in `design-files` private channel.
    alice
        .http
        .post(format!(
            "{}/v1/workspaces/{}/members/{}",
            alice.base_url, alice.workspace_id, outsider.user_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();

    // Real valid 32x16 PNG so inline image metadata + ThumbHash + WebP thumbnail all execute.
    let mut img = image::RgbaImage::new(32, 16);
    for pixel in img.pixels_mut() {
        *pixel = image::Rgba([0x25, 0x63, 0xEB, 0xFF]);
    }
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    let checksum = format!("{:x}", Sha256::digest(&png_bytes));

    let ticket: Value = alice
        .http
        .post(format!("{}/v1/files/presign", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "pixel.png",
            "mime": "image/png",
            "size": png_bytes.len(),
            "checksum": checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let _first_file_id = Uuid::parse_str(ticket["file_id"].as_str().unwrap()).unwrap();
    let upload_url = ticket["upload_url"].as_str().unwrap();

    // Tampered upload checksum must fail with 400.
    let bad_put = alice
        .http
        .put(format!("{}{upload_url}", alice.base_url))
        .bearer_auth(&alice.token)
        .header("content-type", "image/png")
        .header("x-checksum-sha256", "0".repeat(64))
        .body(png_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(bad_put.status(), 400);

    // Re-presign & upload valid bytes.
    let ticket2: Value = alice
        .http
        .post(format!("{}/v1/files/presign", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "pixel.png",
            "mime": "image/png",
            "size": png_bytes.len(),
            "checksum": checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let file_id = Uuid::parse_str(ticket2["file_id"].as_str().unwrap()).unwrap();
    let upload_url2 = ticket2["upload_url"].as_str().unwrap();

    let ok_put = alice
        .http
        .put(format!("{}{upload_url2}", alice.base_url))
        .bearer_auth(&alice.token)
        .header("content-type", "image/png")
        .header("x-checksum-sha256", &checksum)
        .body(png_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(ok_put.status(), 200);
    let upload_body: Value = ok_put.json().await.unwrap();
    assert_eq!(upload_body["width"], 32);
    assert_eq!(upload_body["height"], 16);
    let uploaded_thumbhash = upload_body["thumbhash"]
        .as_str()
        .expect("upload returns base64 thumbhash")
        .to_string();
    assert!(!uploaded_thumbhash.is_empty());

    let mut ws_alice = alice.connect_ws().await;
    let mut ws_bob = bob.connect_ws().await;

    ws_alice
        .send_json(&json!({
            "type": "message.send",
            "client_msg_id": Uuid::new_v4(),
            "channel_id": priv_ch.id,
            "body": {
                "text": "design asset",
                "attachments": [{
                    "file_id": file_id,
                    "name": "pixel.png",
                    "mime": "image/png",
                    "size": png_bytes.len()
                }]
            }
        }))
        .await;

    ws_bob
        .expect_event(
            "Bob receives attachment message with canonical dimensions & thumbhash",
            |ev| {
                matches!(ev, WsServerEvent::MessageCreated { channel_id, message, .. }
                if *channel_id == priv_ch.id
                    && message.body["attachments"][0]["file_id"] == file_id.to_string()
                    && message.body["attachments"][0]["width"] == 32
                    && message.body["attachments"][0]["height"] == 16
                    && message.body["attachments"][0]["thumbhash"] == uploaded_thumbhash)
            },
        )
        .await;

    // Channel member Bob can download original + WebP thumbnail; non-member Outsider gets 403!
    let bob_dl = bob
        .http
        .get(format!("{}/v1/files/{file_id}", bob.base_url))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_dl.status(), 200);
    assert_eq!(bob_dl.bytes().await.unwrap().as_ref(), png_bytes.as_slice());

    let bob_thumb = bob
        .http
        .get(format!("{}/v1/files/{file_id}/thumbnail", bob.base_url))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_thumb.status(), 200);
    assert_eq!(
        bob_thumb
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("image/webp")
    );

    let outsider_dl = outsider
        .http
        .get(format!("{}/v1/files/{file_id}", outsider.base_url))
        .bearer_auth(&outsider.token)
        .send()
        .await
        .unwrap();
    assert_eq!(outsider_dl.status(), 403);

    ws_alice.close().await;
    ws_bob.close().await;
}

#[tokio::test]
async fn comm_08_dual_node_pubsub_fanout_and_broker_outage_resync() {
    let cluster = TestCluster::dual_node_pubsub().await;
    let node_a = cluster.node(0);
    let node_b = cluster.node(1);

    let alice = TestActor::register(node_a, "alice@test.local", "password123", "Alice").await;
    let bob = TestActor::register(node_b, "bob@test.local", "password123", "Bob").await;
    let ch = alice.default_channel_id;
    alice.invite_into_workspace_and_channel(&bob, ch).await;

    // Alice connects WS to Node A; Bob connects WS to Node B!
    let mut ws_alice_a = alice.connect_ws_on(node_a).await;
    let mut ws_bob_b = bob.connect_ws_on(node_b).await;

    // 1. Message sent on Node A fans out over RESP Pub/Sub to Bob on Node B!
    let cid = Uuid::new_v4();
    ws_alice_a
        .send_json(&json!({
            "type": "message.send",
            "client_msg_id": cid,
            "channel_id": ch,
            "body": { "text": "cross-node pubsub delivery" }
        }))
        .await;

    ws_bob_b
        .expect_event("Bob on Node B receives message from Node A", |ev| {
            matches!(ev, WsServerEvent::MessageCreated { channel_id, message, .. }
                if *channel_id == ch && message.body["text"] == "cross-node pubsub delivery")
        })
        .await;

    // 2. Simulate Redis Pub/Sub outage -> subscriber reconnects & emits `server.resync`
    // -> active WS receives `realtime_resync_required` so client re-handshakes and backfills!
    cluster.broker.as_ref().unwrap().drop_all_subscribers();

    ws_bob_b
        .expect_event("realtime_resync_required after pubsub outage", |ev| {
            matches!(ev, WsServerEvent::Error { code, .. } if code == "realtime_resync_required")
        })
        .await;

    // Reconnect Bob on Node B after resync and verify cross-node delivery resumes!
    let mut ws_bob_reconnected = bob.connect_ws_on(node_b).await;
    ws_alice_a = alice.connect_ws_on(node_a).await;
    ws_alice_a
        .send_json(&json!({
            "type": "message.send",
            "client_msg_id": Uuid::new_v4(),
            "channel_id": ch,
            "body": { "text": "post-recovery cross-node message" }
        }))
        .await;
    ws_bob_reconnected
        .expect_event("post-recovery delivery on Node B", |ev| {
            matches!(ev, WsServerEvent::MessageCreated { message, .. }
                if message.body["text"] == "post-recovery cross-node message")
        })
        .await;

    ws_alice_a.close().await;
    ws_bob_reconnected.close().await;
}

#[tokio::test]
async fn comm_09_tcp_fault_proxy_sever_and_blackhole_reconnect_after_seq_backfill() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let proxy = FaultTcpProxy::start(node.addr).await;
    let proxy_ws_base = format!("ws://{}", proxy.addr);
    let proxy_http_base = format!("http://{}", proxy.addr);

    let alice = TestActor::register(node, "alice@test.local", "password123", "Alice").await;
    let bob = TestActor::register(node, "bob@test.local", "password123", "Bob").await;
    let ch = alice.default_channel_id;
    alice.invite_into_workspace_and_channel(&bob, ch).await;

    // Alice connects through FaultTcpProxy; Bob connects directly.
    let mut ws_alice = WsClientConn::connect(&proxy_ws_base, &alice.token).await;
    let mut ws_bob = bob.connect_ws().await;

    // Bob sends seq=1 while proxy is healthy.
    ws_bob
        .send_json(&json!({
            "type": "message.send",
            "client_msg_id": Uuid::new_v4(),
            "channel_id": ch,
            "body": { "text": "before network cut (seq 1)" }
        }))
        .await;
    ws_alice
        .expect_event(
            "seq 1 before cut",
            |ev| matches!(ev, WsServerEvent::MessageCreated { message, .. } if message.seq == 1),
        )
        .await;

    // Enable blackhole (drops frames silently), then hard-sever Alice's TCP connection!
    proxy.set_blackhole(true);
    proxy.sever_all();

    // While Alice is disconnected, Bob sends seq 2, 3, 4.
    for expected_seq in 2..=4 {
        ws_bob
            .send_json(&json!({
                "type": "message.send",
                "client_msg_id": Uuid::new_v4(),
                "channel_id": ch,
                "body": { "text": format!("missed while offline {expected_seq}") }
            }))
            .await;
        ws_bob
            .expect_event(
                "Bob ack",
                |ev| matches!(ev, WsServerEvent::MessageAck { seq, .. } if *seq == expected_seq),
            )
            .await;
    }

    // Restore network and reconnect Alice -> backfill `after_seq=1` recovers [2, 3, 4]!
    proxy.set_blackhole(false);
    let ws_alice_reconnected = WsClientConn::connect(&proxy_ws_base, &alice.token).await;
    assert!(ws_alice_reconnected.hello_channels.contains(&ch));

    let page: MessagePageDto = alice
        .http
        .get(format!(
            "{proxy_http_base}/v1/channels/{ch}/messages?after_seq=1&limit=50"
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let seqs: Vec<i64> = page.messages.iter().map(|m| m.seq).collect();
    assert_eq!(seqs, vec![2, 3, 4]);
    assert!(!page.has_more);

    ws_alice_reconnected.close().await;
    ws_bob.close().await;
}

#[tokio::test]
async fn comm_10_direct_message_full_lifecycle_immediate_ws_send_and_workspace_grant() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice@test.local", "password123", "Alice").await;
    let bob = TestActor::register(node, "bob@test.local", "password123", "Bob").await;
    let charlie = TestActor::register(node, "charlie@test.local", "password123", "Charlie").await;
    let dave = TestActor::register(node, "dave@test.local", "password123", "Dave").await;
    alice
        .invite_into_workspace_and_channel(&bob, alice.default_channel_id)
        .await;
    alice
        .invite_into_workspace_and_channel(&charlie, alice.default_channel_id)
        .await;
    alice
        .invite_into_workspace_and_channel(&dave, alice.default_channel_id)
        .await;

    // Both Alice and Bob connect BEFORE the DM exists.
    let mut ws_alice = alice.connect_ws().await;
    let mut ws_bob = bob.connect_ws().await;

    // 1. Alice creates a 1v1 DM with Bob.
    let dm: ChannelDto = alice
        .http
        .post(format!("{}/v1/channels/direct", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "user_ids": [bob.user_id]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dm.kind, "direct");
    assert_eq!(dm.participants.len(), 2);

    // 2. Immediately send a WS message and typing indicator WITHOUT sending
    // `channels.sync` first — the WS miss-check must authorize the fresh DM.
    let first_cid = Uuid::new_v4();
    ws_alice
        .send_json(&json!({
            "type": "typing.start",
            "channel_id": dm.id,
        }))
        .await;
    ws_alice
        .send_json(&json!({
            "type": "message.send",
            "client_msg_id": first_cid,
            "channel_id": dm.id,
            "body": { "text": "@Bob 马上开会" }
        }))
        .await;

    ws_alice
        .expect_event(
            "Alice receives ack on freshly created DM without channels.sync",
            |ev| {
                matches!(
                    ev,
                    WsServerEvent::MessageAck {
                        client_msg_id,
                        channel_id,
                        seq: 1,
                        ..
                    } if *client_msg_id == first_cid && *channel_id == dm.id
                )
            },
        )
        .await;

    // Bob receives `channel.granted` WITH `workspace_id`, AND the message itself!
    ws_bob
        .expect_event("Bob receives channel.granted with workspace_id", |ev| {
            matches!(
                ev,
                WsServerEvent::ChannelGranted {
                    channel_id: Some(cid),
                    workspace_id: Some(wid),
                    target_user_id,
                    ..
                } if *cid == dm.id && *wid == alice.workspace_id && *target_user_id == bob.user_id
            )
        })
        .await;

    let first_msg_id = match ws_bob
        .expect_event("Bob receives DM message live", |ev| {
            matches!(
                ev,
                WsServerEvent::MessageCreated { channel_id, message, .. }
                    if *channel_id == dm.id && message.body["text"] == "@Bob 马上开会"
            )
        })
        .await
    {
        WsServerEvent::MessageCreated { message, .. } => message.id,
        _ => unreachable!(),
    };

    // 3. Bob replies in a thread, reacts, pins, saves, marks read -> all views
    // resolve the DM display name ("Alice") instead of `dm-<uuid>`.
    let reply_cid = Uuid::new_v4();
    ws_bob
        .send_json(&json!({
            "type": "message.send",
            "client_msg_id": reply_cid,
            "channel_id": dm.id,
            "parent_id": first_msg_id,
            "body": { "text": "好的，马上进会议室" }
        }))
        .await;
    ws_alice
        .expect_event("Alice receives Bob's DM thread reply", |ev| {
            matches!(
                ev,
                WsServerEvent::MessageCreated { channel_id, message, .. }
                    if *channel_id == dm.id && message.parent_id == Some(first_msg_id)
            )
        })
        .await;

    let mentions_json: serde_json::Value = bob
        .http
        .get(format!("{}/v1/mentions", bob.base_url))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(mentions_json[0]["channel_name"], "Alice");

    let threads_json: serde_json::Value = bob
        .http
        .get(format!("{}/v1/threads", bob.base_url))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(threads_json[0]["channel_name"], "Alice");

    // 4. Empty PATCH on a Group DM must be rejected rather than clearing its title.
    let group_dm: ChannelDto = alice
        .http
        .post(format!("{}/v1/channels/direct", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "user_ids": [bob.user_id, charlie.user_id]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let rename_ok = alice
        .http
        .patch(format!("{}/v1/channels/{}", alice.base_url, group_dm.id))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "上线保障组" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rename_ok.status(), 200);

    let empty_patch = alice
        .http
        .patch(format!("{}/v1/channels/{}", alice.base_url, group_dm.id))
        .bearer_auth(&alice.token)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_patch.status(), 400);

    let channels_after: Vec<ChannelDto> = alice
        .http
        .get(format!(
            "{}/v1/workspaces/{}/channels",
            alice.base_url, alice.workspace_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let group_after = channels_after.iter().find(|c| c.id == group_dm.id).unwrap();
    assert_eq!(group_after.topic, "上线保障组");

    // Outsider Dave cannot access or search messages inside the DM.
    let dave_read = dave
        .http
        .get(format!("{}/v1/channels/{}/messages", dave.base_url, dm.id))
        .bearer_auth(&dave.token)
        .send()
        .await
        .unwrap();
    assert_eq!(dave_read.status(), 403);

    ws_alice.close().await;
    ws_bob.close().await;
}

#[tokio::test]
async fn create_channel_persists_all_notifications_and_syncs_peer_device() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice@test.local", "password123", "Alice").await;

    // Simulate Alice's second device already connected over WS.
    let mut ws_peer = alice.connect_ws().await;

    let created: ChannelDto = alice
        .http
        .post(format!(
            "{}/v1/workspaces/{}/channels",
            alice.base_url, alice.workspace_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({
            "name": "release-war-room",
            "topic": "v1.0",
            "kind": "public"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    ws_peer
        .expect_event("peer receives channel.granted on channel creation", |ev| {
            matches!(
                ev,
                WsServerEvent::ChannelGranted {
                    channel_id: Some(cid),
                    workspace_id: Some(wid),
                    target_user_id,
                    ..
                } if *cid == created.id && *wid == alice.workspace_id && *target_user_id == alice.user_id
            )
        })
        .await;

    let prefs: Vec<Value> = alice
        .http
        .get(format!(
            "{}/v1/me/channel_notification_preferences?workspace_id={}",
            alice.base_url, alice.workspace_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let default_pref = prefs
        .iter()
        .find(|item| item["channel_id"] == alice.default_channel_id.to_string())
        .expect("default workspace channel should expose notify_level preference");
    assert_eq!(default_pref["notify_level"], "all");

    let created_pref = prefs
        .iter()
        .find(|item| item["channel_id"] == created.id.to_string())
        .expect("newly created channel should expose notify_level preference");
    assert_eq!(created_pref["notify_level"], "all");

    ws_peer.close().await;
}

#[tokio::test]
async fn legacy_ws_clients_receive_direct_mentions_only_while_v2_clients_receive_broadcast_and_direct()
 {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice@test.local", "password123", "Alice").await;
    let bob = TestActor::register(node, "bob@test.local", "password123", "Bob").await;
    let carol = TestActor::register(node, "carol@test.local", "password123", "Carol").await;
    let ch = alice.default_channel_id;
    alice.invite_into_workspace_and_channel(&bob, ch).await;
    alice.invite_into_workspace_and_channel(&carol, ch).await;

    // Carol connects as a legacy client (no `v=2`), Bob connects as a v2 client.
    let mut ws_carol_legacy = WsClientConn::connect(&node.ws_base_url, &carol.token).await;
    let mut ws_bob_v2 = WsClientConn::connect_v2(&node.ws_base_url, &bob.token).await;

    let sent: oarchat_server::models::MessageDto = alice
        .http
        .post(format!("{}/v1/channels/{ch}/messages", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({ "text": "@all @Bob 请确认发布时间" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    // Legacy client receives ONLY direct mentions (`[bob]`) in `message.mentions`
    // so it will NOT auto-follow broadcast-only recipient Carol into the thread.
    ws_carol_legacy
        .expect_event(
            "legacy WS receives only direct mentions in message.mentions",
            |ev| {
                matches!(
                    ev,
                    WsServerEvent::MessageCreated { message, .. }
                        if message.id == sent.id && message.mentions == vec![bob.user_id]
                )
            },
        )
        .await;

    // v2 client receives full broadcast + direct mentions in `message.mentions`
    // alongside `direct_mentions == [bob]`.
    ws_bob_v2
        .expect_event(
            "v2 WS receives full broadcast mentions + direct_mentions",
            |ev| {
                matches!(
                    ev,
                    WsServerEvent::MessageCreated {
                        message,
                        direct_mentions,
                        ..
                    } if message.id == sent.id
                        && message.mentions.contains(&bob.user_id)
                        && message.mentions.contains(&carol.user_id)
                        && *direct_mentions == vec![bob.user_id]
                )
            },
        )
        .await;

    ws_carol_legacy.close().await;
    ws_bob_v2.close().await;
}

#[tokio::test]
async fn comm_13_legacy_draft_put_preserves_mentions_while_explicit_empty_clears() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice-draft@test.local", "password123", "Alice").await;
    let member_all = TestActor::register(node, "all-draft@test.local", "password123", "all").await;
    let bob = TestActor::register(node, "bob-draft@test.local", "password123", "Bob").await;

    let ch = alice.default_channel_id;
    alice
        .invite_into_workspace_and_channel(&member_all, ch)
        .await;
    alice.invite_into_workspace_and_channel(&bob, ch).await;

    // 1. New client saves a draft targeting personal member `all`.
    let put_new = alice
        .http
        .put(format!("{}/v1/channels/{ch}/draft", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "text": "**Release** @all ",
            "mentions": [{
                "start": 12,
                "end": 16,
                "user_id": member_all.user_id.to_string(),
                "display_name": "all"
            }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_new.status(), 200);

    // 2. Legacy client appends a few words while omitting `mentions`.
    let put_legacy = alice
        .http
        .put(format!("{}/v1/channels/{ch}/draft", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "text": "**Release** @all please review"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_legacy.status(), 200);

    let drafts: Vec<Value> = alice
        .http
        .get(format!("{}/v1/drafts", alice.base_url))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let draft = drafts
        .iter()
        .find(|d| d["channel_id"] == ch.to_string())
        .expect("saved draft must be returned");
    assert_eq!(draft["text"], "**Release** @all please review");
    assert_eq!(
        draft["mentions"],
        json!([{
            "start": 12,
            "end": 16,
            "user_id": member_all.user_id.to_string(),
            "display_name": "all"
        }])
    );

    // 3. New client explicitly clears mentions by sending `"mentions": []`.
    let put_clear = alice
        .http
        .put(format!("{}/v1/channels/{ch}/draft", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "text": "**Release** @all please review",
            "mentions": []
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_clear.status(), 200);

    let drafts_after_clear: Vec<Value> = alice
        .http
        .get(format!("{}/v1/drafts", alice.base_url))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cleared_draft = drafts_after_clear
        .iter()
        .find(|d| d["channel_id"] == ch.to_string())
        .expect("cleared draft must still be returned");
    assert_eq!(cleared_draft["mentions"], json!([]));
}

#[tokio::test]
async fn comm_14_video_thumbnail_upload_auth_serving_and_metadata_enrichment() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice-vid@test.local", "password123", "Alice").await;
    let bob = TestActor::register(node, "bob-vid@test.local", "password123", "Bob").await;
    let outsider =
        TestActor::register(node, "outsider-vid@test.local", "password123", "Outsider").await;

    let priv_ch: ChannelDto = alice
        .http
        .post(format!(
            "{}/v1/workspaces/{}/channels",
            alice.base_url, alice.workspace_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "video-review", "kind": "private" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    alice
        .invite_into_workspace_and_channel(&bob, priv_ch.id)
        .await;
    alice
        .invite_into_workspace_and_channel(&outsider, alice.default_channel_id)
        .await;

    // 1. Alice uploads an MP4 video (minimal ftyp header payload).
    let mp4_bytes: Vec<u8> = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isommp41".to_vec();
    let mp4_checksum = format!("{:x}", Sha256::digest(&mp4_bytes));
    let ticket: Value = alice
        .http
        .post(format!("{}/v1/files/presign", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "launch-1080p60.mp4",
            "mime": "video/mp4",
            "size": mp4_bytes.len(),
            "checksum": mp4_checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let video_id = Uuid::parse_str(ticket["file_id"].as_str().unwrap()).unwrap();
    let upload_url = ticket["upload_url"].as_str().unwrap();

    let put_mp4 = alice
        .http
        .put(format!("{}{upload_url}", alice.base_url))
        .bearer_auth(&alice.token)
        .header("content-type", "video/mp4")
        .header("x-checksum-sha256", &mp4_checksum)
        .body(mp4_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(put_mp4.status(), 200);

    // 2. Before poster upload, GET /v1/files/{id}/thumbnail MUST return 404 (never raw MP4 passthrough).
    let missing_thumb = alice
        .http
        .get(format!("{}/v1/files/{video_id}/thumbnail", alice.base_url))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    assert_eq!(missing_thumb.status(), 404);

    // Build a valid 1280x720 RGB poster PNG.
    let mut poster_img = image::RgbImage::new(1280, 720);
    for (x, y, px) in poster_img.enumerate_pixels_mut() {
        *px = image::Rgb([((x * 255) / 1280) as u8, ((y * 255) / 720) as u8, 0x6E]);
    }
    let mut poster_png = Vec::new();
    image::DynamicImage::ImageRgb8(poster_img)
        .write_to(
            &mut std::io::Cursor::new(&mut poster_png),
            image::ImageFormat::Png,
        )
        .unwrap();

    // 3. Non-uploader Bob & Outsider MUST NOT upload or overwrite Alice's video cover (403).
    let bob_put = bob
        .http
        .put(format!("{}/v1/files/{video_id}/thumbnail", bob.base_url))
        .bearer_auth(&bob.token)
        .header("content-type", "image/png")
        .body(poster_png.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(bob_put.status(), 403);

    let outsider_put = outsider
        .http
        .put(format!(
            "{}/v1/files/{video_id}/thumbnail",
            outsider.base_url
        ))
        .bearer_auth(&outsider.token)
        .header("content-type", "image/png")
        .body(poster_png.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(outsider_put.status(), 403);

    // 4. Invalid non-image bytes from uploader MUST fail with 400 invalid_thumbnail_image.
    let bad_img = alice
        .http
        .put(format!("{}/v1/files/{video_id}/thumbnail", alice.base_url))
        .bearer_auth(&alice.token)
        .header("content-type", "image/jpeg")
        .body(b"not-a-valid-image-payload".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(bad_img.status(), 400);

    // 5. Uploader Alice uploads valid 1280x720 poster -> 200 with canonical dims + ThumbHash.
    let ok_thumb = alice
        .http
        .put(format!("{}/v1/files/{video_id}/thumbnail", alice.base_url))
        .bearer_auth(&alice.token)
        .header("content-type", "image/png")
        .body(poster_png.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(ok_thumb.status(), 200);
    let thumb_resp: oarchat_server::models::UploadFileThumbnailResponse =
        ok_thumb.json().await.unwrap();
    assert!(thumb_resp.ok);
    assert_eq!(thumb_resp.file_id, video_id);
    assert_eq!(thumb_resp.width, Some(1280));
    assert_eq!(thumb_resp.height, Some(720));
    let expected_hash = thumb_resp
        .thumbhash
        .clone()
        .expect("video thumbnail upload must return thumbhash");
    assert!(!expected_hash.is_empty());

    // 6. Send message referencing video -> server auto-enriches attachment with dims + thumbhash.
    let mut ws_alice = alice.connect_ws().await;
    let mut ws_bob = bob.connect_ws().await;
    ws_alice
        .send_json(&json!({
            "type": "message.send",
            "client_msg_id": Uuid::new_v4(),
            "channel_id": priv_ch.id,
            "body": {
                "text": "new launch video",
                "attachments": [{
                    "file_id": video_id,
                    "name": "launch-1080p60.mp4",
                    "mime": "video/mp4",
                    "size": mp4_bytes.len()
                }]
            }
        }))
        .await;
    ws_bob
        .expect_event(
            "Bob receives video message with server-enriched dimensions & thumbhash",
            |ev| {
                matches!(ev, WsServerEvent::MessageCreated { channel_id, message, .. }
                    if *channel_id == priv_ch.id
                        && message.body["attachments"][0]["file_id"] == video_id.to_string()
                        && message.body["attachments"][0]["width"] == 1280
                        && message.body["attachments"][0]["height"] == 720
                        && message.body["attachments"][0]["thumbhash"] == expected_hash)
            },
        )
        .await;

    // 7. Channel member Bob fetches cached Retina WebP poster; non-member Outsider gets 403.
    let bob_thumb = bob
        .http
        .get(format!("{}/v1/files/{video_id}/thumbnail", bob.base_url))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_thumb.status(), 200);
    assert_eq!(
        bob_thumb
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("image/webp")
    );
    assert_eq!(
        bob_thumb
            .headers()
            .get("x-oarchat-thumbnail")
            .and_then(|v| v.to_str().ok()),
        Some("cached")
    );
    let webp_bytes = bob_thumb.bytes().await.unwrap();
    let decoded = image::load_from_memory(&webp_bytes).expect("valid webp video poster");
    assert_eq!(decoded.width(), 960);
    assert_eq!(decoded.height(), 540);

    let outsider_thumb = outsider
        .http
        .get(format!(
            "{}/v1/files/{video_id}/thumbnail",
            outsider.base_url
        ))
        .bearer_auth(&outsider.token)
        .send()
        .await
        .unwrap();
    assert_eq!(outsider_thumb.status(), 403);

    // 8. Files Center listing returns FileDto with width, height, and thumbhash populated.
    let files_resp: Value = bob
        .http
        .get(format!(
            "{}/v1/files?workspace_id={}",
            bob.base_url, alice.workspace_id
        ))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let listed = files_resp
        .as_array()
        .expect("files array")
        .iter()
        .find(|f| f["id"] == video_id.to_string())
        .expect("video must appear in workspace files list");
    assert_eq!(listed["width"], 1280);
    assert_eq!(listed["height"], 720);
    assert_eq!(listed["thumbhash"], expected_hash);

    // 9. Reject PUT /v1/files/{non_video_id}/thumbnail on non-video files (400).
    let txt_bytes = b"hello world".to_vec();
    let txt_checksum = format!("{:x}", Sha256::digest(&txt_bytes));
    let txt_ticket: Value = alice
        .http
        .post(format!("{}/v1/files/presign", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "notes.txt",
            "mime": "text/plain",
            "size": txt_bytes.len(),
            "checksum": txt_checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let txt_id = Uuid::parse_str(txt_ticket["file_id"].as_str().unwrap()).unwrap();
    let txt_url = txt_ticket["upload_url"].as_str().unwrap();
    let txt_put = alice
        .http
        .put(format!("{}{txt_url}", alice.base_url))
        .bearer_auth(&alice.token)
        .header("content-type", "text/plain")
        .header("x-checksum-sha256", &txt_checksum)
        .body(txt_bytes)
        .send()
        .await
        .unwrap();
    assert_eq!(txt_put.status(), 200);
    let reject_non_video = alice
        .http
        .put(format!("{}/v1/files/{txt_id}/thumbnail", alice.base_url))
        .bearer_auth(&alice.token)
        .header("content-type", "image/png")
        .body(poster_png)
        .send()
        .await
        .unwrap();
    assert_eq!(reject_non_video.status(), 400);

    ws_alice.close().await;
    ws_bob.close().await;
}

/// 15. Content-addressable instant file reuse (WeChat-style "秒传"):
///     - Same-workspace member reuses committed object + thumbnail metadata with zero PUT bytes
///     - Legacy clients omitting `allow_instant_reuse` preserve normal upload behavior
///     - Deduplicated workspace storage quota counts shared physical blobs once and allows
///       0-delta instant reuse at 100% storage usage while still enforcing single-file plan limits
///     - Strict multi-tenant isolation (cross-workspace & unauthorized external guest never dedup)
///     - Reference-counted GC preserves physical object + `-thumb` until the LAST `files` row
///       pointing to that `object_key` is deleted, then physically reclaims both.
#[tokio::test]
async fn comm_15_file_instant_reuse_dedup_refcount_gc_and_isolation() {
    let cluster = TestCluster::single_node().await;
    let node = cluster.node(0);
    let alice = TestActor::register(node, "alice-reuse@test.local", "password123", "Alice").await;
    let bob = TestActor::register(node, "bob-reuse@test.local", "password123", "Bob").await;
    let carol = TestActor::register(node, "carol-reuse@test.local", "password123", "Carol").await;
    let guest =
        TestActor::register(node, "guest-reuse@test.local", "password123", "GuestDave").await;

    // Create private channel in Alice's workspace, invite Bob as regular member, and add GuestDave
    // as an external guest in the workspace (initially NOT in `ch_id`).
    let priv_ch: ChannelDto = alice
        .http
        .post(format!(
            "{}/v1/workspaces/{}/channels",
            alice.base_url, alice.workspace_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "media-lab", "kind": "private" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ch_id = priv_ch.id;
    alice.invite_into_workspace_and_channel(&bob, ch_id).await;
    sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'guest') ON CONFLICT DO NOTHING",
    )
    .bind(alice.workspace_id)
    .bind(guest.user_id)
    .execute(&node.pool)
    .await
    .unwrap();

    // 1. Alice uploads a video + poster thumbnail through normal 3-step flow.
    let video_bytes = vec![0x56u8; 48 * 1024];
    let video_checksum = format!("{:x}", Sha256::digest(&video_bytes));
    let mut poster_img = image::RgbaImage::new(640, 360);
    for px in poster_img.pixels_mut() {
        *px = image::Rgba([24, 118, 210, 255]);
    }
    let mut poster_png = Vec::new();
    image::DynamicImage::ImageRgba8(poster_img)
        .write_to(
            &mut std::io::Cursor::new(&mut poster_png),
            image::ImageFormat::Png,
        )
        .unwrap();

    let alice_pre: Value = alice
        .http
        .post(format!("{}/v1/files/presign", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "launch-cut.mp4",
            "mime": "video/mp4",
            "size": video_bytes.len(),
            "checksum": video_checksum,
            "allow_instant_reuse": true,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alice_pre.get("instant_reused"), None);
    let alice_fid = Uuid::parse_str(alice_pre["file_id"].as_str().unwrap()).unwrap();
    let alice_put = alice
        .http
        .put(format!(
            "{}{}",
            alice.base_url,
            alice_pre["upload_url"].as_str().unwrap()
        ))
        .bearer_auth(&alice.token)
        .header("content-type", "video/mp4")
        .header("x-checksum-sha256", &video_checksum)
        .body(video_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(alice_put.status(), 200);
    let thumb_put: Value = alice
        .http
        .put(format!("{}/v1/files/{alice_fid}/thumbnail", alice.base_url))
        .bearer_auth(&alice.token)
        .header("content-type", "image/png")
        .body(poster_png)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let expected_hash = thumb_put["thumbhash"].as_str().unwrap().to_string();
    assert_eq!(thumb_put["width"], 640);
    assert_eq!(thumb_put["height"], 360);

    let alice_msg_resp: Value = alice
        .http
        .post(format!("{}/v1/channels/{ch_id}/messages", alice.base_url))
        .bearer_auth(&alice.token)
        .json(&json!({
            "text": "original video",
            "attachments": [{
                "file_id": alice_fid,
                "name": "launch-cut.mp4",
                "mime": "video/mp4",
                "size": video_bytes.len(),
            }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_msg_id = Uuid::parse_str(alice_msg_resp["id"].as_str().unwrap()).unwrap();
    let shared_object_key: String =
        sqlx::query_scalar("SELECT object_key FROM files WHERE id = $1")
            .bind(alice_fid)
            .fetch_one(&node.pool)
            .await
            .unwrap();

    // 2. Legacy client (omitting `allow_instant_reuse`) does NOT get instant-reused, preserving PUT flow.
    let legacy_pre: Value = bob
        .http
        .post(format!("{}/v1/files/presign", bob.base_url))
        .bearer_auth(&bob.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "legacy-client.mp4",
            "mime": "video/mp4",
            "size": video_bytes.len(),
            "checksum": video_checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(legacy_pre.get("instant_reused"), None);
    let legacy_fid = Uuid::parse_str(legacy_pre["file_id"].as_str().unwrap()).unwrap();
    // Clean up uncommitted legacy presign row so it doesn't reserve extra quota in step 4.
    sqlx::query("DELETE FROM files WHERE id = $1")
        .bind(legacy_fid)
        .execute(&node.pool)
        .await
        .unwrap();

    // 3. Bob (same workspace member) presigns same bytes with `allow_instant_reuse: true` -> instant hit!
    let bob_pre: Value = bob
        .http
        .post(format!("{}/v1/files/presign", bob.base_url))
        .bearer_auth(&bob.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "launch-cut-reposted.mp4",
            "mime": "video/mp4",
            "size": video_bytes.len(),
            "checksum": video_checksum,
            "allow_instant_reuse": true,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_pre["instant_reused"], true);
    assert_eq!(bob_pre["has_thumbnail"], true);
    assert_eq!(bob_pre["width"], 640);
    assert_eq!(bob_pre["height"], 360);
    assert_eq!(bob_pre["thumbhash"], expected_hash);
    assert_eq!(bob_pre.get("direct_upload_url"), None);
    let bob_fid = Uuid::parse_str(bob_pre["file_id"].as_str().unwrap()).unwrap();
    assert_ne!(bob_fid, alice_fid);
    let bob_object_key: String = sqlx::query_scalar("SELECT object_key FROM files WHERE id = $1")
        .bind(bob_fid)
        .fetch_one(&node.pool)
        .await
        .unwrap();
    assert_eq!(bob_object_key, shared_object_key);

    // Bob never called PUT /content or PUT /thumbnail — downloads work immediately!
    let bob_dl = bob
        .http
        .get(format!("{}/v1/files/{bob_fid}", bob.base_url))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_dl.status(), 200);
    assert_eq!(
        bob_dl.bytes().await.unwrap().as_ref(),
        video_bytes.as_slice()
    );

    let bob_thumb = bob
        .http
        .get(format!("{}/v1/files/{bob_fid}/thumbnail", bob.base_url))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_thumb.status(), 200);
    assert_eq!(
        bob_thumb
            .headers()
            .get("x-oarchat-thumbnail")
            .and_then(|v| v.to_str().ok()),
        Some("cached")
    );
    let bob_msg_resp: Value = bob
        .http
        .post(format!("{}/v1/channels/{ch_id}/messages", bob.base_url))
        .bearer_auth(&bob.token)
        .json(&json!({
            "text": "instant reused copy",
            "attachments": [{
                "file_id": bob_fid,
                "name": "launch-cut-reposted.mp4",
                "mime": "video/mp4",
                "size": video_bytes.len(),
            }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_msg_id = Uuid::parse_str(bob_msg_resp["id"].as_str().unwrap()).unwrap();

    // 4. Deduplicated workspace storage accounting & 0-delta reuse at 100% storage quota.
    let billing_before: Value = alice
        .http
        .get(format!(
            "{}/v1/workspaces/{}/billing",
            alice.base_url, alice.workspace_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        billing_before["usage"]["storage_used_bytes"].as_i64(),
        Some(video_bytes.len() as i64),
        "deduplicated physical blob must only be counted once in workspace storage usage"
    );

    // Tighten workspace storage quota to exact current usage (0 bytes remaining).
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, storage_quota_bytes, max_upload_bytes)
         VALUES ($1, 'free', $2, $3)
         ON CONFLICT (workspace_id) DO UPDATE SET storage_quota_bytes = $2, max_upload_bytes = $3",
    )
    .bind(alice.workspace_id)
    .bind(video_bytes.len() as i64)
    .bind(10 * 1024 * 1024i64)
    .execute(&node.pool)
    .await
    .unwrap();

    // Brand-new file fails with storage_quota_exceeded when 0 bytes remain.
    let new_bytes = b"brand-new-file-payload".to_vec();
    let new_cs = format!("{:x}", Sha256::digest(&new_bytes));
    let blocked_new = bob
        .http
        .post(format!("{}/v1/files/presign", bob.base_url))
        .bearer_auth(&bob.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "new.txt",
            "mime": "text/plain",
            "size": new_bytes.len(),
            "checksum": new_cs,
            "allow_instant_reuse": true,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_new.status(), 400);
    assert_eq!(
        blocked_new.json::<Value>().await.unwrap()["code"],
        "storage_quota_exceeded"
    );

    // Instant reuse STILL succeeds at 0 remaining bytes because physical delta = 0!
    let bob_zero_delta: Value = bob
        .http
        .post(format!("{}/v1/files/presign", bob.base_url))
        .bearer_auth(&bob.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "zero-delta-copy.mp4",
            "mime": "video/mp4",
            "size": video_bytes.len(),
            "checksum": video_checksum,
            "allow_instant_reuse": true,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_zero_delta["instant_reused"], true);
    let bob_orphan_fid = Uuid::parse_str(bob_zero_delta["file_id"].as_str().unwrap()).unwrap();

    // Single-file max_upload_bytes plan cap is STILL enforced even for reusable content.
    sqlx::query("UPDATE workspace_quotas SET max_upload_bytes = $2 WHERE workspace_id = $1")
        .bind(alice.workspace_id)
        .bind((video_bytes.len() as i64) - 1)
        .execute(&node.pool)
        .await
        .unwrap();
    let blocked_single = bob
        .http
        .post(format!("{}/v1/files/presign", bob.base_url))
        .bearer_auth(&bob.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "too-large-plan.mp4",
            "mime": "video/mp4",
            "size": video_bytes.len(),
            "checksum": video_checksum,
            "allow_instant_reuse": true,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_single.status(), 413);
    // Restore generous quota for remaining isolation & GC tests.
    sqlx::query(
        "UPDATE workspace_quotas SET storage_quota_bytes = $2, max_upload_bytes = $3 WHERE workspace_id = $1",
    )
    .bind(alice.workspace_id)
    .bind(500 * 1024 * 1024i64)
    .bind(100 * 1024 * 1024i64)
    .execute(&node.pool)
    .await
    .unwrap();

    // 5. Cross-workspace isolation: Carol in another workspace MUST NOT dedup against Alice's workspace.
    let carol_pre: Value = carol
        .http
        .post(format!("{}/v1/files/presign", carol.base_url))
        .bearer_auth(&carol.token)
        .json(&json!({
            "workspace_id": carol.workspace_id,
            "name": "probe-cross-ws.mp4",
            "mime": "video/mp4",
            "size": video_bytes.len(),
            "checksum": video_checksum,
            "allow_instant_reuse": true,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        carol_pre.get("instant_reused"),
        None,
        "cross-workspace presign must NEVER instant-reuse or leak existence"
    );

    // 6. External guest isolation: GuestDave outside `ch_id` MUST NOT dedup against private channel files.
    let guest_denied_pre: Value = guest
        .http
        .post(format!("{}/v1/files/presign", guest.base_url))
        .bearer_auth(&guest.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "probe-guest.mp4",
            "mime": "video/mp4",
            "size": video_bytes.len(),
            "checksum": video_checksum,
            "allow_instant_reuse": true,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        guest_denied_pre.get("instant_reused"),
        None,
        "external guest without channel access must NEVER dedup against inaccessible workspace files"
    );
    // Once GuestDave is invited into `ch_id`, he legitimately has access and can instant-reuse.
    sqlx::query(
        "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(ch_id)
    .bind(guest.user_id)
    .execute(&node.pool)
    .await
    .unwrap();
    let guest_allowed_pre: Value = guest
        .http
        .post(format!("{}/v1/files/presign", guest.base_url))
        .bearer_auth(&guest.token)
        .json(&json!({
            "workspace_id": alice.workspace_id,
            "name": "guest-authorized.mp4",
            "mime": "video/mp4",
            "size": video_bytes.len(),
            "checksum": video_checksum,
            "allow_instant_reuse": true,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(guest_allowed_pre["instant_reused"], true);
    let guest_fid = Uuid::parse_str(guest_allowed_pre["file_id"].as_str().unwrap()).unwrap();

    // 7. Reference-counted GC safety:
    //    Deleting Bob's orphan file, Bob's message, and Guest's orphan file MUST keep physical blob
    //    and thumbnail intact while Alice's message still references `alice_fid`.
    let del_orphan = bob
        .http
        .delete(format!("{}/v1/files/{bob_orphan_fid}", bob.base_url))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_orphan.status(), 200);
    let del_guest_file = guest
        .http
        .delete(format!("{}/v1/files/{guest_fid}", guest.base_url))
        .bearer_auth(&guest.token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_guest_file.status(), 200);
    let del_bob_msg = bob
        .http
        .delete(format!("{}/v1/messages/{bob_msg_id}", bob.base_url))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_bob_msg.status(), 200);

    let pending_del_while_shared: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM deleted_storage_objects WHERE object_key = $1 AND completed_at IS NULL",
    )
    .bind(&shared_object_key)
    .fetch_one(&node.pool)
    .await
    .unwrap();
    assert_eq!(
        pending_del_while_shared, 0,
        "shared object_key must NOT be enqueued for storage deletion while Alice's row still references it"
    );
    let _ = oarchat_server::files::flush_deleted_storage_objects(&node.state, 64)
        .await
        .unwrap();
    let alice_still_ok = alice
        .http
        .get(format!("{}/v1/files/{alice_fid}", alice.base_url))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    assert_eq!(alice_still_ok.status(), 200);
    assert_eq!(
        alice_still_ok.bytes().await.unwrap().as_ref(),
        video_bytes.as_slice()
    );
    let alice_thumb_still_ok = alice
        .http
        .get(format!("{}/v1/files/{alice_fid}/thumbnail", alice.base_url))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    assert_eq!(alice_thumb_still_ok.status(), 200);

    // Deleting Alice's message removes the LAST reference -> enqueues and physically deletes both blob & `-thumb`!
    let del_alice_msg = alice
        .http
        .delete(format!("{}/v1/messages/{alice_msg_id}", alice.base_url))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    assert_eq!(del_alice_msg.status(), 200);

    let queued_after_last: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM deleted_storage_objects WHERE object_key = $1")
            .bind(&shared_object_key)
            .fetch_one(&node.pool)
            .await
            .unwrap();
    assert!(
        queued_after_last >= 1,
        "deleting the last files row referencing a shared object must enqueue physical storage deletion"
    );
    let storage = node.state.active_storage();
    let thumb_key = oarchat_server::files::thumbnail_object_key(&shared_object_key);
    let _ = oarchat_server::files::flush_deleted_storage_objects(&node.state, 64)
        .await
        .unwrap();
    // `DELETE /v1/messages/{alice_msg_id}` also spawns a background flusher that may claim the
    // immediate `deleted_storage_objects` row (`not_before = now() + 5m`) before the synchronous
    // flush above runs; meanwhile a second post-expiry row (`not_before = presign_expires_at + 30s`)
    // remains intentionally uncompleted for ~15.5m. Wait until at least one immediate cleanup row
    // has completed and both backing objects are physically gone.
    let flush_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let completed: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM deleted_storage_objects WHERE object_key = $1 AND completed_at IS NOT NULL",
        )
        .bind(&shared_object_key)
        .fetch_one(&node.pool)
        .await
        .unwrap();
        let blob_gone = !storage.exists(&shared_object_key).await.unwrap();
        let thumb_gone = !storage.exists(&thumb_key).await.unwrap();
        if completed >= 1 && blob_gone && thumb_gone {
            break;
        }
        assert!(
            tokio::time::Instant::now() < flush_deadline,
            "timed out waiting for immediate deleted_storage_objects flush to complete for {shared_object_key} (completed={completed}, blob_gone={blob_gone}, thumb_gone={thumb_gone})"
        );
        let ready_to_flush: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM deleted_storage_objects WHERE object_key = $1 AND completed_at IS NULL AND not_before <= now()",
        )
        .bind(&shared_object_key)
        .fetch_one(&node.pool)
        .await
        .unwrap();
        if ready_to_flush > 0 {
            let flushed = oarchat_server::files::flush_deleted_storage_objects(&node.state, 64)
                .await
                .unwrap();
            if flushed == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        } else {
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }
    assert!(
        !storage.exists(&shared_object_key).await.unwrap(),
        "backing blob must be physically removed once the last reference is deleted"
    );
    assert!(
        !storage.exists(&thumb_key).await.unwrap(),
        "shared thumbnail must also be physically removed once the last reference is deleted"
    );
}
