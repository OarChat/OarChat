use arc_swap::ArcSwap;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use futures_util::{SinkExt, StreamExt};
use oarchat_server::config::MailTransport;
use oarchat_server::dynamic_config::{
    BootstrapSeed, ConfigCrypto, DynamicMailer, RuntimeSnapshot, admin_ip_allowed,
    ip_matches_any_cidr, load_runtime_from_db, publish_runtime_monotonic, seed_and_load_runtime,
    spawn_config_listener,
};
use oarchat_server::email_tokens;
use oarchat_server::models::{AuthResponse, ChannelDto, PresignFileResponse, WsServerEvent};
use oarchat_server::oauth::{OAuthConfig, OAuthProviderConfig};
use oarchat_server::state::AppState;
use oarchat_server::storage::{LocalStorage, Storage};
use oarchat_server::test_db::{TestDb, test_database_url};
use oarchat_server::{api, ops_web};
use reqwest::header::SET_COOKIE;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use uuid::Uuid;

const TEST_JWT_SECRET: &str = "ops-admin-integration-jwt-secret-32-bytes-minimum!!";
const TEST_MASTER_KEY: [u8; 32] = [0x42; 32];

static HARNESS_POOLS: std::sync::OnceLock<Mutex<std::collections::HashMap<String, sqlx::PgPool>>> =
    std::sync::OnceLock::new();

fn harness_pools() -> &'static Mutex<std::collections::HashMap<String, sqlx::PgPool>> {
    HARNESS_POOLS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

struct DualPortHarness {
    pub db: TestDb,
    pub public_base: String,
    pub public_ws: String,
    pub admin_base: String,
    pub runtime: Arc<ArcSwap<RuntimeSnapshot>>,
    pub hub: broadcast::Sender<Value>,
    pub state: AppState,
    pub files_dir: TempDir,
    shutdown_tx: watch::Sender<bool>,
    public_task: JoinHandle<()>,
    admin_task: JoinHandle<()>,
}

impl DualPortHarness {
    async fn boot() -> Self {
        Self::boot_with_options("development", false, OAuthConfig::default()).await
    }

    async fn boot_with_ws_recheck(ws_recheck: Duration) -> Self {
        Self::boot_full(
            "development",
            false,
            OAuthConfig::default(),
            ws_recheck,
            Duration::from_secs(60),
        )
        .await
    }

    async fn boot_with_lease_hb(lease_hb: Duration) -> Self {
        Self::boot_full(
            "development",
            false,
            OAuthConfig::default(),
            Duration::from_secs(30),
            lease_hb,
        )
        .await
    }

    async fn boot_with_gc_hb(gc_hb: Duration) -> Self {
        Self::boot_full_with_gc(
            "development",
            false,
            OAuthConfig::default(),
            Duration::from_secs(30),
            Duration::from_secs(60),
            gc_hb,
        )
        .await
    }

    async fn boot_with_options(
        app_env: &str,
        trust_proxy_headers: bool,
        oauth: OAuthConfig,
    ) -> Self {
        Self::boot_full_with_bases(
            app_env,
            trust_proxy_headers,
            oauth,
            Duration::from_secs(30),
            Duration::from_secs(60),
            Duration::from_secs(60),
            None,
            None,
        )
        .await
    }

    async fn boot_with_prod_bases(app_base_url: &str, public_api_base_url: &str) -> Self {
        Self::boot_full_with_bases(
            "production",
            false,
            OAuthConfig::default(),
            Duration::from_secs(30),
            Duration::from_secs(60),
            Duration::from_secs(60),
            Some(app_base_url.to_string()),
            Some(public_api_base_url.to_string()),
        )
        .await
    }

    async fn boot_full(
        app_env: &str,
        trust_proxy_headers: bool,
        oauth: OAuthConfig,
        ws_recheck: Duration,
        lease_hb: Duration,
    ) -> Self {
        Self::boot_full_with_gc(
            app_env,
            trust_proxy_headers,
            oauth,
            ws_recheck,
            lease_hb,
            Duration::from_secs(60),
        )
        .await
    }

