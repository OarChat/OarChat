use crate::state::wait_for_shutdown;
use futures_util::StreamExt;
use redis::aio::ConnectionManager;
use serde_json::Value;
use std::time::Duration;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

pub const EVENT_CHANNEL: &str = "omachat:events";

macro_rules! wait_step {
    ($sd:expr, $to:expr, $fut:expr, $tag:literal) => {
        tokio::select! {
            () = wait_for_shutdown($sd) => return Ok(true),
            r = tokio::time::timeout($to, $fut) => r.map_err(|_| anyhow::anyhow!(concat!("redis pubsub ", $tag, " timed out")))??,
        }
    };
}

pub async fn publish(r: &mut ConnectionManager, ev: &Value) -> Result<(), redis::RedisError> {
    let mut cmd = redis::cmd("PUBLISH");
    cmd.arg(EVENT_CHANNEL).arg(ev.to_string());
    cmd.query_async::<i64>(r).await.map(|_| ())
}

pub fn event_channel_id(ev: &Value) -> Option<Uuid> {
    Uuid::parse_str(ev.get("channel_id")?.as_str()?).ok()
}

#[allow(dead_code)]
pub fn spawn_redis_subscriber(url: String, hub: broadcast::Sender<Value>) {
    spawn_redis_subscriber_with_shutdown(url, hub, watch::channel(false).1);
}

pub fn spawn_redis_subscriber_with_shutdown(
    url: String,
    hub: broadcast::Sender<Value>,
    mut sd: watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        let (mut resync, iv, to) = (false, Duration::from_secs(20), Duration::from_secs(5));
        while !*sd.borrow() {
            match run_subscriber_with_keepalive(&url, &hub, resync, iv, to, &mut sd).await {
                Ok(true) => break,
                Ok(false) => tracing::warn!("redis subscriber ended; reconnecting"),
                Err(error) => tracing::warn!(?error, "redis subscriber failed; reconnecting"),
            }
            resync = true;
            tokio::select! {
                () = wait_for_shutdown(&mut sd) => break,
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    });
}

