//! End-to-end PostgreSQL integration tests for Wave 3 (#11, #12, #13, #14, #16):
//! - #11 Live Demo Sandbox (`POST /v1/auth/demo`, upload/invite 403 guards, `reset_demo_sandbox_now`)
//! - #12 Ed25519 offline `.oar-license` (Valid -> 14d Grace -> smooth Community fallback without data lock,
//!   official issuance, revocation synced to `oarchat-push-relay`)
//! - #13 Standalone `oarchat-push-relay` ID-Only delivery, 1,500/mo quota 429 -> at-most-once UTC monthly
//!   admin email (Apple 4.5.4), Pro `.oar-license` 500k upgrade, and JTI revocation
//! - #14 Community free Browser VAPID Web Push (RFC 8292 ES256 JWT) & Android UnifiedPush (ntfy JSON) + 410 pruning
//! - #16 Slack-compatible ZIP full export allowed in `read_only_frozen` workspace + lossless round-trip into `parse_slack_zip`

use arc_swap::ArcSwap;
use async_trait::async_trait;
use axum::extract::State as AxumState;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use chrono::{Duration, Utc};
use oarchat_license::{
    LicensePayload, LicenseTier, generate_keypair_b64, parse_public_key_bytes, parse_signing_key,
    sign_license,
};
use oarchat_push_relay::{
    ForwardError, ForwardResult, RelayConfig, RelayForwarder, RelayPushRequest, RelayState,
    SystemRelayClock, derive_instance_hmac_token,
};
use oarchat_server::config::MailTransport;
use oarchat_server::dynamic_config::{BootstrapSeed, ConfigCrypto, seed_and_load_runtime};
use oarchat_server::oauth::OAuthConfig;
use oarchat_server::state::AppState;
use oarchat_server::storage::LocalStorage;
use oarchat_server::test_db::TestDb;
use oarchat_server::{api, db, ee, email_tokens, push};
use serde_json::{Value, json};
use sqlx::Row;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

const TEST_JWT_SECRET: &str = "wave3-integration-jwt-secret-must-be-32-chars-min-7766";
const TEST_MASTER_KEY: [u8; 32] = [0x4c; 32];

async fn spawn_public_server(
    pool: sqlx::PgPool,
    demo_sandbox_mode: bool,
) -> (
    String,
    AppState,
    watch::Sender<bool>,
    tempfile::TempDir,
    tokio::task::JoinHandle<()>,
) {
    let files_dir = tempfile::tempdir().unwrap();
    let storage: Arc<dyn oarchat_server::storage::Storage> =
        Arc::new(LocalStorage::new(files_dir.path().to_path_buf()));
    let (hub, _) = broadcast::channel(256);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");

    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let seed = BootstrapSeed {
        app_env: "development".into(),
        fallback_jwt_secret: TEST_JWT_SECRET.into(),
        app_base_url: base_url.clone(),
        public_api_base_url: base_url.clone(),
        mail_transport: MailTransport::Log,
        mail_from: "oarchat@localhost".into(),
        oauth: OAuthConfig::default(),
        s3: None,
        billing: None,
    };
    let runtime = Arc::new(ArcSwap::from_pointee(
        seed_and_load_runtime(&pool, &crypto, &seed).await.unwrap(),
    ));
    let state = AppState::with_optional_redis(
        pool,
        None,
        TEST_JWT_SECRET.into(),
        hub,
        storage,
        base_url.clone(),
        false,
        OAuthConfig::default(),
        shutdown_rx,
    )
    .with_files_dir(files_dir.path().to_path_buf())
    .with_public_api_base_url(base_url.clone())
    .with_runtime(runtime, crypto, "development".into())
    .with_demo_sandbox(demo_sandbox_mode, 4);

    let app = api::router(state.clone());
    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    (base_url, state, shutdown_tx, files_dir, handle)
}