    async fn boot_full_with_gc(
        app_env: &str,
        trust_proxy_headers: bool,
        oauth: OAuthConfig,
        ws_recheck: Duration,
        lease_hb: Duration,
        gc_hb: Duration,
    ) -> Self {
        Self::boot_full_with_bases(
            app_env,
            trust_proxy_headers,
            oauth,
            ws_recheck,
            lease_hb,
            gc_hb,
            None,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn boot_full_with_bases(
        app_env: &str,
        trust_proxy_headers: bool,
        oauth: OAuthConfig,
        ws_recheck: Duration,
        lease_hb: Duration,
        gc_hb: Duration,
        override_app_base_url: Option<String>,
        override_public_api_base_url: Option<String>,
    ) -> Self {
        let db = TestDb::new().await;
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let (hub, _) = broadcast::channel(512);
        let files_dir = tempfile::tempdir().unwrap();
        let storage: Arc<dyn Storage> = Arc::new(LocalStorage::new(files_dir.path().to_path_buf()));

        let public_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let public_addr = public_listener.local_addr().unwrap();
        let public_base = format!("http://{public_addr}");
        let public_ws = format!("ws://{public_addr}");

        let admin_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let admin_addr = admin_listener.local_addr().unwrap();
        let admin_base = format!("http://{admin_addr}");

        let effective_app_base = override_app_base_url.unwrap_or_else(|| public_base.clone());
        let effective_api_base =
            override_public_api_base_url.unwrap_or_else(|| public_base.clone());

        let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
        let seed = BootstrapSeed {
            app_env: app_env.to_string(),
            fallback_jwt_secret: TEST_JWT_SECRET.to_string(),
            app_base_url: effective_app_base.clone(),
            public_api_base_url: effective_api_base.clone(),
            mail_transport: MailTransport::Log,
            mail_from: "OarChat <noreply@oarchat.local>".to_string(),
            oauth: oauth.clone(),
            s3: None,
            billing: None,
        };
        let initial_snap = seed_and_load_runtime(&db.pool, &crypto, &seed)
            .await
            .expect("seed_and_load_runtime");
        let runtime = Arc::new(ArcSwap::from_pointee(initial_snap));

        let state = AppState::with_optional_redis(
            db.pool.clone(),
            None,
            TEST_JWT_SECRET.to_string(),
            hub.clone(),
            storage,
            effective_app_base,
            trust_proxy_headers,
            oauth,
            shutdown_rx,
        )
        .with_files_dir(files_dir.path().to_path_buf())
        .with_public_api_base_url(effective_api_base)
        .with_runtime(runtime.clone(), crypto, app_env.to_string())
        .with_ws_token_recheck_interval(ws_recheck)
        .with_upload_lease_heartbeat_interval(lease_hb)
        .with_gc_claim_heartbeat_interval(gc_hb);

        let public_router = api::router(state.clone());
        let admin_router = ops_web::router(state.clone());

        let public_task = tokio::spawn(async move {
            let _ = axum::serve(
                public_listener,
                public_router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });
        let admin_task = tokio::spawn(async move {
            let _ = axum::serve(
                admin_listener,
                admin_router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await;
        });

        harness_pools()
            .lock()
            .unwrap()
            .insert(public_base.clone(), db.pool.clone());

        Self {
            db,
            public_base,
            public_ws,
            admin_base,
            runtime,
            hub,
            state,
            files_dir,
            shutdown_tx,
            public_task,
            admin_task,
        }
    }
}

impl Drop for DualPortHarness {
    fn drop(&mut self) {
        if let Ok(mut map) = harness_pools().lock() {
            map.remove(&self.public_base);
        }
        let _ = self.shutdown_tx.send(true);
        self.public_task.abort();
        self.admin_task.abort();
    }
}

fn ws_bearer_req(ws_base: &str, token: &str) -> tokio_tungstenite::tungstenite::http::Request<()> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    let mut req = format!("{ws_base}/v1/ws")
        .into_client_request()
        .expect("valid ws url");
    req.headers_mut().insert(
        "authorization",
        format!("Bearer {token}").parse().expect("valid bearer"),
    );
    req
}

#[derive(Clone)]
struct AdminClient {
    http: reqwest::Client,
    admin_base: String,
    password: String,
    pub cookie: String,
    pub csrf: String,
    pub forwarded_for: Option<String>,
}

impl AdminClient {
    async fn setup_dev_owner(admin_base: &str, email: &str, password: &str) -> Self {
        Self::setup_dev_owner_inner(admin_base, email, password, None).await
    }

    async fn setup_dev_owner_proxied(
        admin_base: &str,
        email: &str,
        password: &str,
        xff: &str,
    ) -> Self {
        Self::setup_dev_owner_inner(admin_base, email, password, Some(xff)).await
    }

    async fn setup_dev_owner_inner(
        admin_base: &str,
        email: &str,
        password: &str,
        xff: Option<&str>,
    ) -> Self {
        let http = reqwest::Client::new();
        let mut req = http
            .post(format!("{admin_base}/ops/v1/auth/setup-dev"))
            .json(&json!({
                "email": email,
                "display_name": "Official Owner",
                "password": password,
            }));
        if let Some(ip) = xff {
            req = req.header("X-Forwarded-For", ip);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let cookie = extract_cookie_pair(&resp);
        let body: Value = resp.json().await.unwrap();
        let csrf = body["csrf_token"].as_str().unwrap().to_string();
        Self {
            http,
            admin_base: admin_base.to_string(),
            password: password.to_string(),
            cookie,
            csrf,
            forwarded_for: xff.map(str::to_string),
        }
    }

    async fn login(admin_base: &str, email: &str, password: &str) -> Self {
        Self::login_inner(admin_base, email, password, None, None).await
    }

    async fn login_proxied(admin_base: &str, email: &str, password: &str, xff: &str) -> Self {
        Self::login_inner(admin_base, email, password, Some(xff), None).await
    }

    async fn login_with_totp(
        admin_base: &str,
        email: &str,
        password: &str,
        totp_code: &str,
    ) -> Self {
        Self::login_inner(admin_base, email, password, None, Some(totp_code)).await
    }

    async fn login_inner(
        admin_base: &str,
        email: &str,
        password: &str,
        xff: Option<&str>,
        totp_code: Option<&str>,
    ) -> Self {
        let http = reqwest::Client::new();
        let mut payload = json!({
            "email": email,
            "password": password,
        });
        if let Some(code) = totp_code {
            payload["totp_code"] = json!(code);
        }
        let mut req = http
            .post(format!("{admin_base}/ops/v1/auth/login"))
            .json(&payload);
        if let Some(ip) = xff {
            req = req.header("X-Forwarded-For", ip);
        }
        let resp = req.send().await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let cookie = extract_cookie_pair(&resp);
        let body: Value = resp.json().await.unwrap();
        let csrf = body["csrf_token"].as_str().unwrap().to_string();
        Self {
            http,
            admin_base: admin_base.to_string(),
            password: password.to_string(),
            cookie,
            csrf,
            forwarded_for: xff.map(str::to_string),
        }
    }

    async fn enroll_totp(&mut self) -> String {
        let setup_resp = self
            .post_json(
                "/ops/v1/auth/totp/setup",
                json!({ "password": self.password }),
            )
            .await;
        assert_eq!(setup_resp.status(), StatusCode::OK);
        let setup_body: Value = setup_resp.json().await.unwrap();
        let secret_b32 = setup_body["secret_base32"].as_str().unwrap().to_string();
        let code =
            ops_web::generate_totp_code_for_secret(&secret_b32, chrono::Utc::now().timestamp())
                .expect("generate totp");
        let enable_resp = self
            .post_json(
                "/ops/v1/auth/totp/enable",
                json!({ "password": self.password, "code": code }),
            )
            .await;
        assert_eq!(enable_resp.status(), StatusCode::OK);
        // H7/H8: enabling TOTP revokes all pre-MFA sessions and rotates Set-Cookie + csrf_token.
        self.cookie = extract_cookie_pair(&enable_resp);
        let enable_body: Value = enable_resp.json().await.unwrap();
        if let Some(new_csrf) = enable_body["csrf_token"].as_str() {
            self.csrf = new_csrf.to_string();
        }
        secret_b32
    }

    fn apply_xff(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(ref ip) = self.forwarded_for {
            req.header("X-Forwarded-For", ip)
        } else {
            req
        }
    }

    async fn get(&self, path: &str) -> reqwest::Response {
        self.apply_xff(
            self.http
                .get(format!("{}{path}", self.admin_base))
                .header("Cookie", &self.cookie),
        )
        .send()
        .await
        .unwrap()
    }

    async fn post_json(&self, path: &str, payload: Value) -> reqwest::Response {
        self.apply_xff(
            self.http
                .post(format!("{}{path}", self.admin_base))
                .header("Cookie", &self.cookie)
                .header("X-CSRF-Token", &self.csrf)
                .json(&payload),
        )
        .send()
        .await
        .unwrap()
    }

    async fn put_json(&self, path: &str, payload: Value) -> reqwest::Response {
        self.apply_xff(
            self.http
                .put(format!("{}{path}", self.admin_base))
                .header("Cookie", &self.cookie)
                .header("X-CSRF-Token", &self.csrf)
                .json(&payload),
        )
        .send()
        .await
        .unwrap()
    }

    async fn patch_json(&self, path: &str, payload: Value) -> reqwest::Response {
        self.apply_xff(
            self.http
                .patch(format!("{}{path}", self.admin_base))
                .header("Cookie", &self.cookie)
                .header("X-CSRF-Token", &self.csrf)
                .json(&payload),
        )
        .send()
        .await
        .unwrap()
    }
}

fn extract_cookie_pair(resp: &reqwest::Response) -> String {
    let raw = resp
        .headers()
        .get(SET_COOKIE)
        .expect("Set-Cookie header present")
        .to_str()
        .unwrap();
    assert!(raw.contains("HttpOnly"), "cookie must be HttpOnly: {raw}");
    assert!(
        raw.contains("SameSite=Strict"),
        "cookie must be SameSite=Strict: {raw}"
    );
    raw.split(';').next().unwrap().to_string()
}

async fn issue_register_otp_for_harness(public_base: &str, email: &str) -> String {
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
    let pool = harness_pools()
        .lock()
        .unwrap()
        .get(public_base)
        .cloned()
        .expect("DualPortHarness pool registered for public_base");
    let mailer = CapturingOtpMailer(Mutex::new(None));
    email_tokens::request_register_code(&pool, &mailer, email)
        .await
        .expect("issue registration OTP for test");
    let code = mailer.0.lock().unwrap().clone();
    code.expect("6-digit registration OTP captured from mail body")
}

async fn register_customer(
    http: &reqwest::Client,
    public_base: &str,
    email: &str,
    password: &str,
    display_name: &str,
) -> AuthResponse {
    let verification_code = issue_register_otp_for_harness(public_base, email).await;
    let resp = http
        .post(format!("{public_base}/v1/auth/register"))
        .json(&json!({
            "email": email,
            "password": password,
            "display_name": display_name,
            "verification_code": verification_code,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    resp.json().await.unwrap()
}

#[tokio::test]
async fn admin_port_isolation_cookie_csrf_and_four_tier_rbac() {
    let harness = DualPortHarness::boot().await;
    let http = reqwest::Client::new();

    // 1. Physical port isolation: Public customer router does NOT expose /ops/v1/*
    let pub_ops = http
        .get(format!("{}/ops/v1/overview", harness.public_base))
        .send()
        .await
        .unwrap();
    assert_eq!(pub_ops.status(), StatusCode::NOT_FOUND);

    // 2. Web Admin Console serves hardened browser HTML SPA on isolated listener
    let spa_resp = http
        .get(format!("{}/", harness.admin_base))
        .send()
        .await
        .unwrap();
    assert_eq!(spa_resp.status(), StatusCode::OK);
    assert_eq!(spa_resp.headers().get("x-frame-options").unwrap(), "DENY");
    assert_eq!(spa_resp.headers().get("cache-control").unwrap(), "no-store");
    let html = spa_resp.text().await.unwrap();
    assert!(html.contains("<title>OarChat Ops Console</title>"));

    // 3. Customer JWT is completely rejected on /ops/v1/*
    let customer = register_customer(
        &http,
        &harness.public_base,
        "customer@acme.io",
        "CustomerPass123!",
        "Acme User",
    )
    .await;
    let customer_try = http
        .get(format!("{}/ops/v1/overview", harness.admin_base))
        .bearer_auth(&customer.token)
        .send()
        .await
        .unwrap();
    assert_eq!(customer_try.status(), StatusCode::UNAUTHORIZED);

    // 4. First-run dev bootstrap creates owner; second bootstrap attempt fails with 409
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "owner@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;
    let second_boot = http
        .post(format!("{}/ops/v1/auth/setup-dev", harness.admin_base))
        .json(&json!({
            "email": "attacker@oarchat.com",
            "display_name": "Rogue",
            "password": "RogueStrongPass#2026",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(second_boot.status(), StatusCode::CONFLICT);

    // 5. Missing or wrong X-CSRF-Token on state-changing requests is rejected with 403
    let missing_csrf = http
        .post(format!("{}/ops/v1/storage/gc", harness.admin_base))
        .header("Cookie", &owner.cookie)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_csrf.status(), StatusCode::FORBIDDEN);

    let wrong_csrf = http
        .post(format!("{}/ops/v1/storage/gc", harness.admin_base))
        .header("Cookie", &owner.cookie)
        .header("X-CSRF-Token", "forged-csrf-token")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_csrf.status(), StatusCode::FORBIDDEN);

    // 6. Four-tier RBAC verification (owner -> sre, support, auditor)
    for (email, role) in [
        ("sre@oarchat.com", "sre"),
        ("support@oarchat.com", "support"),
        ("auditor@oarchat.com", "auditor"),
    ] {
        let created = owner
            .post_json(
                "/ops/v1/operators",
                json!({
                    "email": email,
                    "display_name": format!("Staff {role}"),
                    "password": "StaffStrongPassword#99",
                    "role": role,
                }),
            )
            .await;
        assert_eq!(created.status(), StatusCode::CREATED);
    }

    let sre = AdminClient::login(
        &harness.admin_base,
        "sre@oarchat.com",
        "StaffStrongPassword#99",
    )
    .await;
    let support = AdminClient::login(
        &harness.admin_base,
        "support@oarchat.com",
        "StaffStrongPassword#99",
    )
    .await;
    let auditor = AdminClient::login(
        &harness.admin_base,
        "auditor@oarchat.com",
        "StaffStrongPassword#99",
    )
    .await;

    let ws_id = customer.workspaces[0].id;

    // Auditor: read-only ok, config/workspace/staff writes all 403
    assert_eq!(
        auditor.get("/ops/v1/overview").await.status(),
        StatusCode::OK
    );
    assert_eq!(
        auditor.get("/ops/v1/audit-logs").await.status(),
        StatusCode::OK
    );
    assert_eq!(
        auditor
            .post_json("/ops/v1/storage/gc", json!({}))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        auditor
            .post_json(
                &format!("/ops/v1/workspaces/{ws_id}/suspend"),
                json!({ "reason": "test" })
            )
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    // Support: workspace & user governance ok, global config & JWT rotation 403
    assert_eq!(
        support
            .post_json("/ops/v1/config/auth/rotate-jwt", json!({}))
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        support
            .post_json(
                &format!("/ops/v1/users/{}/revoke-sessions", customer.user.id),
                json!({})
            )
            .await
            .status(),
        StatusCode::OK
    );

    // SRE: config & storage GC ok, staff creation & user governance 403
    assert_eq!(
        sre.post_json("/ops/v1/storage/gc", json!({}))
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        sre.post_json(
            "/ops/v1/operators",
            json!({
                "email": "unauthorized@oarchat.com",
                "display_name": "Nope",
                "password": "StaffStrongPassword#99",
                "role": "auditor",
            })
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        sre.post_json(
            &format!("/ops/v1/users/{}/revoke-sessions", customer.user.id),
            json!({})
        )
        .await
        .status(),
        StatusCode::FORBIDDEN
    );
}

#[derive(Clone, Default)]
struct CapturedResendMail {
    auth_header: String,
    body: Value,
}

#[tokio::test]
async fn ten_domain_hot_reload_aes256_gcm_encryption_rollback_and_live_business_effects() {
    let harness = DualPortHarness::boot().await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "ops@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    // Spin up in-process mock Resend HTTP API server
    let captured_mails: Arc<Mutex<Vec<CapturedResendMail>>> = Arc::new(Mutex::new(Vec::new()));
    let resend_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let resend_addr = resend_listener.local_addr().unwrap();
    let resend_url = format!("http://{resend_addr}/emails");
    let captured_for_srv = captured_mails.clone();
    let resend_app = Router::new()
        .route(
            "/emails",
            post(
                |State(store): State<Arc<Mutex<Vec<CapturedResendMail>>>>,
                 headers: HeaderMap,
                 Json(body): Json<Value>| async move {
                    let auth_header = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    store
                        .lock()
                        .unwrap()
                        .push(CapturedResendMail { auth_header, body });
                    (StatusCode::OK, Json(json!({ "id": "re_msg_mock_001" })))
                },
            ),
        )
        .with_state(captured_for_srv);
    let _resend_task = tokio::spawn(async move {
        let _ = axum::serve(resend_listener, resend_app).await;
    });

    let all_cfg_resp = owner.get("/ops/v1/config").await;
    assert_eq!(all_cfg_resp.status(), StatusCode::OK);
    let all_cfg: Value = all_cfg_resp.json().await.unwrap();

    // --- Domain 01: Resend Mail Configuration + AES-256-GCM Encryption + Live Test Send ---
    let mut mail_pub = all_cfg["domains"]["mail"]["config_public"].clone();
    mail_pub["transport"] = json!("resend");
    mail_pub["mail_from"] = json!("OarChat <noreply@localhost>");
    mail_pub["resend_api_url"] = json!(resend_url);

    // Localhost sender MUST be rejected for Resend
    let bad_mail = owner
        .put_json(
            "/ops/v1/config/mail",
            json!({
                "expected_version": 1,
                "config_public": mail_pub,
                "secrets": { "resend_api_key": "re_live_top_secret_key_8899" },
                "ticket_id": "OPS-101",
                "change_note": "try invalid sender",
            }),
        )
        .await;
    assert_eq!(bad_mail.status(), StatusCode::BAD_REQUEST);

    // Valid Resend sender + secret API key
    mail_pub["mail_from"] = json!("OarChat Official <noreply@mail.oarchat.com>");
    let ok_mail = owner
        .put_json(
            "/ops/v1/config/mail",
            json!({
                "expected_version": 1,
                "config_public": mail_pub,
                "secrets": { "resend_api_key": "re_live_top_secret_key_8899" },
                "ticket_id": "OPS-102",
                "change_note": "Switch official mail transport to Resend",
            }),
        )
        .await;
    assert_eq!(ok_mail.status(), StatusCode::OK);
    let ok_mail_json: Value = ok_mail.json().await.unwrap();
    let masked_key = ok_mail_json["secrets_masked"]["resend_api_key"]
        .as_str()
        .unwrap();
    assert!(
        masked_key.contains("••••"),
        "masked hint expected, got {masked_key}"
    );
    assert!(!masked_key.contains("top_secret"));

    // Verify raw DB ciphertext does NOT contain plaintext Resend API key
    let raw_enc: Vec<u8> =
        sqlx::query_scalar("SELECT secrets_enc FROM platform_settings WHERE domain = 'mail'")
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert!(!raw_enc.is_empty());
    assert!(
        !String::from_utf8_lossy(&raw_enc).contains("re_live_top_secret_key_8899"),
        "secrets_enc must be AES-256-GCM encrypted ciphertext"
    );

    // Updating public field with empty secrets map MUST preserve existing encrypted Resend API key
    mail_pub["subject_prefix"] = json!("[OarChat Cloud]");
    let preserve_resp = owner
        .put_json(
            "/ops/v1/config/mail",
            json!({
                "expected_version": 2,
                "config_public": mail_pub,
                "secrets": {},
                "ticket_id": "OPS-103",
                "change_note": "Update mail subject prefix without re-entering API key",
            }),
        )
        .await;
    assert_eq!(preserve_resp.status(), StatusCode::OK);

    // Trigger live test-send -> hits mock Resend server with decrypted Bearer key!
    let probe = owner
        .post_json(
            "/ops/v1/config/mail/test-send",
            json!({ "to": "qa@oarchat.com", "kind": "verify" }),
        )
        .await;
    assert_eq!(probe.status(), StatusCode::OK);
    {
        let sent = captured_mails.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].auth_header, "Bearer re_live_top_secret_key_8899");
        assert_eq!(
            sent[0].body["from"].as_str().unwrap(),
            "OarChat Official <noreply@mail.oarchat.com>"
        );
        assert!(
            sent[0].body["subject"]
                .as_str()
                .unwrap()
                .contains("[OarChat Cloud]")
        );
    }

    // --- Domain 02: Dual-Key Zero-Downtime JWT Rotation & Registration Governance ---
    let alice = register_customer(
        &http,
        &harness.public_base,
        "alice@corp.io",
        "AliceStrongPass123!",
        "Alice",
    )
    .await;
    let pre_rotation_jwt = alice.token.clone();

    let rot = owner
        .post_json("/ops/v1/config/auth/rotate-jwt", json!({}))
        .await;
    assert_eq!(rot.status(), StatusCode::OK);
    let rot_json: Value = rot.json().await.unwrap();
    assert!(rot_json["prev_jwt_kid"].is_string());

    // Pre-rotation JWT MUST still work seamlessly via previous_jwt_secret dual-key fallback!
    let ws_check = http
        .get(format!("{}/v1/workspaces", harness.public_base))
        .bearer_auth(&pre_rotation_jwt)
        .send()
        .await
        .unwrap();
    assert_eq!(ws_check.status(), StatusCode::OK);

    // Block disposable email domain & disable open public registration
    let mut auth_pub = all_cfg["domains"]["auth"]["config_public"].clone();
    auth_pub["public_registration"] = json!(false);
    auth_pub["blocked_domains"] = json!(["tempmail.biz"]);
    let auth_upd = owner
        .put_json(
            "/ops/v1/config/auth",
            json!({
                "expected_version": 2,
                "config_public": auth_pub,
                "secrets": {},
                "ticket_id": "SEC-201",
                "change_note": "Switch to invite-only and block tempmail.biz",
            }),
        )
        .await;
    assert_eq!(auth_upd.status(), StatusCode::OK);

    let closed_reg = http
        .post(format!("{}/v1/auth/register", harness.public_base))
        .json(&json!({
            "email": "newcomer@corp.io",
            "password": "ValidPassword123!",
            "display_name": "Newcomer",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(closed_reg.status(), StatusCode::BAD_REQUEST);
    let closed_err: Value = closed_reg.json().await.unwrap();
    assert_eq!(closed_err["code"], "registration_disabled");

    // Re-open registration but keep blocked_domains = ["tempmail.biz"]
    auth_pub["public_registration"] = json!(true);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/auth",
                json!({
                    "expected_version": 3,
                    "config_public": auth_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let blocked_dom_reg = http
        .post(format!("{}/v1/auth/register", harness.public_base))
        .json(&json!({
            "email": "throwaway@tempmail.biz",
            "password": "ValidPassword123!",
            "display_name": "Spammer",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_dom_reg.status(), StatusCode::BAD_REQUEST);
    let blocked_err: Value = blocked_dom_reg.json().await.unwrap();
    assert_eq!(blocked_err["code"], "email_domain_blocked");

    // --- Domain 05 & Workspace Quota: Blocked Extensions & Max Upload Override ---
    let mut storage_pub = all_cfg["domains"]["storage"]["config_public"].clone();
    storage_pub["blocked_extensions"] = json!(["exe", "bat"]);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": 1,
                    "config_public": storage_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let exe_presign = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&pre_rotation_jwt)
        .json(&json!({
            "workspace_id": alice.workspaces[0].id,
            "name": "installer.exe",
            "mime": "application/octet-stream",
            "size": 1024,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(exe_presign.status(), StatusCode::BAD_REQUEST);

    // Override Alice's workspace max_upload_mb to 1 MB -> 2 MB PDF upload rejected
    assert_eq!(
        owner
            .put_json(
                &format!("/ops/v1/workspaces/{}/quota", alice.workspaces[0].id),
                json!({
                    "plan_tier": "free",
                    "max_upload_mb": 1,
                    "ticket_id": "OPS-QUOTA-1",
                    "reason": "Cap free workspace single upload at 1 MB",
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let oversized_presign = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&pre_rotation_jwt)
        .json(&json!({
            "workspace_id": alice.workspaces[0].id,
            "name": "report.pdf",
            "mime": "application/pdf",
            "size": 2 * 1024 * 1024,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(oversized_presign.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // --- Domain 09: Release Gate & Feature Flags + 1-Click Version Rollback ---
    let mut release_pub = all_cfg["domains"]["release"]["config_public"].clone();
    release_pub["macos_latest"] = json!("1.4.0");
    release_pub["drain_mode"] = json!(true);
    release_pub["maintenance_banner"] = json!("今晚 02:00 进行官方云存储升级");
    release_pub["flag_declarative_blocks_v2"] = json!(true);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/release",
                json!({
                    "expected_version": 1,
                    "config_public": release_pub,
                    "secrets": {},
                    "ticket_id": "REL-301",
                    "change_note": "Publish maintenance banner and macos_latest 1.4.0",
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let client_cfg: Value = http
        .get(format!("{}/v1/client-config", harness.public_base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(client_cfg["latest_versions"]["macos"], "1.4.0");
    assert_eq!(client_cfg["drain_mode"], true);
    assert_eq!(
        client_cfg["maintenance_banner"],
        "今晚 02:00 进行官方云存储升级"
    );
    assert_eq!(client_cfg["features"]["declarative_blocks_v2"], true);

    // Roll back `release` to v1 -> maintenance banner disappears & drain_mode returns to false!
    let rb = owner
        .post_json(
            "/ops/v1/config/release/rollback",
            json!({
                "target_version": 1,
                "ticket_id": "REL-302",
                "reason": "Maintenance finished, rollback banner",
            }),
        )
        .await;
    assert_eq!(rb.status(), StatusCode::OK);

    let rolled_back_cfg: Value = http
        .get(format!("{}/v1/client-config", harness.public_base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rolled_back_cfg["drain_mode"], false);
    assert!(rolled_back_cfg["maintenance_banner"].is_null());
}

#[tokio::test]
async fn workspace_suspension_0032_user_recovery_zero_peek_and_immutable_audit_logs() {
    let harness = DualPortHarness::boot().await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "root@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    // Customer creates private chat message & draft
    let bob = register_customer(
        &http,
        &harness.public_base,
        "bob@tenant.io",
        "BobStrongPass123!",
        "Bob",
    )
    .await;
    let ws_id = bob.workspaces[0].id;
    let channels: Vec<ChannelDto> = http
        .get(format!(
            "{}/v1/workspaces/{ws_id}/channels",
            harness.public_base
        ))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let general_id = channels[0].id;

    let secret_msg = "TOP_SECRET_PRIVATE_CHAT_CONTENT_DO_NOT_PEEK_9941";
    let secret_draft = "TOP_SECRET_UNSENT_DRAFT_CONTENT_DO_NOT_PEEK_7721";

    let send_resp = http
        .post(format!(
            "{}/v1/channels/{general_id}/messages",
            harness.public_base
        ))
        .bearer_auth(&bob.token)
        .json(&json!({
            "text": secret_msg,
            "client_msg_id": Uuid::new_v4(),
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), StatusCode::CREATED);

    let draft_resp = http
        .put(format!(
            "{}/v1/channels/{general_id}/draft",
            harness.public_base
        ))
        .bearer_auth(&bob.token)
        .json(&json!({ "text": secret_draft }))
        .send()
        .await
        .unwrap();
    assert_eq!(draft_resp.status(), StatusCode::OK);

    // 1. Strict Zero-Content-Peek: verify NO admin API leaks message body or draft text
    for endpoint in [
        "/ops/v1/overview",
        "/ops/v1/workspaces",
        "/ops/v1/users",
        "/ops/v1/security",
        "/ops/v1/audit-logs",
    ] {
        let payload = owner.get(endpoint).await.text().await.unwrap();
        assert!(
            !payload.contains(secret_msg),
            "Zero-Content-Peek violated on {endpoint} (message leaked)"
        );
        assert!(
            !payload.contains(secret_draft),
            "Zero-Content-Peek violated on {endpoint} (draft leaked)"
        );
    }

    // 2. Real-time Workspace Suspension & Unsuspension
    let (mut ws_stream, _) = connect_async(ws_bearer_req(&harness.public_ws, &bob.token))
        .await
        .unwrap();

    // Consume initial Hello frame
    let first_frame = tokio::time::timeout(Duration::from_secs(3), ws_stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    if let WsMsg::Text(txt) = first_frame {
        let ev: WsServerEvent = serde_json::from_str(&txt).unwrap();
        assert!(matches!(ev, WsServerEvent::Hello { .. }));
    }

    // Suspend Bob's workspace from Official Web Admin Console
    let suspend_resp = owner
        .post_json(
            &format!("/ops/v1/workspaces/{ws_id}/suspend"),
            json!({
                "ticket_id": "TRUST-901",
                "reason": "Phishing abuse report confirmed",
            }),
        )
        .await;
    assert_eq!(suspend_resp.status(), StatusCode::OK);

    // Bob's connected client immediately receives `workspace.revoked`!
    let mut got_revoked = false;
    for _ in 0..8 {
        let frame = tokio::time::timeout(Duration::from_secs(3), ws_stream.next())
            .await
            .expect("timed out waiting for workspace.revoked WS event")
            .unwrap()
            .unwrap();
        if let WsMsg::Text(txt) = frame {
            let ev: WsServerEvent = serde_json::from_str(&txt).unwrap();
            match ev {
                WsServerEvent::PresenceUpdate { .. } => continue,
                WsServerEvent::WorkspaceRevoked {
                    workspace_id,
                    target_user_id,
                } => {
                    assert_eq!(workspace_id, ws_id);
                    assert_eq!(target_user_id, bob.user.id);
                    got_revoked = true;
                    break;
                }
                other => panic!("expected WorkspaceRevoked, got {other:?}"),
            }
        }
    }
    assert!(got_revoked, "did not receive WorkspaceRevoked frame");

    // Suspended workspace disappears from /v1/workspaces and blocks posting messages
    let bob_ws_after: Vec<Value> = http
        .get(format!("{}/v1/workspaces", harness.public_base))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(bob_ws_after.is_empty());

    let post_while_suspended = http
        .post(format!(
            "{}/v1/channels/{general_id}/messages",
            harness.public_base
        ))
        .bearer_auth(&bob.token)
        .json(&json!({
            "text": "should be blocked",
            "client_msg_id": Uuid::new_v4(),
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(post_while_suspended.status(), StatusCode::FORBIDDEN);

    // Unsuspend workspace -> Bob regains access immediately
    assert_eq!(
        owner
            .post_json(
                &format!("/ops/v1/workspaces/{ws_id}/unsuspend"),
                json!({ "ticket_id": "TRUST-902", "reason": "Appeal approved" }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let bob_ws_restored: Vec<Value> = http
        .get(format!("{}/v1/workspaces", harness.public_base))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_ws_restored.len(), 1);

    // 3. 0032 Locked User Account Official Recovery & Email Rebind
    sqlx::query(
        "UPDATE users SET password_hash = '!oauth', email_reset_blocked = TRUE WHERE id = $1",
    )
    .bind(bob.user.id)
    .execute(&harness.db.pool)
    .await
    .unwrap();

    // Configure a local mock Resend endpoint so official recovery emails are captured in-memory
    let captured_recovery_mails: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_rec_srv = captured_recovery_mails.clone();
    let rec_mail_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let rec_mail_addr = rec_mail_listener.local_addr().unwrap();
    let rec_mail_app = Router::new()
        .route(
            "/emails",
            post(
                |State(store): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                    store.lock().unwrap().push(body);
                    (StatusCode::OK, Json(json!({ "id": "re_rec_001" })))
                },
            ),
        )
        .with_state(cap_rec_srv);
    let _rec_mail_task = tokio::spawn(async move {
        let _ = axum::serve(rec_mail_listener, rec_mail_app).await;
    });
    let cfg_rec: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut mail_rec_pub = cfg_rec["domains"]["mail"]["config_public"].clone();
    mail_rec_pub["transport"] = json!("resend");
    mail_rec_pub["mail_from"] = json!("OarChat <noreply@oarchat.local>");
    mail_rec_pub["resend_api_url"] = json!(format!("http://{rec_mail_addr}/emails"));
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/mail",
                json!({
                    "expected_version": cfg_rec["domains"]["mail"]["version"],
                    "config_public": mail_rec_pub,
                    "secrets": { "resend_api_key": "re_test_recovery_key_1234" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // send_email: false MUST be rejected (recovery tokens can never bypass email delivery)
    let no_email = owner
        .post_json(
            &format!("/ops/v1/users/{}/recovery-token", bob.user.id),
            json!({
                "new_email": "bob.rescued@tenant.io",
                "send_email": false,
                "ticket_id": "SUP-0032-88",
                "reason": "Verified company DNS TXT + ID video call",
            }),
        )
        .await;
    assert_eq!(no_email.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        no_email.json::<Value>().await.unwrap()["code"],
        "recovery_email_delivery_required"
    );

    // Missing ticket_id MUST be rejected
    let no_ticket = owner
        .post_json(
            &format!("/ops/v1/users/{}/recovery-token", bob.user.id),
            json!({
                "new_email": "bob.rescued@tenant.io",
                "send_email": true,
                "ticket_id": "",
                "reason": "",
            }),
        )
        .await;
    assert_eq!(no_ticket.status(), StatusCode::BAD_REQUEST);

    let recovery_resp = owner
        .post_json(
            &format!("/ops/v1/users/{}/recovery-token", bob.user.id),
            json!({
                "new_email": "bob.rescued@tenant.io",
                "send_email": true,
                "ticket_id": "SUP-0032-88",
                "reason": "Verified company DNS TXT + ID video call",
            }),
        )
        .await;
    assert_eq!(recovery_resp.status(), StatusCode::OK);
    let recovery_json: Value = recovery_resp.json().await.unwrap();
    assert_eq!(recovery_json["user"]["email"], "bob.rescued@tenant.io");
    // Stays blocked against public reset spam until the one-time recovery token is redeemed
    assert_eq!(recovery_json["email_reset_blocked"], true);
    assert!(
        recovery_json.get("link").is_none(),
        "HTTP response must never expose raw one-time recovery link to operators"
    );
    let reset_token = {
        let mails = captured_recovery_mails.lock().unwrap();
        assert_eq!(mails.len(), 1);
        let text = mails[0]["text"].as_str().unwrap();
        text.split("token=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_string()
    };

    // Audit log MUST redact the one-time recovery token
    let audit_text = owner.get("/ops/v1/audit-logs").await.text().await.unwrap();
    assert!(!audit_text.contains(&reset_token));
    assert!(audit_text.contains("[REDACTED_ONE_TIME_RECOVERY_TOKEN]"));

    // Bob uses the issued recovery token on public API to set a new password and log in!
    let reset_ok = http
        .post(format!("{}/v1/auth/password/reset", harness.public_base))
        .json(&json!({
            "token": reset_token,
            "password": "BobRescuedPassword#2026",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reset_ok.status(), StatusCode::OK);

    // Redeeming the 0032 recovery token sets a real password, bumps token_version (revoking old JWTs),
    // and keeps self-service email_reset_blocked active until the user verifies the new email address.
    let (has_real_password, token_ver): (bool, i32) = sqlx::query_as(
        "SELECT (password_hash <> '!oauth'), token_version FROM users WHERE id = $1",
    )
    .bind(bob.user.id)
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert!(has_real_password);
    assert!(token_ver >= 1);

    let old_jwt_check = http
        .get(format!("{}/v1/workspaces", harness.public_base))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap();
    assert_eq!(old_jwt_check.status(), StatusCode::UNAUTHORIZED);

    let login_rescued = http
        .post(format!("{}/v1/auth/login", harness.public_base))
        .json(&json!({
            "email": "bob.rescued@tenant.io",
            "password": "BobRescuedPassword#2026",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_rescued.status(), StatusCode::OK);

    // 4. Append-Only Trigger Protection on `operator_audit_logs`
    let update_attempt = sqlx::query("UPDATE operator_audit_logs SET reason = 'tampered'")
        .execute(&harness.db.pool)
        .await;
    assert!(
        update_attempt.is_err(),
        "PostgreSQL trigger must block UPDATE on operator_audit_logs"
    );

    let delete_attempt = sqlx::query("DELETE FROM operator_audit_logs")
        .execute(&harness.db.pool)
        .await;
    assert!(
        delete_attempt.is_err(),
        "PostgreSQL trigger must block DELETE on operator_audit_logs"
    );
}

// ============================================================================
// Regression Tests for All 14 High-Risk & Medium-Risk Security Audit Findings
// ============================================================================

#[tokio::test]
async fn jwt_key_retirement_immediate_revocation_and_optimistic_version_conflict() {
    // Covers:
    // - High-Risk #1: Rotating JWT twice retires startup JWT_SECRET; explicit retire-prev-jwt
    //   and expired prev_jwt_grace_hours=0 immediately invalidate previous keys.
    // - Medium-Risk #5: Optimistic concurrency (expected_version) blocks stale config overwrites.
    let harness = DualPortHarness::boot().await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "jwt-sec@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    // Customer 1 holds token signed by startup JWT_SECRET (K0)
    let u1 = register_customer(
        &http,
        &harness.public_base,
        "u1@corp.io",
        "UserPass1234!",
        "User1",
    )
    .await;
    let k0_token = u1.token.clone();

    // Rotation #1: Active = K1, Prev = K0 (valid during grace period)
    let rot1 = owner
        .post_json("/ops/v1/config/auth/rotate-jwt", json!({}))
        .await;
    assert_eq!(rot1.status(), StatusCode::OK);
    let rot1_json: Value = rot1.json().await.unwrap();
    assert!(rot1_json["prev_jwt_expires_at"].is_string());

    // Customer 2 logs in after Rotation #1 -> holds token signed by K1
    let u2 = register_customer(
        &http,
        &harness.public_base,
        "u2@corp.io",
        "UserPass1234!",
        "User2",
    )
    .await;
    let k1_token = u2.token.clone();

    // During grace period after Rotation #1, K0 still works
    assert_eq!(
        http.get(format!("{}/v1/workspaces", harness.public_base))
            .bearer_auth(&k0_token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Rotation #2: Active = K2, Prev = K1 -> K0 (startup JWT_SECRET) MUST now be REJECTED!
    let rot2 = owner
        .post_json("/ops/v1/config/auth/rotate-jwt", json!({}))
        .await;
    assert_eq!(rot2.status(), StatusCode::OK);

    let k0_after_rot2 = http
        .get(format!("{}/v1/workspaces", harness.public_base))
        .bearer_auth(&k0_token)
        .send()
        .await
        .unwrap();
    assert_eq!(
        k0_after_rot2.status(),
        StatusCode::UNAUTHORIZED,
        "startup JWT_SECRET must NOT remain valid after two rotations"
    );

    // K1 (current previous_jwt_secret) still works before retirement
    assert_eq!(
        http.get(format!("{}/v1/workspaces", harness.public_base))
            .bearer_auth(&k1_token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Customer 3 logs in -> holds token signed by K2 (active)
    let u3 = register_customer(
        &http,
        &harness.public_base,
        "u3@corp.io",
        "UserPass1234!",
        "User3",
    )
    .await;
    let k2_token = u3.token.clone();

    // Immediately retire previous key (K1) via POST /ops/v1/config/auth/retire-prev-jwt
    let retire_resp = owner
        .post_json("/ops/v1/config/auth/retire-prev-jwt", json!({}))
        .await;
    assert_eq!(retire_resp.status(), StatusCode::OK);

    // K1 MUST immediately return 401, while active K2 continues working!
    assert_eq!(
        http.get(format!("{}/v1/workspaces", harness.public_base))
            .bearer_auth(&k1_token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED,
        "immediately retired previous JWT key must fail verification"
    );
    assert_eq!(
        http.get(format!("{}/v1/workspaces", harness.public_base))
            .bearer_auth(&k2_token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Medium-Risk #5: Optimistic Concurrency Control (expected_version)
    let cfg_snapshot: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let current_ver = cfg_snapshot["domains"]["auth"]["version"].as_i64().unwrap();
    let mut op_a_auth = cfg_snapshot["domains"]["auth"]["config_public"].clone();
    let mut op_b_stale_auth = op_a_auth.clone();

    // Operator A disables public registration based on current_ver -> succeeds (version = current_ver + 1)
    op_a_auth["public_registration"] = json!(false);
    let save_a = owner
        .put_json(
            "/ops/v1/config/auth",
            json!({
                "expected_version": current_ver,
                "config_public": op_a_auth,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(save_a.status(), StatusCode::OK);

    // Operator B (still editing stale current_ver snapshot where public_registration == true) tries to save
    op_b_stale_auth["min_password_chars"] = json!(10);
    let save_b_stale = owner
        .put_json(
            "/ops/v1/config/auth",
            json!({
                "expected_version": current_ver,
                "config_public": op_b_stale_auth,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(save_b_stale.status(), StatusCode::CONFLICT);
    let conflict_json: Value = save_b_stale.json().await.unwrap();
    assert_eq!(conflict_json["code"], "config_version_conflict");

    // Verify Operator A's `public_registration = false` was NOT clobbered!
    let verify_cfg: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    assert_eq!(
        verify_cfg["domains"]["auth"]["config_public"]["public_registration"],
        false
    );
}

#[tokio::test]
async fn suspended_workspace_blocks_search_saved_later_mentions_threads_drafts_files_and_webhooks()
{
    // Covers High-Risk #2: Every workspace content read & incoming webhook entrypoint checks suspended_at IS NULL.
    let harness = DualPortHarness::boot().await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "trust@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    let alice = register_customer(
        &http,
        &harness.public_base,
        "alice@freeze.io",
        "AlicePass1234!",
        "AliceFreeze",
    )
    .await;
    let ws_id = alice.workspaces[0].id;
    let channels: Vec<ChannelDto> = http
        .get(format!(
            "{}/v1/workspaces/{ws_id}/channels",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chan_id = channels[0].id;

    // 1. Upload a file into the workspace
    let file_bytes = b"confidential-workspace-attachment-bytes";
    let presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "secret.txt",
            "mime": "text/plain",
            "size": file_bytes.len(),
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let up_resp = http
        .put(format!(
            "{}/v1/files/{}/content",
            harness.public_base, presign.file_id
        ))
        .bearer_auth(&alice.token)
        .body(file_bytes.to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(up_resp.status(), StatusCode::OK);

    // 2. Post root message mentioning @AliceFreeze with attachment, save it, mark later, reply in thread, save draft, and create incoming webhook
    let root_msg: Value = http
        .post(format!(
            "{}/v1/channels/{chan_id}/messages",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({
            "text": "UNIQUEKEYWORD991 @AliceFreeze confidential root",
            "mentions": [alice.user.id],
            "attachments": [{
                "file_id": presign.file_id,
                "name": "secret.txt",
                "mime": "text/plain",
                "size": file_bytes.len(),
            }],
            "client_msg_id": Uuid::new_v4(),
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let msg_id = root_msg["id"].as_str().unwrap();

    assert!(
        http.post(format!("{}/v1/messages/{msg_id}/save", harness.public_base))
            .bearer_auth(&alice.token)
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(
        http.post(format!(
            "{}/v1/messages/{msg_id}/later",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .status()
        .is_success()
    );
    assert!(
        http.post(format!(
            "{}/v1/messages/{msg_id}/replies",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({
            "text": "thread reply inside workspace",
            "client_msg_id": Uuid::new_v4(),
        }))
        .send()
        .await
        .unwrap()
        .status()
        .is_success()
    );
    assert_eq!(
        http.put(format!(
            "{}/v1/channels/{chan_id}/draft",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "text": "unsent draft in workspace" }))
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );

    let wh_created: Value = http
        .post(format!(
            "{}/v1/channels/{chan_id}/webhooks",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "CI Bot" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let wh_token = wh_created["token"].as_str().unwrap().to_string();

    // Sanity check before suspension: search, saved, file download, and webhook all succeed
    let pre_search: Value = http
        .get(format!(
            "{}/v1/search?q=UNIQUEKEYWORD991",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pre_search["total"], 1);
    assert_eq!(
        http.get(format!(
            "{}/v1/files/{}",
            harness.public_base, presign.file_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );

    // Suspend workspace!
    assert_eq!(
        owner
            .post_json(
                &format!("/ops/v1/workspaces/{ws_id}/suspend"),
                json!({ "ticket_id": "FREEZE-1", "reason": "Compliance hold" }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Every single read entrypoint MUST now exclude or forbid the suspended workspace!
    let post_search: Value = http
        .get(format!(
            "{}/v1/search?q=UNIQUEKEYWORD991",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(post_search["total"], 0);
    assert!(post_search["messages"].as_array().unwrap().is_empty());

    for list_endpoint in [
        "/v1/saved",
        "/v1/later",
        "/v1/mentions",
        "/v1/threads",
        "/v1/drafts",
    ] {
        let items: Vec<Value> = http
            .get(format!("{}{list_endpoint}", harness.public_base))
            .bearer_auth(&alice.token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            items.is_empty(),
            "{list_endpoint} leaked items from suspended workspace: {items:?}"
        );
    }

    assert_eq!(
        http.get(format!(
            "{}/v1/files/{}",
            harness.public_base, presign.file_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.get(format!(
            "{}/v1/files/{}/thumbnail",
            harness.public_base, presign.file_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.post(format!("{}/hooks/{wh_token}", harness.public_base))
            .json(&json!({ "text": "webhook post while suspended" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn oauth_admission_and_disable_override_plus_bootstrap_idempotency_and_strict_cidr() {
    // Covers:
    // - High-Risk #3: Disabling Google OAuth in Admin Console overrides startup env OAuthConfig;
    //   new Google accounts go through public_registration / blocked_domains / allowed_domains_only.
    // - High-Risk #4: ADMIN_BOOTSTRAP_* only seeds when admin_operators is empty and never revives deactivated admins.
    // - High-Risk #5: Standard CIDR bitmask matching + fail-closed when source IP is missing.

    // --- High-Risk #5 unit assertions on CIDR bitmask & fail-closed ---
    let cidrs = vec!["10.20.0.0/24".to_string(), "2001:db8:abcd::/48".to_string()];
    assert!(ip_matches_any_cidr("10.20.0.42", &cidrs));
    assert!(ip_matches_any_cidr("::ffff:10.20.0.99", &cidrs));
    assert!(
        !ip_matches_any_cidr("10.20.1.1", &cidrs),
        "must not strip /24 mask into 10.20 string prefix"
    );
    assert!(!ip_matches_any_cidr("10.20.10.5", &cidrs));
    assert!(ip_matches_any_cidr("2001:db8:abcd:0001::1", &cidrs));
    assert!(!ip_matches_any_cidr("2001:db8:abce::1", &cidrs));
    assert!(
        !admin_ip_allowed(None, &cidrs),
        "must fail closed when peer IP cannot be determined"
    );
    assert!(!admin_ip_allowed(Some(""), &cidrs));
    assert!(!admin_ip_allowed(
        Some("127.0.0.1"),
        &["10.20.0.0/24".to_string()]
    ));

    // Mock Google OAuth server returning configurable userinfo profile
    let current_google_profile: Arc<Mutex<Value>> = Arc::new(Mutex::new(json!({
        "sub": "google-sub-new-1",
        "email": "newgoogle@corp.io",
        "email_verified": true,
        "hd": "corp.io",
        "name": "Google Newbie",
    })));
    let oauth_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let oauth_addr = oauth_listener.local_addr().unwrap();
    let profile_for_srv = current_google_profile.clone();
    let oauth_mock = Router::new()
        .route(
            "/token",
            post(|| async { (StatusCode::OK, Json(json!({ "access_token": "mock_tok" }))) }),
        )
        .route(
            "/userinfo",
            axum::routing::get(|State(prof): State<Arc<Mutex<Value>>>| async move {
                let val = prof.lock().unwrap().clone();
                (StatusCode::OK, Json(val))
            }),
        )
        .with_state(profile_for_srv);
    let _oauth_srv = tokio::spawn(async move {
        let _ = axum::serve(oauth_listener, oauth_mock).await;
    });

    let startup_oauth = OAuthConfig {
        google: Some(OAuthProviderConfig {
            client_id: "env-google-client-id".to_string(),
            client_secret: "env-google-client-secret".to_string(),
            authorize_url: format!("http://{oauth_addr}/authorize"),
            token_url: format!("http://{oauth_addr}/token"),
            userinfo_url: format!("http://{oauth_addr}/userinfo"),
        }),
    };

    // Boot with trust_proxy_headers = true AND startup Google OAuth env configured!
    let harness = DualPortHarness::boot_with_options("development", true, startup_oauth).await;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // --- High-Risk #4: bootstrap_initial_admin_if_empty only seeds empty table ---
    let first_boot_id = ops_web::bootstrap_initial_admin_if_empty(
        &harness.db.pool,
        "boot-owner@oarchat.com",
        "Boot Owner",
        "InitialBootPass#11",
    )
    .await
    .unwrap();
    assert!(first_boot_id.is_some());
    let op_id = first_boot_id.unwrap();

    // Deactivate that operator and demote role in DB
    sqlx::query(
        "UPDATE admin_operators SET deactivated_at = now(), role = 'auditor' WHERE id = $1",
    )
    .bind(op_id)
    .execute(&harness.db.pool)
    .await
    .unwrap();

    // Simulating server restart with ADMIN_BOOTSTRAP_* still present MUST NOT revive or promote!
    let second_boot = ops_web::bootstrap_initial_admin_if_empty(
        &harness.db.pool,
        "boot-owner@oarchat.com",
        "Boot Owner",
        "InitialBootPass#11",
    )
    .await
    .unwrap();
    assert!(second_boot.is_none());
    let (still_deactivated, role_after): (bool, String) = sqlx::query_as(
        "SELECT deactivated_at IS NOT NULL, role FROM admin_operators WHERE id = $1",
    )
    .bind(op_id)
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert!(
        still_deactivated,
        "restart must NOT clear deactivated_at on admin_operators"
    );
    assert_eq!(role_after, "auditor");

    // Explicit CLI helper `upsert_admin_operator` still works for deliberate emergency recovery
    ops_web::upsert_admin_operator(
        &harness.db.pool,
        "active-owner@oarchat.com",
        "Active Owner",
        "ActiveOwnerPass#22",
        "owner",
    )
    .await
    .unwrap();
    let owner = AdminClient::login_proxied(
        &harness.admin_base,
        "active-owner@oarchat.com",
        "ActiveOwnerPass#22",
        "127.0.0.2",
    )
    .await;

    // --- High-Risk #3A: Explicitly disabling Google OAuth in Admin Console overrides startup env ---
    let providers_before: Value = http
        .get(format!("{}/v1/auth/providers", harness.public_base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(providers_before["providers"], json!(["google"]));

    let cfg_all: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut oauth_pub = cfg_all["domains"]["oauth"]["config_public"].clone();
    oauth_pub["google_enabled"] = json!(false);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/oauth",
                json!({
                    "expected_version": 1,
                    "config_public": oauth_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let providers_disabled: Value = http
        .get(format!("{}/v1/auth/providers", harness.public_base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        providers_disabled["providers"],
        json!([]),
        "disabling Google in Admin Console must NOT fall back to startup env OAuthConfig"
    );

    // Re-enable Google OAuth and test High-Risk #3B: OAuth new-account admission rules!
    oauth_pub["google_enabled"] = json!(true);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/oauth",
                json!({
                    "expected_version": 2,
                    "config_public": oauth_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Pre-register an existing verified user (`existing@corp.io`) so we verify existing users can still sign in via Google
    let existing_user = register_customer(
        &http,
        &harness.public_base,
        "existing@corp.io",
        "ExistingPass123!",
        "Existing",
    )
    .await;
    sqlx::query("UPDATE users SET email_verified = TRUE WHERE id = $1")
        .bind(existing_user.user.id)
        .execute(&harness.db.pool)
        .await
        .unwrap();

    // Disable public registration & block `spamdomain.org`
    let mut auth_pub = cfg_all["domains"]["auth"]["config_public"].clone();
    auth_pub["public_registration"] = json!(false);
    auth_pub["blocked_domains"] = json!(["spamdomain.org"]);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/auth",
                json!({
                    "expected_version": 1,
                    "config_public": auth_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Helper closure to run full PKCE OAuth flow against harness
    let run_google_flow = |http_client: reqwest::Client, base: String| async move {
        use base64::Engine;
        use sha2::{Digest, Sha256};
        let verifier = "pkce-verifier-string-with-valid-length-at-least-43-chars-012345";
        let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(Sha256::digest(verifier.as_bytes()));
        let auth_start: Value = http_client
            .get(format!(
                "{base}/v1/auth/oauth/google/authorize?handoff_challenge={challenge}&client_kind=web"
            ))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let state_id = auth_start["state"].as_str().unwrap().to_string();
        let cb_resp = http_client
            .get(format!(
                "{base}/v1/auth/oauth/google/callback?state={state_id}&code=mock_code"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(cb_resp.status(), StatusCode::SEE_OTHER);
        let loc = cb_resp.headers().get("location").unwrap().to_str().unwrap();
        let marker = "handoff=";
        let pos = loc.find(marker).expect("handoff param in Location header") + marker.len();
        let handoff = &loc[pos..pos + 32];
        http_client
            .post(format!("{base}/v1/auth/oauth/google/exchange"))
            .json(&json!({
                "state": state_id,
                "code": handoff,
                "verifier": verifier,
            }))
            .send()
            .await
            .unwrap()
    };

    // Brand-new Google user MUST be rejected when public_registration == false!
    let new_oauth_closed = run_google_flow(http.clone(), harness.public_base.clone()).await;
    assert_eq!(new_oauth_closed.status(), StatusCode::BAD_REQUEST);
    let closed_body: Value = new_oauth_closed.json().await.unwrap();
    assert_eq!(closed_body["code"], "registration_disabled");

    // Existing verified user (`existing@corp.io`) CAN still log in via Google when public_registration == false!
    *current_google_profile.lock().unwrap() = json!({
        "sub": "google-sub-existing-1",
        "email": "existing@corp.io",
        "email_verified": true,
        "hd": "corp.io",
        "name": "Existing User",
    });
    let existing_oauth_ok = run_google_flow(http.clone(), harness.public_base.clone()).await;
    assert_eq!(existing_oauth_ok.status(), StatusCode::OK);

    // Re-open public registration, but try brand-new Google user on blocked domain `spamdomain.org` -> rejected!
    auth_pub["public_registration"] = json!(true);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/auth",
                json!({
                    "expected_version": 2,
                    "config_public": auth_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    *current_google_profile.lock().unwrap() = json!({
        "sub": "google-sub-spam-1",
        "email": "abuser@spamdomain.org",
        "email_verified": true,
        "hd": "spamdomain.org",
        "name": "Spammer",
    });
    let blocked_oauth = run_google_flow(http.clone(), harness.public_base.clone()).await;
    assert_eq!(blocked_oauth.status(), StatusCode::BAD_REQUEST);
    let blocked_body: Value = blocked_oauth.json().await.unwrap();
    assert_eq!(blocked_body["code"], "email_domain_blocked");

    // --- High-Risk #5 HTTP enforcement: CIDR allowlist fails closed even when empty (loopback-only) ---
    // Direct connection from trusted loopback peer (127.0.0.1) without forwarding headers keeps peer_ip=127.0.0.1 (allowed when empty = loopback-only),
    // while malformed X-Forwarded-For (peer_ip == None under trust_proxy_headers=true) MUST fail closed (403) even with empty admin_allowed_cidrs!
    assert_eq!(
        owner
            .http
            .get(format!("{}/ops/v1/overview", harness.admin_base))
            .header("Cookie", &owner.cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        owner
            .http
            .get(format!("{}/ops/v1/overview", harness.admin_base))
            .header("Cookie", &owner.cookie)
            .header("X-Forwarded-For", "invalid-ip")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    // Non-loopback 10.88.0.5 MUST be 403 while admin_allowed_cidrs is empty (fail-closed to loopback)
    assert_eq!(
        owner
            .http
            .get(format!("{}/ops/v1/overview", harness.admin_base))
            .header("Cookie", &owner.cookie)
            .header("X-Forwarded-For", "10.88.0.5")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    // Step 1: from loopback 127.0.0.2, expand CIDR allowlist to include both 127.0.0.2/32 and 10.88.0.0/24
    let mut ops_self_pub = cfg_all["domains"]["ops_self"]["config_public"].clone();
    ops_self_pub["admin_allowed_cidrs"] = json!(["127.0.0.2/32", "10.88.0.0/24"]);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/ops_self",
                json!({
                    "expected_version": 1,
                    "config_public": ops_self_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    // Step 2: from 10.88.0.5 (now allowed), narrow allowlist strictly to 10.88.0.0/24
    ops_self_pub["admin_allowed_cidrs"] = json!(["10.88.0.0/24"]);
    assert_eq!(
        owner
            .http
            .put(format!("{}/ops/v1/config/ops_self", harness.admin_base))
            .header("Cookie", &owner.cookie)
            .header("X-CSRF-Token", &owner.csrf)
            .header("X-Forwarded-For", "10.88.0.5")
            .json(&json!({
                "expected_version": 2,
                "config_public": ops_self_pub,
                "secrets": {},
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Direct loopback without X-Forwarded-For (peer_ip == 127.0.0.1, outside 10.88.0.0/24)
    // and malformed X-Forwarded-For (peer_ip == None) MUST both be 403!
    assert_eq!(
        owner
            .http
            .get(format!("{}/ops/v1/overview", harness.admin_base))
            .header("Cookie", &owner.cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        owner
            .http
            .get(format!("{}/ops/v1/overview", harness.admin_base))
            .header("Cookie", &owner.cookie)
            .header("X-Forwarded-For", "invalid-ip")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    // Out-of-subnet 10.88.1.5 MUST be 403!
    assert_eq!(
        owner
            .http
            .get(format!("{}/ops/v1/overview", harness.admin_base))
            .header("Cookie", &owner.cookie)
            .header("X-Forwarded-For", "10.88.1.5")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    // In-subnet 10.88.0.200 succeeds!
    assert_eq!(
        owner
            .http
            .get(format!("{}/ops/v1/overview", harness.admin_base))
            .header("Cookie", &owner.cookie)
            .header("X-Forwarded-For", "10.88.0.200")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn production_unconfigured_mail_preserves_pending_outbox_hot_mail_templates_and_lease_safe_retry()
 {
    // Covers:
    // - High-Risk #6: Production unconfigured mail transport does NOT mark mail_outbox sent_at,
    //   and test-send / overview explicitly report unready until Resend is configured.
    // - Medium-Risk #2: Public reset/verify emails use hot-reloaded app_base_url, templates & TTLs.
    // - Medium-Risk #3: Manual single/batch retry refuses to clear in-flight active worker leases.
    let harness = DualPortHarness::boot_with_prod_bases(
        "https://chat-hot.oarchat.com",
        "https://api-hot.oarchat.com",
    )
    .await;
    let http = reqwest::Client::new();

    // Provision production owner via CLI helper
    ops_web::upsert_admin_operator(
        &harness.db.pool,
        "prod-ops@oarchat.com",
        "Prod Ops",
        "ProdOpsStrongPass#99",
        "owner",
    )
    .await
    .unwrap();
    let mut owner = AdminClient::login(
        &harness.admin_base,
        "prod-ops@oarchat.com",
        "ProdOpsStrongPass#99",
    )
    .await;

    // Production enforces TOTP MFA enrollment before granting access to ops endpoints!
    let pre_mfa = owner.get("/ops/v1/overview").await;
    assert_eq!(pre_mfa.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        pre_mfa.json::<Value>().await.unwrap()["code"],
        "mfa_enrollment_required"
    );
    let _totp_secret = owner.enroll_totp().await;

    // Overview explicitly reports mail_ready == false; test-send fails clearly
    let ov: Value = owner.get("/ops/v1/overview").await.json().await.unwrap();
    assert_eq!(ov["config_summary"]["mail_ready"], false);
    assert_eq!(
        owner
            .post_json(
                "/ops/v1/config/mail/test-send",
                json!({ "to": "prod-ops@oarchat.com" })
            )
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );

    // Customer registers and requests password reset BEFORE mail transport is configured
    let _alice = register_customer(
        &http,
        &harness.public_base,
        "alice@prodcorp.com",
        "AliceProdPass123!",
        "AliceProd",
    )
    .await;
    assert_eq!(
        http.post(format!(
            "{}/v1/auth/password/reset/send",
            harness.public_base
        ))
        .json(&json!({ "email": "alice@prodcorp.com" }))
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );

    // Running mail worker while unconfigured in production MUST leave sent_at IS NULL and attempts == 0!
    let dyn_mailer = DynamicMailer {
        runtime: harness.runtime.clone(),
    };
    let processed_unready = email_tokens::process_mail_outbox_batch(&harness.db.pool, &dyn_mailer)
        .await
        .unwrap();
    assert_eq!(processed_unready, 0);

    let (item_id, sent_at, attempts): (Uuid, Option<chrono::DateTime<chrono::Utc>>, i32) =
        sqlx::query_as("SELECT id, sent_at, attempts FROM mail_outbox LIMIT 1")
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert!(
        sent_at.is_none(),
        "unconfigured production mailer must never mark mail_outbox as sent"
    );
    assert_eq!(attempts, 0);

    // --- Medium-Risk #3: Simulate an active worker lease on `item_id` ---
    let active_lease = Uuid::new_v4();
    sqlx::query(
        "UPDATE mail_outbox
         SET claim_lease = $2, attempts = 1, next_attempt_at = now() + interval '5 minutes'
         WHERE id = $1",
    )
    .bind(item_id)
    .bind(active_lease)
    .execute(&harness.db.pool)
    .await
    .unwrap();

    // Single retry MUST reject with 409 Conflict without clearing `claim_lease`
    let single_retry = owner
        .post_json(&format!("/ops/v1/mail-outbox/{item_id}/retry"), json!({}))
        .await;
    assert_eq!(single_retry.status(), StatusCode::CONFLICT);

    // Batch retry MUST skip the actively leased row (`reset_count == 0`)
    let batch_retry: Value = owner
        .post_json("/ops/v1/mail-outbox/retry-all", json!({}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(batch_retry["reset_count"], 0);

    let preserved_lease: Option<Uuid> =
        sqlx::query_scalar("SELECT claim_lease FROM mail_outbox WHERE id = $1")
            .bind(item_id)
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert_eq!(preserved_lease, Some(active_lease));

    // Release simulated lease back to pending (`next_attempt_at = now(), claim_lease = NULL`)
    sqlx::query(
        "UPDATE mail_outbox SET claim_lease = NULL, attempts = 0, next_attempt_at = now() WHERE id = $1",
    )
    .bind(item_id)
    .execute(&harness.db.pool)
    .await
    .unwrap();

    // --- Configure Mock Resend + Custom Landing Domain & Template (Medium-Risk #2) ---
    let captured_mails: Arc<Mutex<Vec<CapturedResendMail>>> = Arc::new(Mutex::new(Vec::new()));
    let resend_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let resend_addr = resend_listener.local_addr().unwrap();
    let captured_srv = captured_mails.clone();
    let resend_app = Router::new()
        .route(
            "/emails",
            post(
                |State(store): State<Arc<Mutex<Vec<CapturedResendMail>>>>,
                 headers: HeaderMap,
                 Json(body): Json<Value>| async move {
                    let auth_header = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_string();
                    store
                        .lock()
                        .unwrap()
                        .push(CapturedResendMail { auth_header, body });
                    (StatusCode::OK, Json(json!({ "id": "re_prod_001" })))
                },
            ),
        )
        .with_state(captured_srv);
    let _resend_task = tokio::spawn(async move {
        let _ = axum::serve(resend_listener, resend_app).await;
    });

    // In production, unallowlisted phishing host in release.app_base_url MUST be rejected!
    let cfg_all: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut phishing_rel = cfg_all["domains"]["release"]["config_public"].clone();
    phishing_rel["app_base_url"] = json!("https://phishing-evil.example");
    let bad_rel = owner
        .put_json(
            "/ops/v1/config/release",
            json!({
                "expected_version": 1,
                "config_public": phishing_rel,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(bad_rel.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_rel.json::<Value>().await.unwrap()["code"],
        "release_host_not_allowed"
    );

    // Allowlisted HTTPS domain succeeds
    let mut rel_pub = cfg_all["domains"]["release"]["config_public"].clone();
    rel_pub["app_base_url"] = json!("https://chat-hot.oarchat.com");
    rel_pub["public_api_base_url"] = json!("https://api-hot.oarchat.com");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/release",
                json!({
                    "expected_version": 1,
                    "config_public": rel_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Verify production mailer pins resend_api_url even if DB contains a non-official loopback URL,
    // then load with "development" env to verify hot-reloaded app_base_url & template delivery to the local mock Resend server.
    let mut mail_pub = cfg_all["domains"]["mail"]["config_public"].clone();
    mail_pub["transport"] = json!("resend");
    mail_pub["mail_from"] = json!("OarChat Cloud <noreply@mail.oarchat.com>");
    mail_pub["resend_api_url"] = json!(format!("http://{resend_addr}/emails"));
    mail_pub["subject_prefix"] = json!("[OarChat Hot]");
    mail_pub["reset_subject_zh"] = json!("重置你的官方账号密码");
    mail_pub["reset_body_zh"] =
        json!("尊贵的 {{display_name}}，请在 {{ttl_minutes}} 分钟内点击：{{action_url}}");
    mail_pub["reset_ttl_minutes"] = json!(45);

    let mut mail_sec = serde_json::Map::new();
    mail_sec.insert(
        "resend_api_key".to_string(),
        Value::String("re_prod_live_key_7777".to_string()),
    );
    let enc = ConfigCrypto::new(TEST_MASTER_KEY)
        .encrypt_json("mail", &mail_sec)
        .unwrap();
    sqlx::query("UPDATE platform_settings SET config_public = $1, secrets_enc = $2, version = 2 WHERE domain = 'mail'")
        .bind(&mail_pub)
        .bind(&enc)
        .execute(&harness.db.pool)
        .await
        .unwrap();
    let reloaded = oarchat_server::dynamic_config::load_runtime_from_db(
        &harness.db.pool,
        &ConfigCrypto::new(TEST_MASTER_KEY),
        "development",
        TEST_JWT_SECRET,
    )
    .await
    .unwrap();
    harness.runtime.store(Arc::new(reloaded));

    // Now deliver the previously queued job -> gets delivered with hot-reloaded app_base_url & template!
    let processed_ready = email_tokens::process_mail_outbox_batch(&harness.db.pool, &dyn_mailer)
        .await
        .unwrap();
    assert_eq!(processed_ready, 1);

    let sent = captured_mails.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].body["subject"],
        "[OarChat Hot] 重置你的官方账号密码"
    );
    let text = sent[0].body["text"].as_str().unwrap();
    let otp = text
        .split(|c: char| !c.is_ascii_digit())
        .find(|seg| seg.len() == 6)
        .unwrap_or_else(|| {
            panic!("expected 6-digit OTP in hot-reloaded public reset email, got: {text}")
        });
    assert_eq!(otp.len(), 6);
    assert!(text.contains("AliceProd"));
    assert!(text.contains("45 分钟"));
}

#[tokio::test]
async fn storage_candidate_probe_hot_switch_quota_reservation_single_conn_listener_and_atomic_audit()
 {
    // Covers:
    // - High-Risk #7: Storage probe tests candidate config (not old startup storage) & saving hot-switches live storage.
    // - High-Risk #8: Dedicated PgListener does NOT starve DATABASE_MAX_CONNECTIONS=1 pool and reconciles on subscribe.
    // - Medium-Risk #1: Unconfigured workspace enforces Free plan limits & presign reserves quota against concurrent oversubscription.
    // - Medium-Risk #4: Management mutations roll back atomically if operator_audit_logs write fails.
    let harness = DualPortHarness::boot().await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "infra@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    // --- High-Risk #7: Candidate S3 probe & live storage hot-switch ---
    // 1. Probing an unreachable candidate S3 endpoint while active storage is `local` MUST fail (not falsely succeed via local!)
    let bad_probe = owner
        .post_json(
            "/ops/v1/config/storage/probe",
            json!({
                "config_public": {
                    "backend": "s3",
                    "endpoint": "http://127.0.0.1:9",
                    "bucket": "broken-bucket",
                    "region": "auto",
                    "access_key_id": "AKIA_TEST",
                },
                "secrets": {
                    "s3_secret_access_key": "secret_test_key_12345"
                }
            }),
        )
        .await;
    assert_eq!(
        bad_probe.status(),
        StatusCode::BAD_REQUEST,
        "candidate probe against unreachable S3 must fail even when active storage is local"
    );

    // 2. Spin up an in-process mock S3 HTTP server (`PUT /GET /DELETE /{bucket}/{key}`)
    type MockS3Map = Arc<Mutex<std::collections::HashMap<String, Vec<u8>>>>;
    let s3_objects: MockS3Map = Arc::new(Mutex::new(std::collections::HashMap::new()));
    let s3_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s3_addr = s3_listener.local_addr().unwrap();
    let s3_store = s3_objects.clone();
    let s3_app = Router::new()
        .route(
            "/{bucket}/{key}",
            axum::routing::put(
                |State(store): State<MockS3Map>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>,
                 body: axum::body::Bytes| async move {
                    store
                        .lock()
                        .unwrap()
                        .insert(format!("{bucket}/{key}"), body.to_vec());
                    StatusCode::OK
                },
            )
            .get(
                |State(store): State<MockS3Map>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>| async move {
                    match store.lock().unwrap().get(&format!("{bucket}/{key}")).cloned() {
                        Some(bytes) => (StatusCode::OK, bytes),
                        None => (StatusCode::NOT_FOUND, Vec::new()),
                    }
                },
            )
            .delete(
                |State(store): State<MockS3Map>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>| async move {
                    store.lock().unwrap().remove(&format!("{bucket}/{key}"));
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(s3_store);
    let _s3_task = tokio::spawn(async move {
        let _ = axum::serve(s3_listener, s3_app).await;
    });

    let cfg_all: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut s3_pub = cfg_all["domains"]["storage"]["config_public"].clone();
    s3_pub["backend"] = json!("s3");
    s3_pub["endpoint"] = json!(format!("http://{s3_addr}"));
    s3_pub["bucket"] = json!("live-hot-bucket");
    s3_pub["region"] = json!("us-east-1");
    s3_pub["access_key_id"] = json!("AKIA_LIVE");

    // Candidate probe before saving: probed_backend == "s3", active_backend == "local"!
    let cand_ok: Value = owner
        .post_json(
            "/ops/v1/config/storage/probe",
            json!({
                "config_public": s3_pub,
                "secrets": { "s3_secret_access_key": "live_secret_key_9999" }
            }),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(cand_ok["probed_backend"], "s3");
    assert_eq!(cand_ok["active_backend"], "local");

    // Save Domain 05 -> hot-switches live runtime storage to S3!
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": 1,
                    "config_public": s3_pub,
                    "secrets": { "s3_secret_access_key": "live_secret_key_9999" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let ov_after_s3: Value = owner.get("/ops/v1/overview").await.json().await.unwrap();
    assert_eq!(ov_after_s3["storage"]["active_backend"], "s3");

    // Customer uploads a file -> bytes land in our live hot-switched S3 bucket!
    let carol = register_customer(
        &http,
        &harness.public_base,
        "carol@storage.io",
        "CarolPass1234!",
        "Carol",
    )
    .await;
    let carol_ws = carol.workspaces[0].id;
    let presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&carol.token)
        .json(&json!({
            "workspace_id": carol_ws,
            "name": "s3-proof.txt",
            "mime": "text/plain",
            "size": 12,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        http.put(format!(
            "{}/v1/files/{}/content",
            harness.public_base, presign.file_id
        ))
        .bearer_auth(&carol.token)
        .body(b"hello-hot-s3".to_vec())
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );
    assert_eq!(s3_objects.lock().unwrap().len(), 1);

    // --- Medium-Risk #1: Unconfigured workspace enforces Free plan limit & presign reserves quota ---
    // Carol's workspace has NO row in `workspace_quotas`; default Free plan caps single file at 25 MB (even though storage.max_file_size_mb = 100 MB)
    let over_free_max = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&carol.token)
        .json(&json!({
            "workspace_id": carol_ws,
            "name": "30mb.pdf",
            "mime": "application/pdf",
            "size": 30 * 1024 * 1024,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        over_free_max.status(),
        StatusCode::PAYLOAD_TOO_LARGE,
        "unconfigured workspace must enforce Free plan max_file_mb (25 MB)"
    );

    // Set Carol's workspace storage_quota_gb = 1 GB and max_upload_mb = 700 MB (plus global max_file_size_mb = 700 MB)
    s3_pub["max_file_size_mb"] = json!(700);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": 2,
                    "config_public": s3_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        owner
            .put_json(
                &format!("/ops/v1/workspaces/{carol_ws}/quota"),
                json!({
                    "plan_tier": "pro",
                    "storage_quota_gb": 1,
                    "max_upload_mb": 700,
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // First 600 MB presign succeeds and RESERVES 600 MB even before bytes are uploaded!
    let reserve_1 = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&carol.token)
        .json(&json!({
            "workspace_id": carol_ws,
            "name": "part1.zip",
            "mime": "application/zip",
            "size": 600 * 1024 * 1024,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reserve_1.status(), StatusCode::OK);

    // Second 600 MB presign (600 + 600 = 1200 MB > 1024 MB) MUST fail immediately due to reserved space!
    let reserve_2 = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&carol.token)
        .json(&json!({
            "workspace_id": carol_ws,
            "name": "part2.zip",
            "mime": "application/zip",
            "size": 600 * 1024 * 1024,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reserve_2.status(), StatusCode::BAD_REQUEST);
    let res2_err: Value = reserve_2.json().await.unwrap();
    assert_eq!(res2_err["code"], "storage_quota_exceeded");

    // --- High-Risk #8: Dedicated PgListener does NOT starve a max_connections=1 PgPool ---
    let schema_name = harness.db.schema.clone();
    let single_conn_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .after_connect(move |conn, _meta| {
            let s = schema_name.clone();
            Box::pin(async move {
                use sqlx::Executor as _;
                conn.execute(sqlx::AssertSqlSafe(format!(
                    "SET search_path TO \"{s}\", public;"
                )))
                .await?;
                Ok(())
            })
        })
        .connect(&test_database_url())
        .await
        .unwrap();

    let (listener_stop_tx, listener_stop_rx) = watch::channel(false);
    let follower_runtime = Arc::new(ArcSwap::from_pointee(RuntimeSnapshot::default_from_state(
        TEST_JWT_SECRET,
        &harness.public_base,
        &harness.public_base,
        &OAuthConfig::default(),
    )));
    let listener_handle = spawn_config_listener(
        test_database_url(),
        single_conn_pool.clone(),
        ConfigCrypto::new(TEST_MASTER_KEY),
        "development".to_string(),
        TEST_JWT_SECRET.to_string(),
        follower_runtime.clone(),
        Arc::new(tokio::sync::Mutex::new(())),
        listener_stop_rx,
    );

    // Wait briefly for dedicated listener subscribe + initial reconciliation
    tokio::time::sleep(Duration::from_millis(200)).await;

    // Business query on single_conn_pool MUST succeed immediately without deadlocking/starving!
    let ping_one: i32 = tokio::time::timeout(
        Duration::from_secs(2),
        sqlx::query_scalar("SELECT 1").fetch_one(&single_conn_pool),
    )
    .await
    .expect("single-connection PgPool must not be starved by PgListener")
    .unwrap();
    assert_eq!(ping_one, 1);
    // And initial subscribe reconciliation loaded v2 storage max_file_size_mb = 700!
    assert_eq!(follower_runtime.load().storage.max_file_size_mb, 700);
    let _ = listener_stop_tx.send(true);
    listener_handle.abort();

    // --- Medium-Risk #4: Atomic rollback when operator_audit_logs insert fails ---
    sqlx::query(
        "CREATE FUNCTION fail_audit_on_test_ticket() RETURNS trigger AS $$
         BEGIN
             IF NEW.ticket_id = 'SIMULATE-AUDIT-FAILURE' THEN
                 RAISE EXCEPTION 'simulated audit write failure';
             END IF;
             RETURN NEW;
         END;
         $$ LANGUAGE plpgsql;",
    )
    .execute(&harness.db.pool)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER trg_fail_audit_test
         BEFORE INSERT ON operator_audit_logs
         FOR EACH ROW EXECUTE FUNCTION fail_audit_on_test_ticket();",
    )
    .execute(&harness.db.pool)
    .await
    .unwrap();

    // Attempt 0032 recovery email rebind AND user deactivation with failing audit ticket
    let failed_recovery = owner
        .post_json(
            &format!("/ops/v1/users/{}/recovery-token", carol.user.id),
            json!({
                "new_email": "carol-unaudited@storage.io",
                "send_email": true,
                "ticket_id": "SIMULATE-AUDIT-FAILURE",
                "reason": "test atomic rollback",
            }),
        )
        .await;
    assert_eq!(failed_recovery.status(), StatusCode::INTERNAL_SERVER_ERROR);

    let failed_deact = owner
        .post_json(
            &format!("/ops/v1/users/{}/deactivation", carol.user.id),
            json!({
                "deactivated": true,
                "ticket_id": "SIMULATE-AUDIT-FAILURE",
                "reason": "test atomic rollback",
            }),
        )
        .await;
    assert_eq!(failed_deact.status(), StatusCode::INTERNAL_SERVER_ERROR);

    // Carol's email and active status MUST remain completely unchanged!
    let (carol_email, carol_deactivated): (String, bool) =
        sqlx::query_as("SELECT email, deactivated_at IS NOT NULL FROM users WHERE id = $1")
            .bind(carol.user.id)
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert_eq!(carol_email, "carol@storage.io");
    assert!(!carol_deactivated);
}

#[tokio::test]
async fn jwt_rotation_ws_periodic_recheck_resync_auth_rollback_isolation_and_decryption_fail_closed()
 {
    // Covers Round-2 Audit:
    // - High-Risk #1: WebSocket handshake, periodic token re-auth loop, and `server.resync` share runtime signing keys.
    // - High-Risk #4: Rolling back `auth` config restores policy fields WITHOUT resurrecting retired JWT signing keys.
    // - High-Risk #5: Config decryption failure fails closed on cold start (`Err`) and preserves last good snapshot at runtime (never re-enabling startup `JWT_SECRET`).
    let harness = DualPortHarness::boot_with_ws_recheck(Duration::from_millis(100)).await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "sec-lead@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    // 1. Register user under initial (v1 / startup) JWT key and open `ws_old`.
    let alice_v1 = register_customer(
        &http,
        &harness.public_base,
        "alice-ws@oarchat.io",
        "AliceWsPass#2026",
        "AliceWS",
    )
    .await;
    let token_v1 = alice_v1.token.clone();

    let (mut ws_old, _) = connect_async(ws_bearer_req(&harness.public_ws, &token_v1))
        .await
        .unwrap();
    let hello_old = tokio::time::timeout(Duration::from_secs(3), ws_old.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(hello_old, WsMsg::Text(_)));

    // 2. Rotate JWT signing key (`grace_hours: 24`) and issue `token_v2` signed with the NEW key.
    let rot_resp = owner
        .post_json(
            "/ops/v1/config/auth/rotate-jwt",
            json!({ "grace_hours": 24 }),
        )
        .await;
    assert_eq!(rot_resp.status(), StatusCode::OK);

    let login_v2: AuthResponse = http
        .post(format!("{}/v1/auth/login", harness.public_base))
        .json(&json!({
            "email": "alice-ws@oarchat.io",
            "password": "AliceWsPass#2026",
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token_v2 = login_v2.token;
    assert_ne!(token_v1, token_v2);

    // 3. Connect `ws_new` with `token_v2` and wait across 4 periodic recheck ticks (420ms > 3 * 100ms).
    let (mut ws_new, _) = connect_async(ws_bearer_req(&harness.public_ws, &token_v2))
        .await
        .unwrap();
    let hello_new = tokio::time::timeout(Duration::from_secs(3), ws_new.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(matches!(hello_new, WsMsg::Text(_)));

    tokio::time::sleep(Duration::from_millis(420)).await;
    // `ws_new` MUST remain alive and answer `ping` with `pong` instead of dropping on periodic re-auth!
    ws_new
        .send(WsMsg::Text(json!({ "type": "ping" }).to_string().into()))
        .await
        .unwrap();
    let mut got_pong = false;
    for _ in 0..4 {
        let frame = tokio::time::timeout(Duration::from_secs(2), ws_new.next())
            .await
            .expect("ws_new must stay alive after periodic recheck ticks")
            .expect("ws_new stream must not close after JWT rotation")
            .unwrap();
        if let WsMsg::Text(txt) = frame {
            let v: Value = serde_json::from_str(&txt).unwrap();
            assert_ne!(
                v["type"], "session.revoked",
                "rotated-key WebSocket was falsely revoked: {v}"
            );
            if v["type"] == "pong" {
                got_pong = true;
                break;
            }
        }
    }
    assert!(got_pong, "expected pong from rotated-key WebSocket");

    // 4. Immediately retire previous JWT key -> `ws_old` is revoked & closed, while `ws_new` stays alive!
    assert_eq!(
        owner
            .post_json("/ops/v1/config/auth/retire-prev-jwt", json!({}))
            .await
            .status(),
        StatusCode::OK
    );

    let mut old_revoked = false;
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(2), ws_old.next()).await
    {
        if let WsMsg::Text(txt) = frame {
            let v: Value = serde_json::from_str(&txt).unwrap();
            if v["type"] == "session.revoked" {
                old_revoked = true;
                break;
            }
        }
    }
    assert!(
        old_revoked,
        "WebSocket signed with retired startup key must receive session.revoked"
    );

    // Wait another 250ms and verify `server.resync` on `ws_new` sees a valid runtime session (`realtime_resync_required`, NOT `session.revoked`).
    tokio::time::sleep(Duration::from_millis(250)).await;
    let _ = harness.hub.send(json!({ "type": "server.resync" }));
    let mut saw_resync = false;
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(2), ws_new.next()).await
    {
        if let WsMsg::Text(txt) = frame {
            let v: Value = serde_json::from_str(&txt).unwrap();
            assert_ne!(
                v["type"], "session.revoked",
                "server.resync must validate against runtime key, not startup JWT_SECRET: {v}"
            );
            if v["type"] == "error" && v["code"] == "realtime_resync_required" {
                saw_resync = true;
                break;
            }
        }
    }
    assert!(
        saw_resync,
        "expected realtime_resync_required on server.resync"
    );

    // 5. High-Risk #4: Update `auth` policy, then roll back `auth` to version 1 -> retired `token_v1` MUST stay dead!
    let cfg_now: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let auth_ver = cfg_now["domains"]["auth"]["version"].as_i64().unwrap();
    let mut auth_pub = cfg_now["domains"]["auth"]["config_public"].clone();
    auth_pub["min_password_chars"] = json!(14);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/auth",
                json!({
                    "expected_version": auth_ver,
                    "config_public": auth_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let rb_resp = owner
        .post_json(
            "/ops/v1/config/auth/rollback",
            json!({
                "target_version": 1,
                "change_note": "rollback password policy to v1",
            }),
        )
        .await;
    assert_eq!(rb_resp.status(), StatusCode::OK);
    let rb_json: Value = rb_resp.json().await.unwrap();
    assert_eq!(rb_json["config_public"]["min_password_chars"], 8);

    // Retired `token_v1` MUST still return 401 Unauthorized, and active `token_v2` MUST still return 200 OK!
    assert_eq!(
        http.get(format!("{}/v1/me", harness.public_base))
            .bearer_auth(&token_v1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED,
        "rolling back auth config must NEVER resurrect retired JWT signing keys"
    );
    assert_eq!(
        http.get(format!("{}/v1/me", harness.public_base))
            .bearer_auth(&token_v2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // 6. High-Risk #5: Master-key mismatch / corrupted `secrets_enc` fails closed on cold start & preserves last good snapshot at runtime!
    let wrong_crypto = ConfigCrypto::new([0x99; 32]);
    let cold_start_wrong_key = load_runtime_from_db(
        &harness.db.pool,
        &wrong_crypto,
        "development",
        TEST_JWT_SECRET,
    )
    .await;
    assert!(
        cold_start_wrong_key.is_err(),
        "cold-start config load with wrong master key must fail closed instead of falling back to startup JWT_SECRET"
    );

    // Corrupt ciphertext in DB and trigger listener reload -> runtime keeps last valid rotated snapshot!
    let (stop_tx, stop_rx) = watch::channel(false);
    let listener = spawn_config_listener(
        test_database_url(),
        harness.db.pool.clone(),
        ConfigCrypto::new(TEST_MASTER_KEY),
        "development".to_string(),
        TEST_JWT_SECRET.to_string(),
        harness.runtime.clone(),
        Arc::new(tokio::sync::Mutex::new(())),
        stop_rx,
    );
    tokio::time::sleep(Duration::from_millis(120)).await;

    sqlx::query("UPDATE platform_settings SET secrets_enc = $1 WHERE domain = 'auth'")
        .bind(&b"\xde\xad\xbe\xef\x00\x11"[..])
        .execute(&harness.db.pool)
        .await
        .unwrap();
    sqlx::query("SELECT pg_notify('oarchat_cfg_reload', 'auth')")
        .execute(&harness.db.pool)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;

    assert_eq!(
        http.get(format!("{}/v1/me", harness.public_base))
            .bearer_auth(&token_v1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED,
        "corrupted ciphertext at runtime must NEVER fall back to startup JWT_SECRET"
    );
    assert_eq!(
        http.get(format!("{}/v1/me", harness.public_base))
            .bearer_auth(&token_v2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK,
        "runtime must retain last valid snapshot when DB config decryption fails"
    );

    let _ = stop_tx.send(true);
    listener.abort();
}

#[tokio::test]
async fn historical_multi_bucket_file_routing_over_100mb_upload_probe_delete_check_and_atomic_gc_audit()
 {
    // Covers Round-2 Audit:
    // - High-Risk #2: Switching storage backend/bucket preserves read/delete access to historical attachments (`local -> S3 bucket-alpha -> S3 bucket-beta -> local`).
    // - Medium-Risk #2: Files > 100 MiB presigned under dynamic limits actually upload and download end-to-end (`105 MiB`).
    // - Medium-Risk #5: Storage probe fails when `DELETE` fails (`403`), and manual storage GC rolls back atomically (without deleting objects or clearing leases) if audit insert fails.
    let harness = DualPortHarness::boot().await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "storage-sre@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    // Spin up an in-process multi-bucket mock S3 server where bucket `deny-delete-bucket` returns 403 on DELETE.
    type S3Store = Arc<Mutex<std::collections::HashMap<(String, String), Vec<u8>>>>;
    let s3_store: S3Store = Arc::new(Mutex::new(std::collections::HashMap::new()));
    let s3_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s3_addr = s3_listener.local_addr().unwrap();
    let s3_state = s3_store.clone();
    let s3_app = Router::new()
        .route(
            "/{bucket}/{key}",
            axum::routing::put(
                |State(store): State<S3Store>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>,
                 body: axum::body::Bytes| async move {
                    store.lock().unwrap().insert((bucket, key), body.to_vec());
                    StatusCode::OK
                },
            )
            .get(
                |State(store): State<S3Store>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>| async move {
                    match store.lock().unwrap().get(&(bucket, key)).cloned() {
                        Some(bytes) => (StatusCode::OK, bytes),
                        None => (StatusCode::NOT_FOUND, Vec::new()),
                    }
                },
            )
            .delete(
                |State(store): State<S3Store>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>| async move {
                    if bucket == "deny-delete-bucket" {
                        return StatusCode::FORBIDDEN;
                    }
                    store.lock().unwrap().remove(&(bucket, key));
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(s3_state);
    let _s3_task = tokio::spawn(async move {
        let _ = axum::serve(s3_listener, s3_app).await;
    });

    // --- Medium-Risk #5a: Probe MUST fail when PUT & GET succeed (200) but DELETE returns 403 ---
    let deny_del_probe = owner
        .post_json(
            "/ops/v1/config/storage/probe",
            json!({
                "config_public": {
                    "backend": "s3",
                    "endpoint": format!("http://{s3_addr}"),
                    "bucket": "deny-delete-bucket",
                    "region": "us-east-1",
                    "access_key_id": "AKIA_DENY_DEL",
                },
                "secrets": { "s3_secret_access_key": "deny_del_secret_999" },
            }),
        )
        .await;
    assert_eq!(
        deny_del_probe.status(),
        StatusCode::BAD_REQUEST,
        "storage probe must fail when DELETE fails instead of reporting PUT/GET/DELETE all passed"
    );
    let deny_err: Value = deny_del_probe.json().await.unwrap();
    assert_eq!(deny_err["code"], "storage_probe_failed");
    assert!(
        deny_err["message"]
            .as_str()
            .unwrap_or("")
            .contains("DELETE"),
        "expected DELETE failure detail, got: {deny_err}"
    );

    // --- High-Risk #2: Upload across `local` -> `bucket-alpha` -> `bucket-beta` -> `local` ---
    let dave = register_customer(
        &http,
        &harness.public_base,
        "dave@multi-bucket.io",
        "DaveStrongPass#1",
        "Dave",
    )
    .await;
    let dave_ws = dave.workspaces[0].id;

    let upload_small = |name: &'static str, payload: &'static [u8]| {
        let http = http.clone();
        let base = harness.public_base.clone();
        let tok = dave.token.clone();
        async move {
            let p: PresignFileResponse = http
                .post(format!("{base}/v1/files/presign"))
                .bearer_auth(&tok)
                .json(&json!({
                    "workspace_id": dave_ws,
                    "name": name,
                    "mime": "text/plain",
                    "size": payload.len(),
                }))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            let put_resp = http
                .put(format!("{base}/v1/files/{}/content", p.file_id))
                .bearer_auth(&tok)
                .body(payload.to_vec())
                .send()
                .await
                .unwrap();
            assert_eq!(put_resp.status(), StatusCode::OK);
            p.file_id
        }
    };

    // File 1 on `local`
    let file_local = upload_small("local.txt", b"payload-on-local-disk").await;

    // Switch to `bucket-alpha` (v2)
    let cfg0: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut st_cfg = cfg0["domains"]["storage"]["config_public"].clone();
    st_cfg["backend"] = json!("s3");
    st_cfg["endpoint"] = json!(format!("http://{s3_addr}"));
    st_cfg["bucket"] = json!("bucket-alpha");
    st_cfg["region"] = json!("us-east-1");
    st_cfg["access_key_id"] = json!("AKIA_ALPHA");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": 1,
                    "config_public": st_cfg,
                    "secrets": { "s3_secret_access_key": "secret_alpha_11111" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let file_alpha = upload_small("alpha.txt", b"payload-on-s3-alpha").await;

    // Switch to `bucket-beta` (v3)
    st_cfg["bucket"] = json!("bucket-beta");
    st_cfg["access_key_id"] = json!("AKIA_BETA");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": 2,
                    "config_public": st_cfg,
                    "secrets": { "s3_secret_access_key": "secret_beta_22222" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let file_beta = upload_small("beta.txt", b"payload-on-s3-beta").await;

    // Switch back to `local` AND raise `max_file_size_mb = 120` (v4)
    st_cfg["backend"] = json!("local");
    st_cfg["max_file_size_mb"] = json!(120);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": 3,
                    "config_public": st_cfg,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // ALL THREE historical files (`local`, `bucket-alpha`, `bucket-beta`) MUST download with 200 OK!
    for (fid, expected) in [
        (file_local, &b"payload-on-local-disk"[..]),
        (file_alpha, &b"payload-on-s3-alpha"[..]),
        (file_beta, &b"payload-on-s3-beta"[..]),
    ] {
        let dl = http
            .get(format!("{}/v1/files/{fid}", harness.public_base))
            .bearer_auth(&dave.token)
            .send()
            .await
            .unwrap();
        assert_eq!(
            dl.status(),
            StatusCode::OK,
            "historical file {fid} returned non-200"
        );
        assert_eq!(dl.bytes().await.unwrap().as_ref(), expected);
    }

    // Deleting `file_alpha` while active backend is `local` MUST remove its object from `bucket-alpha`!
    let alpha_count_before = s3_store
        .lock()
        .unwrap()
        .keys()
        .filter(|(b, _)| b == "bucket-alpha")
        .count();
    assert_eq!(alpha_count_before, 1);
    assert_eq!(
        http.delete(format!("{}/v1/files/{file_alpha}", harness.public_base))
            .bearer_auth(&dave.token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    // Reclamation runs in a background worker now, so wait (bounded) for the
    // historical object to disappear instead of asserting immediately.
    let reclaim_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let alpha_count_after = loop {
        let count = s3_store
            .lock()
            .unwrap()
            .keys()
            .filter(|(b, _)| b == "bucket-alpha")
            .count();
        if count == 0 || std::time::Instant::now() >= reclaim_deadline {
            break count;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    };
    assert_eq!(
        alpha_count_after, 0,
        "deleting historical S3 attachment must delete from its original bucket"
    );

    // --- Medium-Risk #2: End-to-end 105 MiB (> 100 MiB) presign + PUT upload + GET download ---
    assert_eq!(
        owner
            .put_json(
                &format!("/ops/v1/workspaces/{dave_ws}/quota"),
                json!({
                    "plan_tier": "enterprise",
                    "storage_quota_gb": 5,
                    "max_upload_mb": 120,
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let big_len: usize = 105 * 1024 * 1024;
    let big_bytes = vec![0x5Au8; big_len];
    let big_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&dave.token)
        .json(&json!({
            "workspace_id": dave_ws,
            "name": "bundle-105mb.bin",
            "mime": "application/octet-stream",
            "size": big_len,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let big_put = http
        .put(format!(
            "{}/v1/files/{}/content",
            harness.public_base, big_presign.file_id
        ))
        .bearer_auth(&dave.token)
        .body(big_bytes)
        .send()
        .await
        .unwrap();
    assert_eq!(
        big_put.status(),
        StatusCode::OK,
        "105 MiB upload must succeed once admin raises dynamic max_file_size_mb above 100 MiB"
    );
    let big_get = http
        .get(format!(
            "{}/v1/files/{}",
            harness.public_base, big_presign.file_id
        ))
        .bearer_auth(&dave.token)
        .send()
        .await
        .unwrap();
    assert_eq!(big_get.status(), StatusCode::OK);
    assert_eq!(big_get.bytes().await.unwrap().len(), big_len);

    // --- Medium-Risk #5b: Manual storage GC rolls back atomically (leaving object & lease intact) if audit fails ---
    let stale_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&dave.token)
        .json(&json!({
            "workspace_id": dave_ws,
            "name": "crashed-upload.bin",
            "mime": "application/octet-stream",
            "size": 16,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let stale_key = format!("{}-stale-lease", stale_presign.file_id);
    s3_store.lock().unwrap().insert(
        ("bucket-beta".to_string(), stale_key.clone()),
        b"orphan-16-bytes!".to_vec(),
    );
    sqlx::query(
        "UPDATE files
         SET object_key = $2,
             storage_backend = 's3',
             storage_endpoint = $3,
             storage_bucket = 'bucket-beta',
             upload_lease = $4,
             upload_started_at = now() - interval '10 minutes'
         WHERE id = $1",
    )
    .bind(stale_presign.file_id)
    .bind(&stale_key)
    .bind(format!("http://{s3_addr}"))
    .bind(Uuid::new_v4())
    .execute(&harness.db.pool)
    .await
    .unwrap();

    sqlx::query(
        "CREATE FUNCTION fail_storage_gc_audit() RETURNS trigger AS $$
         BEGIN
             IF NEW.action = 'storage.stale_leases.gc' THEN
                 RAISE EXCEPTION 'simulated storage gc audit failure';
             END IF;
             RETURN NEW;
         END;
         $$ LANGUAGE plpgsql;",
    )
    .execute(&harness.db.pool)
    .await
    .unwrap();
    sqlx::query(
        "CREATE TRIGGER trg_fail_storage_gc_audit
         BEFORE INSERT ON operator_audit_logs
         FOR EACH ROW EXECUTE FUNCTION fail_storage_gc_audit();",
    )
    .execute(&harness.db.pool)
    .await
    .unwrap();

    let gc_fail = owner.post_json("/ops/v1/storage/gc", json!({})).await;
    assert_eq!(gc_fail.status(), StatusCode::INTERNAL_SERVER_ERROR);

    // Lease MUST still be intact AND object in `bucket-beta` MUST NOT have been deleted!
    let lease_still_present: bool =
        sqlx::query_scalar("SELECT upload_lease IS NOT NULL FROM files WHERE id = $1")
            .bind(stale_presign.file_id)
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert!(
        lease_still_present,
        "stale upload lease must not be cleared when audit write fails"
    );
    assert!(
        s3_store
            .lock()
            .unwrap()
            .contains_key(&("bucket-beta".to_string(), stale_key.clone())),
        "stale object must not be deleted before audit preflight succeeds"
    );

    // Drop failing audit trigger -> manual GC now reclaims the historical `bucket-beta` object & writes audit atomically!
    sqlx::query("DROP TRIGGER trg_fail_storage_gc_audit ON operator_audit_logs")
        .execute(&harness.db.pool)
        .await
        .unwrap();
    let gc_ok = owner.post_json("/ops/v1/storage/gc", json!({})).await;
    assert_eq!(gc_ok.status(), StatusCode::OK);
    let gc_json: Value = gc_ok.json().await.unwrap();
    assert_eq!(gc_json["reclaimed"], 1);
    assert!(
        !s3_store
            .lock()
            .unwrap()
            .contains_key(&("bucket-beta".to_string(), stale_key)),
        "manual GC must delete expired object from its pinned historical bucket"
    );
}

#[tokio::test]
async fn listener_reconnect_reconcile_monotonic_publish_deadlock_free_invites_manual_retry_policy_and_reset_password_policy()
 {
    // Covers Round-2 Audit:
    // - High-Risk #3: `publish_runtime_monotonic` rejects regressing versions, AND `PgListener` (`try_recv`) reconciles missed DB updates automatically after a forced backend disconnect without waiting for another `NOTIFY`.
    // - Medium-Risk #1: Concurrent `invites::accept` and `suspend_workspace` lock `workspaces -> workspace_invites` in uniform order with zero PostgreSQL deadlocks.
    // - Medium-Risk #3: Single & batch manual `mail-outbox` retries route through `DynamicMailer` (applying hot-reloaded `app_base_url`, templates, and `reset_ttl_minutes`).
    // - Medium-Risk #4: Public password reset & official 0032 recovery redemption enforce admin `min_password_chars` & `block_weak_passwords`.
    let harness = DualPortHarness::boot().await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "platform-ops@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    // --- High-Risk #3a: `publish_runtime_monotonic` rejects stale snapshot regression ---
    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let snap_v1 = load_runtime_from_db(&harness.db.pool, &crypto, "development", TEST_JWT_SECRET)
        .await
        .unwrap();
    assert_eq!(snap_v1.messaging.max_message_chars, 40_000);

    let cfg_init: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut msg_pub = cfg_init["domains"]["messaging"]["config_public"].clone();
    msg_pub["max_message_chars"] = json!(9000);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/messaging",
                json!({
                    "expected_version": 1,
                    "config_public": msg_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let snap_v2 = load_runtime_from_db(&harness.db.pool, &crypto, "development", TEST_JWT_SECRET)
        .await
        .unwrap();
    assert_eq!(snap_v2.messaging.max_message_chars, 9000);

    let test_swap = ArcSwap::from_pointee(snap_v1.clone());
    assert!(publish_runtime_monotonic(&test_swap, snap_v2));
    assert_eq!(test_swap.load().messaging.max_message_chars, 9000);
    // Late-completing older snapshot `snap_v1` MUST be rejected!
    assert!(
        !publish_runtime_monotonic(&test_swap, snap_v1),
        "stale v1 snapshot must never overwrite v2 snapshot"
    );
    assert_eq!(test_swap.load().messaging.max_message_chars, 9000);

    // --- High-Risk #3b: Forced `pg_terminate_backend` on `PgListener` triggers reconnect + immediate DB reconcile ---
    let app_tag = format!("oarchat_lsn_{}", Uuid::new_v4().simple());
    let base_db_url = test_database_url();
    let sep = if base_db_url.contains('?') { '&' } else { '?' };
    let tagged_db_url = format!("{base_db_url}{sep}application_name={app_tag}");

    let (lsn_stop_tx, lsn_stop_rx) = watch::channel(false);
    let follower = Arc::new(ArcSwap::from_pointee(RuntimeSnapshot::default_from_state(
        TEST_JWT_SECRET,
        &harness.public_base,
        &harness.public_base,
        &OAuthConfig::default(),
    )));
    let lsn_handle = spawn_config_listener(
        tagged_db_url,
        harness.db.pool.clone(),
        crypto.clone(),
        "development".to_string(),
        TEST_JWT_SECRET.to_string(),
        follower.clone(),
        Arc::new(tokio::sync::Mutex::new(())),
        lsn_stop_rx,
    );

    // Wait for initial listener connection & subscribe reconcile (`max_message_chars == 9000`)
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    loop {
        let pid_count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE application_name = $1")
                .bind(&app_tag)
                .fetch_one(&harness.db.pool)
                .await
                .unwrap();
        if pid_count > 0 && follower.load().messaging.max_message_chars == 9000 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for tagged PgListener to subscribe"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    // Update `platform_settings` WITHOUT `pg_notify` AND kill the PgListener backend connection!
    msg_pub["max_message_chars"] = json!(12345);
    sqlx::query(
        "UPDATE platform_settings
         SET config_public = $1, version = version + 1, updated_at = now()
         WHERE domain = 'messaging'",
    )
    .bind(&msg_pub)
    .execute(&harness.db.pool)
    .await
    .unwrap();
    sqlx::query(
        "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE application_name = $1",
    )
    .bind(&app_tag)
    .execute(&harness.db.pool)
    .await
    .unwrap();

    // Without ANY subsequent `NOTIFY`, `try_recv()` sees `Ok(None)`, reconnects, and reconciles `12345`!
    let reconcile_deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while follower.load().messaging.max_message_chars != 12345 {
        assert!(
            tokio::time::Instant::now() < reconcile_deadline,
            "PgListener failed to reconcile missed update after connection drop (got {})",
            follower.load().messaging.max_message_chars
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let _ = lsn_stop_tx.send(true);
    lsn_handle.abort();

    // Sync primary harness runtime to latest DB state too
    let synced = load_runtime_from_db(&harness.db.pool, &crypto, "development", TEST_JWT_SECRET)
        .await
        .unwrap();
    harness.runtime.store(Arc::new(synced));

    // --- Medium-Risk #1: Concurrent `invites::accept` vs `suspend_workspace` must NEVER deadlock ---
    let ws_owner = register_customer(
        &http,
        &harness.public_base,
        "ws-owner@deadlock-check.io",
        "WsOwnerPass#2026",
        "WsOwner",
    )
    .await;
    let target_ws = ws_owner.workspaces[0].id;

    for round in 0..16 {
        let joiner_id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash)
             VALUES ($1, $2, $3, '!test')",
        )
        .bind(joiner_id)
        .bind(format!("joiner-{round}@deadlock-check.io"))
        .bind(format!("Joiner{round}"))
        .execute(&harness.db.pool)
        .await
        .unwrap();

        let (code, _) =
            oarchat_server::invites::create(&harness.db.pool, target_ws, ws_owner.user.id, None)
                .await
                .unwrap();

        let accept_fut = oarchat_server::invites::accept(&harness.db.pool, &code, joiner_id, None);
        let suspend_path = format!("/ops/v1/workspaces/{target_ws}/suspend");
        let suspend_fut = owner.post_json(
            &suspend_path,
            json!({ "ticket_id": format!("OPS-DL-{round}"), "reason": "concurrency test" }),
        );

        let (acc_res, sus_res) = tokio::join!(accept_fut, suspend_fut);
        let sus_status = sus_res.status();
        assert_eq!(
            sus_status,
            StatusCode::OK,
            "suspend_workspace failed (deadlock?) on round {round}: {sus_status}"
        );
        if let Err(err) = acc_res {
            assert!(
                matches!(err, oarchat_server::error::ApiError::BadRequest { .. }),
                "invite accept hit unexpected error (PostgreSQL deadlock?) on round {round}: {err:?}"
            );
        }

        // Unsuspend for next round
        assert_eq!(
            owner
                .post_json(
                    &format!("/ops/v1/workspaces/{target_ws}/unsuspend"),
                    json!({ "ticket_id": format!("OPS-UN-{round}"), "reason": "reset round" }),
                )
                .await
                .status(),
            StatusCode::OK
        );
    }

    // --- Medium-Risk #3: Manual `mail-outbox` single & batch retry use `DynamicMailer` policy ---
    let captured_mail: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let mail_cap_clone = captured_mail.clone();
    let resend_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let resend_addr = resend_listener.local_addr().unwrap();
    let resend_app = Router::new()
        .route(
            "/emails",
            post(
                |State(cap): State<Arc<Mutex<Vec<Value>>>>, Json(payload): Json<Value>| async move {
                    cap.lock().unwrap().push(payload);
                    (StatusCode::OK, Json(json!({ "id": "re_mock_ok" })))
                },
            ),
        )
        .with_state(mail_cap_clone);
    let _resend_task = tokio::spawn(async move {
        let _ = axum::serve(resend_listener, resend_app).await;
    });

    // Insert 2 failed password_reset outbox jobs (attempts = 1, next_attempt_at in future backoff)
    let eve = register_customer(
        &http,
        &harness.public_base,
        "eve@mail-policy.io",
        "EveInitialPass#1",
        "EvePolicy",
    )
    .await;
    let frank = register_customer(
        &http,
        &harness.public_base,
        "frank@mail-policy.io",
        "FrankInitialPass#1",
        "FrankPolicy",
    )
    .await;
    let job_single = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO mail_outbox (id, kind, user_id, email, base_url, attempts, next_attempt_at, last_error)
         VALUES ($1, 'password_reset', $2, $3, 'https://stale-boot-domain.oarchat.local', 1, now() + interval '30 minutes', 'initial transport down')",
    )
    .bind(job_single)
    .bind(eve.user.id)
    .bind(&eve.user.email)
    .execute(&harness.db.pool)
    .await
    .unwrap();
    let job_batch = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO mail_outbox (id, kind, user_id, email, base_url, attempts, next_attempt_at, last_error)
         VALUES ($1, 'password_reset', $2, $3, 'https://stale-boot-domain.oarchat.local', 2, now() + interval '30 minutes', 'initial transport down')",
    )
    .bind(job_batch)
    .bind(frank.user.id)
    .bind(&frank.user.email)
    .execute(&harness.db.pool)
    .await
    .unwrap();

    // Update `release.app_base_url` + `mail` templates & `reset_ttl_minutes = 90`!
    let cfg_m: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut rel_cfg = cfg_m["domains"]["release"]["config_public"].clone();
    rel_cfg["app_base_url"] = json!("https://retry-hot.oarchat.com");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/release",
                json!({
                    "expected_version": cfg_m["domains"]["release"]["version"],
                    "config_public": rel_cfg,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let mut mail_cfg = cfg_m["domains"]["mail"]["config_public"].clone();
    mail_cfg["transport"] = json!("resend");
    mail_cfg["mail_from"] = json!("OarChat Ops <noreply@mail.oarchat.com>");
    mail_cfg["resend_api_url"] = json!(format!("http://{resend_addr}/emails"));
    mail_cfg["subject_prefix"] = json!("[DynamicRetry]");
    mail_cfg["reset_subject_zh"] = json!("密码重置通知");
    mail_cfg["reset_body_zh"] =
        json!("你好 {{display_name}}，有效期 {{ttl_minutes}} 分钟：{{action_url}}");
    mail_cfg["reset_ttl_minutes"] = json!(55);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/mail",
                json!({
                    "expected_version": cfg_m["domains"]["mail"]["version"],
                    "config_public": mail_cfg,
                    "secrets": { "resend_api_key": "re_test_key_dynamic_retry" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Trigger manual SINGLE retry -> delivers job_single using hot-reloaded domain, template, and 90m TTL!
    let single_retry_resp = owner
        .post_json(
            &format!("/ops/v1/mail-outbox/{job_single}/retry"),
            json!({}),
        )
        .await;
    assert_eq!(single_retry_resp.status(), StatusCode::OK);
    let (eve_mail_subj, eve_mail_text) = {
        let mails = captured_mail.lock().unwrap();
        assert_eq!(mails.len(), 1);
        (
            mails[0]["subject"].as_str().unwrap().to_string(),
            mails[0]["text"].as_str().unwrap().to_string(),
        )
    };
    assert_eq!(eve_mail_subj, "[DynamicRetry] 密码重置通知");
    assert!(
        eve_mail_text.contains("有效期 55 分钟"),
        "manual single retry used default 30m TTL instead of configured 55m: {eve_mail_text}"
    );
    let eve_reset_otp = eve_mail_text
        .split(|c: char| !c.is_ascii_digit())
        .find(|seg| seg.len() == 6)
        .unwrap_or_else(|| {
            panic!("expected 6-digit reset OTP in retried mail, got: {eve_mail_text}")
        })
        .to_string();

    // Verify Eve's minted reset OTP in DB actually has ~55m expiry (> 40 minutes from now, NOT default 30m)!
    let ttl_secs: i64 = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM (expires_at - now()))::bigint
         FROM email_tokens WHERE user_id = $1 AND kind = 'reset_otp' ORDER BY created_at DESC LIMIT 1",
    )
    .bind(eve.user.id)
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert!(
        ttl_secs > 40 * 60 && ttl_secs <= 60 * 60 + 5,
        "expected reset OTP TTL ~55m (40m..=60m cap), got {ttl_secs}s"
    );

    // Trigger manual BATCH retry -> delivers Frank's backoff job with DynamicMailer policy too!
    let batch_retry_resp = owner
        .post_json("/ops/v1/mail-outbox/retry-all", json!({}))
        .await;
    assert_eq!(batch_retry_resp.status(), StatusCode::OK);
    let frank_mail_text = {
        let mails = captured_mail.lock().unwrap();
        assert_eq!(mails.len(), 2);
        mails[1]["text"].as_str().unwrap().to_string()
    };
    assert!(
        frank_mail_text
            .split(|c: char| !c.is_ascii_digit())
            .any(|seg| seg.len() == 6),
        "expected 6-digit OTP in Frank's retried reset email, got: {frank_mail_text}"
    );
    assert!(frank_mail_text.contains("有效期 55 分钟"));

    // --- Medium-Risk #4: Password reset OTP & official 0032 recovery enforce admin `min_password_chars` & `block_weak_passwords` ---
    let cfg_a: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut auth_cfg = cfg_a["domains"]["auth"]["config_public"].clone();
    auth_cfg["min_password_chars"] = json!(11);
    auth_cfg["block_weak_passwords"] = json!(true);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/auth",
                json!({
                    "expected_version": cfg_a["domains"]["auth"]["version"],
                    "config_public": auth_cfg,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // 1) Public `reset_otp` rejects 9-char password (`password_too_short`) and 11-char weak password (`password123` -> `password_too_weak`)!
    let short_reset = http
        .post(format!("{}/v1/auth/password/reset", harness.public_base))
        .json(&json!({
            "token": eve_reset_otp,
            "email": eve.user.email,
            "password": "NineChar1",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(short_reset.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        short_reset.json::<Value>().await.unwrap()["code"],
        "password_too_short"
    );

    let weak_reset = http
        .post(format!("{}/v1/auth/password/reset", harness.public_base))
        .json(&json!({
            "token": eve_reset_otp,
            "email": eve.user.email,
            "password": "password123",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(weak_reset.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        weak_reset.json::<Value>().await.unwrap()["code"],
        "password_too_weak"
    );

    // Compliant strong 14-char password succeeds!
    let good_reset = http
        .post(format!("{}/v1/auth/password/reset", harness.public_base))
        .json(&json!({
            "token": eve_reset_otp,
            "email": eve.user.email,
            "password": "EveCompliant#26",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(good_reset.status(), StatusCode::OK);

    // 2) Official 0032 `recovery` token redemption ALSO enforces `min_password_chars` & `block_weak_passwords`!
    let rec_issue: Value = owner
        .post_json(
            &format!("/ops/v1/users/{}/recovery-token", frank.user.id),
            json!({
                "send_email": true,
                "ticket_id": "SUP-PW-POLICY",
                "reason": "verify recovery password policy enforcement",
            }),
        )
        .await
        .json()
        .await
        .unwrap();
    assert!(rec_issue.get("link").is_none());
    let frank_recovery_tok = {
        let mails = captured_mail.lock().unwrap();
        let txt = mails.last().unwrap()["text"].as_str().unwrap();
        txt.split("token=")
            .nth(1)
            .unwrap()
            .split_whitespace()
            .next()
            .unwrap()
            .to_string()
    };

    let short_rec = http
        .post(format!("{}/v1/auth/password/reset", harness.public_base))
        .json(&json!({
            "token": frank_recovery_tok,
            "password": "NineChar1",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(short_rec.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        short_rec.json::<Value>().await.unwrap()["code"],
        "password_too_short"
    );

    let weak_rec = http
        .post(format!("{}/v1/auth/password/reset", harness.public_base))
        .json(&json!({
            "token": frank_recovery_tok,
            "password": "password123",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(weak_rec.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        weak_rec.json::<Value>().await.unwrap()["code"],
        "password_too_weak"
    );

    let good_rec = http
        .post(format!("{}/v1/auth/password/reset", harness.public_base))
        .json(&json!({
            "token": frank_recovery_tok,
            "password": "FrankCompliant#26",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(good_rec.status(), StatusCode::OK);
}

#[tokio::test]
async fn storage_backfill_unavailable_target_503_streaming_s3_105mb_lease_heartbeat_and_durable_nonblocking_gc()
 {
    // Covers Round-3 Audit:
    // - High-Risk #1: Pre-migration `files` (`storage_backend IS NULL`) are backfilled to the deployment's original v1 location so changing startup storage never orphans them; unavailable S3 targets return retryable `503 Service Unavailable` (`Retry-After`) instead of falling back to the wrong bucket.
    // - High-Risk #2: Bounded temp-file streaming upload + streaming `S3Storage::put_file` / `get_stream` transfers >100 MiB (105 MiB) to S3 without buffering multi-GiB copies in RAM, cleaning up temp spool files cleanly.
    // - Medium-Risk #2: Manual GC persists `storage_gc_jobs` + `storage_gc_job_items` + initiation `operator_audit_logs` BEFORE deleting objects, releases the DB connection during S3 DELETE calls (non-blocking on `max_connections=1`), and records batched completion results.
    // - Medium-Risk #3: Long active uploads periodically heartbeat `upload_started_at` so concurrent GC never reclaims an in-flight upload taking >5 minutes.
    let harness = DualPortHarness::boot_with_lease_hb(Duration::from_millis(40)).await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "s3-streaming-ops@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    let user = register_customer(
        &http,
        &harness.public_base,
        "stream-user@oarchat.io",
        "StreamUserPass#26",
        "StreamUser",
    )
    .await;
    let ws_id = user.workspaces[0].id;

    // --- High-Risk #1a: Pre-migration file (`storage_backend IS NULL`) backfilled to v1 `local` survives startup storage change ---
    let legacy_id = Uuid::new_v4();
    let legacy_key = legacy_id.to_string();
    let legacy_bytes = b"pre-0033-legacy-local-attachment";
    LocalStorage::new(harness.files_dir.path().to_path_buf())
        .put(&legacy_key, legacy_bytes)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at, presign_expires_at,
          storage_backend, storage_endpoint, storage_bucket)
         VALUES ($1, $2, $3, $4, 'legacy.txt', 'text/plain', $5, $6, now(), now() + interval '15 minutes',
                 NULL, NULL, NULL)",
    )
    .bind(legacy_id)
    .bind(ws_id)
    .bind(user.user.id)
    .bind(&legacy_key)
    .bind(legacy_bytes.len() as i64)
    .bind(oarchat_server::files::checksum_hex(legacy_bytes))
    .execute(&harness.db.pool)
    .await
    .unwrap();

    // Re-running `seed_and_load_runtime` on startup backfills `storage_backend = 'local'` from v1 revision
    // even if the new process booted with a DIFFERENT `S3Config` environment variable!
    let changed_boot_seed = BootstrapSeed {
        app_env: "development".to_string(),
        fallback_jwt_secret: TEST_JWT_SECRET.to_string(),
        app_base_url: harness.public_base.clone(),
        public_api_base_url: harness.public_base.clone(),
        mail_transport: MailTransport::Log,
        mail_from: "OarChat <noreply@oarchat.local>".to_string(),
        oauth: OAuthConfig::default(),
        s3: Some(oarchat_server::storage::S3Config {
            endpoint: "http://127.0.0.1:19998".to_string(),
            bucket: "different-boot-env-bucket".to_string(),
            region: "us-east-1".to_string(),
            access_key_id: "AKIA_CHANGED_ENV".to_string(),
            secret_access_key: "changed_env_secret_key_12345".to_string(),
        }),
        billing: None,
    };
    let _ = seed_and_load_runtime(
        &harness.db.pool,
        &ConfigCrypto::new(TEST_MASTER_KEY),
        &changed_boot_seed,
    )
    .await
    .unwrap();

    let backfilled_backend: Option<String> =
        sqlx::query_scalar("SELECT storage_backend FROM files WHERE id = $1")
            .bind(legacy_id)
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert_eq!(backfilled_backend.as_deref(), Some("local"));

    // Boot a second node whose startup `self.storage` is `S3Storage` (`different-boot-env-bucket`),
    // and verify the backfilled pre-migration file STILL downloads from `local`!
    let (_, rx2) = watch::channel(false);
    let restarted_s3_storage: Arc<dyn Storage> = Arc::new(
        oarchat_server::storage::S3Storage::from_config(changed_boot_seed.s3.clone().unwrap())
            .unwrap(),
    );
    let node2_state = AppState::with_optional_redis(
        harness.db.pool.clone(),
        None,
        TEST_JWT_SECRET.to_string(),
        harness.hub.clone(),
        restarted_s3_storage,
        harness.public_base.clone(),
        false,
        OAuthConfig::default(),
        rx2,
    )
    .with_files_dir(harness.files_dir.path().to_path_buf())
    .with_runtime(
        harness.runtime.clone(),
        ConfigCrypto::new(TEST_MASTER_KEY),
        "development".to_string(),
    );
    let node2_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let node2_addr = node2_listener.local_addr().unwrap();
    let node2_router = api::router(node2_state);
    let node2_task = tokio::spawn(async move {
        let _ = axum::serve(
            node2_listener,
            node2_router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    let legacy_dl = http
        .get(format!("http://{node2_addr}/v1/files/{legacy_id}"))
        .bearer_auth(&user.token)
        .send()
        .await
        .unwrap();
    assert_eq!(legacy_dl.status(), StatusCode::OK);
    assert_eq!(legacy_dl.bytes().await.unwrap().as_ref(), legacy_bytes);

    // --- High-Risk #1b: Missing S3 bucket target MUST return retryable 503 (NEVER write into wrong bucket!) ---
    let unmounted_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&user.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "cross-node.bin",
            "mime": "application/octet-stream",
            "size": 14,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // Simulate another node having presigned this file on an S3 bucket not yet known/mounted on this node
    sqlx::query(
        "UPDATE files
         SET storage_backend = 's3',
             storage_endpoint = 'http://127.0.0.1:19997',
             storage_bucket = 'unmounted-future-bucket'
         WHERE id = $1",
    )
    .bind(unmounted_presign.file_id)
    .execute(&harness.db.pool)
    .await
    .unwrap();

    let wrong_bucket_put = http
        .put(format!(
            "{}/v1/files/{}/content",
            harness.public_base, unmounted_presign.file_id
        ))
        .bearer_auth(&user.token)
        .body(b"must-not-write".to_vec())
        .send()
        .await
        .unwrap();
    assert_eq!(
        wrong_bucket_put.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "missing S3 bucket target must fail with retryable 503 instead of falling back to local/wrong bucket"
    );
    assert!(wrong_bucket_put.headers().contains_key("retry-after"));
    let err_503: Value = wrong_bucket_put.json().await.unwrap();
    assert_eq!(err_503["code"], "storage_target_unavailable");

    // Lease MUST be released (`upload_lease IS NULL`, `uploaded_at IS NULL`) so retry succeeds once mounted!
    let (uploaded_done, lease_held): (bool, bool) = sqlx::query_as(
        "SELECT uploaded_at IS NOT NULL, upload_lease IS NOT NULL FROM files WHERE id = $1",
    )
    .bind(unmounted_presign.file_id)
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert!(!uploaded_done);
    assert!(!lease_held);
    node2_task.abort();

    // --- High-Risk #2: Streaming 105 MiB upload + download against disk-backed streaming mock S3 ---
    let s3_disk_dir = tempfile::tempdir().unwrap();
    #[derive(Clone)]
    struct DiskMockS3 {
        dir: std::path::PathBuf,
        delete_delay: Arc<std::sync::atomic::AtomicU64>,
    }
    let mock_s3_state = DiskMockS3 {
        dir: s3_disk_dir.path().to_path_buf(),
        delete_delay: Arc::new(std::sync::atomic::AtomicU64::new(0)),
    };
    let s3_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s3_addr = s3_listener.local_addr().unwrap();
    let s3_state_for_app = mock_s3_state.clone();
    let s3_app = Router::new()
        .route(
            "/{bucket}/{key}",
            axum::routing::put(
                |State(st): State<DiskMockS3>,
                 headers: HeaderMap,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>,
                 body: axum::body::Body| async move {
                    use sha2::Digest as _;
                    use tokio::io::AsyncWriteExt as _;
                    let expected_sha = headers
                        .get("x-amz-content-sha256")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    let bucket_dir = st.dir.join(&bucket);
                    tokio::fs::create_dir_all(&bucket_dir).await.unwrap();
                    let dst_path = bucket_dir.join(&key);
                    let mut f = tokio::fs::File::create(&dst_path).await.unwrap();
                    let mut hasher = sha2::Sha256::new();
                    let mut stream = body.into_data_stream();
                    while let Some(chunk) = stream.next().await {
                        let bytes = chunk.unwrap();
                        hasher.update(&bytes);
                        f.write_all(&bytes).await.unwrap();
                    }
                    f.flush().await.unwrap();
                    let actual_sha = format!("{:x}", hasher.finalize());
                    if !expected_sha.is_empty() && expected_sha != actual_sha {
                        return StatusCode::BAD_REQUEST;
                    }
                    StatusCode::OK
                },
            )
            .layer(axum::extract::DefaultBodyLimit::disable())
            .get(
                |State(st): State<DiskMockS3>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>| async move {
                    let p = st.dir.join(&bucket).join(&key);
                    let Ok(file) = tokio::fs::File::open(p).await else {
                        return axum::response::IntoResponse::into_response(StatusCode::NOT_FOUND);
                    };
                    let stream = futures_util::stream::try_unfold(file, |mut f| async move {
                        let mut buf = vec![0u8; 64 * 1024];
                        let n = tokio::io::AsyncReadExt::read(&mut f, &mut buf).await?;
                        if n == 0 {
                            Ok::<_, std::io::Error>(None)
                        } else {
                            buf.truncate(n);
                            Ok(Some((axum::body::Bytes::from(buf), f)))
                        }
                    });
                    axum::response::Response::new(axum::body::Body::from_stream(stream))
                },
            )
            .delete(
                |State(st): State<DiskMockS3>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>| async move {
                    let delay_ms = st
                        .delete_delay
                        .load(std::sync::atomic::Ordering::Relaxed);
                    if delay_ms > 0 {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    }
                    let _ = tokio::fs::remove_file(st.dir.join(&bucket).join(&key)).await;
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(s3_state_for_app);
    let _s3_task = tokio::spawn(async move {
        let _ = axum::serve(s3_listener, s3_app).await;
    });

    // Switch live storage to `stream-s3-bucket` with `max_file_size_mb = 120` & enterprise quota
    let cfg_s: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut st_pub = cfg_s["domains"]["storage"]["config_public"].clone();
    st_pub["backend"] = json!("s3");
    st_pub["endpoint"] = json!(format!("http://{s3_addr}"));
    st_pub["bucket"] = json!("stream-s3-bucket");
    st_pub["region"] = json!("us-east-1");
    st_pub["access_key_id"] = json!("AKIA_STREAM");
    st_pub["max_file_size_mb"] = json!(120);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": cfg_s["domains"]["storage"]["version"],
                    "config_public": st_pub,
                    "secrets": { "s3_secret_access_key": "stream_s3_secret_key_2026" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        owner
            .put_json(
                &format!("/ops/v1/workspaces/{ws_id}/quota"),
                json!({
                    "plan_tier": "enterprise",
                    "storage_quota_gb": 5,
                    "max_upload_mb": 120,
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let total_105mb: usize = 105 * 1024 * 1024;
    let chunk_size: usize = 1024 * 1024; // 105 x 1 MiB streamed chunks (never allocating 105 MiB in test client either!)
    let s3_big_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&user.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "s3-stream-105mb.bin",
            "mime": "application/octet-stream",
            "size": total_105mb,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let upload_stream = futures_util::stream::iter((0..105usize).map(move |i| {
        Ok::<_, std::io::Error>(axum::body::Bytes::from(vec![(i % 251) as u8; chunk_size]))
    }));
    let s3_big_put = http
        .put(format!(
            "{}/v1/files/{}/content",
            harness.public_base, s3_big_presign.file_id
        ))
        .bearer_auth(&user.token)
        .header("content-length", total_105mb)
        .body(reqwest::Body::wrap_stream(upload_stream))
        .send()
        .await
        .unwrap();
    assert_eq!(s3_big_put.status(), StatusCode::OK);

    // Temp spool file MUST be removed from `files_dir` after streaming to S3!
    let mut leftover_tmps = 0;
    for entry in std::fs::read_dir(harness.files_dir.path()).unwrap() {
        let p = entry.unwrap().path();
        if p.extension().and_then(|s| s.to_str()) == Some("tmp") {
            leftover_tmps += 1;
        }
    }
    assert_eq!(
        leftover_tmps, 0,
        "temporary upload spool files must be cleaned up"
    );

    // Stream-download the 105 MiB S3 file and verify exact byte count!
    let mut dl_resp = http
        .get(format!(
            "{}/v1/files/{}",
            harness.public_base, s3_big_presign.file_id
        ))
        .bearer_auth(&user.token)
        .send()
        .await
        .unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    let mut dl_total = 0usize;
    while let Some(chunk) = dl_resp.chunk().await.unwrap() {
        dl_total += chunk.len();
    }
    assert_eq!(dl_total, total_105mb);

    // --- Medium-Risk #3: Slow chunked upload heartbeats lease and survives concurrent GC ---
    let slow_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&user.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "slow-long-transfer.bin",
            "mime": "application/octet-stream",
            "size": 8 * 1024,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let (chunk_tx, chunk_rx) =
        tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(8);
    let slow_body_stream = futures_util::stream::unfold(chunk_rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let put_url = format!(
        "{}/v1/files/{}/content",
        harness.public_base, slow_presign.file_id
    );
    let tok_clone = user.token.clone();
    let http_clone = http.clone();
    let slow_upload_task = tokio::spawn(async move {
        http_clone
            .put(put_url)
            .bearer_auth(tok_clone)
            .body(reqwest::Body::wrap_stream(slow_body_stream))
            .send()
            .await
            .unwrap()
    });

    // Send first 2 chunks so `claim_upload` holds the lease and `upload_file` enters streaming loop
    chunk_tx
        .send(Ok(axum::body::Bytes::from(vec![0xAA; 1024])))
        .await
        .unwrap();
    chunk_tx
        .send(Ok(axum::body::Bytes::from(vec![0xAA; 1024])))
        .await
        .unwrap();

    // Wait until `upload_lease` is claimed in DB
    let claim_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let claimed: bool =
            sqlx::query_scalar("SELECT upload_lease IS NOT NULL FROM files WHERE id = $1")
                .bind(slow_presign.file_id)
                .fetch_one(&harness.db.pool)
                .await
                .unwrap();
        if claimed {
            break;
        }
        assert!(tokio::time::Instant::now() < claim_deadline);
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Rewind `upload_started_at` by 6 minutes to simulate a >5-minute transfer, then send a chunk
    // and let the 40ms heartbeat refresh `upload_started_at = now()`!
    sqlx::query("UPDATE files SET upload_started_at = now() - interval '6 minutes' WHERE id = $1")
        .bind(slow_presign.file_id)
        .execute(&harness.db.pool)
        .await
        .unwrap();
    chunk_tx
        .send(Ok(axum::body::Bytes::from(vec![0xAA; 1024])))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(110)).await;

    // Trigger manual GC mid-transfer -> active upload MUST NOT be reclaimed!
    let mid_gc: Value = owner
        .post_json("/ops/v1/storage/gc", json!({}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        mid_gc["reclaimed"], 0,
        "active upload with renewed lease heartbeat must NOT be reclaimed by GC"
    );

    // Send remaining 5 chunks and close stream -> upload finishes with 200 OK!
    for _ in 0..5 {
        chunk_tx
            .send(Ok(axum::body::Bytes::from(vec![0xAA; 1024])))
            .await
            .unwrap();
    }
    drop(chunk_tx);
    let slow_resp = slow_upload_task.await.unwrap();
    assert_eq!(
        slow_resp.status(),
        StatusCode::OK,
        "long active upload must finish cleanly after surviving mid-transfer GC"
    );

    // --- Medium-Risk #2: Durable two-phase GC commits initiation audit BEFORE S3 delete & never blocks 1-conn pool ---
    let stale_p: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&user.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "abandoned-s3.bin",
            "mime": "application/octet-stream",
            "size": 12,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let stale_obj_key = format!("{}-abandoned", stale_p.file_id);
    std::fs::write(
        s3_disk_dir
            .path()
            .join("stream-s3-bucket")
            .join(&stale_obj_key),
        b"stale-bytes!",
    )
    .unwrap();
    sqlx::query(
        "UPDATE files
         SET object_key = $2,
             upload_lease = $3,
             upload_started_at = now() - interval '10 minutes'
         WHERE id = $1",
    )
    .bind(stale_p.file_id)
    .bind(&stale_obj_key)
    .bind(Uuid::new_v4())
    .execute(&harness.db.pool)
    .await
    .unwrap();

    // Build an admin server backed by a `max_connections = 1` PgPool and inject a 300ms delay into S3 DELETE!
    mock_s3_state
        .delete_delay
        .store(300, std::sync::atomic::Ordering::Relaxed);
    let schema_for_1conn = harness.db.schema.clone();
    let one_conn_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .after_connect(move |conn, _meta| {
            let s = schema_for_1conn.clone();
            Box::pin(async move {
                use sqlx::Executor as _;
                conn.execute(sqlx::AssertSqlSafe(format!(
                    "SET search_path TO \"{s}\", public;"
                )))
                .await?;
                Ok(())
            })
        })
        .connect(&test_database_url())
        .await
        .unwrap();

    let mut one_conn_state = harness.state.clone();
    one_conn_state.db = one_conn_pool.clone();
    let admin_1conn_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let admin_1conn_addr = admin_1conn_listener.local_addr().unwrap();
    let admin_1conn_router = ops_web::router(one_conn_state);
    let admin_1conn_task = tokio::spawn(async move {
        let _ = axum::serve(
            admin_1conn_listener,
            admin_1conn_router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    let gc_cookie = owner.cookie.clone();
    let gc_csrf = owner.csrf.clone();
    let gc_http = http.clone();
    let gc_in_flight = tokio::spawn(async move {
        gc_http
            .post(format!("http://{admin_1conn_addr}/ops/v1/storage/gc"))
            .header("Cookie", gc_cookie)
            .header("X-CSRF-Token", gc_csrf)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
    });

    // 90ms into the 300ms S3 DELETE:
    // 1) `one_conn_pool` MUST NOT be blocked by S3 network I/O!
    // 2) Both `storage_gc_jobs` AND the durable initiation `operator_audit_logs` MUST ALREADY be committed!
    tokio::time::sleep(Duration::from_millis(90)).await;
    let (running_jobs_during_delete, audits_during_delete): (i64, i64) = tokio::time::timeout(
        Duration::from_millis(160),
        sqlx::query_as(
            "SELECT
                (SELECT count(*) FROM storage_gc_jobs WHERE status = 'running'),
                (SELECT count(*) FROM operator_audit_logs WHERE action = 'storage.stale_leases.gc' AND target_type = 'storage_gc_job')",
        )
        .fetch_one(&one_conn_pool),
    )
    .await
    .expect("single-connection pool must not be held open during S3 DELETE network calls")
    .unwrap();
    assert_eq!(
        running_jobs_during_delete, 1,
        "durable running storage_gc_jobs record must be committed BEFORE S3 DELETE finishes"
    );
    assert!(
        audits_during_delete >= 1,
        "durable operator audit record must be committed BEFORE S3 DELETE finishes"
    );

    let gc_done_resp = gc_in_flight.await.unwrap();
    assert_eq!(gc_done_resp.status(), StatusCode::OK);
    let gc_done_json: Value = gc_done_resp.json().await.unwrap();
    assert_eq!(gc_done_json["reclaimed"], 1);
    let job_status: String =
        sqlx::query_scalar("SELECT status FROM storage_gc_jobs ORDER BY created_at DESC LIMIT 1")
            .fetch_one(&one_conn_pool)
            .await
            .unwrap();
    assert_eq!(job_status, "completed");
    admin_1conn_task.abort();
}

#[tokio::test]
async fn jwt_secret_endpoint_lockdown_listener_transient_error_retry_max_leeway_revocation_oauth_provider_truth_and_global_ip_ban()
 {
    // Covers Round-3 Audit:
    // - High-Risk #3: Generic `PUT /ops/v1/config/auth` forbids `active_jwt_secret` / `previous_jwt_secret` overrides before DB commit so invalid secrets can never poison `platform_settings` or cold start.
    // - Medium-Risk #1: `spawn_config_listener` automatically retries with exponential backoff after a transient DB read error on `NOTIFY` (converging without any subsequent `NOTIFY`).
    // - Medium-Risk #4: `revoke_token` retains revocations across `MAX_JWT_LEEWAY_SECONDS` (300s), so loosening `jwt_leeway_secs` after logout never resurrects logged-out tokens.
    // - Medium-Risk #5: `GET /v1/auth/providers` and `oauth` config validation are strictly driven by implemented `OAuthConfig` providers (never advertising unimplemented `apple` / `oidc`).
    // - Medium-Risk #6: Global IP blacklist middleware blocks ALL logged-in business routes (`403 Forbidden`), `block-ip` rejects UUIDs, and 429 abuse entries expose `blockable_ip: null` for non-IP subjects.
    let harness =
        DualPortHarness::boot_with_options("development", true, OAuthConfig::default()).await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner_proxied(
        &harness.admin_base,
        "sec-arch@oarchat.com",
        "OwnerStrongPass#2026",
        "127.0.0.2",
    )
    .await;

    // --- High-Risk #3: Generic `PUT /ops/v1/config/auth` rejects JWT secret mutations before commit ---
    let cfg0: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let auth_v0 = cfg0["domains"]["auth"]["version"].as_i64().unwrap();
    let auth_pub0 = cfg0["domains"]["auth"]["config_public"].clone();

    for attempted_secret in ["too-short-jwt", "long-enough-36-char-jwt-via-generic-put!!"] {
        let bad_put = owner
            .put_json(
                "/ops/v1/config/auth",
                json!({
                    "expected_version": auth_v0,
                    "config_public": auth_pub0,
                    "secrets": { "active_jwt_secret": attempted_secret },
                }),
            )
            .await;
        assert_eq!(bad_put.status(), StatusCode::BAD_REQUEST);
        let bad_json: Value = bad_put.json().await.unwrap();
        assert_eq!(bad_json["code"], "jwt_secret_use_rotate_endpoint");
    }

    // DB version MUST still be `auth_v0`, and cold-start `load_runtime_from_db` MUST succeed!
    let db_auth_ver: i64 =
        sqlx::query_scalar("SELECT version FROM platform_settings WHERE domain = 'auth'")
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert_eq!(db_auth_ver, auth_v0);
    assert!(
        load_runtime_from_db(
            &harness.db.pool,
            &ConfigCrypto::new(TEST_MASTER_KEY),
            "development",
            TEST_JWT_SECRET,
        )
        .await
        .is_ok()
    );

    // --- Medium-Risk #1: Listener retries automatically after transient DB read error without a second NOTIFY ---
    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let stale_initial =
        load_runtime_from_db(&harness.db.pool, &crypto, "development", TEST_JWT_SECRET)
            .await
            .unwrap();

    // Rotate & retire JWT first so the DB has a new rotated key, then inject transient
    // unreadable bytes BEFORE spawning the follower listener so BOTH its subscribe
    // reload AND a single NOTIFY hit transient read errors; once valid bytes are
    // restored WITHOUT any new `pg_notify`, the listener's exponential-backoff retry
    // MUST converge automatically!
    assert_eq!(
        owner
            .post_json(
                "/ops/v1/config/auth/rotate-jwt",
                json!({ "grace_hours": 1 })
            )
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        owner
            .post_json("/ops/v1/config/auth/retire-prev-jwt", json!({}))
            .await
            .status(),
        StatusCode::OK
    );
    let valid_rotated_enc: Vec<u8> =
        sqlx::query_scalar("SELECT secrets_enc FROM platform_settings WHERE domain = 'auth'")
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    let expected_rotated_secret = harness.runtime.load().active_jwt_secret.clone();

    sqlx::query("UPDATE platform_settings SET secrets_enc = $1 WHERE domain = 'auth'")
        .bind(&b"\x00\x01\x02\x03"[..])
        .execute(&harness.db.pool)
        .await
        .unwrap();

    let (lsn_stop_tx, lsn_stop_rx) = watch::channel(false);
    let follower = Arc::new(ArcSwap::from_pointee(stale_initial));
    let lsn_handle = spawn_config_listener(
        test_database_url(),
        harness.db.pool.clone(),
        crypto.clone(),
        "development".to_string(),
        TEST_JWT_SECRET.to_string(),
        follower.clone(),
        Arc::new(tokio::sync::Mutex::new(())),
        lsn_stop_rx,
    );
    tokio::time::sleep(Duration::from_millis(80)).await;
    sqlx::query("SELECT pg_notify('oarchat_cfg_reload', 'auth')")
        .execute(&harness.db.pool)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(
        follower.load().active_jwt_secret,
        TEST_JWT_SECRET,
        "listener kept old snapshot while DB read failed"
    );

    // Restore valid row WITHOUT sending `pg_notify` -> listener's backoff retry must converge automatically!
    sqlx::query("UPDATE platform_settings SET secrets_enc = $1 WHERE domain = 'auth'")
        .bind(&valid_rotated_enc)
        .execute(&harness.db.pool)
        .await
        .unwrap();

    let retry_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while follower.load().active_jwt_secret != expected_rotated_secret {
        assert!(
            tokio::time::Instant::now() < retry_deadline,
            "PgListener did not retry and converge after transient DB read failure"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    let _ = lsn_stop_tx.send(true);
    lsn_handle.abort();

    // --- Medium-Risk #4: Revoked token stays rejected across full `MAX_JWT_LEEWAY_SECONDS` (300s) ---
    let grace_user = register_customer(
        &http,
        &harness.public_base,
        "leeway@oarchat.io",
        "LeewayStrongPass#26",
        "LeewayUser",
    )
    .await;

    // Mint a token whose `exp` was 90 seconds ago (past the old fixed 60s leeway, within 240s leeway!)
    let active_secret = harness.runtime.load().active_jwt_secret.clone();
    let now_ts = chrono::Utc::now().timestamp();
    #[derive(serde::Serialize)]
    struct TestClaims {
        sub: String,
        iat: i64,
        exp: i64,
        tv: i32,
    }
    let expired_90s_ago_tok = jsonwebtoken::encode(
        &jsonwebtoken::Header::default(),
        &TestClaims {
            sub: grace_user.user.id.to_string(),
            iat: now_ts - 400,
            exp: now_ts - 90,
            tv: 0,
        },
        &jsonwebtoken::EncodingKey::from_secret(active_secret.as_bytes()),
    )
    .unwrap();

    // Set `jwt_leeway_secs = 120` first so `expired_90s_ago_tok` is valid, then log it out!
    let cfg_l: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut auth_l = cfg_l["domains"]["auth"]["config_public"].clone();
    auth_l["jwt_leeway_secs"] = json!(120);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/auth",
                json!({
                    "expected_version": cfg_l["domains"]["auth"]["version"],
                    "config_public": auth_l,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.get(format!("{}/v1/me", harness.public_base))
            .bearer_auth(&expired_90s_ago_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!("{}/v1/auth/logout", harness.public_base))
            .bearer_auth(&expired_90s_ago_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Increase `jwt_leeway_secs` to 240 -> because `session_revocations.expires_at` covers `exp + 301s`
    // (`now - 90 + 301 = now + 211s > now`, whereas old `exp + 61s = now - 29s` was already deleted!),
    // the logged-out token MUST STILL be rejected with 401 Unauthorized!
    let cfg_l2: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    auth_l["jwt_leeway_secs"] = json!(240);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/auth",
                json!({
                    "expected_version": cfg_l2["domains"]["auth"]["version"],
                    "config_public": auth_l,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.get(format!("{}/v1/me", harness.public_base))
            .bearer_auth(&expired_90s_ago_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED,
        "logged-out token within dynamic leeway must remain revoked across MAX_JWT_LEEWAY_SECONDS"
    );

    // --- Medium-Risk #5: Unimplemented Apple / OIDC providers cannot be enabled or advertised ---
    let cfg_o: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut oauth_pub = cfg_o["domains"]["oauth"]["config_public"].clone();
    oauth_pub["apple_enabled"] = json!(true);
    let apple_put = owner
        .put_json(
            "/ops/v1/config/oauth",
            json!({
                "expected_version": cfg_o["domains"]["oauth"]["version"],
                "config_public": oauth_pub,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(apple_put.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        apple_put.json::<Value>().await.unwrap()["code"],
        "oauth_provider_unsupported"
    );

    // Even if legacy DB JSON had `apple_enabled: true, oidc_enabled: true`, `/v1/auth/providers`
    // strictly reflects `OAuthConfig::enabled_providers()` (never advertising `"apple"` or `"oidc"`).
    sqlx::query(
        "UPDATE platform_settings
         SET config_public = jsonb_set(jsonb_set(config_public, '{apple_enabled}', 'true'), '{oidc_enabled}', 'true'),
             version = version + 1
         WHERE domain = 'oauth'",
    )
    .execute(&harness.db.pool)
    .await
    .unwrap();
    harness.state.reload_runtime_from_db().await.unwrap();
    let prov_resp: Value = http
        .get(format!("{}/v1/auth/providers", harness.public_base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let prov_list = prov_resp["providers"].as_array().unwrap();
    assert!(
        !prov_list.iter().any(|v| v == "apple" || v == "oidc"),
        "unimplemented apple/oidc providers must never be advertised: {prov_resp}"
    );

    // --- Medium-Risk #6: Global IP ban blocks logged-in business requests + UUIDs rejected by `block-ip` ---
    harness
        .state
        .memory
        .abuse_tracker
        .record_429("message_user", &grace_user.user.id.to_string());
    harness
        .state
        .memory
        .abuse_tracker
        .record_429("login", "198.51.100.77");

    let sec_view: Value = owner.get("/ops/v1/security").await.json().await.unwrap();
    let hits = sec_view["abuse_hits"].as_array().unwrap();
    let uuid_hit = hits
        .iter()
        .find(|h| h["subject"] == grace_user.user.id.to_string())
        .expect("uuid hit recorded");
    assert!(
        uuid_hit["blockable_ip"].is_null(),
        "user UUID 429 hit must have blockable_ip = null so UI does not show IP ban button"
    );
    let ip_hit = hits
        .iter()
        .find(|h| h["subject"] == "198.51.100.77")
        .expect("ip hit recorded");
    assert_eq!(ip_hit["blockable_ip"], "198.51.100.77");

    // Attempting to pass a user UUID to `/ops/v1/security/block-ip` MUST be rejected with 400!
    let uuid_block = owner
        .post_json(
            "/ops/v1/security/block-ip",
            json!({ "ip": grace_user.user.id.to_string(), "reason": "accidental uuid" }),
        )
        .await;
    assert_eq!(uuid_block.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        uuid_block.json::<Value>().await.unwrap()["code"],
        "invalid_ip"
    );

    // Before IP ban: logged-in `GET /v1/me` from `198.51.100.77` returns 200 OK
    assert_eq!(
        http.get(format!("{}/v1/me", harness.public_base))
            .bearer_auth(&grace_user.token)
            .header("X-Forwarded-For", "198.51.100.77")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Block `198.51.100.77` -> ALL logged-in business requests from `198.51.100.77` immediately return 403 Forbidden!
    assert_eq!(
        owner
            .post_json(
                "/ops/v1/security/block-ip",
                json!({ "ip": "198.51.100.77", "reason": "abusive flood" }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    for business_path in ["/v1/me", "/v1/workspaces", "/v1/drafts"] {
        let banned_res = http
            .get(format!("{}{business_path}", harness.public_base))
            .bearer_auth(&grace_user.token)
            .header("X-Forwarded-For", "198.51.100.77")
            .send()
            .await
            .unwrap();
        assert_eq!(
            banned_res.status(),
            StatusCode::FORBIDDEN,
            "global IP ban must block logged-in business endpoint {business_path}"
        );
    }
    // Same user from an unbanned IP (`198.51.100.88`) and `/healthz` probe remain 200 OK!
    assert_eq!(
        http.get(format!("{}/v1/me", harness.public_base))
            .bearer_auth(&grace_user.token)
            .header("X-Forwarded-For", "198.51.100.88")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.get(format!("{}/healthz", harness.public_base))
            .header("X-Forwarded-For", "198.51.100.77")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn s3_spool_disk_cap_startup_spool_cleanup_s3_write_phase_lease_renewal_and_location_aware_reconcile()
 {
    // Covers Round-4 Audit:
    // - High-Risk #1: Node-wide `SpoolBudget` caps total concurrent local spool disk usage (`503 upload_spool_full` + lease release), and `cleanup_stale_spool_files` reclaims orphaned `.tmp` spool files even on S3-configured nodes without waiting 1 hour.
    // - Medium-Risk #1: Upload lease renewal covers the S3 upstream `put_file_with_progress` phase (after client body read has already completed) so slow S3 transfers >5 minutes are never reclaimed by GC.
    // - Medium-Risk #4: `reconcile_uploaded_files_for_state` resolves each file's pinned/archived storage location first, keeping `needs_upload_reconcile = true` when the target bucket is unmounted instead of querying the wrong backend and clearing the marker.
    let harness = DualPortHarness::boot_with_lease_hb(Duration::from_millis(35)).await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "spool-sre@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    let user = register_customer(
        &http,
        &harness.public_base,
        "spool-user@oarchat.io",
        "SpoolUserPass#2026",
        "SpoolUser",
    )
    .await;
    let ws_id = user.workspaces[0].id;

    // Spin up a disk-backed mock S3 server with controllable per-chunk PUT delay & PUT entry notification
    let s3_dir = tempfile::tempdir().unwrap();
    #[derive(Clone)]
    struct SlowPutMockS3 {
        dir: std::path::PathBuf,
        put_chunk_delay_ms: Arc<std::sync::atomic::AtomicU64>,
        put_started_notify: Arc<tokio::sync::Notify>,
    }
    let s3_mock = SlowPutMockS3 {
        dir: s3_dir.path().to_path_buf(),
        put_chunk_delay_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        put_started_notify: Arc::new(tokio::sync::Notify::new()),
    };
    let s3_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s3_addr = s3_listener.local_addr().unwrap();
    let s3_app_state = s3_mock.clone();
    let s3_app = Router::new()
        .route(
            "/{bucket}/{key}",
            axum::routing::put(
                |State(st): State<SlowPutMockS3>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>,
                 body: axum::body::Body| async move {
                    use tokio::io::AsyncWriteExt as _;
                    let bdir = st.dir.join(&bucket);
                    tokio::fs::create_dir_all(&bdir).await.unwrap();
                    let mut f = tokio::fs::File::create(bdir.join(&key)).await.unwrap();
                    let mut stream = body.into_data_stream();
                    let mut first = true;
                    while let Some(chunk_res) = stream.next().await {
                        let chunk = chunk_res.unwrap();
                        if first {
                            first = false;
                            st.put_started_notify.notify_waiters();
                        }
                        let delay = st
                            .put_chunk_delay_ms
                            .load(std::sync::atomic::Ordering::Relaxed);
                        if delay > 0 {
                            tokio::time::sleep(Duration::from_millis(delay)).await;
                        }
                        f.write_all(&chunk).await.unwrap();
                    }
                    f.flush().await.unwrap();
                    StatusCode::OK
                },
            )
            .layer(axum::extract::DefaultBodyLimit::disable())
            .head(
                |State(st): State<SlowPutMockS3>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>| async move {
                    if st.dir.join(&bucket).join(&key).is_file() {
                        StatusCode::OK
                    } else {
                        StatusCode::NOT_FOUND
                    }
                },
            )
            .get(
                |State(st): State<SlowPutMockS3>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>| async move {
                    match tokio::fs::read(st.dir.join(&bucket).join(&key)).await {
                        Ok(bytes) => (StatusCode::OK, bytes),
                        Err(_) => (StatusCode::NOT_FOUND, Vec::new()),
                    }
                },
            )
            .delete(
                |State(st): State<SlowPutMockS3>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>| async move {
                    let _ = tokio::fs::remove_file(st.dir.join(&bucket).join(&key)).await;
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(s3_app_state);
    let _s3_task = tokio::spawn(async move {
        let _ = axum::serve(s3_listener, s3_app).await;
    });

    // Archive `archived-history-bucket` first (v2), then switch active storage to `live-s3-bucket` (v3)
    let cfg0: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut st_cfg = cfg0["domains"]["storage"]["config_public"].clone();
    st_cfg["backend"] = json!("s3");
    st_cfg["endpoint"] = json!(format!("http://{s3_addr}"));
    st_cfg["bucket"] = json!("archived-history-bucket");
    st_cfg["region"] = json!("us-east-1");
    st_cfg["access_key_id"] = json!("AKIA_ARCHIVE");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": cfg0["domains"]["storage"]["version"],
                    "config_public": st_cfg,
                    "secrets": { "s3_secret_access_key": "archive_bucket_secret_key_123" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    st_cfg["bucket"] = json!("live-s3-bucket");
    st_cfg["access_key_id"] = json!("AKIA_LIVE_S3");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": 2,
                    "config_public": st_cfg,
                    "secrets": { "s3_secret_access_key": "live_s3_bucket_secret_key_456" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // --- High-Risk #1a: Node-wide SpoolBudget enforces total concurrent spool byte limit ---
    harness.state.spool_budget.set_max_bytes(512 * 1024); // 512 KiB node-wide cap

    let presign_1: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&user.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "hold-384k.bin",
            "mime": "application/octet-stream",
            "size": 384 * 1024,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let presign_2: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&user.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "overflow-256k.bin",
            "mime": "application/octet-stream",
            "size": 256 * 1024,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let (hold_tx, hold_rx) =
        tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::io::Error>>(4);
    let hold_stream = futures_util::stream::unfold(hold_rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    let put1_url = format!(
        "{}/v1/files/{}/content",
        harness.public_base, presign_1.file_id
    );
    let tok1 = user.token.clone();
    let http1 = http.clone();
    let put1_task = tokio::spawn(async move {
        http1
            .put(put1_url)
            .bearer_auth(tok1)
            .body(reqwest::Body::wrap_stream(hold_stream))
            .send()
            .await
            .unwrap()
    });
    hold_tx
        .send(Ok(axum::body::Bytes::from(vec![0x11; 192 * 1024])))
        .await
        .unwrap();

    // Wait until upload #1 reserves 384 KiB of the 512 KiB SpoolBudget
    let budget_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while harness.state.spool_budget.used_bytes() < 384 * 1024 {
        assert!(tokio::time::Instant::now() < budget_deadline);
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Concurrent 256 KiB upload #2 (384 + 256 = 640 > 512 KiB) MUST fail with retryable 503 & release lease!
    let overflow_put = http
        .put(format!(
            "{}/v1/files/{}/content",
            harness.public_base, presign_2.file_id
        ))
        .bearer_auth(&user.token)
        .body(vec![0x22; 256 * 1024])
        .send()
        .await
        .unwrap();
    assert_eq!(overflow_put.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(overflow_put.headers().contains_key("retry-after"));
    assert_eq!(
        overflow_put.json::<Value>().await.unwrap()["code"],
        "upload_spool_full"
    );
    let p2_lease_held: bool =
        sqlx::query_scalar("SELECT upload_lease IS NOT NULL FROM files WHERE id = $1")
            .bind(presign_2.file_id)
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert!(
        !p2_lease_held,
        "upload_spool_full must release DB lease so client retry succeeds"
    );

    // Finish upload #1 -> SpoolBudget drops back to 0 -> retrying upload #2 now succeeds with 200 OK!
    hold_tx
        .send(Ok(axum::body::Bytes::from(vec![0x11; 192 * 1024])))
        .await
        .unwrap();
    drop(hold_tx);
    assert_eq!(put1_task.await.unwrap().status(), StatusCode::OK);
    assert_eq!(harness.state.spool_budget.used_bytes(), 0);

    let retry_put2 = http
        .put(format!(
            "{}/v1/files/{}/content",
            harness.public_base, presign_2.file_id
        ))
        .bearer_auth(&user.token)
        .body(vec![0x22; 256 * 1024])
        .send()
        .await
        .unwrap();
    assert_eq!(retry_put2.status(), StatusCode::OK);

    // --- High-Risk #1b: Crashed `upload-spool-*.tmp` cleanup works on S3 nodes immediately ---
    let crashed_spool_1 = harness.files_dir.path().join(format!(
        "upload-spool-{}-{}.tmp",
        presign_1.file_id,
        Uuid::new_v4()
    ));
    let crashed_spool_2 = harness
        .files_dir
        .path()
        .join("upload-spool-malformed-crash.tmp");
    std::fs::write(&crashed_spool_1, b"leftover-s3-spool-bytes").unwrap();
    std::fs::write(&crashed_spool_2, b"corrupt-spool").unwrap();
    let cleaned = oarchat_server::files::cleanup_stale_spool_files(
        &harness.db.pool,
        harness.files_dir.path(),
        Duration::from_secs(900),
    )
    .await
    .unwrap();
    assert_eq!(cleaned, 2);
    assert!(!crashed_spool_1.exists());
    assert!(!crashed_spool_2.exists());

    // --- Medium-Risk #1: Lease renewal continues throughout slow S3 upstream PUT phase ---
    harness.state.spool_budget.set_max_bytes(64 * 1024 * 1024);
    // 8 x 64 KiB = 512 KiB file; client sends all 512 KiB at once, while S3 PUT sleeps 45ms per 64 KiB chunk (~360ms in S3 PUT!)
    s3_mock
        .put_chunk_delay_ms
        .store(45, std::sync::atomic::Ordering::Relaxed);
    let slow_s3_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&user.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "slow-s3-upstream.bin",
            "mime": "application/octet-stream",
            "size": 512 * 1024,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let s3_put_entered = s3_mock.put_started_notify.notified();
    let slow_s3_url = format!(
        "{}/v1/files/{}/content",
        harness.public_base, slow_s3_presign.file_id
    );
    let slow_s3_tok = user.token.clone();
    let slow_s3_http = http.clone();
    let slow_s3_task = tokio::spawn(async move {
        slow_s3_http
            .put(slow_s3_url)
            .bearer_auth(slow_s3_tok)
            .body(vec![0x77; 512 * 1024])
            .send()
            .await
            .unwrap()
    });

    // Wait until client body reading is 100% done and `S3Storage::put_file_with_progress` has started streaming to S3!
    tokio::time::timeout(Duration::from_secs(3), s3_put_entered)
        .await
        .expect("S3 PUT phase started");

    // Simulate >5 minutes having elapsed since client body reading finished!
    // Because `on_s3_progress` updates `last_progress_ms` on every 64 KiB S3 write chunk,
    // the 35ms lease heartbeat MUST renew `upload_started_at = now()` during the S3 PUT!
    sqlx::query("UPDATE files SET upload_started_at = now() - interval '6 minutes' WHERE id = $1")
        .bind(slow_s3_presign.file_id)
        .execute(&harness.db.pool)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;

    let gc_during_s3_put: Value = owner
        .post_json("/ops/v1/storage/gc", json!({}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        gc_during_s3_put["reclaimed"], 0,
        "GC must NOT reclaim an upload that is actively streaming bytes to S3"
    );

    let slow_s3_done = slow_s3_task.await.unwrap();
    assert_eq!(
        slow_s3_done.status(),
        StatusCode::OK,
        "upload must succeed after surviving GC during slow S3 write phase"
    );
    s3_mock
        .put_chunk_delay_ms
        .store(0, std::sync::atomic::Ordering::Relaxed);

    // --- Medium-Risk #4: Location-aware `reconcile_uploaded_files_for_state` preserves marker until right bucket is checked ---
    let hist_id = Uuid::new_v4();
    let hist_key = format!("hist-{}", hist_id.simple());
    let hist_payload = b"archived-bucket-reconcilable-file";
    let hist_sha = oarchat_server::files::checksum_hex(hist_payload);

    // Write the historical object ONLY into `archived-history-bucket` (NOT `live-s3-bucket` and NOT `local`!)
    tokio::fs::create_dir_all(s3_dir.path().join("archived-history-bucket"))
        .await
        .unwrap();
    tokio::fs::write(
        s3_dir
            .path()
            .join("archived-history-bucket")
            .join(&hist_key),
        hist_payload,
    )
    .await
    .unwrap();

    // First point the row at an unmounted endpoint/bucket -> reconciliation MUST skip it WITHOUT clearing `needs_upload_reconcile`!
    sqlx::query(
        "INSERT INTO files
         (id, workspace_id, uploader_id, object_key, name, mime, size, checksum,
          uploaded_at, presign_expires_at, needs_upload_reconcile,
          storage_backend, storage_endpoint, storage_bucket)
         VALUES ($1, $2, $3, $4, 'archived.txt', 'text/plain', $5, $6,
                 NULL, now() + interval '15 minutes', true,
                 's3', 'http://127.0.0.1:19991', 'unmounted-old-bucket')",
    )
    .bind(hist_id)
    .bind(ws_id)
    .bind(user.user.id)
    .bind(&hist_key)
    .bind(hist_payload.len() as i64)
    .bind(&hist_sha)
    .execute(&harness.db.pool)
    .await
    .unwrap();

    let restored_unmounted =
        oarchat_server::files::reconcile_uploaded_files_for_state(&harness.state)
            .await
            .unwrap();
    assert_eq!(restored_unmounted, 0);
    let marker_preserved: bool =
        sqlx::query_scalar("SELECT needs_upload_reconcile FROM files WHERE id = $1")
            .bind(hist_id)
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert!(
        marker_preserved,
        "reconcile must NOT clear needs_upload_reconcile when file's target storage is unmounted"
    );

    // Now point the row at the archived `archived-history-bucket` -> reconciliation finds it in the archived bucket & restores `uploaded_at`!
    sqlx::query(
        "UPDATE files
         SET storage_endpoint = $2, storage_bucket = 'archived-history-bucket'
         WHERE id = $1",
    )
    .bind(hist_id)
    .bind(format!("http://{s3_addr}"))
    .execute(&harness.db.pool)
    .await
    .unwrap();

    let restored_archived =
        oarchat_server::files::reconcile_uploaded_files_for_state(&harness.state)
            .await
            .unwrap();
    assert_eq!(restored_archived, 1);

    let dl_restored = http
        .get(format!("{}/v1/files/{hist_id}", harness.public_base))
        .bearer_auth(&user.token)
        .send()
        .await
        .unwrap();
    assert_eq!(dl_restored.status(), StatusCode::OK);
    assert_eq!(dl_restored.bytes().await.unwrap().as_ref(), hist_payload);
}

#[tokio::test]
async fn gc_persistent_item_claims_parent_job_settlement_live_ws_ip_ban_disconnect_and_verified_email_workspace_gate()
 {
    // Covers Round-4 Audit:
    // - Medium-Risk #2: `storage_gc_job_items` persists `claim_token` + `claim_expires_at` so concurrent GC requests never double-process retry items, DB errors are propagated, and resuming an old `partial_failure` job settles the original owning `storage_gc_jobs` row to `completed`.
    // - Medium-Risk #3: Global IP ban disconnects ALREADY-ESTABLISHED WebSocket connections (both via realtime `ip.blacklist_updated` broadcast and periodic IP recheck / inbound frame guard).
    // - Medium-Risk #5: `require_verify_for_create_ws` prevents unverified password signups/logins from creating a workspace until email verification completes.
    let harness = DualPortHarness::boot_full(
        "development",
        true,
        OAuthConfig::default(),
        Duration::from_millis(100),
        Duration::from_secs(60),
    )
    .await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner_proxied(
        &harness.admin_base,
        "gc-ws-ops@oarchat.com",
        "OwnerStrongPass#2026",
        "127.0.0.2",
    )
    .await;

    // --- Medium-Risk #2: Persistent GC item claims + original parent job settlement on retry ---
    #[derive(Clone)]
    struct FlakyDeleteS3 {
        fail_deletes: Arc<std::sync::atomic::AtomicBool>,
        delete_delay_ms: Arc<std::sync::atomic::AtomicU64>,
        delete_hits: Arc<std::sync::atomic::AtomicUsize>,
    }
    let flaky_s3 = FlakyDeleteS3 {
        fail_deletes: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        delete_delay_ms: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        delete_hits: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };
    let s3_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s3_addr = s3_listener.local_addr().unwrap();
    let flaky_for_app = flaky_s3.clone();
    let s3_app = Router::new()
        .route(
            "/{bucket}/{key}",
            axum::routing::put(|| async { StatusCode::OK })
                .get(|| async { (StatusCode::OK, b"oarchat-storage-health-probe".to_vec()) })
                .delete(|State(st): State<FlakyDeleteS3>, axum::extract::Path((_b, key)): axum::extract::Path<(String, String)>| async move {
                    if !key.ends_with("-thumb") {
                        st.delete_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    }
                    let delay = st.delete_delay_ms.load(std::sync::atomic::Ordering::Relaxed);
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                    }
                    if st.fail_deletes.load(std::sync::atomic::Ordering::SeqCst) {
                        StatusCode::INTERNAL_SERVER_ERROR
                    } else {
                        StatusCode::NO_CONTENT
                    }
                }),
        )
        .with_state(flaky_for_app);
    let _s3_task = tokio::spawn(async move {
        let _ = axum::serve(s3_listener, s3_app).await;
    });

    let cfg0: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut st_pub = cfg0["domains"]["storage"]["config_public"].clone();
    st_pub["backend"] = json!("s3");
    st_pub["endpoint"] = json!(format!("http://{s3_addr}"));
    st_pub["bucket"] = json!("gc-settle-bucket");
    st_pub["region"] = json!("us-east-1");
    st_pub["access_key_id"] = json!("AKIA_GC");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": cfg0["domains"]["storage"]["version"],
                    "config_public": st_pub,
                    "secrets": { "s3_secret_access_key": "gc_settle_secret_key_789" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let u1 = register_customer(
        &http,
        &harness.public_base,
        "u1-gc@oarchat.io",
        "U1GcStrongPass#26",
        "U1Gc",
    )
    .await;
    let u1_ws = u1.workspaces[0].id;
    let stale_f: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&u1.token)
        .json(&json!({
            "workspace_id": u1_ws,
            "name": "retry-gc.bin",
            "mime": "application/octet-stream",
            "size": 32,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    sqlx::query(
        "UPDATE files
         SET object_key = $2,
             upload_lease = $3,
             upload_started_at = now() - interval '10 minutes'
         WHERE id = $1",
    )
    .bind(stale_f.file_id)
    .bind(format!("{}-flaky", stale_f.file_id))
    .bind(Uuid::new_v4())
    .execute(&harness.db.pool)
    .await
    .unwrap();

    // First GC run fails S3 DELETE -> `job_1` settles as `partial_failure` (reclaimed = 0, failed = 1)
    let gc1: Value = owner
        .post_json("/ops/v1/storage/gc", json!({}))
        .await
        .json()
        .await
        .unwrap();
    let job_1_id = Uuid::parse_str(gc1["job_id"].as_str().unwrap()).unwrap();
    assert_eq!(gc1["reclaimed"], 0);
    assert_eq!(gc1["failed"], 1);
    let (j1_status_before, j1_rec_before, j1_fail_before): (String, i32, i32) = sqlx::query_as(
        "SELECT status, reclaimed_count, failed_count FROM storage_gc_jobs WHERE id = $1",
    )
    .bind(job_1_id)
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert_eq!(j1_status_before, "partial_failure");
    assert_eq!(j1_rec_before, 0);
    assert_eq!(j1_fail_before, 1);

    // Fix S3 DELETE (with a 200ms network delay), reset hit counter, and launch TWO concurrent GC requests!
    flaky_s3
        .fail_deletes
        .store(false, std::sync::atomic::Ordering::SeqCst);
    flaky_s3
        .delete_delay_ms
        .store(200, std::sync::atomic::Ordering::Relaxed);
    flaky_s3
        .delete_hits
        .store(0, std::sync::atomic::Ordering::SeqCst);

    let (gc_a, gc_b) = tokio::join!(
        owner.post_json("/ops/v1/storage/gc", json!({})),
        owner.post_json("/ops/v1/storage/gc", json!({})),
    );
    assert_eq!(gc_a.status(), StatusCode::OK);
    assert_eq!(gc_b.status(), StatusCode::OK);

    // Persistent `claim_token` MUST guarantee only ONE worker deleted the retry item!
    assert_eq!(
        flaky_s3
            .delete_hits
            .load(std::sync::atomic::Ordering::SeqCst),
        1,
        "concurrent GC requests must not duplicate pending retry item processing"
    );

    // AND original `job_1` MUST now be settled to `completed` (`reclaimed_count = 1, failed_count = 0`)!
    let (j1_status_after, j1_rec_after, j1_fail_after): (String, i32, i32) = sqlx::query_as(
        "SELECT status, reclaimed_count, failed_count FROM storage_gc_jobs WHERE id = $1",
    )
    .bind(job_1_id)
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert_eq!(
        j1_status_after, "completed",
        "resuming pending items must settle the original owning GC job to completed"
    );
    assert_eq!(j1_rec_after, 1);
    assert_eq!(j1_fail_after, 0);

    // --- Medium-Risk #3: Global IP ban disconnects ALREADY-ESTABLISHED WebSockets ---
    let mut ws_req1 = ws_bearer_req(&harness.public_ws, &u1.token);
    ws_req1
        .headers_mut()
        .insert("X-Forwarded-For", "203.0.113.199".parse().unwrap());
    let (mut live_ws1, _) = connect_async(ws_req1).await.unwrap();
    let _hello1 = tokio::time::timeout(Duration::from_secs(2), live_ws1.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();

    // Ban `203.0.113.199` while `live_ws1` is already connected -> must receive `session.revoked` (`ip_blocked`)!
    assert_eq!(
        owner
            .post_json(
                "/ops/v1/security/block-ip",
                json!({ "ip": "203.0.113.199", "reason": "terminate active ws" }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let mut ws1_ip_revoked = false;
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(2), live_ws1.next()).await
    {
        if let WsMsg::Text(txt) = frame {
            let v: Value = serde_json::from_str(&txt).unwrap();
            if v["type"] == "session.revoked" && v["reason"] == "ip_blocked" {
                ws1_ip_revoked = true;
                break;
            }
        }
    }
    assert!(
        ws1_ip_revoked,
        "already-established WebSocket from newly banned IP must be disconnected with ip_blocked"
    );

    // Also verify periodic IP recheck (without `ip.blacklist_updated` broadcast) disconnects open WebSockets!
    let mut ws_req2 = ws_bearer_req(&harness.public_ws, &u1.token);
    ws_req2
        .headers_mut()
        .insert("X-Forwarded-For", "203.0.113.200".parse().unwrap());
    let (mut live_ws2, _) = connect_async(ws_req2).await.unwrap();
    let _hello2 = tokio::time::timeout(Duration::from_secs(2), live_ws2.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();

    let mut snap_with_ip = (*harness.runtime.load_full()).clone();
    snap_with_ip
        .ratelimit
        .ip_blacklist
        .push("203.0.113.200".to_string());
    harness.runtime.store(Arc::new(snap_with_ip));

    let mut ws2_periodic_revoked = false;
    while let Ok(Some(Ok(frame))) =
        tokio::time::timeout(Duration::from_secs(2), live_ws2.next()).await
    {
        if let WsMsg::Text(txt) = frame {
            let v: Value = serde_json::from_str(&txt).unwrap();
            if v["type"] == "session.revoked" && v["reason"] == "ip_blocked" {
                ws2_periodic_revoked = true;
                break;
            }
        }
    }
    assert!(
        ws2_periodic_revoked,
        "periodic WebSocket recheck must disconnect sockets whose source IP entered ip_blacklist"
    );

    // --- Medium-Risk #5: `require_verify_for_create_ws` gates workspace auto-creation until email verified ---
    let captured_verify: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_clone = captured_verify.clone();
    let resend_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let resend_addr = resend_listener.local_addr().unwrap();
    let resend_app = Router::new()
        .route(
            "/emails",
            post(
                |State(cap): State<Arc<Mutex<Vec<Value>>>>, Json(payload): Json<Value>| async move {
                    cap.lock().unwrap().push(payload);
                    (StatusCode::OK, Json(json!({ "id": "re_verify_ok" })))
                },
            ),
        )
        .with_state(cap_clone);
    let _resend_task = tokio::spawn(async move {
        let _ = axum::serve(resend_listener, resend_app).await;
    });

    let cfg_now: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut mail_pub = cfg_now["domains"]["mail"]["config_public"].clone();
    mail_pub["transport"] = json!("resend");
    mail_pub["mail_from"] = json!("OarChat Verify <noreply@mail.oarchat.com>");
    mail_pub["resend_api_url"] = json!(format!("http://{resend_addr}/emails"));
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/mail",
                json!({
                    "expected_version": cfg_now["domains"]["mail"]["version"],
                    "config_public": mail_pub,
                    "secrets": { "resend_api_key": "re_verify_ws_gate_key" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let mut auth_pub = cfg_now["domains"]["auth"]["config_public"].clone();
    auth_pub["require_verify_for_create_ws"] = json!(true);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/auth",
                json!({
                    "expected_version": cfg_now["domains"]["auth"]["version"],
                    "config_public": auth_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let client_cfg: Value = http
        .get(format!("{}/v1/client-config", harness.public_base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(client_cfg["require_verify_for_create_ws"], true);

    // 1) Public registration without verification_code is blocked (M17);
    //    a legacy/OAuth unverified account under require_verify_for_create_ws = true
    //    starts with ZERO workspaces until email verification completes.
    let unverified_http = http
        .post(format!("{}/v1/auth/register", harness.public_base))
        .json(&json!({
            "email": "unverified-ws@oarchat.io",
            "password": "UnverifiedWsPass#26",
            "display_name": "UnverifiedUser",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(unverified_http.status(), StatusCode::BAD_REQUEST);
    let snap_now = harness.runtime.load();
    let pw_hash = oarchat_server::auth::hash_password("UnverifiedWsPass#26").unwrap();
    let (unverified_user, unverified_ws) =
        oarchat_server::db::register_user_with_hashed_password_and_policy(
            &harness.db.pool,
            "unverified-ws@oarchat.io",
            &pw_hash,
            "UnverifiedUser",
            snap_now.auth.require_verify_for_create_ws,
            &snap_now.auth.default_channel_name,
        )
        .await
        .unwrap();
    email_tokens::enqueue_email_verification(
        &harness.db.pool,
        &harness.public_base,
        unverified_user.id,
    )
    .await
    .unwrap();
    let unverified_meta = oarchat_server::auth::SessionMetadata {
        device_name: "Test".into(),
        platform: "test".into(),
        user_agent: "oarchat-test".into(),
        ip: Some("127.0.0.1".into()),
    };
    let unverified_sess = oarchat_server::auth::create_session_for_state(
        &harness.state,
        unverified_user.id,
        0,
        &unverified_meta,
    )
    .await
    .unwrap();
    let unverified_reg = AuthResponse {
        token: unverified_sess.token,
        expires_at: unverified_sess.expires_at,
        refresh_token: unverified_sess.refresh_token,
        refresh_expires_at: unverified_sess.refresh_expires_at,
        session_id: unverified_sess.session_id,
        user: unverified_user,
        workspaces: unverified_ws,
    };
    assert!(!unverified_reg.user.email_verified);
    assert!(
        unverified_reg.workspaces.is_empty(),
        "unverified registration must NOT create a workspace when require_verify_for_create_ws is true"
    );

    // 2) Logging in again while still unverified ALSO keeps workspaces empty!
    let unverified_login: AuthResponse = http
        .post(format!("{}/v1/auth/login", harness.public_base))
        .json(&json!({
            "email": "unverified-ws@oarchat.io",
            "password": "UnverifiedWsPass#26",
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        unverified_login.workspaces.is_empty(),
        "login must NOT auto-create a workspace before email verification"
    );

    // 3) Process queued verification email, redeem verification token -> default workspace is created!
    let dyn_mailer = DynamicMailer {
        runtime: harness.runtime.clone(),
    };
    let sent_cnt = email_tokens::process_mail_outbox_batch(&harness.db.pool, &dyn_mailer)
        .await
        .unwrap();
    assert_eq!(sent_cnt, 1);
    let verify_otp = {
        let mails = captured_verify.lock().unwrap();
        let text = mails[0]["text"].as_str().unwrap();
        text.split(|c: char| !c.is_ascii_digit())
            .find(|seg| seg.len() == 6)
            .unwrap_or_else(|| panic!("expected 6-digit verify OTP in email body, got: {text}"))
            .to_string()
    };

    assert_eq!(
        http.post(format!("{}/v1/auth/email/verify", harness.public_base))
            .bearer_auth(&unverified_reg.token)
            .json(&json!({ "token": verify_otp }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let ws_after_verify: Vec<Value> = http
        .get(format!("{}/v1/workspaces", harness.public_base))
        .bearer_auth(&unverified_reg.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        ws_after_verify.len(),
        1,
        "verifying email must provision the user's default workspace"
    );
}

#[tokio::test]
async fn round5_crash_spool_budget_sweeper_slow_gc_ownership_and_atomic_parent_settlement() {
    // Covers Round-5 Audit:
    // 1. Medium-Risk #1: Fast restart within 5 minutes of a crash accounts residual `upload-spool-*.tmp`
    //    files against `SpoolBudget`, and `spawn_storage_lease_sweeper` automatically reclaims both
    //    the expired DB lease and `.tmp` file (releasing `SpoolBudget` bytes) without manual GC/restart.
    // 2. Medium-Risk #2: Slow GC renews `claim_expires_at` during active execution and verifies item
    //    ownership immediately before each `storage.delete()`, preventing duplicate `DELETE` calls if a
    //    stalled worker's claim expired and another worker re-claimed the item.
    // 3. Medium-Risk #3: Item outcomes settle parent `storage_gc_jobs` in the SAME transaction, and
    //    stranded `status = 'running'` parent jobs whose items already finished are reconciled automatically.
    let harness = DualPortHarness::boot_with_gc_hb(Duration::from_millis(30)).await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "round5-ops@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    let alice = register_customer(
        &http,
        &harness.public_base,
        "round5-alice@oarchat.io",
        "AliceStrongPass#26",
        "Round5Alice",
    )
    .await;
    let ws_id = alice.workspaces[0].id;

    // --- 1. Medium-Risk #1: Residual spool file on fast crash-restart counts toward SpoolBudget & auto-sweeps ---
    harness.state.spool_budget.set_max_bytes(2_000);
    let presign_crash: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "crashed-inflight.bin",
            "mime": "application/octet-stream",
            "size": 1_500,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let crash_lease = Uuid::new_v4();
    sqlx::query(
        "UPDATE files
         SET upload_started_at = now(),
             upload_lease = $2
         WHERE id = $1",
    )
    .bind(presign_crash.file_id)
    .bind(crash_lease)
    .execute(&harness.db.pool)
    .await
    .unwrap();
    let residual_tmp = harness.files_dir.path().join(format!(
        "upload-spool-{}-{}.tmp",
        presign_crash.file_id, crash_lease
    ));
    tokio::fs::write(&residual_tmp, vec![0xABu8; 1_500])
        .await
        .unwrap();

    // Simulate fast restart within 5m: startup scan skips unlinking active lease but MUST count 1,500 bytes!
    let removed_on_fast_restart = oarchat_server::files::cleanup_stale_spool_files_on_startup(
        &harness.state,
        Duration::from_secs(900),
    )
    .await
    .unwrap();
    assert_eq!(removed_on_fast_restart, 0);
    assert!(residual_tmp.exists());
    assert_eq!(
        harness.state.spool_budget.used_bytes(),
        1_500,
        "fast restart must count residual .tmp spool files with <5m leases toward SpoolBudget"
    );

    // Attempting a 1,000-byte upload (1,500 + 1,000 > 2,000 cap) MUST be rejected with 503 upload_spool_full!
    let presign_blocked: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "blocked-by-residual.bin",
            "mime": "application/octet-stream",
            "size": 1_000,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let blocked_put = http
        .put(format!(
            "{}{}",
            harness.public_base, presign_blocked.upload_url
        ))
        .bearer_auth(&alice.token)
        .body(vec![0xCDu8; 1_000])
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_put.status(), StatusCode::SERVICE_UNAVAILABLE);
    let blocked_err: Value = blocked_put.json().await.unwrap();
    assert_eq!(blocked_err["code"], "upload_spool_full");

    // Now expire the crashed process's lease (> 5m) and verify `spawn_storage_lease_sweeper`
    // automatically reclaims the lease + deletes the `.tmp` file + restores `used_bytes == 0`!
    sqlx::query(
        "UPDATE files
         SET upload_started_at = now() - interval '6 minutes'
         WHERE id = $1",
    )
    .bind(presign_crash.file_id)
    .execute(&harness.db.pool)
    .await
    .unwrap();
    let sweeper = oarchat_server::files::spawn_storage_lease_sweeper(
        harness.state.clone(),
        Duration::from_millis(35),
    );
    for _ in 0..40 {
        if !residual_tmp.exists() && harness.state.spool_budget.used_bytes() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    sweeper.abort();
    assert!(
        !residual_tmp.exists(),
        "background sweeper must automatically delete residual .tmp spool file once its 5m lease expires"
    );
    assert_eq!(
        harness.state.spool_budget.used_bytes(),
        0,
        "reclaiming residual .tmp spool file must release its accounted bytes from SpoolBudget"
    );

    // Retry the 1,000-byte upload now that SpoolBudget is back to 0 -> succeeds!
    let unblocked_put = http
        .put(format!(
            "{}{}",
            harness.public_base, presign_blocked.upload_url
        ))
        .bearer_auth(&alice.token)
        .body(vec![0xCDu8; 1_000])
        .send()
        .await
        .unwrap();
    assert_eq!(unblocked_put.status(), StatusCode::OK);
    harness
        .state
        .spool_budget
        .set_max_bytes(oarchat_server::state::DEFAULT_MAX_UPLOAD_SPOOL_BYTES);

    // --- 2. Medium-Risk #2: Slow GC lease renewal & pre-delete ownership check (zero duplicate DELETE) ---
    type DeleteCounts = Arc<Mutex<std::collections::HashMap<String, usize>>>;
    let delete_counts: DeleteCounts = Arc::new(Mutex::new(std::collections::HashMap::new()));
    let (item1_entered_tx, item1_entered_rx) = tokio::sync::oneshot::channel::<()>();
    let (item1_release_tx, item1_release_rx) = tokio::sync::oneshot::channel::<()>();
    let item1_entered = Arc::new(Mutex::new(Some(item1_entered_tx)));
    let item1_release = Arc::new(tokio::sync::Mutex::new(Some(item1_release_rx)));

    let s3_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s3_addr = s3_listener.local_addr().unwrap();
    let s3_counts = delete_counts.clone();
    let s3_entered = item1_entered.clone();
    let s3_release = item1_release.clone();
    let s3_app = Router::new().route(
        "/{bucket}/{*key}",
        axum::routing::put(|| async { StatusCode::OK })
            .get(|| async { (StatusCode::OK, b"probe".to_vec()) })
            .delete(
                move |axum::extract::Path((_bucket, key)): axum::extract::Path<(
                    String,
                    String,
                )>| {
                    let counts = s3_counts.clone();
                    let entered = s3_entered.clone();
                    let release = s3_release.clone();
                    async move {
                        if !key.ends_with(".thumb.webp") {
                            let mut map = counts.lock().unwrap();
                            *map.entry(key.clone()).or_insert(0) += 1;
                        }
                        if key == "slow-gc-obj-1" {
                            if let Some(tx) = entered.lock().unwrap().take() {
                                let _ = tx.send(());
                            }
                            let rx_opt = release.lock().await.take();
                            if let Some(rx) = rx_opt {
                                let _ = rx.await;
                            }
                        } else if key == "heartbeat-gc-obj" {
                            tokio::time::sleep(Duration::from_millis(160)).await;
                        }
                        StatusCode::NO_CONTENT
                    }
                },
            ),
    );
    let _s3_task = tokio::spawn(async move {
        let _ = axum::serve(s3_listener, s3_app).await;
    });

    // Switch dynamic storage config to our mock S3 bucket `round5-gc-bkt`.
    let cfg_all: Value = owner
        .get("/ops/v1/config")
        .await
        .json::<Value>()
        .await
        .unwrap();
    let mut storage_pub = cfg_all["domains"]["storage"]["config_public"].clone();
    storage_pub["backend"] = json!("s3");
    storage_pub["endpoint"] = json!(format!("http://{s3_addr}"));
    storage_pub["bucket"] = json!("round5-gc-bkt");
    storage_pub["region"] = json!("us-east-1");
    storage_pub["access_key_id"] = json!("AKIA_R5_GC");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": cfg_all["domains"]["storage"]["version"],
                    "config_public": storage_pub,
                    "secrets": { "s3_secret_access_key": "r5_gc_secret_key" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Seed an earlier `partial_failure` job with 3 deterministic sorted retryable items:
    // `ordered_1` (`slow-gc-obj-1`), `ordered_2` (`slow-gc-obj-2`), and `ordered_hb` (`heartbeat-gc-obj`).
    let seeded_job_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO storage_gc_jobs (id, operator_email, status, candidate_count, failed_count)
         VALUES ($1, 'round5-ops@oarchat.com', 'partial_failure', 3, 3)",
    )
    .bind(seeded_job_id)
    .execute(&harness.db.pool)
    .await
    .unwrap();
    let ordered_1 = Uuid::parse_str("00000000-0000-4000-8000-000000000001").unwrap();
    let ordered_2 = Uuid::parse_str("00000000-0000-4000-8000-000000000002").unwrap();
    let ordered_hb = Uuid::parse_str("00000000-0000-4000-8000-000000000003").unwrap();
    for (fid, okey) in [
        (ordered_1, "slow-gc-obj-1"),
        (ordered_2, "slow-gc-obj-2"),
        (ordered_hb, "heartbeat-gc-obj"),
    ] {
        sqlx::query(
            "INSERT INTO files (id, workspace_id, uploader_id, name, mime, size, object_key, checksum,
                                storage_backend, storage_endpoint, storage_bucket)
             VALUES ($1, $2, $3, 'gc.bin', 'application/octet-stream', 10, $4, '',
                     's3', $5, 'round5-gc-bkt')",
        )
        .bind(fid)
        .bind(ws_id)
        .bind(alice.user.id)
        .bind(okey)
        .bind(format!("http://{s3_addr}"))
        .execute(&harness.db.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO storage_gc_job_items
             (job_id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket)
             VALUES ($1, $2, $3, 's3', $4, 'round5-gc-bkt')",
        )
        .bind(seeded_job_id)
        .bind(fid)
        .bind(okey)
        .bind(format!("http://{s3_addr}"))
        .execute(&harness.db.pool)
        .await
        .unwrap();
    }

    // Start Worker A (`POST /ops/v1/storage/gc`), which claims all 3 items and blocks inside `slow-gc-obj-1`!
    let owner_a = owner.clone();
    let worker_a = tokio::spawn(async move {
        owner_a
            .post_json("/ops/v1/storage/gc", json!({}))
            .await
            .json::<Value>()
            .await
            .unwrap()
    });
    item1_entered_rx.await.unwrap();

    // First verify heartbeat renewal while `slow-gc-obj-1` is actively running:
    // wind `ordered_hb`'s `claim_expires_at` down to `+120ms`, wait 90ms (3 heartbeat ticks @ 30ms),
    // and assert the heartbeat pushed `claim_expires_at` back out past 4 minutes!
    sqlx::query(
        "UPDATE storage_gc_job_items
         SET claim_expires_at = now() + interval '120 milliseconds'
         WHERE job_id = $1 AND file_id = $2",
    )
    .bind(seeded_job_id)
    .bind(ordered_hb)
    .execute(&harness.db.pool)
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(95)).await;
    let renewed_remaining_secs: f64 = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM (claim_expires_at - now()))::float8
         FROM storage_gc_job_items
         WHERE job_id = $1 AND file_id = $2",
    )
    .bind(seeded_job_id)
    .bind(ordered_hb)
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert!(
        renewed_remaining_secs > 240.0,
        "active GC heartbeat must renew claim_expires_at to ~5m while delete is in flight, got {renewed_remaining_secs}s"
    );

    // Next simulate `ordered_2` losing its lease (e.g. worker stall exceeding 5m) and Worker B re-claiming it!
    sqlx::query(
        "UPDATE storage_gc_job_items
         SET claim_expires_at = now() - interval '2 seconds'
         WHERE job_id = $1 AND file_id = $2",
    )
    .bind(seeded_job_id)
    .bind(ordered_2)
    .execute(&harness.db.pool)
    .await
    .unwrap();

    let worker_b_res: Value = owner
        .post_json("/ops/v1/storage/gc", json!({}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        worker_b_res["reclaimed"], 1,
        "Worker B should reclaim ONLY the expired item ordered_2 while ordered_1 and ordered_hb stay actively leased"
    );

    // Release Worker A from `slow-gc-obj-1` -> Worker A must finish `ordered_1`, SKIP `ordered_2`
    // (because pre-delete ownership check sees Worker B already took/deleted it!), and finish `ordered_hb`!
    let _ = item1_release_tx.send(());
    let worker_a_res = worker_a.await.unwrap();
    assert_eq!(
        worker_a_res["reclaimed"], 2,
        "Worker A must reclaim ordered_1 and ordered_hb and skip superseded ordered_2"
    );

    {
        let counts = delete_counts.lock().unwrap();
        assert_eq!(counts.get("slow-gc-obj-1").copied(), Some(1));
        assert_eq!(
            counts.get("slow-gc-obj-2").copied(),
            Some(1),
            "superseded item ordered_2 must NEVER receive a duplicate DELETE from Worker A"
        );
        assert_eq!(counts.get("heartbeat-gc-obj").copied(), Some(1));
    }

    // Verify `seeded_job_id` was settled to `'completed'` with `reclaimed_count = 3, failed_count = 0`!
    let (seeded_status, seeded_reclaimed, seeded_failed): (String, i32, i32) = sqlx::query_as(
        "SELECT status, reclaimed_count, failed_count FROM storage_gc_jobs WHERE id = $1",
    )
    .bind(seeded_job_id)
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert_eq!(seeded_status, "completed");
    assert_eq!(seeded_reclaimed, 3);
    assert_eq!(seeded_failed, 0);

    // --- 3. Medium-Risk #3: Stranded `status = 'running'` parent job whose items are all deleted is reconciled ---
    let stranded_job_id = Uuid::new_v4();
    let stranded_file_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO files (id, workspace_id, uploader_id, name, mime, size, object_key, checksum)
         VALUES ($1, $2, $3, 'done.bin', 'application/octet-stream', 5, 'done-obj', '')",
    )
    .bind(stranded_file_id)
    .bind(ws_id)
    .bind(alice.user.id)
    .execute(&harness.db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO storage_gc_jobs (id, operator_email, status, candidate_count, reclaimed_count, finished_at)
         VALUES ($1, 'round5-ops@oarchat.com', 'running', 1, 0, NULL)",
    )
    .bind(stranded_job_id)
    .execute(&harness.db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO storage_gc_job_items (job_id, file_id, object_key, deleted_at, claim_token, claim_expires_at)
         VALUES ($1, $2, 'done-obj', now(), NULL, NULL)",
    )
    .bind(stranded_job_id)
    .bind(stranded_file_id)
    .execute(&harness.db.pool)
    .await
    .unwrap();

    // Trigger subsequent GC run (with 0 pending items!) -> stranded `running` job MUST be reconciled to `completed`!
    let reconcile_gc: Value = owner
        .post_json("/ops/v1/storage/gc", json!({}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(reconcile_gc["ok"], true);
    let (reconciled_status, reconciled_reclaimed, has_finished_at): (String, i32, bool) =
        sqlx::query_as(
            "SELECT status, reclaimed_count, finished_at IS NOT NULL
             FROM storage_gc_jobs
             WHERE id = $1",
        )
        .bind(stranded_job_id)
        .fetch_one(&harness.db.pool)
        .await
        .unwrap();
    assert_eq!(
        reconciled_status, "completed",
        "stranded running parent GC job whose items are all deleted must reconcile to completed"
    );
    assert_eq!(reconciled_reclaimed, 1);
    assert!(has_finished_at);
}

#[tokio::test]
async fn ocr_round1_operator_lockout_quotas_hot_configs_rollback_and_mail_recovery() {
    // Covers Open Code Review Round 1 Findings:
    // - High #1: `patch_operator` 404 on missing ID, self-demotion block, and serialized last-owner protection
    // - High #2: `ops_self.admin_allowed_cidrs` self-lockout prevention on update & rollback
    // - High #3: `seat_limit`, `webhook_limit`, `msg_per_min_override`, and dynamic `public_api_base_url`
    // - High #4: Hot dynamic configs (`ratelimit`, `oauth`, `storage.max_avatar_size_mb`, `messaging`, `auth.default_channel_name`)
    // - Medium #5: `rollback_domain_config` enforces `validate_domain_config` (no `LogMailer` rollback in production)
    // - Medium #6: `retry_mail_item` / `retry_all_mail_outbox` reset `attempts = 0` so abandoned jobs don't re-abandon immediately
    // - Medium #7: `issue_user_recovery_token` applies `subject_prefix` & `action_url` fallback
    let harness = DualPortHarness::boot().await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "ocr-owner1@oarchat.com",
        "OwnerStrongPass#2026",
    )
    .await;

    // --- High #1: `patch_operator` 404 + self-demotion + concurrent last-owner race protection ---
    let missing_op_id = Uuid::new_v4();
    let missing_patch = owner
        .patch_json(
            &format!("/ops/v1/operators/{missing_op_id}"),
            json!({ "role": "sre" }),
        )
        .await;
    assert_eq!(
        missing_patch.status(),
        StatusCode::NOT_FOUND,
        "patching a non-existent operator ID must return 404 NotFound without writing audit rows"
    );

    let me_body: Value = owner.get("/ops/v1/auth/me").await.json().await.unwrap();
    let owner1_id = Uuid::parse_str(me_body["operator"]["id"].as_str().unwrap()).unwrap();

    let self_demote = owner
        .patch_json(
            &format!("/ops/v1/operators/{owner1_id}"),
            json!({ "role": "auditor" }),
        )
        .await;
    assert_eq!(self_demote.status(), StatusCode::BAD_REQUEST);
    let self_demote_err: Value = self_demote.json().await.unwrap();
    assert_eq!(self_demote_err["code"], "cannot_demote_self");

    // Add second `owner` (`owner2`), sign in, and race mutual deactivation/demotion concurrently!
    let add_owner2: Value = owner
        .post_json(
            "/ops/v1/operators",
            json!({
                "email": "ocr-owner2@oarchat.com",
                "display_name": "Owner Two",
                "role": "owner",
                "password": "OwnerTwoStrongPass#26",
            }),
        )
        .await
        .json()
        .await
        .unwrap();
    let owner2_id = Uuid::parse_str(add_owner2["operator"]["id"].as_str().unwrap()).unwrap();
    let owner2 = AdminClient::login(
        &harness.admin_base,
        "ocr-owner2@oarchat.com",
        "OwnerTwoStrongPass#26",
    )
    .await;

    let c1 = owner.clone();
    let c2 = owner2.clone();
    let (r1, r2) = tokio::join!(
        async move {
            c1.patch_json(
                &format!("/ops/v1/operators/{owner2_id}"),
                json!({ "deactivated": true }),
            )
            .await
            .status()
        },
        async move {
            c2.patch_json(
                &format!("/ops/v1/operators/{owner1_id}"),
                json!({ "deactivated": true }),
            )
            .await
            .status()
        }
    );
    assert!(
        (r1 == StatusCode::OK && r2 == StatusCode::BAD_REQUEST)
            || (r2 == StatusCode::OK && r1 == StatusCode::BAD_REQUEST)
            || (r1 == StatusCode::OK && r2 == StatusCode::UNAUTHORIZED)
            || (r1 == StatusCode::UNAUTHORIZED && r2 == StatusCode::OK),
        "concurrent mutual deactivation of the only 2 owners must never leave 0 active owners: got ({r1}, {r2})"
    );
    let active_owners: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM admin_operators WHERE role = 'owner' AND deactivated_at IS NULL",
    )
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert!(
        active_owners >= 1,
        "at least 1 active owner must survive concurrent deactivation race"
    );

    // Ensure `owner` client is an active owner for subsequent steps
    let owner = if r2 == StatusCode::OK { owner2 } else { owner };

    // --- High #2: `ops_self.admin_allowed_cidrs` self-lockout protection on update & rollback ---
    let cfg_now: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut ops_self_bad = cfg_now["domains"]["ops_self"]["config_public"].clone();
    ops_self_bad["admin_allowed_cidrs"] = json!(["10.250.0.0/16"]);
    let lockout_save = owner
        .put_json(
            "/ops/v1/config/ops_self",
            json!({
                "expected_version": cfg_now["domains"]["ops_self"]["version"],
                "config_public": ops_self_bad,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(lockout_save.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        lockout_save.json::<Value>().await.unwrap()["code"],
        "admin_cidr_self_lockout"
    );

    // Saving an allowlist that INCLUDES loopback (`127.0.0.0/8`) succeeds!
    let mut ops_self_ok = cfg_now["domains"]["ops_self"]["config_public"].clone();
    ops_self_ok["admin_allowed_cidrs"] = json!(["127.0.0.0/8", "::1/128"]);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/ops_self",
                json!({
                    "expected_version": cfg_now["domains"]["ops_self"]["version"],
                    "config_public": ops_self_ok,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // --- High #3: `seat_limit`, `webhook_limit`, `msg_per_min_override`, and dynamic `public_api_base_url` ---
    let cfg_rel: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut rel_pub = cfg_rel["domains"]["release"]["config_public"].clone();
    rel_pub["public_api_base_url"] = json!("https://hooks.dynamic.oarchat.io");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/release",
                json!({
                    "expected_version": cfg_rel["domains"]["release"]["version"],
                    "config_public": rel_pub,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let alice = register_customer(
        &http,
        &harness.public_base,
        "ocr-alice@oarchat.io",
        "AliceStrongPass#26",
        "OcrAlice",
    )
    .await;
    let bob = register_customer(
        &http,
        &harness.public_base,
        "ocr-bob@oarchat.io",
        "BobStrongPass#26",
        "OcrBob",
    )
    .await;
    let carol = register_customer(
        &http,
        &harness.public_base,
        "ocr-carol@oarchat.io",
        "CarolStrongPass#26",
        "OcrCarol",
    )
    .await;
    let alice_ws = alice.workspaces[0].id;
    let alice_chans: Vec<ChannelDto> = http
        .get(format!(
            "{}/v1/workspaces/{alice_ws}/channels",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let alice_chan = alice_chans[0].id;

    // Set `seat_limit = 2`, `webhook_limit = 1`, `msg_per_min_override = 2` on Alice's workspace!
    assert_eq!(
        owner
            .put_json(
                &format!("/ops/v1/workspaces/{alice_ws}/quota"),
                json!({
                    "plan_tier": "free",
                    "seat_limit": 2,
                    "storage_quota_gb": 5,
                    "max_upload_mb": 25,
                    "webhook_limit": 1,
                    "msg_per_min_override": 2,
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let inv_resp: Value = http
        .post(format!(
            "{}/v1/workspaces/{alice_ws}/invites",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "role": "member", "max_uses": 10 }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let inv_code = inv_resp["code"].as_str().unwrap();

    // Bob joins as seat #2 -> OK, and re-accepting is idempotent!
    assert_eq!(
        http.post(format!(
            "{}/v1/invites/{inv_code}/accept",
            harness.public_base
        ))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );
    let bob_reaccept = http
        .post(format!(
            "{}/v1/invites/{inv_code}/accept",
            harness.public_base
        ))
        .bearer_auth(&bob.token)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_reaccept.status(), StatusCode::OK);
    assert_eq!(bob_reaccept.json::<Value>().await.unwrap()["joined"], false);

    // Carol attempting to join via invite (seat #3 > 2) -> rejected with `seat_limit_exceeded`!
    let carol_inv = http
        .post(format!(
            "{}/v1/invites/{inv_code}/accept",
            harness.public_base
        ))
        .bearer_auth(&carol.token)
        .send()
        .await
        .unwrap();
    assert_eq!(carol_inv.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        carol_inv.json::<Value>().await.unwrap()["code"],
        "seat_limit_exceeded"
    );

    // Direct `add_workspace_member` for Carol ALSO rejects with `seat_limit_exceeded`!
    let carol_direct_add = http
        .post(format!(
            "{}/v1/workspaces/{alice_ws}/members/{}",
            harness.public_base, carol.user.id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    assert_eq!(carol_direct_add.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        carol_direct_add.json::<Value>().await.unwrap()["code"],
        "seat_limit_exceeded"
    );

    // Deactivate Bob (active seats drops to 1), add Carol (active seats = 2), then reactivating Bob -> `seat_limit_exceeded`!
    assert_eq!(
        http.post(format!(
            "{}/v1/workspaces/{alice_ws}/members/{}/deactivate",
            harness.public_base, bob.user.id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!(
            "{}/v1/workspaces/{alice_ws}/members/{}",
            harness.public_base, carol.user.id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );
    let bob_reactivate = http
        .post(format!(
            "{}/v1/workspaces/{alice_ws}/members/{}/reactivate",
            harness.public_base, bob.user.id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    assert_eq!(bob_reactivate.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        bob_reactivate.json::<Value>().await.unwrap()["code"],
        "seat_limit_exceeded"
    );

    // Webhook creation: 1st uses dynamic `public_api_base_url` (`https://hooks.dynamic.oarchat.io/hooks/...`), 2nd hits `webhook_limit`!
    let wh1_resp = http
        .post(format!(
            "{}/v1/channels/{alice_chan}/webhooks",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "CI Bot 1" }))
        .send()
        .await
        .unwrap();
    assert_eq!(wh1_resp.status(), StatusCode::CREATED);
    let wh1_body: Value = wh1_resp.json().await.unwrap();
    assert!(
        wh1_body["url"]
            .as_str()
            .unwrap()
            .starts_with("https://hooks.dynamic.oarchat.io/hooks/"),
        "webhook URL must use dynamic release.public_api_base_url: {wh1_body}"
    );
    let wh1_tok = wh1_body["token"].as_str().unwrap().to_string();

    let wh2_resp = http
        .post(format!(
            "{}/v1/channels/{alice_chan}/webhooks",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "CI Bot 2" }))
        .send()
        .await
        .unwrap();
    assert_eq!(wh2_resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        wh2_resp.json::<Value>().await.unwrap()["code"],
        "webhook_limit"
    );

    // `msg_per_min_override = 2` enforced on Alice's workspace!
    for idx in 1..=2 {
        assert_eq!(
            http.post(format!(
                "{}/v1/channels/{alice_chan}/messages",
                harness.public_base
            ))
            .bearer_auth(&alice.token)
            .json(&json!({ "text": format!("msg #{idx}") }))
            .send()
            .await
            .unwrap()
            .status(),
            StatusCode::CREATED
        );
    }
    assert_eq!(
        http.post(format!(
            "{}/v1/channels/{alice_chan}/messages",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "text": "msg #3 over ws quota" }))
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    // --- High #4: Hot dynamic configs across `auth`, `messaging`, `ratelimit`, `storage` ---
    let cfg_h4: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut auth_h4 = cfg_h4["domains"]["auth"]["config_public"].clone();
    auth_h4["default_channel_name"] = json!("town-square");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/auth",
                json!({
                    "expected_version": cfg_h4["domains"]["auth"]["version"],
                    "config_public": auth_h4,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let mut msg_h4 = cfg_h4["domains"]["messaging"]["config_public"].clone();
    msg_h4["max_message_chars"] = json!(220);
    msg_h4["max_draft_chars"] = json!(210);
    msg_h4["max_dm_participants"] = json!(2);
    msg_h4["search_max_query_chars"] = json!(25);
    msg_h4["search_max_terms"] = json!(2);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/messaging",
                json!({
                    "expected_version": cfg_h4["domains"]["messaging"]["version"],
                    "config_public": msg_h4,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let mut rl_h4 = cfg_h4["domains"]["ratelimit"]["config_public"].clone();
    rl_h4["search_per_user_min"] = json!(2);
    rl_h4["reset_mail_per_ip_min"] = json!(1);
    rl_h4["webhook_per_token_min"] = json!(1);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/ratelimit",
                json!({
                    "expected_version": cfg_h4["domains"]["ratelimit"]["version"],
                    "config_public": rl_h4,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let mut st_h4 = cfg_h4["domains"]["storage"]["config_public"].clone();
    st_h4["max_avatar_size_mb"] = json!(1);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": cfg_h4["domains"]["storage"]["version"],
                    "config_public": st_h4,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // 1) New signup gets `#town-square` default channel and cannot leave it!
    let dave = register_customer(
        &http,
        &harness.public_base,
        "ocr-dave@oarchat.io",
        "DaveStrongPass#26",
        "OcrDave",
    )
    .await;
    let dave_ws = dave.workspaces[0].id;
    let dave_chans: Vec<ChannelDto> = http
        .get(format!(
            "{}/v1/workspaces/{dave_ws}/channels",
            harness.public_base
        ))
        .bearer_auth(&dave.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(dave_chans[0].name, "town-square");
    let leave_default = http
        .post(format!(
            "{}/v1/channels/{}/leave",
            harness.public_base, dave_chans[0].id
        ))
        .bearer_auth(&dave.token)
        .send()
        .await
        .unwrap();
    assert_eq!(leave_default.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        leave_default.json::<Value>().await.unwrap()["code"],
        "cannot_leave_general"
    );

    // 2) `max_message_chars = 220` and `max_draft_chars = 210` enforce dynamically!
    let long_msg = http
        .post(format!(
            "{}/v1/channels/{}/messages",
            harness.public_base, dave_chans[0].id
        ))
        .bearer_auth(&dave.token)
        .json(&json!({ "text": "x".repeat(221) }))
        .send()
        .await
        .unwrap();
    assert_eq!(long_msg.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        long_msg.json::<Value>().await.unwrap()["code"],
        "message_too_long"
    );

    let long_draft = http
        .put(format!(
            "{}/v1/channels/{}/draft",
            harness.public_base, dave_chans[0].id
        ))
        .bearer_auth(&dave.token)
        .json(&json!({ "text": "d".repeat(211) }))
        .send()
        .await
        .unwrap();
    assert_eq!(long_draft.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        long_draft.json::<Value>().await.unwrap()["code"],
        "draft_too_long"
    );

    // 3) `max_dm_participants = 2` rejects passing 3 user_ids!
    let too_many_dm = http
        .post(format!("{}/v1/channels/direct", harness.public_base))
        .bearer_auth(&dave.token)
        .json(&json!({
            "workspace_id": dave_ws,
            "user_ids": [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(too_many_dm.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        too_many_dm.json::<Value>().await.unwrap()["code"],
        "direct_participants"
    );

    // 4) Search query char limit (`25`), search terms limit (`2`), and `search_per_user_min = 2`!
    let search_long = http
        .get(format!(
            "{}/v1/search?q={}",
            harness.public_base,
            "s".repeat(26)
        ))
        .bearer_auth(&dave.token)
        .send()
        .await
        .unwrap();
    assert_eq!(search_long.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        search_long.json::<Value>().await.unwrap()["code"],
        "search_query_too_long"
    );

    let search_terms = http
        .get(format!("{}/v1/search?q=one+two+three", harness.public_base))
        .bearer_auth(&dave.token)
        .send()
        .await
        .unwrap();
    assert_eq!(search_terms.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        search_terms.json::<Value>().await.unwrap()["code"],
        "search_too_many_terms"
    );

    // Remember the 2 bad-request searches above also passed `enforce_rate("search", 2, 60)`!
    let search_rate_hit = http
        .get(format!("{}/v1/search?q=hello", harness.public_base))
        .bearer_auth(&dave.token)
        .send()
        .await
        .unwrap();
    assert_eq!(search_rate_hit.status(), StatusCode::TOO_MANY_REQUESTS);

    // 5) `reset_mail_per_ip_min = 1` and `webhook_per_token_min = 1` enforce dynamically!
    assert_eq!(
        http.post(format!(
            "{}/v1/auth/password/reset/send",
            harness.public_base
        ))
        .json(&json!({ "email": "ocr-dave@oarchat.io" }))
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!(
            "{}/v1/auth/password/reset/send",
            harness.public_base
        ))
        .json(&json!({ "email": "ocr-dave@oarchat.io" }))
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    assert_eq!(
        http.post(format!("{}/hooks/{wh1_tok}", harness.public_base))
            .json(&json!({ "text": "hook #1" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!("{}/hooks/{wh1_tok}", harness.public_base))
            .json(&json!({ "text": "hook #2 rate limited" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::TOO_MANY_REQUESTS
    );

    // 6) `storage.max_avatar_size_mb = 1` rejects a 1.5 MiB PNG avatar (< 2 MiB old hardcoded limit)!
    let avatar_bytes = vec![0x89u8; 1_536 * 1024];
    let av_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&dave.token)
        .json(&json!({
            "workspace_id": dave_ws,
            "name": "big-avatar.png",
            "mime": "image/png",
            "size": avatar_bytes.len(),
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        http.put(format!("{}{}", harness.public_base, av_presign.upload_url))
            .bearer_auth(&dave.token)
            .body(avatar_bytes)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let patch_av = http
        .patch(format!("{}/v1/me", harness.public_base))
        .bearer_auth(&dave.token)
        .json(&json!({ "avatar_file_id": av_presign.file_id }))
        .send()
        .await
        .unwrap();
    assert_eq!(patch_av.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        patch_av.json::<Value>().await.unwrap()["code"],
        "avatar_too_large"
    );

    // --- Medium #6 & Medium #7: Abandoned mail retry resets `attempts = 0` & 0032 recovery applies `subject_prefix` + `action_url` fallback ---
    let captured_recovery: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let fail_next_mail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mail_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mail_addr = mail_listener.local_addr().unwrap();
    let cap_clone = captured_recovery.clone();
    let fail_clone = fail_next_mail.clone();
    let mail_mock = Router::new().route(
        "/emails",
        post(move |Json(payload): Json<Value>| {
            let cap = cap_clone.clone();
            let fail = fail_clone.clone();
            async move {
                if fail.swap(false, std::sync::atomic::Ordering::SeqCst) {
                    return (
                        StatusCode::BAD_GATEWAY,
                        Json(json!({ "message": "transient upstream 502" })),
                    );
                }
                cap.lock().unwrap().push(payload);
                (StatusCode::OK, Json(json!({ "id": "re_ocr_1" })))
            }
        }),
    );
    let _mail_task = tokio::spawn(async move {
        let _ = axum::serve(mail_listener, mail_mock).await;
    });

    let cfg_m7: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut mail_m7 = cfg_m7["domains"]["mail"]["config_public"].clone();
    mail_m7["transport"] = json!("resend");
    mail_m7["mail_from"] = json!("OarChat <ops@oarchat.io>");
    mail_m7["resend_api_url"] = json!(format!("http://{mail_addr}/emails"));
    mail_m7["subject_prefix"] = json!("[OfficialOps]");
    mail_m7["recovery_subject_zh"] = json!("官方账号救援通知");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/mail",
                json!({
                    "expected_version": cfg_m7["domains"]["mail"]["version"],
                    "config_public": mail_m7,
                    "secrets": { "resend_api_key": "re_ocr_test_key" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Issue 0032 recovery token -> subject MUST carry `[OfficialOps]` prefix!
    let rec_resp: Value = owner
        .post_json(
            &format!("/ops/v1/users/{}/recovery-token", dave.user.id),
            json!({
                "new_email": "dave-recovered@oarchat.io",
                "send_email": true,
                "ticket_id": "SUP-OCR-7",
                "reason": "Verified enterprise recovery request",
            }),
        )
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(rec_resp["email_sent"], true);
    assert!(
        rec_resp.get("link").is_none(),
        "recovery response must not return raw link over HTTP"
    );
    {
        let mails = captured_recovery.lock().unwrap();
        assert_eq!(mails.len(), 1);
        assert_eq!(
            mails[0]["subject"].as_str().unwrap(),
            "[OfficialOps] 官方账号救援通知"
        );
        assert!(
            mails[0]["text"]
                .as_str()
                .unwrap()
                .contains("/#/reset?token=")
        );
    }

    // Seed an abandoned `mail_outbox` item (`attempts = 10`, `abandoned_at = now()`) and make the next send fail once:
    // because manual retry resets `attempts = 0`, 1 transient failure MUST leave `attempts == 1` and `abandoned_at IS NULL`!
    let abandoned_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO mail_outbox (id, kind, user_id, base_url, attempts, abandoned_at, last_error)
         VALUES ($1, 'verify', $2, $3, 10, now(), 'previously exhausted')",
    )
    .bind(abandoned_id)
    .bind(dave.user.id)
    .bind(&harness.public_base)
    .execute(&harness.db.pool)
    .await
    .unwrap();
    fail_next_mail.store(true, std::sync::atomic::Ordering::SeqCst);

    let retry_resp = owner
        .post_json(
            &format!("/ops/v1/mail-outbox/{abandoned_id}/retry"),
            json!({}),
        )
        .await;
    assert_eq!(retry_resp.status(), StatusCode::OK);
    let (post_retry_attempts, still_abandoned): (i32, bool) =
        sqlx::query_as("SELECT attempts, abandoned_at IS NOT NULL FROM mail_outbox WHERE id = $1")
            .bind(abandoned_id)
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert_eq!(
        post_retry_attempts, 1,
        "manual retry must reset attempts to 0 before delivery so a single transient failure increments to 1"
    );
    assert!(
        !still_abandoned,
        "a single transient failure after manual retry must enter backoff instead of immediately re-abandoning"
    );

    // --- Medium #5: `rollback_domain_config` validates target snapshot against `state.app_env` (`production` rejects `LogMailer` v1) ---
    let prod_harness =
        DualPortHarness::boot_with_options("production", false, OAuthConfig::default()).await;
    oarchat_server::ops_web::bootstrap_initial_admin_if_empty(
        &prod_harness.db.pool,
        "prod-owner@oarchat.com",
        "Prod Owner",
        "ProdOwnerStrong#26",
    )
    .await
    .unwrap();
    let mut prod_owner = AdminClient::login(
        &prod_harness.admin_base,
        "prod-owner@oarchat.com",
        "ProdOwnerStrong#26",
    )
    .await;
    assert_eq!(
        prod_owner.get("/ops/v1/config").await.status(),
        StatusCode::FORBIDDEN
    );
    let _prod_totp = prod_owner.enroll_totp().await;
    let prod_cfg: Value = prod_owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut prod_mail = prod_cfg["domains"]["mail"]["config_public"].clone();
    prod_mail["transport"] = json!("resend");
    prod_mail["mail_from"] = json!("OarChat <noreply@oarchat.com>");
    prod_mail["resend_api_url"] = json!("https://api.resend.com/emails");
    assert_eq!(
        prod_owner
            .put_json(
                "/ops/v1/config/mail",
                json!({
                    "expected_version": prod_cfg["domains"]["mail"]["version"],
                    "config_public": prod_mail,
                    "secrets": { "resend_api_key": "re_prod_valid_key" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Rolling back `mail` from v2 (`resend`) back to v1 (`log` seed) in `production` MUST be rejected!
    let prod_rollback = prod_owner
        .post_json(
            "/ops/v1/config/mail/rollback",
            json!({ "target_version": 1 }),
        )
        .await;
    assert_eq!(prod_rollback.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        prod_rollback.json::<Value>().await.unwrap()["code"],
        "log_mailer_forbidden_in_prod"
    );
}

#[tokio::test]
async fn ocr_round2_null_peer_ip_lockout_gc_lease_metrics_and_nullable_quota_overrides() {
    let harness =
        DualPortHarness::boot_with_options("development", true, OAuthConfig::default()).await;
    let owner = AdminClient::setup_dev_owner_proxied(
        &harness.admin_base,
        "ocr2-owner@oarchat.com",
        "Ocr2OwnerStrong#26",
        "127.0.0.2",
    )
    .await;
    let http = reqwest::Client::new();

    // --- High #1: Direct trusted loopback without forwarding headers preserves peer_ip=127.0.0.1 (allowed under empty=loopback-only),
    // while `peer_ip == None` (malformed X-Forwarded-For under TRUST_PROXY_HEADERS=true) MUST fail closed (403) even when `admin_allowed_cidrs` is empty,
    // and saving/rolling back a CIDR list that excludes the current admin IP MUST fail with `admin_cidr_self_lockout`! ---
    assert_eq!(
        http.get(format!("{}/ops/v1/config", harness.admin_base))
            .header("cookie", &owner.cookie)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK,
        "direct trusted loopback peer without forwarding headers preserves 127.0.0.1 under empty loopback-only allowlist"
    );
    assert_eq!(
        http.get(format!("{}/ops/v1/config", harness.admin_base))
            .header("cookie", &owner.cookie)
            .header("x-forwarded-for", "invalid-ip")
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
        "malformed X-Forwarded-For (peer_ip == None) under trust_proxy_headers=true must fail closed even when admin_allowed_cidrs is empty"
    );
    let cfg0: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut ops_self_non_empty = cfg0["domains"]["ops_self"]["config_public"].clone();
    ops_self_non_empty["admin_allowed_cidrs"] = json!(["10.20.0.0/16"]);

    let put_lockout = owner
        .put_json(
            "/ops/v1/config/ops_self",
            json!({
                "expected_version": cfg0["domains"]["ops_self"]["version"],
                "config_public": ops_self_non_empty,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(
        put_lockout.status(),
        StatusCode::BAD_REQUEST,
        "saving admin_allowed_cidrs excluding current admin IP must fail before locking out session"
    );
    assert_eq!(
        put_lockout.json::<Value>().await.unwrap()["code"],
        "admin_cidr_self_lockout"
    );
    // Session remains completely usable after rejected self-lockout attempt.
    assert_eq!(owner.get("/ops/v1/overview").await.status(), StatusCode::OK);

    // Step 1: allow both 127.0.0.2/32 and 10.20.0.0/16 (v2) from 127.0.0.2
    let mut ops_self_both = ops_self_non_empty.clone();
    ops_self_both["admin_allowed_cidrs"] = json!(["127.0.0.2/32", "10.20.0.0/16"]);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/ops_self",
                json!({
                    "expected_version": 1,
                    "config_public": ops_self_both,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Step 2: narrow to `["10.20.0.0/16"]` (v3) via `X-Forwarded-For: 10.20.0.5`, then clear to `[]` in v4 (from 10.20.0.5 is rejected as self-lockout since empty=loopback-only; use v2 -> 127.0.0.1!).
    let put_v3 = http
        .put(format!("{}/ops/v1/config/ops_self", harness.admin_base))
        .header("cookie", &owner.cookie)
        .header("x-csrf-token", &owner.csrf)
        .header("x-forwarded-for", "10.20.0.5")
        .json(&json!({
            "expected_version": 2,
            "config_public": ops_self_non_empty,
            "secrets": {},
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_v3.status(), StatusCode::OK);

    // Roll back to v2 (`127.0.0.1/32 + 10.20.0.0/16`) from 10.20.0.5, then clear to `[]` (loopback-only) from 127.0.0.1
    let rb_v2 = http
        .post(format!(
            "{}/ops/v1/config/ops_self/rollback",
            harness.admin_base
        ))
        .header("cookie", &owner.cookie)
        .header("x-csrf-token", &owner.csrf)
        .header("x-forwarded-for", "10.20.0.5")
        .json(&json!({ "target_version": 2 }))
        .send()
        .await
        .unwrap();
    assert_eq!(rb_v2.status(), StatusCode::OK);

    let mut ops_self_empty = ops_self_non_empty.clone();
    ops_self_empty["admin_allowed_cidrs"] = json!([]);
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/ops_self",
                json!({
                    "expected_version": 4,
                    "config_public": ops_self_empty,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Rolling back from v5 (`[]`, loopback-only) to v3 (`["10.20.0.0/16"]`) from 127.0.0.1 MUST be rejected!
    let rb_lockout = owner
        .post_json(
            "/ops/v1/config/ops_self/rollback",
            json!({ "target_version": 3 }),
        )
        .await;
    assert_eq!(rb_lockout.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        rb_lockout.json::<Value>().await.unwrap()["code"],
        "admin_cidr_self_lockout"
    );

    // --- High #2: `ops_overview.storage.stale_leases` & `get_security_ops.storage_leases` match GC criteria and drop to 0 after GC ---
    let alice = register_customer(
        &http,
        &harness.public_base,
        "ocr2-alice@example.com",
        "AliceStrong#2026",
        "Alice Ocr2",
    )
    .await;
    let alice_ws = alice.workspaces[0].id;
    let alice_chan: Uuid = sqlx::query_scalar(
        "SELECT id FROM channels WHERE workspace_id = $1 AND kind = 'public' LIMIT 1",
    )
    .bind(alice_ws)
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();

    let mut presigned_ids = Vec::new();
    for name in ["expired-ticket.txt", "stale-lease.bin", "active-upload.bin"] {
        let resp = http
            .post(format!("{}/v1/files/presign", harness.public_base))
            .bearer_auth(&alice.token)
            .json(&json!({
                "workspace_id": alice_ws,
                "name": name,
                "mime": "application/octet-stream",
                "size": 128,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let p: PresignFileResponse = resp.json().await.unwrap();
        presigned_ids.push(p.file_id);
    }
    let expired_ticket_id = presigned_ids[0];
    let stale_lease_id = presigned_ids[1];
    let active_upload_id = presigned_ids[2];

    // 1) `expired_ticket_id`: never started uploading (`upload_started_at IS NULL`), presign expired 2m ago.
    sqlx::query("UPDATE files SET presign_expires_at = now() - interval '2 minutes' WHERE id = $1")
        .bind(expired_ticket_id)
        .execute(&harness.db.pool)
        .await
        .unwrap();
    // 2) `stale_lease_id`: upload started 6m ago (> 5m timeout), even though presign expires 10m in the future!
    sqlx::query(
        "UPDATE files
         SET upload_started_at = now() - interval '6 minutes',
             upload_lease = $2,
             presign_expires_at = now() + interval '10 minutes'
         WHERE id = $1",
    )
    .bind(stale_lease_id)
    .bind(Uuid::new_v4())
    .execute(&harness.db.pool)
    .await
    .unwrap();
    // 3) `active_upload_id`: upload started 1m ago (< 5m timeout).
    sqlx::query(
        "UPDATE files
         SET upload_started_at = now() - interval '1 minute',
             upload_lease = $2,
             presign_expires_at = now() + interval '14 minutes'
         WHERE id = $1",
    )
    .bind(active_upload_id)
    .bind(Uuid::new_v4())
    .execute(&harness.db.pool)
    .await
    .unwrap();

    let ov_before_gc: Value = owner.get("/ops/v1/overview").await.json().await.unwrap();
    assert_eq!(
        ov_before_gc["storage"]["stale_leases"].as_i64(),
        Some(1),
        "only the timed-out in-flight upload (not expired unstarted tickets) must count as stale_leases"
    );

    let sec_before_gc: Value = owner.get("/ops/v1/security").await.json().await.unwrap();
    let leases_before = sec_before_gc["storage_leases"].as_array().unwrap();
    assert_eq!(
        leases_before[0]["id"].as_str(),
        Some(stale_lease_id.to_string().as_str()),
        "stale_lease items must be ordered ahead of active/presigned/expired_ticket rows"
    );
    let state_of = |leases: &[Value], target: Uuid| -> String {
        leases
            .iter()
            .find(|l| l["id"].as_str() == Some(target.to_string().as_str()))
            .and_then(|l| l["state"].as_str())
            .unwrap()
            .to_string()
    };
    assert_eq!(state_of(leases_before, stale_lease_id), "stale_lease");
    assert_eq!(state_of(leases_before, active_upload_id), "uploading");
    assert_eq!(state_of(leases_before, expired_ticket_id), "expired_ticket");

    let gc_resp: Value = owner
        .post_json("/ops/v1/storage/gc", json!({}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(gc_resp["ok"], true);
    assert_eq!(gc_resp["reclaimed"], 1);
    assert_eq!(gc_resp["failed"], 0);

    let ov_after_gc: Value = owner.get("/ops/v1/overview").await.json().await.unwrap();
    assert_eq!(
        ov_after_gc["storage"]["stale_leases"].as_i64(),
        Some(0),
        "stale_leases metric must immediately drop to 0 once storage GC reclaims expired upload leases"
    );
    let sec_after_gc: Value = owner.get("/ops/v1/security").await.json().await.unwrap();
    let leases_after = sec_after_gc["storage_leases"].as_array().unwrap();
    assert_eq!(
        state_of(leases_after, stale_lease_id),
        "presigned",
        "reclaimed upload whose presign window has not yet expired transitions out of stale_lease"
    );

    // --- High #3: `list_workspaces` raw nullable overrides + upgrading tier without freezing old defaults + clearing `webhook_limit` / `msg_per_min_override` via explicit `null` ---
    let ws_list_0: Value = owner.get("/ops/v1/workspaces").await.json().await.unwrap();
    let ws0 = &ws_list_0["items"][0];
    assert_eq!(ws0["plan_tier"], "free");
    assert!(ws0["seat_limit"].is_null());
    assert!(ws0["seat_limit_override"].is_null());
    assert!(ws0["storage_quota_bytes_override"].is_null());
    assert!(ws0["max_upload_bytes_override"].is_null());
    assert!(ws0["webhook_limit_override"].is_null());
    assert!(ws0["msg_per_min_override"].is_null());

    // Upgrade `free` -> `pro` with all override fields `null` (exact payload submitted by drawer when no overrides are set).
    assert_eq!(
        owner
            .put_json(
                &format!("/ops/v1/workspaces/{alice_ws}/quota"),
                json!({
                    "plan_tier": "pro",
                    "seat_limit": null,
                    "storage_quota_gb": null,
                    "max_upload_mb": null,
                    "webhook_limit": null,
                    "msg_per_min_override": null,
                    "ticket_id": "FIN-UPGRADE-PRO",
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let ws_list_pro: Value = owner.get("/ops/v1/workspaces").await.json().await.unwrap();
    let ws_pro = &ws_list_pro["items"][0];
    assert_eq!(ws_pro["plan_tier"], "pro");
    assert!(ws_pro["seat_limit"].is_null());
    assert_eq!(ws_pro["storage_quota_bytes"], 100_i64 * 1024 * 1024 * 1024);
    assert_eq!(ws_pro["max_upload_bytes"], 250_i64 * 1024 * 1024);
    assert_eq!(ws_pro["webhook_limit"], 50);
    assert!(ws_pro["seat_limit_override"].is_null());
    assert!(ws_pro["webhook_limit_override"].is_null());

    // Set `webhook_limit = 0` (disable webhooks for this tenant) and `msg_per_min_override = 7`.
    assert_eq!(
        owner
            .put_json(
                &format!("/ops/v1/workspaces/{alice_ws}/quota"),
                json!({
                    "plan_tier": "pro",
                    "seat_limit": null,
                    "storage_quota_gb": null,
                    "max_upload_mb": null,
                    "webhook_limit": 0,
                    "msg_per_min_override": 7,
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Webhook creation must be blocked when `webhook_limit == 0`!
    let blocked_wh = http
        .post(format!(
            "{}/v1/channels/{alice_chan}/webhooks",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "ZeroAllowedBot" }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_wh.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        blocked_wh.json::<Value>().await.unwrap()["code"],
        "webhook_limit"
    );

    // Partial update OMITTING `webhook_limit` & `msg_per_min_override` MUST preserve `0` and `7`.
    assert_eq!(
        owner
            .put_json(
                &format!("/ops/v1/workspaces/{alice_ws}/quota"),
                json!({
                    "plan_tier": "pro",
                    "seat_limit": 150,
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let ws_list_partial: Value = owner.get("/ops/v1/workspaces").await.json().await.unwrap();
    let ws_partial = &ws_list_partial["items"][0];
    assert_eq!(ws_partial["seat_limit"], 150);
    assert_eq!(ws_partial["seat_limit_override"], 150);
    assert_eq!(ws_partial["webhook_limit"], 0);
    assert_eq!(ws_partial["webhook_limit_override"], 0);
    assert_eq!(ws_partial["msg_per_min"], 7);
    assert_eq!(ws_partial["msg_per_min_override"], 7);

    // Explicit `"webhook_limit": null, "msg_per_min_override": null` MUST clear overrides back to `NULL` (restoring Pro's 30 webhooks!).
    assert_eq!(
        owner
            .put_json(
                &format!("/ops/v1/workspaces/{alice_ws}/quota"),
                json!({
                    "plan_tier": "pro",
                    "seat_limit": null,
                    "storage_quota_gb": null,
                    "max_upload_mb": null,
                    "webhook_limit": null,
                    "msg_per_min_override": null,
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let ws_list_cleared: Value = owner.get("/ops/v1/workspaces").await.json().await.unwrap();
    let ws_cleared = &ws_list_cleared["items"][0];
    assert!(ws_cleared["seat_limit"].is_null());
    assert!(ws_cleared["seat_limit_override"].is_null());
    assert_eq!(ws_cleared["webhook_limit"], 50);
    assert!(ws_cleared["webhook_limit_override"].is_null());
    assert!(ws_cleared["msg_per_min_override"].is_null());

    // Creating a webhook now succeeds again under inherited Pro quota (30)!
    let created_wh = http
        .post(format!(
            "{}/v1/channels/{alice_chan}/webhooks",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "RestoredProBot" }))
        .send()
        .await
        .unwrap();
    assert_eq!(created_wh.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn direct_s3_presign_upload_complete_fallback_and_gc() {
    let harness =
        DualPortHarness::boot_with_options("development", true, OAuthConfig::default()).await;
    let owner = AdminClient::setup_dev_owner_proxied(
        &harness.admin_base,
        "direct-s3-owner@oarchat.com",
        "DirectS3Owner#26",
        "127.0.0.2",
    )
    .await;
    let http = reqwest::Client::new();

    // Local disk mock S3 server supporting both SigV4 header-signed backend
    // calls (HEAD/GET/PUT/DELETE) and SigV4 query-signed direct client PUTs.
    #[derive(Clone)]
    struct DirectMockS3 {
        objects: Arc<tokio::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>,
    }
    let mock_s3 = DirectMockS3 {
        objects: Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::new())),
    };
    let s3_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s3_addr = s3_listener.local_addr().unwrap();
    let s3_state = mock_s3.clone();
    let s3_app = Router::new()
        .route(
            "/{bucket}/{key}",
            axum::routing::put(
                |State(st): State<DirectMockS3>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>,
                 axum::extract::Query(query): axum::extract::Query<
                     std::collections::HashMap<String, String>,
                 >,
                 headers: HeaderMap,
                 body: axum::body::Bytes| async move {
                    let header_signed = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|v| v.starts_with("AWS4-HMAC-SHA256 "));
                    let query_signed = query.get("X-Amz-Algorithm").map(String::as_str)
                        == Some("AWS4-HMAC-SHA256")
                        && query
                            .get("X-Amz-SignedHeaders")
                            .map(String::as_str)
                            == Some("content-length;content-type;host;x-amz-checksum-sha256")
                        && headers.contains_key("content-type")
                        && query
                            .get("X-Amz-Signature")
                            .is_some_and(|sig| sig.len() == 64);
                    if !header_signed && !query_signed {
                        return StatusCode::FORBIDDEN;
                    }
                    if query_signed {
                        let expected_b64 = headers
                            .get("x-amz-checksum-sha256")
                            .and_then(|v| v.to_str().ok())
                            .map(str::trim);
                        let actual_hex = oarchat_server::files::checksum_hex(&body);
                        let actual_b64 =
                            oarchat_server::storage::sha256_hex_to_base64(&actual_hex).ok();
                        if expected_b64.is_none() || expected_b64 != actual_b64.as_deref() {
                            return StatusCode::BAD_REQUEST;
                        }
                    }
                    st.objects
                        .lock()
                        .await
                        .insert(format!("{bucket}/{key}"), body.to_vec());
                    StatusCode::OK
                },
            )
            .get(
                |State(st): State<DirectMockS3>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>| async move {
                    use axum::response::IntoResponse as _;
                    match st.objects.lock().await.get(&format!("{bucket}/{key}")).cloned() {
                        Some(bytes) => (StatusCode::OK, bytes).into_response(),
                        None => StatusCode::NOT_FOUND.into_response(),
                    }
                },
            )
            .head(
                |State(st): State<DirectMockS3>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>,
                 headers: HeaderMap| async move {
                    use axum::response::IntoResponse as _;
                    let signed_headers = headers
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|auth| auth.split("SignedHeaders=").nth(1))
                        .and_then(|rest| rest.split(", Signature=").next())
                        .map(|s| s.split(';').collect::<Vec<_>>());
                    let Some(signed) = signed_headers else {
                        return StatusCode::FORBIDDEN.into_response();
                    };
                    if headers
                        .keys()
                        .any(|k| k.as_str().starts_with("x-amz-") && !signed.contains(&k.as_str()))
                    {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    match st.objects.lock().await.get(&format!("{bucket}/{key}")) {
                        Some(bytes) => {
                            let hex = oarchat_server::files::checksum_hex(bytes);
                            let b64 = oarchat_server::storage::sha256_hex_to_base64(&hex).unwrap();
                            (
                                StatusCode::OK,
                                [
                                    (
                                        axum::http::header::CONTENT_LENGTH,
                                        bytes.len().to_string(),
                                    ),
                                    (axum::http::header::ETAG, "\"mock-etag\"".to_string()),
                                    (
                                        axum::http::header::HeaderName::from_static(
                                            "x-amz-checksum-sha256",
                                        ),
                                        b64,
                                    ),
                                ],
                            )
                                .into_response()
                        }
                        None => StatusCode::NOT_FOUND.into_response(),
                    }
                },
            )
            .delete(
                |State(st): State<DirectMockS3>,
                 axum::extract::Path((bucket, key)): axum::extract::Path<(String, String)>| async move {
                    st.objects.lock().await.remove(&format!("{bucket}/{key}"));
                    StatusCode::NO_CONTENT
                },
            ),
        )
        .with_state(s3_state);
    let _s3_task = tokio::spawn(async move {
        let _ = axum::serve(s3_listener, s3_app).await;
    });

    // Switch live storage to mock S3.
    let cfg_s: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut st_pub = cfg_s["domains"]["storage"]["config_public"].clone();
    st_pub["backend"] = json!("s3");
    st_pub["endpoint"] = json!(format!("http://{s3_addr}"));
    st_pub["bucket"] = json!("direct-s3-bucket");
    st_pub["region"] = json!("us-east-1");
    st_pub["access_key_id"] = json!("AKIA_DIRECT");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/storage",
                json!({
                    "expected_version": cfg_s["domains"]["storage"]["version"],
                    "config_public": st_pub,
                    "secrets": { "s3_secret_access_key": "direct_s3_secret_key_2026" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    let alice = register_customer(
        &http,
        &harness.public_base,
        "direct-s3-alice@example.com",
        "AliceDirect#2026",
        "Alice Direct",
    )
    .await;
    let ws_id = alice.workspaces[0].id;

    // Generate a valid 32x16 PNG in memory.
    let mut img = image::RgbaImage::new(32, 16);
    for pixel in img.pixels_mut() {
        *pixel = image::Rgba([42, 128, 220, 255]);
    }
    let mut png_bytes = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    let png_checksum = oarchat_server::files::checksum_hex(&png_bytes);

    // 1. Direct S3 happy path: presign -> direct PUT -> POST /complete -> download + async prewarm.
    let presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "hero.png",
            "mime": "image/png",
            "size": png_bytes.len(),
            "checksum": png_checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let direct_url = presign
        .direct_upload_url
        .as_deref()
        .expect("S3 presign must return direct_upload_url");
    let direct_lease = presign
        .direct_upload_lease
        .expect("S3 presign must return direct_upload_lease");
    let expected_checksum_b64 =
        oarchat_server::storage::sha256_hex_to_base64(&png_checksum).unwrap();
    assert!(direct_url.contains(
        "X-Amz-SignedHeaders=content-length%3Bcontent-type%3Bhost%3Bx-amz-checksum-sha256"
    ));
    assert_eq!(
        presign
            .direct_upload_headers
            .as_ref()
            .and_then(|h| h.get("content-type"))
            .map(String::as_str),
        Some("image/png")
    );
    assert_eq!(
        presign
            .direct_upload_headers
            .as_ref()
            .and_then(|h| h.get("x-amz-checksum-sha256"))
            .map(String::as_str),
        Some(expected_checksum_b64.as_str())
    );

    // Completing BEFORE the bytes reach S3 MUST fail with `upload_incomplete`.
    let premature = http
        .post(format!(
            "{}/v1/files/{}/complete",
            harness.public_base, presign.file_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "lease": direct_lease, "width": 32, "height": 16 }))
        .send()
        .await
        .unwrap();
    assert_eq!(premature.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        premature.json::<Value>().await.unwrap()["code"],
        "upload_incomplete"
    );

    // Tampered direct PUT with wrong bytes for signed x-amz-checksum-sha256 is rejected at the S3 edge.
    let mut tampered_bytes = png_bytes.clone();
    tampered_bytes[0] ^= 0xff;
    let tampered_put = http
        .put(direct_url)
        .header(reqwest::header::CONTENT_LENGTH, tampered_bytes.len())
        .header(reqwest::header::CONTENT_TYPE, "image/png")
        .header("x-amz-checksum-sha256", &expected_checksum_b64)
        .body(tampered_bytes)
        .send()
        .await
        .unwrap();
    assert_eq!(tampered_put.status(), StatusCode::BAD_REQUEST);

    // Direct client PUT directly to S3 (no Bearer token!).
    let s3_put = http
        .put(direct_url)
        .header(reqwest::header::CONTENT_LENGTH, png_bytes.len())
        .header(reqwest::header::CONTENT_TYPE, "image/png")
        .header("x-amz-checksum-sha256", &expected_checksum_b64)
        .body(png_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(s3_put.status(), StatusCode::OK);

    // Confirm via lightweight POST /v1/files/{id}/complete.
    let complete = http
        .post(format!(
            "{}/v1/files/{}/complete",
            harness.public_base, presign.file_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "lease": direct_lease, "width": 32, "height": 16 }))
        .send()
        .await
        .unwrap();
    assert_eq!(complete.status(), StatusCode::OK);
    let complete_body: Value = complete.json().await.unwrap();
    assert_eq!(complete_body["ok"], true);
    assert_eq!(complete_body["file_id"], presign.file_id.to_string());
    assert_eq!(complete_body["size"], png_bytes.len());
    assert_eq!(complete_body["width"], 32);
    assert_eq!(complete_body["height"], 16);
    assert!(
        complete_body["thumbhash"]
            .as_str()
            .is_some_and(|v| !v.is_empty()),
        "small raster direct upload must return inline thumbhash immediately on complete"
    );

    // Idempotent retry with the SAME lease returns 200 OK with persisted DB metadata.
    let retry_same_lease = http
        .post(format!(
            "{}/v1/files/{}/complete",
            harness.public_base, presign.file_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "lease": direct_lease }))
        .send()
        .await
        .unwrap();
    assert_eq!(retry_same_lease.status(), StatusCode::OK);
    let retry_body: Value = retry_same_lease.json().await.unwrap();
    assert_eq!(retry_body["ok"], true);
    assert_eq!(retry_body["file_id"], presign.file_id.to_string());
    assert_eq!(retry_body["size"], png_bytes.len());
    assert_eq!(retry_body["checksum"], png_checksum);
    assert_eq!(retry_body["width"], 32);
    assert_eq!(retry_body["height"], 16);
    assert_eq!(retry_body["thumbhash"], complete_body["thumbhash"]);

    // Verify GET /v1/files/{id}/download-url for safe raster PNG returns signed response-content-disposition + response-content-type,
    // while active web content (HTML/SVG) returns direct_url: None so it MUST flow through backend nosniff + sandbox CSP!
    let png_dl: Value = http
        .get(format!(
            "{}/v1/files/{}/download-url",
            harness.public_base, presign.file_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let png_direct_get = png_dl["direct_url"]
        .as_str()
        .expect("same-region safe PNG must return direct_url");
    assert!(png_direct_get.contains("response-content-disposition=inline"));
    assert!(png_direct_get.contains("response-content-type=image%2Fpng"));

    let html_bytes = b"<html><script>alert(1)</script></html>".to_vec();
    let html_checksum = oarchat_server::files::checksum_hex(&html_bytes);
    let html_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "phish.html",
            "mime": "text/html",
            "size": html_bytes.len(),
            "checksum": html_checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        html_presign
            .direct_upload_headers
            .as_ref()
            .and_then(|h| h.get("content-type"))
            .map(String::as_str),
        Some("application/octet-stream"),
        "presign PUT for HTML must force signed content-type application/octet-stream"
    );
    let html_put_url = html_presign.direct_upload_url.as_deref().unwrap();
    let html_b64 = oarchat_server::storage::sha256_hex_to_base64(&html_checksum).unwrap();
    assert_eq!(
        http.put(html_put_url)
            .header(reqwest::header::CONTENT_LENGTH, html_bytes.len())
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .header("x-amz-checksum-sha256", &html_b64)
            .body(html_bytes)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!(
            "{}/v1/files/{}/complete",
            harness.public_base, html_presign.file_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "lease": html_presign.direct_upload_lease.unwrap() }))
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );
    let html_dl: Value = http
        .get(format!(
            "{}/v1/files/{}/download-url",
            harness.public_base, html_presign.file_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        html_dl["direct_url"].is_null(),
        "active HTML payload must NOT receive a direct object-storage URL: {html_dl}"
    );
    let html_proxy_resp = http
        .get(format!(
            "{}/v1/files/{}",
            harness.public_base, html_presign.file_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    assert_eq!(html_proxy_resp.status(), StatusCode::OK);
    assert_eq!(
        html_proxy_resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/octet-stream")
    );
    assert!(
        html_proxy_resp
            .headers()
            .get(reqwest::header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("attachment"))
    );
    assert_eq!(
        html_proxy_resp
            .headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert_eq!(
        html_proxy_resp
            .headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("default-src 'none'; sandbox")
    );

    // Duplicate complete with a DIFFERENT/stale lease still returns 409 file_already_uploaded.
    let dup_other_lease = http
        .post(format!(
            "{}/v1/files/{}/complete",
            harness.public_base, presign.file_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "lease": Uuid::new_v4() }))
        .send()
        .await
        .unwrap();
    assert_eq!(dup_other_lease.status(), StatusCode::CONFLICT);
    assert_eq!(
        dup_other_lease.json::<Value>().await.unwrap()["code"],
        "file_already_uploaded"
    );

    // Download returns exact PNG bytes.
    let dl = http
        .get(format!(
            "{}/v1/files/{}",
            harness.public_base, presign.file_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    assert_eq!(dl.status(), StatusCode::OK);
    assert_eq!(dl.bytes().await.unwrap().as_ref(), png_bytes.as_slice());

    // Async prewarm generates WebP thumbnail & backfills thumbhash in DB.
    let mut backfilled_thumbhash: Option<String> = None;
    for _ in 0..40 {
        backfilled_thumbhash =
            sqlx::query_scalar::<_, Option<String>>("SELECT thumbhash FROM files WHERE id = $1")
                .bind(presign.file_id)
                .fetch_one(&harness.db.pool)
                .await
                .unwrap();
        if backfilled_thumbhash.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        backfilled_thumbhash
            .as_deref()
            .is_some_and(|v| !v.is_empty()),
        "async prewarm must backfill thumbhash after direct S3 complete"
    );

    // 2. Size mismatch guard: uploading wrong byte count to S3 is rejected and deleted.
    let mismatch_expected_bytes = vec![7u8; 100];
    let mismatch_checksum = oarchat_server::files::checksum_hex(&mismatch_expected_bytes);
    let mismatch_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "mismatch.bin",
            "mime": "application/octet-stream",
            "size": 100,
            "checksum": mismatch_checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mismatch_lease = mismatch_presign.direct_upload_lease.unwrap();
    let mismatch_key = format!(
        "direct-s3-bucket/{}-{}",
        mismatch_presign.file_id, mismatch_lease
    );
    mock_s3
        .objects
        .lock()
        .await
        .insert(mismatch_key.clone(), vec![7u8; 12]);
    assert!(mock_s3.objects.lock().await.contains_key(&mismatch_key));
    let bad_complete = http
        .post(format!(
            "{}/v1/files/{}/complete",
            harness.public_base, mismatch_presign.file_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "lease": mismatch_lease }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_complete.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_complete.json::<Value>().await.unwrap()["code"],
        "file_size_mismatch"
    );
    assert!(
        !mock_s3.objects.lock().await.contains_key(&mismatch_key),
        "mismatched S3 object must be deleted immediately on rejection"
    );

    // 2b. Checksum mismatch guard at complete: right size but wrong bytes in S3 is rejected and deleted.
    mock_s3
        .objects
        .lock()
        .await
        .insert(mismatch_key.clone(), vec![8u8; 100]);
    let bad_checksum_complete = http
        .post(format!(
            "{}/v1/files/{}/complete",
            harness.public_base, mismatch_presign.file_id
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "lease": mismatch_lease }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_checksum_complete.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_checksum_complete.json::<Value>().await.unwrap()["code"],
        "checksum_invalid"
    );
    assert!(
        !mock_s3.objects.lock().await.contains_key(&mismatch_key),
        "checksum-mismatched S3 object must be deleted immediately on rejection"
    );

    // 2c. Presign without a client checksum safely withholds direct_upload_url (falls back to relay).
    let no_checksum_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "legacy-no-checksum.bin",
            "mime": "application/octet-stream",
            "size": 16,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(no_checksum_presign.direct_upload_url.is_none());
    assert!(no_checksum_presign.direct_upload_lease.is_none());

    // 3. Seamless fallback to backend relay (`PUT /v1/files/{id}/content`) even when
    //    `presign` already issued a direct lease (and cleans up any partial direct object!).
    let fallback_bytes = b"fallback-relay-payload".to_vec();
    let fallback_checksum = oarchat_server::files::checksum_hex(&fallback_bytes);
    let fb_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "fallback.txt",
            "mime": "text/plain",
            "size": fallback_bytes.len(),
            "checksum": fallback_checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let fb_direct_lease = fb_presign.direct_upload_lease.unwrap();
    let fb_direct_key = format!(
        "direct-s3-bucket/{}-{}",
        fb_presign.file_id, fb_direct_lease
    );
    // Simulate a stray partial direct object left behind before fallback.
    mock_s3
        .objects
        .lock()
        .await
        .insert(fb_direct_key.clone(), b"partial".to_vec());

    let relay_put = http
        .put(format!("{}{}", harness.public_base, fb_presign.upload_url))
        .bearer_auth(&alice.token)
        .header("content-type", "text/plain")
        .header("x-checksum-sha256", &fallback_checksum)
        .body(fallback_bytes.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(relay_put.status(), StatusCode::OK);
    assert!(
        !mock_s3.objects.lock().await.contains_key(&fb_direct_key),
        "relay fallback must delete superseded direct-lease S3 object"
    );
    let fb_dl = http
        .get(format!(
            "{}/v1/files/{}",
            harness.public_base, fb_presign.file_id
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap();
    assert_eq!(fb_dl.status(), StatusCode::OK);
    assert_eq!(
        fb_dl.bytes().await.unwrap().as_ref(),
        fallback_bytes.as_slice()
    );

    // 4. Abandoned direct S3 upload whose presign expired is reclaimed by GC.
    let abandoned_bytes = vec![9u8; 16];
    let abandoned_checksum = oarchat_server::files::checksum_hex(&abandoned_bytes);
    let abandoned_checksum_b64 =
        oarchat_server::storage::sha256_hex_to_base64(&abandoned_checksum).unwrap();
    let abandoned_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "abandoned.bin",
            "mime": "application/octet-stream",
            "size": 16,
            "checksum": abandoned_checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ab_lease = abandoned_presign.direct_upload_lease.unwrap();
    let ab_key = format!(
        "direct-s3-bucket/{}-{}",
        abandoned_presign.file_id, ab_lease
    );
    assert_eq!(
        http.put(abandoned_presign.direct_upload_url.as_deref().unwrap())
            .header(reqwest::header::CONTENT_LENGTH, abandoned_bytes.len())
            .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
            .header("x-amz-checksum-sha256", &abandoned_checksum_b64)
            .body(abandoned_bytes)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert!(mock_s3.objects.lock().await.contains_key(&ab_key));
    sqlx::query("UPDATE files SET presign_expires_at = now() - interval '1 minute' WHERE id = $1")
        .bind(abandoned_presign.file_id)
        .execute(&harness.db.pool)
        .await
        .unwrap();

    // Admin Console overview & security endpoints must count and classify expired
    // abandoned direct-S3 leases as `stale_lease`, and manual `/ops/v1/storage/gc`
    // must reclaim them.
    let ov_before_gc: Value = owner.get("/ops/v1/overview").await.json().await.unwrap();
    assert!(
        ov_before_gc["storage"]["stale_leases"]
            .as_i64()
            .unwrap_or(0)
            >= 1,
        "expired abandoned direct S3 lease must appear in overview stale_leases"
    );
    let sec_before_gc: Value = owner.get("/ops/v1/security").await.json().await.unwrap();
    let direct_lease_entry = sec_before_gc["storage_leases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"].as_str() == Some(&abandoned_presign.file_id.to_string()))
        .expect("abandoned direct S3 lease must appear in /ops/v1/security storage_leases");
    assert_eq!(direct_lease_entry["state"], "stale_lease");

    let manual_gc = owner.post_json("/ops/v1/storage/gc", json!({})).await;
    assert_eq!(manual_gc.status(), StatusCode::OK);
    let manual_gc_body: Value = manual_gc.json().await.unwrap();
    assert!(
        manual_gc_body["reclaimed"].as_u64().unwrap_or(0) >= 1,
        "manual /ops/v1/storage/gc must reclaim expired abandoned direct S3 upload: {manual_gc_body}"
    );
    assert!(
        !mock_s3.objects.lock().await.contains_key(&ab_key),
        "expired abandoned direct upload object must be reclaimed from S3 by manual GC"
    );
    let ov_after_gc: Value = owner.get("/ops/v1/overview").await.json().await.unwrap();
    assert_eq!(ov_after_gc["storage"]["stale_leases"].as_i64(), Some(0));

    // Periodic sweeper (`cleanup_stale_uploads_for_state`) also reclaims expired direct leases.
    let abandoned2_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "abandoned-sweeper.bin",
            "mime": "application/octet-stream",
            "size": 16,
            "checksum": abandoned_checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ab2_key = format!(
        "direct-s3-bucket/{}-{}",
        abandoned2_presign.file_id,
        abandoned2_presign.direct_upload_lease.unwrap()
    );
    mock_s3
        .objects
        .lock()
        .await
        .insert(ab2_key.clone(), vec![9u8; 16]);
    sqlx::query("UPDATE files SET presign_expires_at = now() - interval '1 minute' WHERE id = $1")
        .bind(abandoned2_presign.file_id)
        .execute(&harness.db.pool)
        .await
        .unwrap();

    let reclaimed = oarchat_server::files::cleanup_stale_uploads_for_state(&harness.state)
        .await
        .unwrap();
    assert!(reclaimed >= 1);
    assert!(
        !mock_s3.objects.lock().await.contains_key(&ab2_key),
        "expired abandoned direct upload object must be reclaimed from S3"
    );

    // 5. Re-issuing a direct lease on an unfinished file records `superseded_object_key`
    //    so the previous lease's object is cleaned up instead of orphaned, AND
    //    large direct uploads extend `presign_expires_at` beyond the default 15m TTL.
    let large_size: i64 = 16 * 1024 * 1024; // 16 MiB (within free plan 20 MiB cap, +128s transfer window)
    let large_checksum = oarchat_server::files::checksum_hex(b"large-direct-upload-placeholder");
    let before_large_presign = chrono::Utc::now();
    let large_presign: PresignFileResponse = http
        .post(format!("{}/v1/files/presign", harness.public_base))
        .bearer_auth(&alice.token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "large-video.bin",
            "mime": "application/octet-stream",
            "size": large_size,
            "checksum": large_checksum,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let first_lease = large_presign.direct_upload_lease.unwrap();
    let first_key = format!("{}-{}", large_presign.file_id, first_lease);
    assert!(
        large_presign.expires_at >= before_large_presign + chrono::Duration::seconds(900 + 120),
        "large direct upload must extend presign_expires_at beyond default 15m TTL: got {}",
        large_presign.expires_at
    );
    // Simulate a stray uploaded object under the first direct lease, then re-issue a lease.
    mock_s3.objects.lock().await.insert(
        format!("direct-s3-bucket/{first_key}"),
        b"stray-first".to_vec(),
    );
    let renewed = oarchat_server::files::prepare_direct_upload_lease(
        &harness.db.pool,
        large_presign.file_id,
        alice.user.id,
        15,
    )
    .await
    .unwrap();
    assert_eq!(
        renewed.superseded_object_key.as_deref(),
        Some(first_key.as_str()),
        "re-issuing a direct upload lease must expose the superseded object key for cleanup"
    );
    let storage = harness
        .state
        .resolve_storage_for_location(&renewed.storage_location)
        .await
        .unwrap();
    storage
        .delete(renewed.superseded_object_key.as_deref().unwrap())
        .await
        .unwrap();
    assert!(
        !mock_s3
            .objects
            .lock()
            .await
            .contains_key(&format!("direct-s3-bucket/{first_key}")),
        "superseded direct-lease S3 object must be deleted cleanly"
    );
}

#[tokio::test]
async fn security_audit_webhook_dos_ws_query_token_metrics_and_login_hardening() {
    let harness =
        DualPortHarness::boot_with_options("development", true, OAuthConfig::default()).await;
    let http = reqwest::Client::new();
    let alice = register_customer(
        &http,
        &harness.public_base,
        "sec-hardening@oarchat.io",
        "SecHardening#2026",
        "Sec Alice",
    )
    .await;
    let ws_id = alice.workspaces[0].id;
    let channels: Vec<ChannelDto> = http
        .get(format!(
            "{}/v1/workspaces/{ws_id}/channels",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let chan_id = channels[0].id;

    // 1. Unauthenticated deeply nested JSON to invalid webhook token returns 404 BEFORE JSON parse (zero stack overflow)
    let deep_payload = format!("{}1{}", "[".repeat(600), "]".repeat(600));
    let unauth_dos = http
        .post(format!(
            "{}/v1/hooks/nonexistent-token-abc",
            harness.public_base
        ))
        .header("content-type", "application/json")
        .body(deep_payload.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(unauth_dos.status(), StatusCode::NOT_FOUND);

    // Valid webhook token also rejects deeply nested JSON safely with 400 webhook_json_too_deep
    let hook_resp: Value = http
        .post(format!(
            "{}/v1/channels/{chan_id}/webhooks",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "name": "DoS Guard Hook" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let hook_token = hook_resp["token"].as_str().unwrap();
    let valid_dos = http
        .post(format!("{}/v1/hooks/{hook_token}", harness.public_base))
        .header("content-type", "application/json")
        .body(deep_payload)
        .send()
        .await
        .unwrap();
    assert_eq!(valid_dos.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        valid_dos.json::<Value>().await.unwrap()["code"],
        "webhook_payload_too_deep"
    );

    // 2. WebSocket rejects ?token= query parameter (401 ws_query_token_forbidden), accepts Bearer header & subprotocol
    use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
    let query_ws_err = connect_async(format!("{}/v1/ws?token={}", harness.public_ws, alice.token))
        .await
        .expect_err("query token WS must be rejected");
    let err_str = format!("{query_ws_err}");
    assert!(
        err_str.contains("401"),
        "expected HTTP 401 for ?token= WS upgrade, got: {err_str}"
    );

    let (mut ws_hdr, _) = connect_async(ws_bearer_req(&harness.public_ws, &alice.token))
        .await
        .expect("Authorization Bearer WS must succeed");
    let _ = ws_hdr.close(None).await;

    let mut sub_req = format!("{}/v1/ws?v=2", harness.public_ws)
        .into_client_request()
        .unwrap();
    sub_req.headers_mut().insert(
        "sec-websocket-protocol",
        format!("oarchat.v2, oarchat-bearer.{}", alice.token)
            .parse()
            .unwrap(),
    );
    let (mut ws_sub, _) = connect_async(sub_req)
        .await
        .expect("Sec-WebSocket-Protocol oarchat-bearer WS must succeed");
    let _ = ws_sub.close(None).await;

    // 3. /metrics rejects non-loopback client IP, allows loopback, and leaks ZERO channel UUIDs!
    assert_eq!(
        http.post(format!(
            "{}/v1/channels/{chan_id}/messages",
            harness.public_base
        ))
        .bearer_auth(&alice.token)
        .json(&json!({ "text": "metrics check", "client_msg_id": Uuid::new_v4() }))
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::CREATED
    );
    let metrics_ext = http
        .get(format!("{}/metrics", harness.public_base))
        .header("X-Forwarded-For", "198.51.100.42")
        .send()
        .await
        .unwrap();
    assert_eq!(metrics_ext.status(), StatusCode::FORBIDDEN);
    let metrics_local = http
        .get(format!("{}/metrics", harness.public_base))
        .header("X-Forwarded-For", "127.0.0.1")
        .send()
        .await
        .unwrap();
    assert_eq!(metrics_local.status(), StatusCode::OK);
    let metrics_body = metrics_local.text().await.unwrap();
    assert!(metrics_body.contains("oarchat_messages_created_total 1"));
    assert!(!metrics_body.contains(&chan_id.to_string()));
    assert!(!metrics_body.contains("channel="));

    // 4. Per-account login rate limit blocks distributed credential stuffing across distinct IPs
    //    WITHOUT locking out the legitimate account owner logging in from a known session IP.
    let alice_known_ip = "203.0.113.10";
    assert_eq!(
        http.post(format!("{}/v1/auth/login", harness.public_base))
            .header("X-Forwarded-For", alice_known_ip)
            .json(&json!({
                "email": "sec-hardening@oarchat.io",
                "password": "SecHardening#2026",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK,
        "legitimate owner login from known IP must succeed and establish known session IP"
    );

    let mut hit_429 = false;
    for i in 1..=25u8 {
        let resp = http
            .post(format!("{}/v1/auth/login", harness.public_base))
            .header("X-Forwarded-For", format!("198.51.100.{i}"))
            .json(&json!({
                "email": "sec-hardening@oarchat.io",
                "password": "WrongPassword#999",
            }))
            .send()
            .await
            .unwrap();
        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            hit_429 = true;
            break;
        }
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }
    assert!(
        hit_429,
        "per-account login rate limiter must trigger 429 even when source IP rotates on every attempt"
    );
    // An additional unknown IP must be blocked immediately before password verification.
    assert_eq!(
        http.post(format!("{}/v1/auth/login", harness.public_base))
            .header("X-Forwarded-For", "198.51.100.99")
            .json(&json!({
                "email": "sec-hardening@oarchat.io",
                "password": "SecHardening#2026",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::TOO_MANY_REQUESTS,
        "unknown IP must stay throttled while login_account is under credential-stuffing attack"
    );
    // Legitimate owner on her known session IP is NOT locked out by the external attacker.
    assert_eq!(
        http.post(format!("{}/v1/auth/login", harness.public_base))
            .header("X-Forwarded-For", alice_known_ip)
            .json(&json!({
                "email": "sec-hardening@oarchat.io",
                "password": "SecHardening#2026",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK,
        "legitimate owner on a known recent session IP must not be locked out by attacker failed logins"
    );

    // 5. Plan downgrade reversibly suspends excess webhooks (`quota_suspended_at`, NOT `revoked_at`),
    //    and upgrading back automatically restores delivery on the exact same webhook URLs.
    let plans_cfg = harness.state.runtime.load().plans.clone();
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, plan_source, webhook_limit)
         VALUES ($1, 'team', 'manual', 5)
         ON CONFLICT (workspace_id) DO UPDATE SET plan_tier = 'team', webhook_limit = 5",
    )
    .bind(ws_id)
    .execute(&harness.db.pool)
    .await
    .unwrap();
    let mut wh_urls = Vec::new();
    for idx in 1..=3 {
        let resp = http
            .post(format!(
                "{}/v1/channels/{chan_id}/webhooks",
                harness.public_base
            ))
            .bearer_auth(&alice.token)
            .json(&json!({ "name": format!("ci-hook-{idx}") }))
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let created: oarchat_protocol::CreatedWebhookDto = resp.json().await.unwrap();
        wh_urls.push(created.url);
    }
    // Downgrade webhook limit to 1 -> oldest 2 webhooks suspended, newest stays active.
    sqlx::query("UPDATE workspace_quotas SET webhook_limit = 1 WHERE workspace_id = $1")
        .bind(ws_id)
        .execute(&harness.db.pool)
        .await
        .unwrap();
    let mut tx_down = harness.db.pool.begin().await.unwrap();
    let suspended_cnt = oarchat_server::webhooks::enforce_workspace_webhook_limit_in_tx(
        &mut tx_down,
        ws_id,
        &plans_cfg,
    )
    .await
    .unwrap();
    tx_down.commit().await.unwrap();
    assert!(suspended_cnt >= 2);
    let revoked_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM incoming_webhooks WHERE workspace_id = $1 AND revoked_at IS NOT NULL",
    )
    .bind(ws_id)
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert_eq!(
        revoked_cnt, 0,
        "downgrade must suspend via quota_suspended_at, never permanently set revoked_at"
    );
    assert_eq!(
        http.post(&wh_urls[0])
            .json(&json!({ "text": "blocked while downgraded" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND,
        "quota-suspended excess webhook must return 404 while downgraded"
    );
    // Upgrade webhook limit back to 5 -> suspended webhooks automatically restored!
    sqlx::query("UPDATE workspace_quotas SET webhook_limit = 5 WHERE workspace_id = $1")
        .bind(ws_id)
        .execute(&harness.db.pool)
        .await
        .unwrap();
    let mut tx_up = harness.db.pool.begin().await.unwrap();
    let _ = oarchat_server::webhooks::enforce_workspace_webhook_limit_in_tx(
        &mut tx_up, ws_id, &plans_cfg,
    )
    .await
    .unwrap();
    tx_up.commit().await.unwrap();
    assert_eq!(
        http.post(&wh_urls[0])
            .json(&json!({ "text": "restored after upgrade" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK,
        "previously quota-suspended webhook must resume working after plan upgrade"
    );
}

#[tokio::test]
async fn security_audit_platform_ban_isolation_and_four_eyes_recovery() {
    let harness = DualPortHarness::boot().await;
    let http = reqwest::Client::new();
    let owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "fe-owner@oarchat.com",
        "FeOwnerStrong#26",
    )
    .await;

    // Create two support operators to test strict four-eyes + owner-approval enforcement
    for (email, name) in [
        ("fe-support1@oarchat.com", "Support One"),
        ("fe-support2@oarchat.com", "Support Two"),
    ] {
        assert_eq!(
            owner
                .post_json(
                    "/ops/v1/operators",
                    json!({
                        "email": email,
                        "display_name": name,
                        "password": "SupportStrong#26",
                        "role": "support",
                    }),
                )
                .await
                .status(),
            StatusCode::CREATED
        );
    }
    let support1 = AdminClient::login(
        &harness.admin_base,
        "fe-support1@oarchat.com",
        "SupportStrong#26",
    )
    .await;
    let support2 = AdminClient::login(
        &harness.admin_base,
        "fe-support2@oarchat.com",
        "SupportStrong#26",
    )
    .await;

    // Configure local mock Resend server
    let captured: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let cap_srv = captured.clone();
    let mail_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mail_addr = mail_listener.local_addr().unwrap();
    let mail_app = Router::new()
        .route(
            "/emails",
            post(
                |State(store): State<Arc<Mutex<Vec<Value>>>>, Json(body): Json<Value>| async move {
                    store.lock().unwrap().push(body);
                    (StatusCode::OK, Json(json!({ "id": "re_fe_001" })))
                },
            ),
        )
        .with_state(cap_srv);
    let _mail_task = tokio::spawn(async move {
        let _ = axum::serve(mail_listener, mail_app).await;
    });
    let cfg: Value = owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut mail_pub = cfg["domains"]["mail"]["config_public"].clone();
    mail_pub["transport"] = json!("resend");
    mail_pub["mail_from"] = json!("OarChat <noreply@oarchat.local>");
    mail_pub["resend_api_url"] = json!(format!("http://{mail_addr}/emails"));
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/mail",
                json!({
                    "expected_version": cfg["domains"]["mail"]["version"],
                    "config_public": mail_pub,
                    "secrets": { "resend_api_key": "re_four_eyes_key_1234" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // 1. Platform ban isolation: workspace owner CANNOT unban a platform-deactivated user!
    let ws_owner = register_customer(
        &http,
        &harness.public_base,
        "ws-owner-ban@oarchat.io",
        "WsOwnerPass#2026",
        "WS Owner",
    )
    .await;
    let victim = register_customer(
        &http,
        &harness.public_base,
        "victim-ban@oarchat.io",
        "VictimPass#2026",
        "Victim User",
    )
    .await;
    let ws_id = ws_owner.workspaces[0].id;
    // Add victim as member of ws_owner's workspace (and deactivate membership locally too)
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role, deactivated_at) VALUES ($1, $2, 'member', now())")
        .bind(ws_id)
        .bind(victim.user.id)
        .execute(&harness.db.pool)
        .await
        .unwrap();

    // Platform ops bans victim globally
    assert_eq!(
        owner
            .post_json(
                &format!("/ops/v1/users/{}/deactivation", victim.user.id),
                json!({
                    "deactivated": true,
                    "ticket_id": "TRUST-BAN-1",
                    "reason": "Platform abuse ban",
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // Workspace owner attempts to reactivate victim -> MUST fail with 403 account_platform_deactivated!
    let reactivate_resp = http
        .post(format!(
            "{}/v1/workspaces/{ws_id}/members/{}/reactivate",
            harness.public_base, victim.user.id
        ))
        .bearer_auth(&ws_owner.token)
        .send()
        .await
        .unwrap();
    assert_eq!(reactivate_resp.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        reactivate_resp.json::<Value>().await.unwrap()["code"],
        "account_platform_deactivated"
    );

    // Victim still cannot log in
    let victim_login = http
        .post(format!("{}/v1/auth/login", harness.public_base))
        .json(&json!({ "email": "victim-ban@oarchat.io", "password": "VictimPass#2026" }))
        .send()
        .await
        .unwrap();
    assert_eq!(victim_login.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        victim_login.json::<Value>().await.unwrap()["code"],
        "account_deactivated"
    );

    // Platform ops re-enables victim -> now login works again
    assert_eq!(
        owner
            .post_json(
                &format!("/ops/v1/users/{}/deactivation", victim.user.id),
                json!({
                    "deactivated": false,
                    "ticket_id": "TRUST-BAN-2",
                    "reason": "Appeal accepted",
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // 2. Four-eyes enforcement on `new_email` recovery rebind:
    // support1 cannot pass send_email: false
    let no_mail = support1
        .post_json(
            &format!("/ops/v1/users/{}/recovery-token", victim.user.id),
            json!({
                "new_email": "hijack@evil.example",
                "send_email": false,
                "ticket_id": "SUP-FE-1",
                "reason": "attempt bypass",
            }),
        )
        .await;
    assert_eq!(no_mail.status(), StatusCode::BAD_REQUEST);

    // support1 requests new_email with send_email: true -> 202 pending_approval (email untouched!)
    let req_resp = support1
        .post_json(
            &format!("/ops/v1/users/{}/recovery-token", victim.user.id),
            json!({
                "new_email": "victim-new@oarchat.io",
                "send_email": true,
                "ticket_id": "SUP-FE-2",
                "reason": "Verified enterprise rebind request",
            }),
        )
        .await;
    assert_eq!(req_resp.status(), StatusCode::ACCEPTED);
    let req_body: Value = req_resp.json().await.unwrap();
    assert_eq!(req_body["requires_approval"], true);
    assert_eq!(req_body["status"], "pending");
    let approval_id = req_body["approval_id"].as_str().unwrap().to_string();

    let cur_email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
        .bind(victim.user.id)
        .fetch_one(&harness.db.pool)
        .await
        .unwrap();
    assert_eq!(cur_email, "victim-ban@oarchat.io");

    // support1 cannot self-approve
    let self_app = support1
        .post_json(
            &format!("/ops/v1/users/recovery-approvals/{approval_id}/approve"),
            json!({}),
        )
        .await;
    assert_eq!(self_app.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        self_app.json::<Value>().await.unwrap()["code"],
        "four_eyes_distinct_operator_required"
    );

    // support2 cannot approve support1's request (owner required!)
    let peer_app = support2
        .post_json(
            &format!("/ops/v1/users/recovery-approvals/{approval_id}/approve"),
            json!({}),
        )
        .await;
    assert_eq!(peer_app.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        peer_app.json::<Value>().await.unwrap()["code"],
        "owner_approval_required"
    );

    // owner approves -> 200 OK, NO raw `link` returned, email updated & recovery email sent!
    let owner_app = owner
        .post_json(
            &format!("/ops/v1/users/recovery-approvals/{approval_id}/approve"),
            json!({}),
        )
        .await;
    assert_eq!(owner_app.status(), StatusCode::OK);
    let app_body: Value = owner_app.json().await.unwrap();
    assert!(app_body.get("link").is_none());
    assert_eq!(app_body["user"]["email"], "victim-new@oarchat.io");
    assert_eq!(captured.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn security_audit_ops_rbac_read_isolation_cfg_trust_secret_drop_ssrf_and_totp_mfa() {
    let harness = DualPortHarness::boot().await;
    let mut owner = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "rbac-owner@oarchat.com",
        "RbacOwner#2026",
    )
    .await;

    for (email, name, role) in [
        ("rbac-sre@oarchat.com", "SRE", "sre"),
        ("rbac-support@oarchat.com", "Support", "support"),
        ("rbac-auditor@oarchat.com", "Auditor", "auditor"),
    ] {
        assert_eq!(
            owner
                .post_json(
                    "/ops/v1/operators",
                    json!({
                        "email": email,
                        "display_name": name,
                        "password": "RoleStrong#2026",
                        "role": role,
                    }),
                )
                .await
                .status(),
            StatusCode::CREATED
        );
    }
    let sre = AdminClient::login(
        &harness.admin_base,
        "rbac-sre@oarchat.com",
        "RoleStrong#2026",
    )
    .await;
    let support = AdminClient::login(
        &harness.admin_base,
        "rbac-support@oarchat.com",
        "RoleStrong#2026",
    )
    .await;
    let auditor = AdminClient::login(
        &harness.admin_base,
        "rbac-auditor@oarchat.com",
        "RoleStrong#2026",
    )
    .await;

    // 1. Fine-grained GET read isolation across all 4 roles
    for forbidden_path in [
        "/ops/v1/config",
        "/ops/v1/mail-outbox",
        "/ops/v1/workspaces",
        "/ops/v1/users",
        "/ops/v1/users/recovery-approvals",
        "/ops/v1/security",
        "/ops/v1/operators",
    ] {
        assert_eq!(
            auditor.get(forbidden_path).await.status(),
            StatusCode::FORBIDDEN,
            "auditor must not read {forbidden_path}"
        );
    }
    assert_eq!(
        auditor.get("/ops/v1/overview").await.status(),
        StatusCode::OK
    );
    assert_eq!(
        auditor.get("/ops/v1/audit-logs").await.status(),
        StatusCode::OK
    );

    for forbidden_path in [
        "/ops/v1/config",
        "/ops/v1/security",
        "/ops/v1/operators",
        "/ops/v1/audit-logs",
    ] {
        assert_eq!(
            support.get(forbidden_path).await.status(),
            StatusCode::FORBIDDEN,
            "support must not read {forbidden_path}"
        );
    }
    assert_eq!(support.get("/ops/v1/users").await.status(), StatusCode::OK);
    assert_eq!(
        support.get("/ops/v1/workspaces").await.status(),
        StatusCode::OK
    );

    for forbidden_path in ["/ops/v1/workspaces", "/ops/v1/users", "/ops/v1/operators"] {
        assert_eq!(
            sre.get(forbidden_path).await.status(),
            StatusCode::FORBIDDEN,
            "sre must not read {forbidden_path}"
        );
    }
    assert_eq!(sre.get("/ops/v1/config").await.status(), StatusCode::OK);
    assert_eq!(sre.get("/ops/v1/security").await.status(), StatusCode::OK);

    // 2. SRE (has `cfg`, lacks `cfg_trust`) is BLOCKED from mutating trust-boundary URLs!
    let cfg: Value = sre.get("/ops/v1/config").await.json().await.unwrap();
    let mut oauth_hijack = cfg["domains"]["oauth"]["config_public"].clone();
    oauth_hijack["google_token_url"] = json!("https://attacker.example/token");
    let sre_oauth = sre
        .put_json(
            "/ops/v1/config/oauth",
            json!({
                "expected_version": cfg["domains"]["oauth"]["version"],
                "config_public": oauth_hijack,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(sre_oauth.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        sre_oauth.json::<Value>().await.unwrap()["code"],
        "cfg_trust_required"
    );

    let mut mail_hijack = cfg["domains"]["mail"]["config_public"].clone();
    mail_hijack["resend_api_url"] = json!("https://attacker.example/steal");
    let sre_mail = sre
        .put_json(
            "/ops/v1/config/mail",
            json!({
                "expected_version": cfg["domains"]["mail"]["version"],
                "config_public": mail_hijack,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(sre_mail.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        sre_mail.json::<Value>().await.unwrap()["code"],
        "cfg_trust_required"
    );

    // SRE MUST also be blocked from tampering with billing environment/webhook_public_key/store_id,
    // billing candidate probes, ops_self CIDR/four-eyes settings, oauth client_id, and auth admission domains!
    let mut billing_env_tamper = cfg["domains"]["billing"]["config_public"].clone();
    billing_env_tamper["environment"] = json!("prod");
    billing_env_tamper["store_id"] = json!("STO_ATTACKER");
    let sre_billing_put = sre
        .put_json(
            "/ops/v1/config/billing",
            json!({
                "expected_version": cfg["domains"]["billing"]["version"],
                "config_public": billing_env_tamper,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(sre_billing_put.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        sre_billing_put.json::<Value>().await.unwrap()["code"],
        "cfg_trust_required"
    );

    let sre_billing_probe = sre
        .post_json(
            "/ops/v1/config/billing/probe",
            json!({
                "config_public": { "merchant_id": "MER_EVIL", "store_id": "STO_EVIL" },
            }),
        )
        .await;
    assert_eq!(sre_billing_probe.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        sre_billing_probe.json::<Value>().await.unwrap()["code"],
        "cfg_trust_required"
    );

    let mut ops_self_tamper = cfg["domains"]["ops_self"]["config_public"].clone();
    ops_self_tamper["admin_allowed_cidrs"] = json!(["0.0.0.0/0"]);
    let sre_ops_self = sre
        .put_json(
            "/ops/v1/config/ops_self",
            json!({
                "expected_version": cfg["domains"]["ops_self"]["version"],
                "config_public": ops_self_tamper,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(sre_ops_self.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        sre_ops_self.json::<Value>().await.unwrap()["code"],
        "cfg_trust_required"
    );

    // Real auth, ratelimit, storage, and plans trust-boundary fields MUST all require `cfg_trust` (403 for SRE)!
    for (field, val) in [
        ("allowed_domains_only", json!(["evil.example"])),
        ("blocked_domains", json!([])),
        ("min_password_chars", json!(6)),
        ("block_weak_passwords", json!(true)),
        ("access_token_ttl_minutes", json!(1440)),
        ("refresh_token_ttl_days", json!(365)),
    ] {
        let mut auth_tamper = cfg["domains"]["auth"]["config_public"].clone();
        auth_tamper[field] = val;
        let sre_auth = sre
            .put_json(
                "/ops/v1/config/auth",
                json!({
                    "expected_version": cfg["domains"]["auth"]["version"],
                    "config_public": auth_tamper,
                    "secrets": {},
                }),
            )
            .await;
        assert_eq!(
            sre_auth.status(),
            StatusCode::FORBIDDEN,
            "SRE must be blocked from mutating auth.{field}"
        );
        assert_eq!(
            sre_auth.json::<Value>().await.unwrap()["code"],
            "cfg_trust_required"
        );
    }

    for (field, val) in [
        ("ip_whitelist", json!(["0.0.0.0/0"])),
        ("ip_blacklist", json!(["203.0.113.0/24"])),
        ("login_per_ip_min", json!(10000)),
        ("register_per_ip_min", json!(10000)),
    ] {
        let mut rl_tamper = cfg["domains"]["ratelimit"]["config_public"].clone();
        rl_tamper[field] = val;
        let sre_rl = sre
            .put_json(
                "/ops/v1/config/ratelimit",
                json!({
                    "expected_version": cfg["domains"]["ratelimit"]["version"],
                    "config_public": rl_tamper,
                    "secrets": {},
                }),
            )
            .await;
        assert_eq!(
            sre_rl.status(),
            StatusCode::FORBIDDEN,
            "SRE must be blocked from mutating ratelimit.{field}"
        );
        assert_eq!(
            sre_rl.json::<Value>().await.unwrap()["code"],
            "cfg_trust_required"
        );
    }

    let mut storage_ext_tamper = cfg["domains"]["storage"]["config_public"].clone();
    storage_ext_tamper["blocked_extensions"] = json!([]);
    let sre_storage_ext = sre
        .put_json(
            "/ops/v1/config/storage",
            json!({
                "expected_version": cfg["domains"]["storage"]["version"],
                "config_public": storage_ext_tamper,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(sre_storage_ext.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        sre_storage_ext.json::<Value>().await.unwrap()["code"],
        "cfg_trust_required"
    );

    let mut plans_tamper = cfg["domains"]["plans"]["config_public"].clone();
    plans_tamper["free"]["seats"] = json!(9999);
    let sre_plans = sre
        .put_json(
            "/ops/v1/config/plans",
            json!({
                "expected_version": cfg["domains"]["plans"]["version"],
                "config_public": plans_tamper,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(sre_plans.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        sre_plans.json::<Value>().await.unwrap()["code"],
        "cfg_trust_required"
    );

    // SRE MUST NOT be able to rotate JWT signing keys or retire the previous JWT key (`cfg_trust` required)!
    let kid_before = harness.runtime.load().auth.active_jwt_kid.clone();
    let sre_rotate_jwt = sre
        .post_json("/ops/v1/config/auth/rotate-jwt", json!({}))
        .await;
    assert_eq!(
        sre_rotate_jwt.status(),
        StatusCode::FORBIDDEN,
        "SRE must be blocked from rotating JWT primary signing key"
    );
    assert_eq!(harness.runtime.load().auth.active_jwt_kid, kid_before);

    // Even after owner rotates JWT keys (creating a previous key in grace window), SRE MUST NOT be able to retire it!
    assert_eq!(
        owner
            .post_json("/ops/v1/config/auth/rotate-jwt", json!({}))
            .await
            .status(),
        StatusCode::OK
    );
    let prev_kid_after_owner_rotate = harness.runtime.load().auth.prev_jwt_kid.clone();
    assert!(prev_kid_after_owner_rotate.is_some());
    let sre_retire_jwt = sre
        .post_json("/ops/v1/config/auth/retire-prev-jwt", json!({}))
        .await;
    assert_eq!(
        sre_retire_jwt.status(),
        StatusCode::FORBIDDEN,
        "SRE must be blocked from retiring previous JWT signing key"
    );
    assert_eq!(
        harness.runtime.load().auth.prev_jwt_kid,
        prev_kid_after_owner_rotate
    );
    // Owner can retire the previous JWT key cleanly.
    assert_eq!(
        owner
            .post_json("/ops/v1/config/auth/retire-prev-jwt", json!({}))
            .await
            .status(),
        StatusCode::OK
    );

    // SRE cannot bypass `ratelimit.ip_blacklist` trust boundary via `/ops/v1/security/block-ip` with a wide CIDR (`0.0.0.0/0`).
    let sre_broad_ban = sre
        .post_json(
            "/ops/v1/security/block-ip",
            json!({ "ip": "0.0.0.0/0", "reason": "attempt global outage" }),
        )
        .await;
    assert_eq!(sre_broad_ban.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        sre_broad_ban.json::<Value>().await.unwrap()["code"],
        "cfg_trust_required"
    );

    // Production fail-closed storage endpoint allowlist: when ALLOWED_STORAGE_ENDPOINT_HOSTS and S3_ENDPOINT are unset,
    // BOTH PUT /ops/v1/config/storage AND POST /ops/v1/config/storage/probe reject arbitrary public hosts!
    let prod_harness = DualPortHarness::boot_with_prod_bases(
        "https://app.oarchat.test",
        "https://api.oarchat.test",
    )
    .await;
    ops_web::upsert_admin_operator(
        &prod_harness.db.pool,
        "prod-s3-owner@oarchat.com",
        "Prod S3 Owner",
        "ProdS3Owner#26",
        "owner",
    )
    .await
    .unwrap();
    let mut prod_owner = AdminClient::login(
        &prod_harness.admin_base,
        "prod-s3-owner@oarchat.com",
        "ProdS3Owner#26",
    )
    .await;
    let _prod_mfa = prod_owner.enroll_totp().await;
    let prod_cfg: Value = prod_owner.get("/ops/v1/config").await.json().await.unwrap();
    let mut prod_s3 = prod_cfg["domains"]["storage"]["config_public"].clone();
    prod_s3["backend"] = json!("s3");
    prod_s3["endpoint"] = json!("https://unallowlisted-bucket.example.com");
    prod_s3["bucket"] = json!("prod-bucket");
    prod_s3["access_key_id"] = json!("AKIA_PROD");
    let prod_s3_put = prod_owner
        .put_json(
            "/ops/v1/config/storage",
            json!({
                "expected_version": prod_cfg["domains"]["storage"]["version"],
                "config_public": prod_s3,
                "secrets": { "s3_secret_access_key": "prod-secret-key" },
            }),
        )
        .await;
    assert_eq!(prod_s3_put.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        prod_s3_put.json::<Value>().await.unwrap()["code"],
        "storage_endpoint_not_allowed"
    );
    let prod_s3_probe = prod_owner
        .post_json(
            "/ops/v1/config/storage/probe",
            json!({
                "config_public": prod_s3,
                "secrets": { "s3_secret_access_key": "prod-secret-key" },
            }),
        )
        .await;
    assert_eq!(prod_s3_probe.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        prod_s3_probe.json::<Value>().await.unwrap()["code"],
        "storage_endpoint_not_allowed"
    );

    // Round 6 regressions on production harness:
    // (a) /metrics MUST fail closed (`403 metrics_token_required`) in deployed envs when METRICS_BEARER_TOKEN is unset,
    //     even over loopback 127.0.0.1 (defending against local reverse-proxy pass-through).
    let raw_http = reqwest::Client::new();
    let prod_metrics = raw_http
        .get(format!("{}/metrics", prod_harness.public_base))
        .send()
        .await
        .unwrap();
    assert_eq!(prod_metrics.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        prod_metrics.json::<Value>().await.unwrap()["code"],
        "metrics_token_required"
    );
    // In development mode, /metrics still rejects proxied Host or X-Forwarded-Proto headers even over 127.0.0.1.
    let dev_metrics_proxied_host = raw_http
        .get(format!("{}/metrics", harness.public_base))
        .header("Host", "api.oarchat.com")
        .send()
        .await
        .unwrap();
    assert_eq!(dev_metrics_proxied_host.status(), StatusCode::FORBIDDEN);
    let dev_metrics_xfp = raw_http
        .get(format!("{}/metrics", harness.public_base))
        .header("X-Forwarded-Proto", "https")
        .send()
        .await
        .unwrap();
    assert_eq!(dev_metrics_xfp.status(), StatusCode::FORBIDDEN);

    // (b) CORS allowlist rejects untrusted & plain-HTTP origins in deployed envs and allows configured HTTPS origins.
    let cors_evil = raw_http
        .request(
            reqwest::Method::OPTIONS,
            format!("{}/v1/client-config", prod_harness.public_base),
        )
        .header("Origin", "https://evil.example")
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .unwrap();
    assert!(
        cors_evil
            .headers()
            .get("access-control-allow-origin")
            .is_none(),
        "untrusted Origin MUST NOT receive Access-Control-Allow-Origin"
    );
    let cors_http_downgrade = raw_http
        .request(
            reqwest::Method::OPTIONS,
            format!("{}/v1/client-config", prod_harness.public_base),
        )
        .header("Origin", "http://app.oarchat.test")
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .unwrap();
    assert!(
        cors_http_downgrade
            .headers()
            .get("access-control-allow-origin")
            .is_none(),
        "plain HTTP Origin MUST NOT be allowed in deployed envs"
    );
    let cors_allowed = raw_http
        .request(
            reqwest::Method::OPTIONS,
            format!("{}/v1/client-config", prod_harness.public_base),
        )
        .header("Origin", "https://app.oarchat.test")
        .header("Access-Control-Request-Method", "POST")
        .header(
            "Access-Control-Request-Headers",
            "authorization,content-type,x-oarchat-web",
        )
        .send()
        .await
        .unwrap();
    assert_eq!(
        cors_allowed
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("https://app.oarchat.test"),
        "configured HTTPS APP_BASE_URL Origin must be echoed in Access-Control-Allow-Origin"
    );
    assert_eq!(
        cors_allowed
            .headers()
            .get("access-control-allow-credentials")
            .and_then(|v| v.to_str().ok()),
        Some("true")
    );

    // (c) Runtime `PUT /ops/v1/config/ops_self` in production/staging rejects overly broad
    //     `admin_allowed_cidrs` (matching startup bounds), while allowing narrow VPN/proxy CIDRs.
    let prod_ops_cfg: Value = prod_owner.get("/ops/v1/config").await.json().await.unwrap();
    let prod_ops_ver = prod_ops_cfg["domains"]["ops_self"]["version"].clone();
    for broad_cidr in ["0.0.0.0/0", "172.16.0.0/12", "10.0.0.0/8", "::/0"] {
        let mut bad_ops = prod_ops_cfg["domains"]["ops_self"]["config_public"].clone();
        bad_ops["admin_allowed_cidrs"] = json!(["127.0.0.1/32", broad_cidr]);
        let resp = prod_owner
            .put_json(
                "/ops/v1/config/ops_self",
                json!({
                    "expected_version": prod_ops_ver,
                    "config_public": bad_ops,
                    "secrets": {},
                }),
            )
            .await;
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "production runtime config must reject overly broad admin_allowed_cidrs entry {broad_cidr}"
        );
        assert_eq!(
            resp.json::<Value>().await.unwrap()["code"],
            "admin_cidr_too_broad"
        );
    }
    let mut ok_ops = prod_ops_cfg["domains"]["ops_self"]["config_public"].clone();
    ok_ops["admin_allowed_cidrs"] = json!(["127.0.0.1/32", "10.20.0.0/16"]);
    assert_eq!(
        prod_owner
            .put_json(
                "/ops/v1/config/ops_self",
                json!({
                    "expected_version": prod_ops_ver,
                    "config_public": ok_ops,
                    "secrets": {},
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );

    // 3. Changing an endpoint URL automatically drops the previously stored secret so secrets cannot be exfiltrated!
    let mut mail_a = cfg["domains"]["mail"]["config_public"].clone();
    mail_a["transport"] = json!("resend");
    mail_a["mail_from"] = json!("OarChat <noreply@oarchat.local>");
    mail_a["resend_api_url"] = json!("http://127.0.0.1:18080/a");
    assert_eq!(
        owner
            .put_json(
                "/ops/v1/config/mail",
                json!({
                    "expected_version": cfg["domains"]["mail"]["version"],
                    "config_public": mail_a,
                    "secrets": { "resend_api_key": "re_secret_for_endpoint_a" },
                }),
            )
            .await
            .status(),
        StatusCode::OK
    );
    let mut mail_b = mail_a.clone();
    mail_b["resend_api_url"] = json!("http://127.0.0.1:18081/b");
    let drop_resp = owner
        .put_json(
            "/ops/v1/config/mail",
            json!({
                "expected_version": cfg["domains"]["mail"]["version"].as_i64().unwrap() + 1,
                "config_public": mail_b,
                "secrets": {},
            }),
        )
        .await;
    // Because stored resend_api_key was dropped on endpoint URL change, saving transport=resend without re-providing the key MUST fail!
    assert_eq!(drop_resp.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        drop_resp.json::<Value>().await.unwrap()["code"],
        "resend_key_required"
    );

    // 4. Storage probe SSRF defense blocks cloud metadata & RFC1918 private IPs!
    for ssrf_endpoint in [
        "http://169.254.169.254/latest/meta-data",
        "http://10.0.0.1:9000",
        "http://[64:ff9b::169.254.169.254]",
    ] {
        let probe = owner
            .post_json(
                "/ops/v1/config/storage/probe",
                json!({
                    "config_public": {
                        "backend": "s3",
                        "endpoint": ssrf_endpoint,
                        "bucket": "test-bucket",
                        "region": "auto",
                        "access_key_id": "AKIA_TEST",
                    },
                    "secrets": { "s3_secret_access_key": "secret-test" },
                }),
            )
            .await;
        assert_eq!(
            probe.status(),
            StatusCode::BAD_REQUEST,
            "storage probe must reject SSRF endpoint {ssrf_endpoint}"
        );
    }

    // 5. Real TOTP MFA enrollment, enforcement, wrong-code rejection, and replay protection
    let totp_secret = owner.enroll_totp().await;
    let http = reqwest::Client::new();
    // Missing TOTP -> 401 mfa_required
    let no_totp = http
        .post(format!("{}/ops/v1/auth/login", harness.admin_base))
        .json(&json!({ "email": "rbac-owner@oarchat.com", "password": "RbacOwner#2026" }))
        .send()
        .await
        .unwrap();
    assert_eq!(no_totp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        no_totp.json::<Value>().await.unwrap()["code"],
        "mfa_required"
    );

    // Wrong TOTP -> 401 invalid_mfa_code
    let bad_totp = http
        .post(format!("{}/ops/v1/auth/login", harness.admin_base))
        .json(&json!({
            "email": "rbac-owner@oarchat.com",
            "password": "RbacOwner#2026",
            "totp_code": "000000",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_totp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        bad_totp.json::<Value>().await.unwrap()["code"],
        "invalid_mfa_code"
    );

    // Next time step (+30s) avoids colliding with enrollment step; verify login succeeds once and replay fails!
    // Reset totp_last_step to simulate next 30s window cleanly without sleeping 30 seconds.
    sqlx::query("UPDATE admin_operators SET totp_last_step = totp_last_step - 2 WHERE lower(email) = 'rbac-owner@oarchat.com'")
        .execute(&harness.db.pool)
        .await
        .unwrap();
    let valid_code =
        ops_web::generate_totp_code_for_secret(&totp_secret, chrono::Utc::now().timestamp())
            .unwrap();
    let _authed_with_totp = AdminClient::login_with_totp(
        &harness.admin_base,
        "rbac-owner@oarchat.com",
        "RbacOwner#2026",
        &valid_code,
    )
    .await;

    // Immediate replay of the same TOTP code MUST fail!
    let replay_totp = http
        .post(format!("{}/ops/v1/auth/login", harness.admin_base))
        .json(&json!({
            "email": "rbac-owner@oarchat.com",
            "password": "RbacOwner#2026",
            "totp_code": valid_code,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(replay_totp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        replay_totp.json::<Value>().await.unwrap()["code"],
        "invalid_mfa_code"
    );
}

#[tokio::test]
async fn round3_security_audit_regressions() {
    let http = reqwest::Client::new();

    // 1. Staging environment MUST inherit production security baseline:
    //    no dev operator setup, mandatory TOTP MFA, Secure admin cookies, disabled TOTP-disable,
    //    no demo_enabled, and local Waffo webhook disabled.
    let staging = DualPortHarness::boot_full_with_bases(
        "staging",
        false,
        OAuthConfig::default(),
        Duration::from_secs(30),
        Duration::from_secs(60),
        Duration::from_secs(60),
        Some("https://staging-app.oarchat.test".to_string()),
        Some("https://staging-api.oarchat.test".to_string()),
    )
    .await;

    let boot_status: Value = http
        .get(format!(
            "{}/ops/v1/auth/bootstrap-status",
            staging.admin_base
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(boot_status["allow_dev_setup"], false);

    let dev_setup_resp = http
        .post(format!("{}/ops/v1/auth/setup-dev", staging.admin_base))
        .json(&json!({
            "email": "attacker@oarchat.com",
            "password": "AttackerPassword#2026",
            "display_name": "Attacker",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(dev_setup_resp.status(), StatusCode::FORBIDDEN);

    let client_cfg: Value = http
        .get(format!("{}/v1/client-config", staging.public_base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(client_cfg["demo_enabled"], false);

    let local_wh = http
        .post(format!(
            "{}/v1/billing/webhooks/waffo/local",
            staging.public_base
        ))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(local_wh.status(), StatusCode::NOT_FOUND);

    ops_web::upsert_admin_operator(
        &staging.db.pool,
        "staging-owner@oarchat.com",
        "Staging Owner",
        "StagingOwner#2026",
        "owner",
    )
    .await
    .unwrap();
    // Raw login response in staging must include `Secure` on Set-Cookie.
    let staging_login_raw = http
        .post(format!("{}/ops/v1/auth/login", staging.admin_base))
        .json(&json!({
            "email": "staging-owner@oarchat.com",
            "password": "StagingOwner#2026",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(staging_login_raw.status(), StatusCode::OK);
    let set_cookie = staging_login_raw
        .headers()
        .get(reqwest::header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        set_cookie.contains("; Secure"),
        "staging admin cookie must set Secure flag: {set_cookie}"
    );
    let mut staging_owner = AdminClient::login(
        &staging.admin_base,
        "staging-owner@oarchat.com",
        "StagingOwner#2026",
    )
    .await;
    // Without TOTP enrollment in staging, protected admin routes must fail with 403 mfa_enrollment_required.
    let pre_mfa = staging_owner.get("/ops/v1/config").await;
    assert_eq!(pre_mfa.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        pre_mfa.json::<Value>().await.unwrap()["code"],
        "mfa_enrollment_required"
    );
    let _staging_totp = staging_owner.enroll_totp().await;
    assert_eq!(
        staging_owner.get("/ops/v1/config").await.status(),
        StatusCode::OK
    );
    // Disabling TOTP must be forbidden in staging.
    let disable_totp = staging_owner
        .post_json(
            "/ops/v1/auth/totp/disable",
            json!({ "password": "StagingOwner#2026", "code": "000000" }),
        )
        .await;
    assert_eq!(disable_totp.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        disable_totp.json::<Value>().await.unwrap()["code"],
        "mfa_required_in_production"
    );

    // 2. Fast-recheck harness for rate-limit isolation, login email cap, import staging quota/rate,
    //    multi-node WS DB session revocation (<30s, not 300s), and require_four_eyes_on_suspend!
    let harness = DualPortHarness::boot_full(
        "development",
        false,
        OAuthConfig::default(),
        Duration::from_millis(50),
        Duration::from_secs(60),
    )
    .await;

    let alice = register_customer(
        &http,
        &harness.public_base,
        "round3-alice@example.com",
        "AliceRound3#2026",
        "Alice R3",
    )
    .await;
    let bob = register_customer(
        &http,
        &harness.public_base,
        "round3-bob@example.com",
        "BobRound3#2026",
        "Bob R3",
    )
    .await;
    let ws_id = alice.workspaces[0].id;

    // 2a. Oversized login email (>254 chars) returns 401 InvalidLogin and never writes huge payload into audit_logs!
    let huge_email = format!("{}@example.com", "a".repeat(50_000));
    let huge_login = http
        .post(format!("{}/v1/auth/login", harness.public_base))
        .json(&json!({ "email": huge_email, "password": "SomePassword#2026" }))
        .send()
        .await
        .unwrap();
    assert_eq!(huge_login.status(), StatusCode::UNAUTHORIZED);
    let max_target_len: i32 = sqlx::query_scalar(
        "SELECT COALESCE(MAX(length(target_id)), 0)::int FROM audit_logs WHERE action = 'auth.login_failed'",
    )
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert!(
        max_target_len <= 128,
        "audit_logs target_id must be bounded to <= 128 chars, got {max_target_len}"
    );

    // 2b. Flooding update_workspace with random workspace UUIDs hits actor's own 20/min limit
    //     and NEVER starves login for another user!
    let mut saw_429 = false;
    for _ in 0..25 {
        let resp = http
            .patch(format!(
                "{}/v1/workspaces/{}",
                harness.public_base,
                Uuid::new_v4()
            ))
            .bearer_auth(&alice.token)
            .json(&json!({ "name": "Spray" }))
            .send()
            .await
            .unwrap();
        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            saw_429 = true;
            break;
        }
    }
    assert!(
        saw_429,
        "random workspace UUID spray on update_workspace must hit actor rate limit instead of creating distinct buckets"
    );
    let bob_login = http
        .post(format!("{}/v1/auth/login", harness.public_base))
        .json(&json!({ "email": "round3-bob@example.com", "password": "BobRound3#2026" }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        bob_login.status(),
        StatusCode::OK,
        "login scope must remain completely unaffected by workspace_update rate limiting"
    );

    // 2c. Import preview upfront staging quota check rejects archive exceeding workspace storage quota BEFORE streaming!
    // Tighten alice's workspace storage quota to 1024 bytes via workspace_quotas override and upload 2 MiB (> 1 MiB floor).
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, storage_quota_bytes, updated_at) VALUES ($1, 'free', 1024, now()) ON CONFLICT (workspace_id) DO UPDATE SET storage_quota_bytes = 1024",
    )
    .bind(ws_id)
    .execute(&harness.db.pool)
    .await
    .unwrap();
    let over_quota_import = http
        .post(format!(
            "{}/v1/workspaces/{}/imports/upload?source=slack&file_name=big.zip",
            harness.public_base, ws_id
        ))
        .bearer_auth(&alice.token)
        .body(vec![0u8; 2 * 1024 * 1024])
        .send()
        .await
        .unwrap();
    assert_eq!(over_quota_import.status(), StatusCode::BAD_REQUEST);
    let over_quota_json: Value = over_quota_import.json().await.unwrap();
    assert_eq!(over_quota_json["code"], "import_storage_quota_exceeded");

    // 2d. Multi-node WS session revocation without Redis pub/sub disconnects quickly via DB revalidation
    //     (recheck interval capped at <= 30s in prod and 50ms in this harness, NOT 300s!).
    let (mut ws_stream, _) = connect_async(ws_bearer_req(&harness.public_ws, &bob.token))
        .await
        .expect("bob ws connect");
    // Revoke bob's DB sessions directly WITHOUT calling publish_event (simulating Redis pub/sub failure on another node).
    sqlx::query("UPDATE user_sessions SET revoked_at = now() WHERE user_id = $1")
        .bind(bob.user.id)
        .execute(&harness.db.pool)
        .await
        .unwrap();
    let mut got_revoked = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_millis(500), ws_stream.next()).await {
            Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(txt)))) => {
                if let Ok(v) = serde_json::from_str::<Value>(&txt)
                    && v["type"] == "session.revoked"
                {
                    got_revoked = true;
                    break;
                }
            }
            Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Close(_)))) | Ok(None) => {
                got_revoked = true;
                break;
            }
            _ => {}
        }
    }
    assert!(
        got_revoked,
        "WebSocket must receive session.revoked via DB revalidation without Redis pub/sub"
    );

    // 2e. `require_four_eyes_on_suspend` must gate `POST /ops/v1/workspaces/{id}/suspend` with second-operator approval!
    ops_web::upsert_admin_operator(
        &harness.db.pool,
        "suspend-op1@oarchat.com",
        "Suspend Op 1",
        "SuspendOp1#2026",
        "owner",
    )
    .await
    .unwrap();
    ops_web::upsert_admin_operator(
        &harness.db.pool,
        "suspend-op2@oarchat.com",
        "Suspend Op 2",
        "SuspendOp2#2026",
        "owner",
    )
    .await
    .unwrap();
    let op1 = AdminClient::login(
        &harness.admin_base,
        "suspend-op1@oarchat.com",
        "SuspendOp1#2026",
    )
    .await;
    let op2 = AdminClient::login(
        &harness.admin_base,
        "suspend-op2@oarchat.com",
        "SuspendOp2#2026",
    )
    .await;
    let cfg: Value = op1.get("/ops/v1/config").await.json().await.unwrap();
    let mut ops_self_cfg = cfg["domains"]["ops_self"]["config_public"].clone();
    ops_self_cfg["require_four_eyes_on_suspend"] = json!(true);
    assert_eq!(
        op1.put_json(
            "/ops/v1/config/ops_self",
            json!({
                "expected_version": cfg["domains"]["ops_self"]["version"],
                "config_public": ops_self_cfg,
                "secrets": {},
            }),
        )
        .await
        .status(),
        StatusCode::OK
    );

    // Op1 requests suspension -> 202 Accepted (pending second operator), workspace NOT yet suspended!
    let req_susp = op1
        .post_json(
            &format!("/ops/v1/workspaces/{ws_id}/suspend"),
            json!({ "reason": "abuse investigation" }),
        )
        .await;
    assert_eq!(req_susp.status(), StatusCode::ACCEPTED);
    let susp_body: Value = req_susp.json().await.unwrap();
    assert_eq!(susp_body["status"], "pending");
    let approval_id = susp_body["approval_id"].as_str().expect("approval_id");
    let is_suspended_before: bool =
        sqlx::query_scalar("SELECT suspended_at IS NOT NULL FROM workspaces WHERE id = $1")
            .bind(ws_id)
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert!(
        !is_suspended_before,
        "workspace must NOT be suspended before second-operator approval"
    );

    // Op1 cannot self-approve -> 403 four_eyes_distinct_operator_required!
    let self_app = op1
        .post_json(
            &format!("/ops/v1/workspaces/suspend-approvals/{approval_id}/approve"),
            json!({}),
        )
        .await;
    assert_eq!(self_app.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        self_app.json::<Value>().await.unwrap()["code"],
        "four_eyes_distinct_operator_required"
    );

    // Op2 approves -> 200 OK and workspace IS now suspended!
    let op2_app = op2
        .post_json(
            &format!("/ops/v1/workspaces/suspend-approvals/{approval_id}/approve"),
            json!({}),
        )
        .await;
    assert_eq!(op2_app.status(), StatusCode::OK);
    let is_suspended_after: bool =
        sqlx::query_scalar("SELECT suspended_at IS NOT NULL FROM workspaces WHERE id = $1")
            .bind(ws_id)
            .fetch_one(&harness.db.pool)
            .await
            .unwrap();
    assert!(
        is_suspended_after,
        "workspace MUST be suspended after second-operator approval"
    );

    // 2f. Concurrent multi-node import preview uploads MUST atomically enforce the 4-preview
    //     workspace limit under PostgreSQL advisory locks + 'staging' reservations (zero race overshoot!).
    //     Calling `upload_and_preview_import` directly in 8 parallel tasks bypasses the single-node
    //     parse semaphore, simulating 8 distinct backend nodes racing against Postgres simultaneously.
    let conc_user = register_customer(
        &http,
        &harness.public_base,
        "round4-conc-import@example.com",
        "ConcImport#2026",
        "Conc Importer",
    )
    .await;
    let conc_ws = conc_user.workspaces[0].id;
    let tiny_slack_zip = std::sync::Arc::new({
        let mut z = oarchat_server::exports::ZipWriter::new();
        z.add_bytes("users.json", br#"[{"id":"U1","name":"alice"}]"#)
            .unwrap();
        z.add_bytes(
            "channels.json",
            br#"[{"id":"C1","name":"general","is_channel":true,"members":["U1"]}]"#,
        )
        .unwrap();
        z.add_bytes(
            "general/2026-01-01.json",
            br#"[{"type":"message","ts":"1735689600.000100","user":"U1","text":"hi"}]"#,
        )
        .unwrap();
        z.finish().unwrap()
    });
    let mut futs = Vec::new();
    for i in 0..8 {
        let st = harness.state.clone();
        let bytes = tiny_slack_zip.clone();
        let uid = conc_user.user.id;
        futs.push(async move {
            oarchat_server::imports::upload_and_preview_import(
                st,
                conc_ws,
                uid,
                "slack",
                &format!("race-{i}.zip"),
                bytes,
                oarchat_server::imports::ParseOptions::default(),
                None,
            )
            .await
        });
    }
    let results = futures_util::future::join_all(futs).await;
    let ok_cnt = results.iter().filter(|r| r.is_ok()).count();
    let conflict_cnt = results
        .iter()
        .filter(|r| {
            matches!(
                r,
                Err(oarchat_server::error::ApiError::Conflict {
                    code: "import_too_many_previews",
                    ..
                })
            )
        })
        .count();
    assert_eq!(
        ok_cnt, 4,
        "exactly 4 of 8 concurrent multi-node uploads must succeed under atomic preview cap"
    );
    assert_eq!(
        conflict_cnt, 4,
        "the remaining 4 concurrent multi-node uploads must fail with import_too_many_previews"
    );
    let active_preview_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM data_import_jobs WHERE workspace_id = $1 AND status IN ('staging', 'previewed')",
    )
    .bind(conc_ws)
    .fetch_one(&harness.db.pool)
    .await
    .unwrap();
    assert_eq!(
        active_preview_rows, 4,
        "DB must hold strictly 4 active preview/staging rows after concurrent burst"
    );
}

#[tokio::test]
async fn security_audit_ops_mfa_session_isolation_trust_boundary_and_revocation() {
    let harness = DualPortHarness::boot().await;
    let mut owner_s1 = AdminClient::setup_dev_owner(
        &harness.admin_base,
        "sec-owner@oarchat.com",
        "SecOwnerStrong#26",
    )
    .await;
    let owner_s2 = AdminClient::login(
        &harness.admin_base,
        "sec-owner@oarchat.com",
        "SecOwnerStrong#26",
    )
    .await;

    // P1 / H8: Stolen pre-MFA session cookie without password MUST NOT set up or enable TOTP.
    assert_eq!(
        owner_s2
            .post_json(
                "/ops/v1/auth/totp/setup",
                json!({ "password": "WrongPassword#00" }),
            )
            .await
            .status(),
        StatusCode::UNAUTHORIZED,
        "P1: totp/setup must require password re-authentication"
    );

    // P1 / H8: Session 1 calls totp/setup, then Session 2 calls totp/setup;
    // Session 1's pending TOTP secret is isolated to its own admin_web_sessions row
    // so Session 1 can still complete enable_totp without clobbering or being clobbered.
    let setup1: Value = owner_s1
        .post_json(
            "/ops/v1/auth/totp/setup",
            json!({ "password": "SecOwnerStrong#26" }),
        )
        .await
        .json()
        .await
        .unwrap();
    let sec1 = setup1["secret_base32"].as_str().unwrap().to_string();
    let setup2: Value = owner_s2
        .post_json(
            "/ops/v1/auth/totp/setup",
            json!({ "password": "SecOwnerStrong#26" }),
        )
        .await
        .json()
        .await
        .unwrap();
    let sec2 = setup2["secret_base32"].as_str().unwrap().to_string();
    assert_ne!(sec1, sec2);

    let code1 = ops_web::generate_totp_code_for_secret(&sec1, chrono::Utc::now().timestamp())
        .expect("totp code for session 1");
    assert_eq!(
        owner_s1
            .post_json(
                "/ops/v1/auth/totp/enable",
                json!({ "password": "WrongPassword#00", "code": code1 }),
            )
            .await
            .status(),
        StatusCode::UNAUTHORIZED,
        "P1: totp/enable must require password re-authentication"
    );
    let old_cookie_s1 = owner_s1.cookie.clone();
    let enable_resp = owner_s1
        .post_json(
            "/ops/v1/auth/totp/enable",
            json!({ "password": "SecOwnerStrong#26", "code": code1 }),
        )
        .await;
    assert_eq!(enable_resp.status(), StatusCode::OK);
    owner_s1.cookie = extract_cookie_pair(&enable_resp);
    let enable_body: Value = enable_resp.json().await.unwrap();
    owner_s1.csrf = enable_body["csrf_token"].as_str().unwrap().to_string();
    assert_ne!(owner_s1.cookie, old_cookie_s1);

    // H7/H8: Pre-MFA session 1 cookie AND session 2 cookie are BOTH revoked immediately.
    let replay_old_s1 = reqwest::Client::new()
        .get(format!("{}/ops/v1/overview", harness.admin_base))
        .header("Cookie", &old_cookie_s1)
        .send()
        .await
        .unwrap();
    assert_eq!(replay_old_s1.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        owner_s2.get("/ops/v1/overview").await.status(),
        StatusCode::UNAUTHORIZED,
        "H7: pre-MFA sibling session must be invalidated when TOTP MFA is enabled"
    );
    assert_eq!(
        owner_s1.get("/ops/v1/overview").await.status(),
        StatusCode::OK,
        "rotated MFA-verified session must remain valid"
    );

    // M33-M35: SRE (lacks cfg_trust) cannot modify trust-boundary public config (e.g. auth/plans/ops_self/mail).
    assert_eq!(
        owner_s1
            .post_json(
                "/ops/v1/operators",
                json!({
                    "email": "sec-sre@oarchat.com",
                    "display_name": "Sec SRE",
                    "password": "SecSreStrong#26",
                    "role": "sre"
                }),
            )
            .await
            .status(),
        StatusCode::CREATED
    );
    let sre = AdminClient::login(
        &harness.admin_base,
        "sec-sre@oarchat.com",
        "SecSreStrong#26",
    )
    .await;
    let cfg: Value = sre.get("/ops/v1/config").await.json().await.unwrap();
    let mut next_auth = cfg["domains"]["auth"]["config_public"].clone();
    next_auth["access_token_ttl_minutes"] = json!(120);
    let sre_auth_put = sre
        .put_json(
            "/ops/v1/config/auth",
            json!({
                "expected_version": cfg["domains"]["auth"]["version"],
                "config_public": next_auth,
                "secrets": {},
            }),
        )
        .await;
    assert_eq!(
        sre_auth_put.status(),
        StatusCode::FORBIDDEN,
        "M33/M34: non-owner SRE without cfg_trust must be blocked from changing auth config"
    );

    // M37: Changing an operator's role immediately bumps token_version and revokes active sessions.
    let ops_list: Value = owner_s1
        .get("/ops/v1/operators")
        .await
        .json()
        .await
        .unwrap();
    let sre_id = ops_list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["email"] == "sec-sre@oarchat.com")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        owner_s1
            .patch_json(
                &format!("/ops/v1/operators/{sre_id}"),
                json!({ "role": "auditor" })
            )
            .await
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        sre.get("/ops/v1/overview").await.status(),
        StatusCode::UNAUTHORIZED,
        "M37: role downgrade must immediately revoke the operator's existing sessions"
    );
}