pub(crate) async fn run_subscriber_with_keepalive(
    url: &str,
    hub: &broadcast::Sender<Value>,
    resync: bool,
    every: Duration,
    to: Duration,
    sd: &mut watch::Receiver<bool>,
) -> anyhow::Result<bool> {
    if *sd.borrow() {
        return Ok(true);
    }
    let client = redis::Client::open(url)?;
    let (mut sink, mut stream) = wait_step!(sd, to, client.get_async_pubsub(), "connect").split();
    wait_step!(sd, to, sink.subscribe(EVENT_CHANNEL), "initial subscribe");
    tracing::info!("subscribed to {EVENT_CHANNEL}");
    if resync {
        let _ = hub.send(serde_json::json!({ "type": "server.resync" }));
    }
    let mut iv = tokio::time::interval(every);
    iv.tick().await;
    loop {
        tokio::select! {
            () = wait_for_shutdown(sd) => return Ok(true),
            next = stream.next() => match next {
                None => return Ok(false),
                Some(m) => if let Ok(p) = m.get_payload::<String>() {
                    match serde_json::from_str::<Value>(&p) {
                        Ok(ev) => { let _ = hub.send(ev); }
                        Err(_) => tracing::warn!("skipping malformed realtime event"),
                    }
                }
            },
            _ = iv.tick() => { wait_step!(sd, to, sink.subscribe(EVENT_CHANNEL), "keepalive"); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn pubsub_detects_half_open_blackhole_via_ping_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            // Answer any initial client metadata handshakes (`CLIENT SETINFO`),
            // acknowledge the first `SUBSCRIBE`, and then blackhole all further
            // traffic so only the keepalive probe can detect the dead peer.
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                if n == 0 {
                    return;
                }
                let text = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let setinfo_count = text.matches("setinfo").count();
                for _ in 0..setinfo_count {
                    socket.write_all(b"+OK\r\n").await.unwrap();
                }
                if text.contains("subscribe") {
                    let ack = format!(
                        "*3\r\n$9\r\nsubscribe\r\n${}\r\n{}\r\n:1\r\n",
                        EVENT_CHANNEL.len(),
                        EVENT_CHANNEL
                    );
                    socket.write_all(ack.as_bytes()).await.unwrap();
                    break;
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let (hub, mut rx) = broadcast::channel(16);
        let (_stop_tx, mut stop_rx) = watch::channel(false);
        let url = format!("redis://{addr}");
        let result = run_subscriber_with_keepalive(
            &url,
            &hub,
            true,
            Duration::from_millis(40),
            Duration::from_millis(40),
            &mut stop_rx,
        )
        .await;
        let err = result.expect_err("blackholed pubsub must fail keepalive timeout");
        assert!(
            err.to_string().contains("keepalive timed out"),
            "unexpected error: {err:#}"
        );
        let resync = rx
            .try_recv()
            .expect("emit_resync must broadcast server.resync");
        assert_eq!(resync["type"], "server.resync");
        server.abort();
    }

    #[tokio::test]
    async fn pubsub_keepalive_preserves_single_delivery_on_live_redis() {
        let redis_url =
            std::env::var("REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6379".to_string());
        let client = redis::Client::open(redis_url.clone()).unwrap();
        let Ok(Ok(mut conn)) =
            tokio::time::timeout(Duration::from_millis(500), ConnectionManager::new(client)).await
        else {
            return;
        };
        let (hub, mut rx) = broadcast::channel(32);
        let (stop_tx, mut stop_rx) = watch::channel(false);
        let url_for_sub = redis_url.clone();
        let hub_for_sub = hub.clone();
        let handle = tokio::spawn(async move {
            run_subscriber_with_keepalive(
                &url_for_sub,
                &hub_for_sub,
                false,
                Duration::from_millis(30),
                Duration::from_secs(2),
                &mut stop_rx,
            )
            .await
        });
        // Wait across multiple keepalive `subscribe` ticks, then publish a unique event.
        tokio::time::sleep(Duration::from_millis(120)).await;
        let marker = Uuid::new_v4().to_string();
        publish(
            &mut conn,
            &serde_json::json!({ "type": "test.keepalive", "marker": marker }),
        )
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        let _ = stop_tx.send(true);
        let exited_cleanly = handle.await.unwrap().unwrap();
        assert!(exited_cleanly);

        let mut matching = 0;
        while let Ok(event) = rx.try_recv() {
            if event.get("marker").and_then(Value::as_str) == Some(marker.as_str()) {
                matching += 1;
            }
        }
        assert_eq!(matching, 1, "event must be delivered exactly once");
    }

    #[tokio::test]
    async fn wait_for_shutdown_stays_pending_when_sender_dropped_false_and_wakes_on_true() {
        let (tx, mut rx_dropped) = watch::channel(false);
        drop(tx);
        let dropped_timeout = tokio::time::timeout(
            Duration::from_millis(40),
            wait_for_shutdown(&mut rx_dropped),
        )
        .await;
        assert!(
            dropped_timeout.is_err(),
            "dropping a false shutdown sender must not resolve wait_for_shutdown"
        );

        let (tx_live, mut rx_live) = watch::channel(false);
        let waiter = tokio::spawn(async move {
            wait_for_shutdown(&mut rx_live).await;
        });
        let _ = tx_live.send(false);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(
            !waiter.is_finished(),
            "sending false must not trigger shutdown"
        );
        tx_live.send(true).unwrap();
        tokio::time::timeout(Duration::from_millis(100), waiter)
            .await
            .expect("sending true must resolve wait_for_shutdown immediately")
            .unwrap();
    }

    #[tokio::test]
    async fn pubsub_initial_handshake_and_subscribe_enforce_timeout_and_shutdown() {
        // 1. Half-open blackhole during initial `SUBSCRIBE` (after `CLIENT SETINFO`) times out.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                if n == 0 {
                    return;
                }
                let text = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let setinfo_count = text.matches("setinfo").count();
                for _ in 0..setinfo_count {
                    socket.write_all(b"+OK\r\n").await.unwrap();
                }
                if text.contains("subscribe") {
                    // Never ACK the initial SUBSCRIBE.
                    break;
                }
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let (hub, _rx) = broadcast::channel(8);
        let (_stop_tx, mut stop_rx) = watch::channel(false);
        let err = run_subscriber_with_keepalive(
            &format!("redis://{addr}"),
            &hub,
            false,
            Duration::from_secs(10),
            Duration::from_millis(40),
            &mut stop_rx,
        )
        .await
        .expect_err("stalled initial subscribe must time out");
        assert!(
            err.to_string().contains("timed out"),
            "unexpected error: {err:#}"
        );
        server.abort();

        // 2. Shutdown signal aborts a stalled initial connection immediately.
        let stall_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let stall_addr = stall_listener.local_addr().unwrap();
        let stall_server = tokio::spawn(async move {
            let (_socket, _) = stall_listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let (stop_tx, mut stop_rx) = watch::channel(false);
        let sub_task = tokio::spawn(async move {
            run_subscriber_with_keepalive(
                &format!("redis://{stall_addr}"),
                &hub,
                false,
                Duration::from_secs(10),
                Duration::from_secs(5),
                &mut stop_rx,
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(20)).await;
        stop_tx.send(true).unwrap();
        let exited = tokio::time::timeout(Duration::from_millis(200), sub_task)
            .await
            .expect("stalled connect must exit immediately on shutdown")
            .unwrap()
            .unwrap();
        assert!(exited);
        stall_server.abort();
    }
}