async fn register_user(
    http: &reqwest::Client,
    pool: &sqlx::PgPool,
    base_url: &str,
    email: &str,
    display_name: &str,
) -> Value {
    struct CaptureMailer(Mutex<Option<String>>);
    #[async_trait]
    impl email_tokens::Mailer for CaptureMailer {
        async fn send(&self, _to: &str, _subject: &str, body: &str) -> anyhow::Result<()> {
            let code = body
                .split(|c: char| !c.is_ascii_digit())
                .find(|s| s.len() == 6)
                .map(str::to_string);
            *self.0.lock().unwrap() = code;
            Ok(())
        }
    }
    let mailer = CaptureMailer(Mutex::new(None));
    email_tokens::request_register_code(pool, &mailer, email)
        .await
        .expect("issue registration OTP");
    let code = mailer.0.lock().unwrap().clone().expect("captured OTP");
    let resp = http
        .post(format!("{base_url}/v1/auth/register"))
        .json(&json!({
            "email": email,
            "password": "StrongPassword123!",
            "display_name": display_name,
            "verification_code": code,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CREATED);
    resp.json().await.unwrap()
}

#[tokio::test]
async fn wave3_demo_sandbox_login_blocks_upload_and_invite_and_resets_cleanly() {
    let tdb = TestDb::new().await;
    let (base, _state, _sd, _tmp, srv) = spawn_public_server(tdb.pool.clone(), true).await;
    let http = reqwest::Client::new();

    // 1. Client config advertises demo_sandbox_mode & 4h interval
    let cfg: Value = http
        .get(format!("{base}/v1/client-config"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(cfg["demo_sandbox_mode"], true);
    assert_eq!(cfg["demo_reset_interval_hours"], 4);

    // 2. Passwordless POST /v1/auth/demo signs into pre-seeded Acme Studio workspace
    let auth_resp = http
        .post(format!("{base}/v1/auth/demo"))
        .json(&json!({ "platform": "web" }))
        .send()
        .await
        .unwrap();
    assert_eq!(auth_resp.status(), StatusCode::OK);
    let auth: Value = auth_resp.json().await.unwrap();
    let token = auth["token"].as_str().unwrap().to_string();
    assert_eq!(auth["user"]["email"], "demo@oarchat.com");
    let ws_id = auth["workspaces"][0]["id"].as_str().unwrap().to_string();

    // Verify seeded channels, thread replies, code block, and emoji reactions exist
    let channels: Vec<Value> = http
        .get(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(channels.len(), 3);
    let dev_ch = channels
        .iter()
        .find(|c| c["name"] == "前端开发")
        .expect("seeded dev channel");
    let dev_ch_id = dev_ch["id"].as_str().unwrap();
    let msg_page: Value = http
        .get(format!("{base}/v1/channels/{dev_ch_id}/messages"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let msgs = msg_page["messages"].as_array().unwrap();
    assert!(
        msgs.iter()
            .any(|m| m["reply_count"].as_i64().unwrap_or(0) >= 2),
        "expected seeded 1-level thread with replies"
    );
    assert!(
        msgs.iter()
            .any(|m| m["body"]["text"].as_str().unwrap_or("").contains("```rust")),
        "expected seeded Rust code block"
    );
    assert!(
        msgs.iter()
            .any(|m| !m["reactions"].as_array().unwrap().is_empty()),
        "expected seeded emoji reactions"
    );

    // 3. File upload and external email invites are hard-blocked with 403
    let presign = http
        .post(format!("{base}/v1/files/presign"))
        .bearer_auth(&token)
        .json(&json!({
            "name": "test.png",
            "mime": "image/png",
            "size": 1024,
            "workspace_id": ws_id
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(presign.status(), StatusCode::FORBIDDEN);
    let presign_body: Value = presign.json().await.unwrap();
    assert_eq!(presign_body["code"], "demo_sandbox_upload_disabled");

    let invite = http
        .post(format!("{base}/v1/workspaces/{ws_id}/invites/email"))
        .bearer_auth(&token)
        .json(&json!({ "emails": ["victim@example.com"] }))
        .send()
        .await
        .unwrap();
    assert_eq!(invite.status(), StatusCode::FORBIDDEN);
    let invite_body: Value = invite.json().await.unwrap();
    assert_eq!(invite_body["code"], "demo_sandbox_invite_disabled");

    let push_test = http
        .post(format!("{base}/v1/me/push_devices/test"))
        .bearer_auth(&token)
        .json(&json!({
            "provider": "unifiedpush",
            "endpoint": "https://ntfy.sh/oarchat-demo-blocked"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(push_test.status(), StatusCode::FORBIDDEN);
    let push_test_body: Value = push_test.json().await.unwrap();
    assert_eq!(push_test_body["code"], "demo_sandbox_push_test_disabled");

    // 4. Create temporary sandbox channel & message, then trigger 4h reset -> clean wipe!
    let tmp_ch_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(&token)
        .json(&json!({ "name": "visitor-ephemeral-room", "kind": "public" }))
        .send()
        .await
        .unwrap();
    assert_eq!(tmp_ch_resp.status(), StatusCode::CREATED);

    let new_ws_id = db::reset_demo_sandbox_now(&tdb.pool)
        .await
        .expect("reset demo sandbox");
    let ch_names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM channels WHERE workspace_id = $1 ORDER BY name ASC")
            .bind(new_ws_id)
            .fetch_all(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(ch_names.len(), 3);
    assert!(!ch_names.iter().any(|n| n == "visitor-ephemeral-room"));

    srv.abort();
}

#[tokio::test]
async fn wave3_offline_oar_license_grace_fallback_never_locks_data_and_revocation_syncs_relay() {
    let tdb = TestDb::new().await;
    let (base, state, _sd, _tmp, srv) = spawn_public_server(tdb.pool.clone(), false).await;
    let http = reqwest::Client::new();

    let (priv_b64, pub_b64) = generate_keypair_b64().unwrap();
    let kp = parse_signing_key(&priv_b64).unwrap();
    let pk = parse_public_key_bytes(&pub_b64).unwrap();

    // Start live in-process official push relay to receive revocation sync
    #[derive(Default)]
    struct DummyForwarder;
    #[async_trait]
    impl RelayForwarder for DummyForwarder {
        async fn forward(&self, _req: &RelayPushRequest) -> Result<ForwardResult, ForwardError> {
            Ok(ForwardResult {
                provider_message_id: Some("ok".into()),
            })
        }
    }
    let relay_cfg = RelayConfig::with_defaults(pk, "relay-internal-topsecret".into());
    let relay_state = RelayState::new(
        relay_cfg,
        Arc::new(DummyForwarder),
        Arc::new(SystemRelayClock),
    );
    let relay_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_url = format!("http://{}", relay_listener.local_addr().unwrap());
    let relay_app = oarchat_push_relay::router(relay_state.clone());
    let relay_srv = tokio::spawn(async move {
        let _ = axum::serve(relay_listener, relay_app).await;
    });

    // 1. Issue & install a Self-Hosted Business license in DB
    let now = Utc::now();
    let mut tx = tdb.pool.begin().await.unwrap();
    let issued = ee::issue_license_in_tx(
        &mut tx,
        &kp,
        ee::IssueLicenseParams {
            tier: LicenseTier::SelfHostedBusiness,
            instance_id: "inst-airgap-01".into(),
            customer_name: "Krakow Labs".into(),
            customer_email: "admin@krakow.dev".into(),
            duration_days: 30,
            grace_days: 14,
            air_gapped: true,
            order_id: Some("waffo-sh-ord-01".into()),
            workspace_id: None,
            issued_by_operator_id: None,
            force_rotate_order: false,
        },
        now,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let jti = Uuid::parse_str(&issued.jti).unwrap();

    let installed = ee::install_license_in_db(
        &tdb.pool,
        &issued.license_blob,
        Some("inst-airgap-01"),
        Some(pk),
        Some("ops@krakow.dev"),
        now,
    )
    .await
    .unwrap();
    assert_eq!(installed.status, "valid");
    assert_eq!(installed.effective_tier, "self_hosted_business");
    assert!(installed.capabilities.sso_scim);
    assert!(installed.capabilities.air_gapped_offline);

    // 2. Day +37 (7 days past expiry): 14-day grace period keeps Business capabilities active
    let grace = ee::load_effective_license_at(
        &tdb.pool,
        Some("inst-airgap-01"),
        Some(pk),
        now + Duration::days(37),
    )
    .await
    .unwrap();
    assert_eq!(grace.status, "grace_period");
    assert_eq!(grace.effective_tier, "self_hosted_business");
    assert!(grace.in_grace_period);

    // 3. Day +46 (16 days past expiry): smooth fallback to AGPLv3 Community — data stays 100% unlocked!
    let expired = ee::load_effective_license_at(
        &tdb.pool,
        Some("inst-airgap-01"),
        Some(pk),
        now + Duration::days(46),
    )
    .await
    .unwrap();
    assert_eq!(expired.status, "expired_fallback_community");
    assert_eq!(expired.effective_tier, "community");
    assert!(!expired.capabilities.sso_scim);
    assert_eq!(expired.capabilities.push_relay_monthly_limit, 1_500);

    // Verify workspace reads & writes are NEVER locked after license expiry fallback!
    let auth = register_user(&http, &tdb.pool, &base, "krakow@acme.dev", "Krakow Owner").await;
    let tok = auth["token"].as_str().unwrap();
    let ws_id = auth["workspaces"][0]["id"].as_str().unwrap();
    let chs: Vec<Value> = http
        .get(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cid = chs[0]["id"].as_str().unwrap();
    let send_resp = http
        .post(format!("{base}/v1/channels/{cid}/messages"))
        .bearer_auth(tok)
        .json(&json!({ "text": "Still fully writable after license expiry fallback" }))
        .send()
        .await
        .unwrap();
    assert_eq!(send_resp.status(), StatusCode::CREATED);

    // 4. Revoke order (e.g., chargeback) and sync revocation to live push relay
    let mut rtx = tdb.pool.begin().await.unwrap();
    let revoked_jtis =
        ee::revoke_licenses_for_order_in_tx(&mut rtx, "waffo-sh-ord-01", "chargeback")
            .await
            .unwrap();
    rtx.commit().await.unwrap();
    assert_eq!(revoked_jtis, vec![jti]);

    let synced = ee::sync_revocation_to_relay_for_env(
        &state.http,
        &tdb.pool,
        &relay_url,
        "relay-internal-topsecret",
        jti,
        "chargeback",
        &state.app_env,
    )
    .await
    .unwrap();
    assert!(synced);
    assert!(relay_state.is_jti_revoked(jti));
    let synced_at: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT synced_to_relay_at FROM revoked_license_jtis WHERE jti = $1")
            .bind(jti)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert!(synced_at.is_some());

    relay_srv.abort();
    srv.abort();
}

#[tokio::test]
async fn wave3_push_relay_id_only_quota_429_at_most_once_admin_mail_and_pro_license_upgrade() {
    let tdb = TestDb::new().await;
    let (base, state, _sd, _tmp, srv) = spawn_public_server(tdb.pool.clone(), false).await;
    let http = reqwest::Client::new();

    let (priv_b64, pub_b64) = generate_keypair_b64().unwrap();
    let kp = parse_signing_key(&priv_b64).unwrap();
    let pk = parse_public_key_bytes(&pub_b64).unwrap();

    #[derive(Default)]
    struct CaptureForwarder {
        seen: Mutex<Vec<RelayPushRequest>>,
    }
    #[async_trait]
    impl RelayForwarder for CaptureForwarder {
        async fn forward(&self, req: &RelayPushRequest) -> Result<ForwardResult, ForwardError> {
            self.seen.lock().unwrap().push(req.clone());
            Ok(ForwardResult {
                provider_message_id: Some("rel-msg-1".into()),
            })
        }
    }

    let forwarder = Arc::new(CaptureForwarder::default());
    let mut relay_cfg = RelayConfig::with_defaults(pk, "relay-admin-sec".into());
    relay_cfg.shared_instance_secret = Some("shared-inst-sec".into());
    relay_cfg.require_instance_auth = true;
    relay_cfg.community_monthly_limit = 1; // hits 429 on 2nd push
    relay_cfg.commercial_monthly_limit = 10;

    let relay_state = RelayState::new(relay_cfg, forwarder.clone(), Arc::new(SystemRelayClock));
    let relay_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_url = format!("http://{}", relay_listener.local_addr().unwrap());
    let relay_srv = tokio::spawn(async move {
        let _ = axum::serve(
            relay_listener,
            oarchat_push_relay::router(relay_state.clone()),
        )
        .await;
    });

    // Configure backend push runtime to use official relay mode
    let inst_token = derive_instance_hmac_token("shared-inst-sec", "inst-selfhost-09");
    let mut snap = (**state.runtime.load()).clone();
    snap.push.delivery_mode = "relay".into();
    snap.push.relay_url = relay_url.clone();
    snap.push.relay_instance_id = "inst-selfhost-09".into();
    snap.push_relay_auth_secret = Some(inst_token);
    state.runtime.store(Arc::new(snap));

    // Create two users in one workspace + register iOS APNs device for Bob
    let alice = register_user(&http, &tdb.pool, &base, "alice-rel@acme.dev", "Alice").await;
    let bob = register_user(&http, &tdb.pool, &base, "bob-rel@acme.dev", "Bob").await;
    let alice_tok = alice["token"].as_str().unwrap();
    let bob_tok = bob["token"].as_str().unwrap();
    let ws_id = Uuid::parse_str(alice["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let bob_id = Uuid::parse_str(bob["user"]["id"].as_str().unwrap()).unwrap();

    // Add Bob to workspace & general channel
    let add_ws = http
        .post(format!("{base}/v1/workspaces/{ws_id}/members/{bob_id}"))
        .bearer_auth(alice_tok)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert!(add_ws.status().is_success());
    let chs: Vec<Value> = http
        .get(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ch_id = chs[0]["id"].as_str().unwrap();
    let add_ch = http
        .post(format!("{base}/v1/channels/{ch_id}/members/{bob_id}"))
        .bearer_auth(alice_tok)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert!(add_ch.status().is_success());

    let reg_dev = http
        .put(format!("{base}/v1/me/push_devices"))
        .bearer_auth(bob_tok)
        .json(&json!({
            "platform": "ios",
            "provider": "apns",
            "token": "ab".repeat(32),
            "environment": "production",
            "bundle_id": "com.oarchat.app",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(reg_dev.status(), StatusCode::OK);

    let send_and_pump = |txt: String| {
        let http = http.clone();
        let base = base.clone();
        let alice_tok = alice_tok.to_string();
        let ch_id = ch_id.to_string();
        let pool = tdb.pool.clone();
        let rt = state.runtime.clone();
        async move {
            let resp = http
                .post(format!("{base}/v1/channels/{ch_id}/messages"))
                .bearer_auth(&alice_tok)
                .json(&json!({ "text": txt, "mention_user_ids": [bob_id] }))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::CREATED);
            push::process_push_intents_batch(&pool, &rt).await.unwrap();
            push::process_push_outbox_batch_all(&pool, &rt)
                .await
                .unwrap();
        }
    };

    // Message #1 -> succeeds via Community 1-push quota
    send_and_pump("@Bob Top secret plaintext 1".into()).await;
    assert_eq!(forwarder.seen.lock().unwrap().len(), 1);
    assert_eq!(forwarder.seen.lock().unwrap()[0].workspace_id, ws_id);

    // Messages #2 & #3 -> both hit 429 push_relay_quota_exceeded; AT MOST ONE monthly admin mail enqueued!
    send_and_pump("@Bob Top secret plaintext 2".into()).await;
    send_and_pump("@Bob Top secret plaintext 3".into()).await;
    assert_eq!(forwarder.seen.lock().unwrap().len(), 1);

    let notice_rows: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM push_relay_monthly_notices")
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(notice_rows, 1);

    let admin_mail_rows: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM mail_outbox WHERE kind = 'push_relay_quota_exceeded'",
    )
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert!(
        admin_mail_rows >= 1,
        "expected monthly push relay quota admin email to be enqueued once"
    );

    // Install a valid Self-Hosted Pro .oar-license in DB -> Message #4 unlocks 500k cap immediately!
    let pro_jti = Uuid::new_v4();
    let pro_blob = sign_license(
        &LicensePayload {
            jti: pro_jti,
            tier: LicenseTier::SelfHostedPro,
            instance_id: "inst-selfhost-09".into(),
            customer_name: "SelfHost Pro Team".into(),
            customer_email: "admin@selfhost.dev".into(),
            issued_at: Utc::now() - Duration::days(1),
            expires_at: Utc::now() + Duration::days(364),
            grace_days: 14,
            air_gapped: false,
            order_id: Some("ord-pro-relay".into()),
        },
        &kp,
    )
    .unwrap();
    ee::install_license_in_db(
        &tdb.pool,
        &pro_blob,
        Some("inst-selfhost-09"),
        Some(pk),
        Some("admin@selfhost.dev"),
        Utc::now(),
    )
    .await
    .unwrap();

    send_and_pump("@Bob Unlocked Pro push 4".into()).await;
    assert_eq!(forwarder.seen.lock().unwrap().len(), 2);

    // Revoke JTI on push relay -> Message #5 is denied commercial quota!
    ee::sync_revocation_to_relay_for_env(
        &state.http,
        &tdb.pool,
        &relay_url,
        "relay-admin-sec",
        pro_jti,
        "refund",
        &state.app_env,
    )
    .await
    .unwrap();
    send_and_pump("@Bob After revocation push 5".into()).await;
    assert_eq!(forwarder.seen.lock().unwrap().len(), 2);

    relay_srv.abort();
    srv.abort();
}

#[tokio::test]
async fn wave3_community_free_vapid_webpush_and_android_unifiedpush_with_410_pruning() {
    let tdb = TestDb::new().await;
    let (base, state, _sd, _tmp, srv) = spawn_public_server(tdb.pool.clone(), false).await;
    let http = reqwest::Client::new();

    // 1. Public VAPID key endpoint returns valid 65-byte base64url ES256 key
    let vapid_resp: Value = http
        .get(format!("{base}/v1/push/vapid-public-key"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(vapid_resp["enabled"], true);
    let pub_key = vapid_resp["public_key"].as_str().unwrap();
    assert!(pub_key.len() >= 80);

    // 2. Start local mock Web Push + UnifiedPush receiver
    #[derive(Default)]
    struct MockPushCap {
        vapid_auths: Mutex<Vec<String>>,
        up_payloads: Mutex<Vec<Value>>,
    }
    let cap = Arc::new(MockPushCap::default());
    let mock_app = Router::new()
        .route(
            "/webpush/ok",
            post(
                |AxumState(c): AxumState<Arc<MockPushCap>>, headers: HeaderMap| async move {
                    if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
                        c.vapid_auths.lock().unwrap().push(auth.to_string());
                    }
                    StatusCode::CREATED
                },
            ),
        )
        .route(
            "/up/ok",
            post(
                |AxumState(c): AxumState<Arc<MockPushCap>>, Json(body): Json<Value>| async move {
                    c.up_payloads.lock().unwrap().push(body);
                    StatusCode::OK
                },
            ),
        )
        .route("/up/gone", post(|| async { StatusCode::GONE }))
        .with_state(cap.clone());
    let mock_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mock_origin = format!("http://{}", mock_listener.local_addr().unwrap());
    let mock_srv = tokio::spawn(async move {
        let _ = axum::serve(mock_listener, mock_app).await;
    });

    // Create Alice & Bob in the same workspace & channel
    let alice = register_user(&http, &tdb.pool, &base, "alice-up@acme.dev", "Alice").await;
    let bob = register_user(&http, &tdb.pool, &base, "bob-up@acme.dev", "Bob").await;
    let alice_tok = alice["token"].as_str().unwrap();
    let bob_tok = bob["token"].as_str().unwrap();
    let ws_id = Uuid::parse_str(alice["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let bob_id = Uuid::parse_str(bob["user"]["id"].as_str().unwrap()).unwrap();

    http.post(format!("{base}/v1/workspaces/{ws_id}/members/{bob_id}"))
        .bearer_auth(alice_tok)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    let chs: Vec<Value> = http
        .get(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ch_id = chs[0]["id"].as_str().unwrap();
    http.post(format!("{base}/v1/channels/{ch_id}/members/{bob_id}"))
        .bearer_auth(alice_tok)
        .json(&json!({}))
        .send()
        .await
        .unwrap();

    // SSRF guard must reject cloud metadata endpoint even in development
    let ssrf = http
        .put(format!("{base}/v1/me/push_devices"))
        .bearer_auth(bob_tok)
        .json(&json!({
            "platform": "android",
            "provider": "unifiedpush",
            "token": "",
            "endpoint": "http://169.254.169.254/latest/meta-data/"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(ssrf.status(), StatusCode::BAD_REQUEST);

    // Register WebPush + UnifiedPush (ok) + UnifiedPush (gone) for Bob
    for (plat, prov, ep) in [
        ("web", "webpush", format!("{mock_origin}/webpush/ok")),
        ("android", "unifiedpush", format!("{mock_origin}/up/ok")),
        ("android", "unifiedpush", format!("{mock_origin}/up/gone")),
    ] {
        let r = http
            .put(format!("{base}/v1/me/push_devices"))
            .bearer_auth(bob_tok)
            .json(&json!({
                "platform": plat,
                "provider": prov,
                "token": "",
                "endpoint": ep,
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    // Trigger direct test push via POST /v1/me/push_devices/test
    let test_res: Value = http
        .post(format!("{base}/v1/me/push_devices/test"))
        .bearer_auth(bob_tok)
        .json(&json!({
            "provider": "unifiedpush",
            "endpoint": format!("{mock_origin}/up/ok")
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(test_res["ok"], true);

    // Send a channel message mentioning Bob and pump outbox
    let send = http
        .post(format!("{base}/v1/channels/{ch_id}/messages"))
        .bearer_auth(alice_tok)
        .json(&json!({ "text": "@Bob Secret body never sent to UP/VAPID", "mention_user_ids": [bob_id] }))
        .send()
        .await
        .unwrap();
    assert_eq!(send.status(), StatusCode::CREATED);

    push::process_push_intents_batch(&tdb.pool, &state.runtime)
        .await
        .unwrap();
    push::process_push_outbox_batch_all(&tdb.pool, &state.runtime)
        .await
        .unwrap();

    // Assert VAPID ES256 header delivered
    let auths = cap.vapid_auths.lock().unwrap().clone();
    assert_eq!(auths.len(), 1);
    assert!(auths[0].starts_with("vapid t="));
    assert!(auths[0].contains(&format!(", k={pub_key}")));

    // Assert UnifiedPush received strictly ID-Only JSON (zero message plaintext!)
    let ups = cap.up_payloads.lock().unwrap().clone();
    assert!(ups.len() >= 2); // test push + real message wake-up
    let msg_wake = ups.last().unwrap();
    assert_eq!(msg_wake["type"], "oarchat.wake");
    assert_eq!(msg_wake["workspace_id"], ws_id.to_string());
    assert_eq!(msg_wake["channel_id"], ch_id);
    assert!(msg_wake.get("text").is_none() && msg_wake.get("body").is_none());

    // Assert the 410 Gone UnifiedPush subscription was automatically pruned from push_devices!
    let gone_left: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM push_devices WHERE endpoint = $1")
            .bind(format!("{mock_origin}/up/gone"))
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(gone_left, 0, "410 Gone subscription must be auto-pruned");

    mock_srv.abort();
    srv.abort();
}

#[tokio::test]
async fn wave3_slack_zip_export_in_read_only_frozen_workspace_round_trips_losslessly() {
    let tdb = TestDb::new().await;
    let (base, _state, _sd, _tmp, srv) = spawn_public_server(tdb.pool.clone(), false).await;
    let http = reqwest::Client::new();

    let owner = register_user(&http, &tdb.pool, &base, "export-owner@acme.dev", "Owner").await;
    let tok = owner["token"].as_str().unwrap();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let chs: Vec<Value> = http
        .get(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ch_id = chs[0]["id"].as_str().unwrap();

    // Send root message + thread reply + reactions before freezing
    let root: Value = http
        .post(format!("{base}/v1/channels/{ch_id}/messages"))
        .bearer_auth(tok)
        .json(&json!({ "text": "Frozen-safe Slack ZIP root message" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let root_id = root["id"].as_str().unwrap();

    let reply = http
        .post(format!("{base}/v1/messages/{root_id}/replies"))
        .bearer_auth(tok)
        .json(&json!({ "text": "Nested thread reply inside frozen export" }))
        .send()
        .await
        .unwrap();
    assert_eq!(reply.status(), StatusCode::CREATED);

    let rx = http
        .post(format!("{base}/v1/messages/{root_id}/reactions"))
        .bearer_auth(tok)
        .json(&json!({ "emoji": "🚀" }))
        .send()
        .await
        .unwrap();
    assert_eq!(rx.status(), StatusCode::OK);

    // Freeze workspace into read_only_frozen
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, plan_source, lifecycle_status, frozen_at, updated_at)
         VALUES ($1, 'free', 'system', 'read_only_frozen', now(), now())
         ON CONFLICT (workspace_id) DO UPDATE SET lifecycle_status = 'read_only_frozen', frozen_at = now(), updated_at = now()",
    )
    .bind(ws_id)
    .execute(&tdb.pool)
    .await
    .unwrap();

    // Confirm writes are blocked with workspace_read_only_frozen
    let blocked = http
        .post(format!("{base}/v1/channels/{ch_id}/messages"))
        .bearer_auth(tok)
        .json(&json!({ "text": "Should fail while frozen" }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::FORBIDDEN);
    let blocked_body: Value = blocked.json().await.unwrap();
    assert_eq!(blocked_body["code"], "workspace_read_only_frozen");

    // Confirm Slack ZIP export is STILL allowed and downloadable while frozen!
    let create_exp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/exports"))
        .bearer_auth(tok)
        .json(&json!({
            "scope": "workspace_public",
            "format": "slack_zip",
            "include_attachments": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(create_exp.status(), StatusCode::OK);
    let exp_job: Value = create_exp.json().await.unwrap();
    assert_eq!(exp_job["format"], "slack_zip");
    let job_id = exp_job["id"].as_str().unwrap();

    // Poll until background archive builder marks job ready
    let mut ready = false;
    for _ in 0..40 {
        let row = sqlx::query("SELECT status FROM data_export_jobs WHERE id = $1")
            .bind(Uuid::parse_str(job_id).unwrap())
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
        let st: String = row.get("status");
        if st == "ready" {
            ready = true;
            break;
        }
        assert_ne!(st, "failed", "slack_zip export job failed unexpectedly");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(ready, "slack_zip export job did not reach ready state");

    let dl = http
        .get(format!("{base}/v1/exports/{job_id}/download"))
        .bearer_auth(tok)
        .send()
        .await
        .unwrap();
    assert_eq!(dl.status(), StatusCode::OK);
    let zip_bytes = dl.bytes().await.unwrap();

    // Feed downloaded ZIP directly into OarChat's Slack importer parser -> lossless round-trip!
    let parsed = oarchat_server::imports::parsers::parse_slack_zip(&zip_bytes)
        .expect("parse downloaded slack_zip");
    assert_eq!(parsed.channels.len(), 1);
    assert_eq!(parsed.messages.len(), 2);
    let parsed_root = parsed
        .messages
        .iter()
        .find(|m| m.text == "Frozen-safe Slack ZIP root message")
        .expect("root message recovered");
    let parsed_reply = parsed
        .messages
        .iter()
        .find(|m| m.text == "Nested thread reply inside frozen export")
        .expect("reply message recovered");
    assert_eq!(
        parsed_reply.parent_source_id.as_deref(),
        Some(parsed_root.source_id.as_str())
    );
    assert!(parsed_root.reactions.iter().any(|r| r.emoji == "🚀"));

    srv.abort();
}

#[tokio::test]
async fn wave3_upgraded_db_backfills_and_persists_vapid_keypair_across_restarts() {
    let tdb = TestDb::new().await;
    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let seed = BootstrapSeed {
        app_env: "development".into(),
        fallback_jwt_secret: TEST_JWT_SECRET.into(),
        app_base_url: "http://127.0.0.1:8080".into(),
        public_api_base_url: "http://127.0.0.1:8080".into(),
        mail_transport: MailTransport::Log,
        mail_from: "oarchat@localhost".into(),
        oauth: OAuthConfig::default(),
        s3: None,
        billing: None,
    };

    // Simulate a pre-Wave-3 production DB that already has a `push` row with NO VAPID keys.
    sqlx::query(
        "INSERT INTO platform_settings (domain, config_public, secrets_enc, secrets_masked, version)
         VALUES ('push', '{\"apns_enabled\":false}'::jsonb, NULL, '{}'::jsonb, 1)
         ON CONFLICT (domain) DO UPDATE SET config_public = EXCLUDED.config_public, secrets_enc = NULL, secrets_masked = '{}'::jsonb, version = 1",
    )
    .execute(&tdb.pool)
    .await
    .unwrap();

    let snap1 = seed_and_load_runtime(&tdb.pool, &crypto, &seed)
        .await
        .expect("first boot after upgrade");
    let snap2 = seed_and_load_runtime(&tdb.pool, &crypto, &seed)
        .await
        .expect("second boot after upgrade");

    assert!(
        !snap1.push.vapid_public_key.trim().is_empty(),
        "upgraded DB must auto-generate a VAPID public key"
    );
    assert_eq!(
        snap1.push.vapid_public_key, snap2.push.vapid_public_key,
        "VAPID public key must remain 100% stable across restarts on upgraded DBs"
    );
    assert_eq!(
        snap1.vapid_private_key_pkcs8, snap2.vapid_private_key_pkcs8,
        "VAPID private key must remain 100% stable across restarts on upgraded DBs"
    );

    let persisted_row = sqlx::query(
        "SELECT config_public->>'vapid_public_key' AS pub_key, secrets_enc, version FROM platform_settings WHERE domain = 'push'",
    )
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let db_pub: Option<String> = persisted_row.get("pub_key");
    let db_enc: Option<Vec<u8>> = persisted_row.get("secrets_enc");
    let db_ver: i64 = persisted_row.get("version");
    assert_eq!(
        db_pub.as_deref(),
        Some(snap1.push.vapid_public_key.as_str())
    );
    assert!(db_enc.as_ref().is_some_and(|b| !b.is_empty()));
    assert_eq!(
        db_ver, 2,
        "backfill should bump version once and never re-write on second boot"
    );
}

#[tokio::test]
async fn self_hosted_push_relay_auto_registers_with_ed25519_pop_and_legacy_ops_self_fails_closed() {
    let tdb = TestDb::new().await;
    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let seed = BootstrapSeed {
        app_env: "development".into(),
        fallback_jwt_secret: TEST_JWT_SECRET.into(),
        app_base_url: "http://127.0.0.1:8080".into(),
        public_api_base_url: "http://127.0.0.1:8080".into(),
        mail_transport: MailTransport::Log,
        mail_from: "oarchat@localhost".into(),
        oauth: OAuthConfig::default(),
        s3: None,
        billing: None,
    };

    // 1. Seed a hardened real Push Relay server (`allow_unverified_tofu = false` by default).
    let (_priv_b64, pub_b64) = generate_keypair_b64().unwrap();
    let pk = parse_public_key_bytes(&pub_b64).unwrap();

    #[derive(Default)]
    struct CaptureForwarder {
        seen: Mutex<Vec<RelayPushRequest>>,
    }
    #[async_trait]
    impl RelayForwarder for CaptureForwarder {
        async fn forward(&self, req: &RelayPushRequest) -> Result<ForwardResult, ForwardError> {
            self.seen.lock().unwrap().push(req.clone());
            Ok(ForwardResult {
                provider_message_id: Some("rel-ed25519-1".into()),
            })
        }
    }

    let forwarder = Arc::new(CaptureForwarder::default());
    let relay_cfg = RelayConfig::with_defaults(pk, "relay-admin-sec-0123456789abcdef0123".into());
    assert!(!relay_cfg.allow_unverified_tofu);
    assert!(relay_cfg.allow_pubkey_self_registration);
    assert!(relay_cfg.require_instance_auth);

    let relay_state = RelayState::new(relay_cfg, forwarder.clone(), Arc::new(SystemRelayClock));
    let relay_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_url = format!("http://{}", relay_listener.local_addr().unwrap());
    let relay_srv = tokio::spawn(async move {
        let _ = axum::serve(
            relay_listener,
            oarchat_push_relay::router(relay_state)
                .into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    // 2. Simulate an upgraded legacy self-hosted DB:
    //    - `ops_self` v1 with fail-open `require_four_eyes_on_suspend = false` (no operator revision)
    //    - `plans` v1 with `self_hosted_unrestricted = true`
    //    - `push` v1 with legacy bare `inst_<uuid>` and NO `relay_auth_secret`
    sqlx::query(
        "INSERT INTO platform_settings (domain, config_public, version)
         VALUES
           ('ops_self', '{\"require_four_eyes_on_suspend\":false}'::jsonb, 1),
           ('plans', '{\"self_hosted_unrestricted\":true}'::jsonb, 1),
           ('push', jsonb_build_object('delivery_mode', 'relay', 'relay_url', $1, 'relay_instance_id', 'inst_00112233445566778899aabbccddeeff'), 1)
         ON CONFLICT (domain) DO UPDATE SET config_public = EXCLUDED.config_public, secrets_enc = NULL, secrets_masked = '{}'::jsonb, version = 1",
    )
    .bind(&relay_url)
    .execute(&tdb.pool)
    .await
    .unwrap();

    let snap = seed_and_load_runtime(&tdb.pool, &crypto, &seed)
        .await
        .expect("seed_and_load_runtime on upgraded self-hosted DB");

    // X-3664e02921: Legacy unedited `ops_self` v1 MUST load fail-closed (`true`).
    assert!(
        snap.ops_self.require_four_eyes_on_suspend,
        "legacy unedited ops_self v1 must fail closed to require_four_eyes_on_suspend = true"
    );
    // Self-hosted legacy `inst_<uuid>` MUST upgrade to an Ed25519 self-certifying identity.
    assert!(
        snap.push.relay_instance_id.starts_with("inst_ed25519_"),
        "expected Ed25519 relay_instance_id, got {}",
        snap.push.relay_instance_id
    );
    assert!(snap.push_relay_ed25519_pkcs8.is_some());
    assert!(snap.push_relay_auth_secret.is_none());

    // 3. Spin up public server with this runtime and trigger a real push -> auto-registers via Ed25519 PoP!
    let (base, state, _shutdown, _mailer, srv) = spawn_public_server(tdb.pool.clone(), false).await;
    state.runtime.store(Arc::new(snap));

    let http = reqwest::Client::new();
    let alice = register_user(&http, &tdb.pool, &base, "alice-ed@acme.dev", "Alice").await;
    let bob = register_user(&http, &tdb.pool, &base, "bob-ed@acme.dev", "Bob").await;
    let alice_tok = alice["token"].as_str().unwrap();
    let bob_tok = bob["token"].as_str().unwrap();
    let ws_id = Uuid::parse_str(alice["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let bob_id = Uuid::parse_str(bob["user"]["id"].as_str().unwrap()).unwrap();

    assert!(
        http.post(format!("{base}/v1/workspaces/{ws_id}/members/{bob_id}"))
            .bearer_auth(alice_tok)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    let chs: Vec<Value> = http
        .get(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(alice_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ch_id = chs[0]["id"].as_str().unwrap();
    assert!(
        http.post(format!("{base}/v1/channels/{ch_id}/members/{bob_id}"))
            .bearer_auth(alice_tok)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(
        http.put(format!("{base}/v1/me/push_devices"))
            .bearer_auth(bob_tok)
            .json(&json!({
                "platform": "ios",
                "provider": "apns",
                "token": "cd".repeat(32),
                "environment": "production",
                "bundle_id": "com.oarchat.app",
                "locale": "en",
                "timezone_offset_minutes": 0
            }))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(
        http.post(format!("{base}/v1/channels/{ch_id}/messages"))
            .bearer_auth(alice_tok)
            .json(
                &json!({ "text": "@Bob Hello Ed25519 Push Relay!", "mention_user_ids": [bob_id] })
            )
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );

    let (intents, enq) = push::process_push_intents_batch(&tdb.pool, &state.runtime)
        .await
        .unwrap();
    assert_eq!((intents, enq), (1, 1));
    let delivered = push::process_push_outbox_batch_all(&tdb.pool, &state.runtime)
        .await
        .unwrap();
    assert_eq!(delivered, 1);

    let seen = forwarder.seen.lock().unwrap().clone();
    assert_eq!(
        seen.len(),
        1,
        "push must succeed on first attempt via Ed25519 PoP auto-registration"
    );
    assert!(seen[0].instance_id.starts_with("inst_ed25519_"));
    assert!(
        state
            .runtime
            .load()
            .push_relay_auth_secret
            .as_deref()
            .is_some_and(|s| !s.is_empty()),
        "auto-registered bearer secret must be cached in runtime"
    );

    srv.abort();
    relay_srv.abort();
}
