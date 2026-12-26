//! End-to-end PostgreSQL + Axum HTTP integration tests for OarChat Live Support:
//! - Migration `0080_live_support.sql` schema & constraints
//! - RBAC gating (`support_admin_required`, `support_agent_required`, zero secret leak for non-admins)
//! - HMAC-SHA256 secret visibility, rotation, and `identify()` verified session reuse/reopen
//! - Dynamic per-workspace CORS & domain allowlist enforcement (`support_domain_not_allowed`)
//! - Routing modes (`single`, `round_robin`, `pool`), unassign/return-to-pool, and resolve preserving assignee
//! - Strict SQL-enforced internal note isolation (`is_internal = FALSE` for visitors)
//! - Coalesced offline reply mail enqueue (`support_offline_reply` in `mail_outbox`)
//! - Remote master switch kill (`enabled = false` -> `403 support_disabled`)
//! - Embeddable widget endpoints (`/widget.js`, `/support-widget/frame`, `/support-widget/frame.js`)

use arc_swap::ArcSwap;
use async_trait::async_trait;
use axum::http::StatusCode;
use hmac::{Hmac, Mac};
use oarchat_protocol::support::{
    CreateSupportSessionRequest, CreateSupportSessionResponse, PublicSupportMessageRequest,
    PublicSupportMessagesResponse, PublicSupportPageUpdateRequest, PublicSupportWidgetConfigDto,
    SendSupportMessageRequest, SetSupportAgentRequest, SupportAttachmentDto, SupportConfigDto,
    SupportMessageDto, SupportMessagesResponse, SupportRoutingMode, SupportSessionDto,
    SupportSessionStatus, SupportSessionsResponse, UpdateSupportConfigRequest,
    UpdateSupportSessionRequest,
};
use oarchat_server::config::MailTransport;
use oarchat_server::dynamic_config::{BootstrapSeed, ConfigCrypto, seed_and_load_runtime};
use oarchat_server::oauth::OAuthConfig;
use oarchat_server::state::AppState;
use oarchat_server::storage::LocalStorage;
use oarchat_server::test_db::TestDb;
use oarchat_server::{api, email_tokens};
use serde_json::{Value, json};
use sha2::Sha256;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

const TEST_JWT_SECRET: &str = "live-support-integration-jwt-secret-32-chars-min-2026";
const TEST_MASTER_KEY: [u8; 32] = [0x5a; 32];

fn sign_identify_hmac(secret: &str, external_id: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("hmac key");
    mac.update(external_id.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

async fn spawn_server(
    pool: sqlx::PgPool,
) -> (
    String,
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
    .with_runtime(runtime, crypto, "development".into());

    let app = api::router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    (base_url, shutdown_tx, files_dir, handle)
}

async fn register_user(
    http: &reqwest::Client,
    pool: &sqlx::PgPool,
    base: &str,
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
        .post(format!("{base}/v1/auth/register"))
        .json(&json!({
            "email": email,
            "password": "Password123!",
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
async fn live_support_end_to_end_rbac_cors_routing_internal_isolation_mail_and_kill_switch() {
    let tdb = TestDb::new().await;
    let (base, _sd, _tmp, srv) = spawn_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();

    // 1. Register workspace owner (Alice), regular member/agent (Bob), non-agent member (Carol),
    // external guest (Dave), and another non-agent member named "Acme" (Erin) for mention-boundary tests.
    let alice = register_user(&http, &tdb.pool, &base, "alice-sup@acme.dev", "Alice").await;
    let bob = register_user(&http, &tdb.pool, &base, "bob-sup@acme.dev", "Bob").await;
    let carol = register_user(&http, &tdb.pool, &base, "carol-sup@acme.dev", "Carol").await;
    let dave = register_user(&http, &tdb.pool, &base, "dave-guest@acme.dev", "Dave").await;
    let erin = register_user(&http, &tdb.pool, &base, "erin-sup@acme.dev", "Acme").await;
    let alice_tok = alice["token"].as_str().unwrap().to_string();
    let bob_tok = bob["token"].as_str().unwrap().to_string();
    let carol_tok = carol["token"].as_str().unwrap().to_string();
    let dave_tok = dave["token"].as_str().unwrap().to_string();
    let erin_tok = erin["token"].as_str().unwrap().to_string();
    let alice_id = Uuid::parse_str(alice["user"]["id"].as_str().unwrap()).unwrap();
    let bob_id = Uuid::parse_str(bob["user"]["id"].as_str().unwrap()).unwrap();
    let carol_id = Uuid::parse_str(carol["user"]["id"].as_str().unwrap()).unwrap();
    let dave_id = Uuid::parse_str(dave["user"]["id"].as_str().unwrap()).unwrap();
    let erin_id = Uuid::parse_str(erin["user"]["id"].as_str().unwrap()).unwrap();
    let ws_id = Uuid::parse_str(alice["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    for (uid, role) in [
        (bob_id, "member"),
        (carol_id, "member"),
        (dave_id, "guest"),
        (erin_id, "member"),
    ] {
        sqlx::query(
            "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
        )
        .bind(ws_id)
        .bind(uid)
        .bind(role)
        .execute(&tdb.pool)
        .await
        .unwrap();
    }

    // 2. Non-admin member cannot configure Live Support
    let forbidden_cfg = http
        .put(format!("{base}/v1/workspaces/{ws_id}/support/config"))
        .bearer_auth(&bob_tok)
        .json(&UpdateSupportConfigRequest {
            enabled: Some(true),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(forbidden_cfg.status(), StatusCode::FORBIDDEN);

    // 3. Owner enables Live Support, sets allowed domains, and inspects HMAC secret
    let cfg_resp: SupportConfigDto = http
        .put(format!("{base}/v1/workspaces/{ws_id}/support/config"))
        .bearer_auth(&alice_tok)
        .json(&UpdateSupportConfigRequest {
            enabled: Some(true),
            brand_name: Some("Acme Live Support".into()),
            allowed_domains: Some(vec!["acme.example".into(), "*.docs.acme.example".into()]),
            routing_mode: Some(SupportRoutingMode::RoundRobin),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(cfg_resp.enabled);
    assert!(cfg_resp.can_manage);
    assert!(cfg_resp.has_hmac_secret);
    let initial_secret = cfg_resp
        .hmac_secret
        .clone()
        .expect("workspace admin must receive hmac_secret");
    assert!(!cfg_resp.site_key.is_empty());
    // SupportConfigDto Debug impl must redact hmac_secret
    let cfg_debug = format!("{cfg_resp:?}");
    assert!(
        !cfg_debug.contains(&initial_secret),
        "SupportConfigDto Debug output must redact hmac_secret"
    );

    // 4. Rotate HMAC secret -> generates a brand-new secret
    let rotated_cfg: SupportConfigDto = http
        .put(format!("{base}/v1/workspaces/{ws_id}/support/config"))
        .bearer_auth(&alice_tok)
        .json(&UpdateSupportConfigRequest {
            rotate_hmac_secret: true,
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let active_secret = rotated_cfg
        .hmac_secret
        .clone()
        .expect("rotated hmac_secret returned");
    assert_ne!(initial_secret, active_secret);

    // 5. Designate Alice and Bob as agents; Carol stays a non-agent member
    for uid in [alice_id, bob_id] {
        let resp = http
            .put(format!("{base}/v1/workspaces/{ws_id}/support/agents/{uid}"))
            .bearer_auth(&alice_tok)
            .json(&SetSupportAgentRequest {
                is_agent: true,
                duty_online: Some(true),
            })
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    // External guest (Dave) CANNOT be designated as a support agent or access support config/sessions
    let guest_agent_attempt = http
        .put(format!(
            "{base}/v1/workspaces/{ws_id}/support/agents/{dave_id}"
        ))
        .bearer_auth(&alice_tok)
        .json(&SetSupportAgentRequest {
            is_agent: true,
            duty_online: Some(true),
        })
        .send()
        .await
        .unwrap();
    assert!(
        guest_agent_attempt.status() == StatusCode::BAD_REQUEST
            || guest_agent_attempt.status() == StatusCode::FORBIDDEN,
        "guest must not be assignable as support agent, got {}",
        guest_agent_attempt.status()
    );
    let guest_sessions_attempt = http
        .get(format!("{base}/v1/workspaces/{ws_id}/support/sessions"))
        .bearer_auth(&dave_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(guest_sessions_attempt.status(), StatusCode::FORBIDDEN);

    // Non-agent Carol sees zero secret/config leak and gets 403 on sessions
    let carol_cfg: SupportConfigDto = http
        .get(format!("{base}/v1/workspaces/{ws_id}/support/config"))
        .bearer_auth(&carol_tok)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!carol_cfg.is_agent);
    assert!(carol_cfg.hmac_secret.is_none());
    assert!(carol_cfg.site_key.is_empty());

    let carol_sessions = http
        .get(format!("{base}/v1/workspaces/{ws_id}/support/sessions"))
        .bearer_auth(&carol_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(carol_sessions.status(), StatusCode::FORBIDDEN);

    // Agent Bob (non-admin) also never receives hmac_secret
    let bob_cfg: SupportConfigDto = http
        .get(format!("{base}/v1/workspaces/{ws_id}/support/config"))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(bob_cfg.is_agent);
    assert!(!bob_cfg.can_manage);
    assert!(bob_cfg.hmac_secret.is_none());

    // 6. Widget static endpoints + dynamic CSP frame-ancestors + dynamic CORS
    let loader_resp = http.get(format!("{base}/widget.js")).send().await.unwrap();
    assert_eq!(loader_resp.status(), StatusCode::OK);
    let loader_body = loader_resp.text().await.unwrap();
    assert!(loader_body.contains("OarChatSupport"));

    let frame_resp = http
        .get(format!(
            "{base}/support-widget/frame?site_key={}",
            cfg_resp.site_key
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(frame_resp.status(), StatusCode::OK);
    assert_eq!(
        frame_resp
            .headers()
            .get("referrer-policy")
            .and_then(|v| v.to_str().ok()),
        Some("same-origin"),
        "widget iframe must use Referrer-Policy: same-origin so frame.js config fetch works in prod"
    );
    let csp = frame_resp
        .headers()
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(csp.contains("https://acme.example"));
    assert!(csp.contains("https://*.docs.acme.example"));
    assert!(
        csp.contains("https://docs.acme.example"),
        "wildcard allowed domain must also permit bare apex domain in CSP frame-ancestors"
    );

    // Allowed origin receives reflected Access-Control-Allow-Origin
    let pub_cfg_resp = http
        .get(format!(
            "{base}/v1/support/widget/config?site_key={}",
            cfg_resp.site_key
        ))
        .header("Origin", "https://acme.example")
        .send()
        .await
        .unwrap();
    assert_eq!(pub_cfg_resp.status(), StatusCode::OK);
    assert_eq!(
        pub_cfg_resp
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("https://acme.example")
    );
    let pub_cfg: PublicSupportWidgetConfigDto = pub_cfg_resp.json().await.unwrap();
    assert!(pub_cfg.enabled);
    assert!(pub_cfg.any_agent_online);
    assert_eq!(pub_cfg.agents.len(), 2);

    // Disallowed origin is rejected with 403 support_domain_not_allowed
    let blocked_create = http
        .post(format!("{base}/v1/support/sessions"))
        .header("Origin", "https://evil-acme.example")
        .json(&CreateSupportSessionRequest {
            site_key: cfg_resp.site_key.clone(),
            visitor_name: "Mallory".into(),
            visitor_email: "mallory@evil.example".into(),
            external_id: None,
            identity_hash: None,
            resume_session_id: None,
            resume_visitor_token: None,
            initial_message: "Should be blocked".into(),
            current_page: "/".into(),
            page_full: String::new(),
            referrer: String::new(),
            device: String::new(),
            location: String::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_create.status(), StatusCode::FORBIDDEN);
    assert!(
        blocked_create
            .headers()
            .get("access-control-allow-origin")
            .is_none(),
        "unauthorized origin must never receive Access-Control-Allow-Origin"
    );
    let blocked_json: Value = blocked_create.json().await.unwrap();
    assert_eq!(blocked_json["code"], "support_domain_not_allowed");

    // 7. Critical security regression: an attacker forging an unverified external_id MUST NOT
    // hijack a subsequent HMAC-verified identify() session or inherit attacker email.
    let ext_id = "crm_user_9001";
    let forged_unverified: CreateSupportSessionResponse = http
        .post(format!("{base}/v1/support/sessions"))
        .header("Origin", "https://acme.example")
        .json(&CreateSupportSessionRequest {
            site_key: cfg_resp.site_key.clone(),
            visitor_name: "Mallory".into(),
            visitor_email: "mallory@attacker.example".into(),
            external_id: Some(ext_id.into()),
            identity_hash: Some(
                "0000000000000000000000000000000000000000000000000000000000000000".into(),
            ),
            resume_session_id: None,
            resume_visitor_token: None,
            initial_message: "Attacker pre-planted session".into(),
            current_page: "/pricing".into(),
            page_full: String::new(),
            referrer: String::new(),
            device: String::new(),
            location: String::new(),
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!forged_unverified.verified);
    let stored_forged_ext: Option<String> =
        sqlx::query_scalar("SELECT visitor_external_id FROM support_sessions WHERE id = $1")
            .bind(forged_unverified.session_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert!(
        stored_forged_ext.is_none(),
        "unverified session must never persist visitor_external_id"
    );

    // Legitimate visitor creates verified session via HMAC identify() -> gets isolated session
    let valid_hash = sign_identify_hmac(&active_secret, ext_id);
    let vis_created: CreateSupportSessionResponse = http
        .post(format!("{base}/v1/support/sessions"))
        .header("Origin", "https://acme.example")
        .json(&CreateSupportSessionRequest {
            site_key: cfg_resp.site_key.clone(),
            visitor_name: "Lin Zhiyuan".into(),
            visitor_email: "zhiyuan@nova-labs.example".into(),
            external_id: Some(ext_id.into()),
            identity_hash: Some(valid_hash.clone()),
            resume_session_id: None,
            resume_visitor_token: None,
            initial_message: "Do you support SAML 2.0?".into(),
            current_page: "/pricing".into(),
            page_full: "https://acme.example/pricing".into(),
            referrer: "https://google.com".into(),
            device: "macOS · Chrome".into(),
            location: "zh-CN".into(),
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(vis_created.verified);
    assert_ne!(
        vis_created.session_id, forged_unverified.session_id,
        "verified identify() must NEVER bind to an unverified session"
    );
    assert_eq!(vis_created.messages.len(), 1);
    let sid = vis_created.session_id;
    let vis_tok = vis_created.visitor_token.clone();

    // Visitor WS endpoint must reject ?token= query parameter
    let ws_query_attempt = http
        .get(format!(
            "{base}/v1/support/ws?session_id={sid}&token={vis_tok}"
        ))
        .header("Origin", "https://acme.example")
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
        .send()
        .await
        .unwrap();
    assert_eq!(
        ws_query_attempt.status(),
        StatusCode::UNAUTHORIZED,
        "public support WS must reject query-string visitor_token"
    );
    let ws_query_json: Value = ws_query_attempt.json().await.unwrap();
    assert_eq!(ws_query_json["code"], "ws_query_token_forbidden");

    // Agent posts an internal note mentioning Bob & non-agent Carol (plus an email client@acme.com
    // that MUST NOT substring-match member Erin named "Acme", plus attempted guest dave_id).
    let internal_msg: SupportMessageDto = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}/messages"
        ))
        .bearer_auth(&alice_tok)
        .json(&SendSupportMessageRequest {
            body: "@Bob @Carol Enterprise prospect client@acme.com - offer 20% annual discount"
                .into(),
            is_internal: true,
            attachments: Vec::new(),
            mentioned_user_ids: vec![bob_id, carol_id, dave_id],
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(internal_msg.is_internal);
    assert!(internal_msg.mentioned_user_ids.contains(&carol_id));
    assert!(
        !internal_msg.mentioned_user_ids.contains(&dave_id),
        "guest must never be added to mentioned_user_ids"
    );
    assert!(
        !internal_msg.mentioned_user_ids.contains(&erin_id),
        "email client@acme.com must not substring-match member named Acme"
    );

    // Non-agent Carol now sees has_mentioned_sessions = true, can inspect the mentioned session,
    // can collaborate via internal note, and is strictly blocked from posting public replies.
    let carol_cfg_after: SupportConfigDto = http
        .get(format!("{base}/v1/workspaces/{ws_id}/support/config"))
        .bearer_auth(&carol_tok)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(carol_cfg_after.has_mentioned_sessions);

    let carol_list: SupportSessionsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/support/sessions"))
        .bearer_auth(&carol_tok)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(carol_list.sessions.len(), 1);
    assert_eq!(carol_list.sessions[0].id, sid);

    let carol_public_attempt = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}/messages"
        ))
        .bearer_auth(&carol_tok)
        .json(&SendSupportMessageRequest {
            body: "Unauthorized public message".into(),
            is_internal: false,
            attachments: Vec::new(),
            mentioned_user_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(carol_public_attempt.status(), StatusCode::FORBIDDEN);

    // Collaborator Carol tries to escalate by mentioning Erin in an internal note -> ignored
    let carol_note: SupportMessageDto = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}/messages"
        ))
        .bearer_auth(&carol_tok)
        .json(&SendSupportMessageRequest {
            body: "Approved 20% enterprise quote. @Acme".into(),
            is_internal: true,
            attachments: Vec::new(),
            mentioned_user_ids: vec![erin_id],
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(carol_note.is_internal);
    assert!(
        carol_note.mentioned_user_ids.is_empty(),
        "non-agent collaborator must not be able to grant session access to new users"
    );
    let erin_sessions = http
        .get(format!("{base}/v1/workspaces/{ws_id}/support/sessions"))
        .bearer_auth(&erin_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(
        erin_sessions.status(),
        StatusCode::FORBIDDEN,
        "Erin must remain denied after email substring and collaborator mention attempts"
    );

    // Agent uploads a private attachment for an internal note -> visitor MUST NOT download it
    let secret_att: SupportAttachmentDto = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}/attachments"
        ))
        .bearer_auth(&alice_tok)
        .header("content-type", "text/plain")
        .header("x-filename", "internal-margin.txt")
        .body(b"CONFIDENTIAL_INTERNAL_MARGIN".to_vec())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let _internal_with_att: SupportMessageDto = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}/messages"
        ))
        .bearer_auth(&alice_tok)
        .json(&SendSupportMessageRequest {
            body: "Internal cost sheet".into(),
            is_internal: true,
            attachments: vec![secret_att.clone()],
            mentioned_user_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let visitor_secret_dl = http
        .get(format!("{base}{}", secret_att.url))
        .header("Origin", "https://acme.example")
        .bearer_auth(&vis_tok)
        .send()
        .await
        .unwrap();
    assert!(
        visitor_secret_dl.status() == StatusCode::FORBIDDEN
            || visitor_secret_dl.status() == StatusCode::NOT_FOUND,
        "visitor must be blocked from downloading internal-note attachments, got {}",
        visitor_secret_dl.status()
    );

    // Round 2 security regression (Item 5): attempting to re-bind an already-bound internal
    // attachment in a public reply MUST fail and MUST NOT flip `is_internal` to FALSE.
    let rebind_internal_attempt = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}/messages"
        ))
        .bearer_auth(&alice_tok)
        .json(&SendSupportMessageRequest {
            body: String::new(),
            is_internal: false,
            attachments: vec![secret_att.clone()],
            mentioned_user_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(
        rebind_internal_attempt.status(),
        StatusCode::BAD_REQUEST,
        "re-binding an already-bound internal attachment must be ignored"
    );
    let still_internal: bool =
        sqlx::query_scalar("SELECT is_internal FROM support_attachments WHERE id = $1")
            .bind(secret_att.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert!(
        still_internal,
        "re-bind attempt must never flip internal attachment to public"
    );

    // Agent uploads a small PNG screenshot attachment & attaches it to a public reply
    let png_bytes: Vec<u8> = vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D,
    ];
    let uploaded_att: SupportAttachmentDto = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}/attachments"
        ))
        .bearer_auth(&alice_tok)
        .header("content-type", "image/png")
        .header("x-filename", "sso-diagram.png")
        .body(png_bytes.clone())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(uploaded_att.is_image);
    assert_eq!(uploaded_att.file_name, "sso-diagram.png");

    // Round 2 regression (Items 1 & 2): active_support_attachment_keys includes live uploads and
    // storage_backend is persisted so startup LocalStorage GC never deletes live support files.
    let active_keys = oarchat_server::support::active_support_attachment_keys(&tdb.pool)
        .await
        .expect("query active support attachment keys");
    assert!(
        active_keys.len() >= 2,
        "active_support_attachment_keys must include uploaded support attachments"
    );
    let att_backend: Option<String> =
        sqlx::query_scalar("SELECT storage_backend FROM support_attachments WHERE id = $1")
            .bind(uploaded_att.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(att_backend.as_deref(), Some("local"));

    // Round 2 regression (Item 6): attachment CORS preflight permits app origin + `Range` header
    // and exposes `Content-Disposition`.
    let att_preflight = http
        .request(
            reqwest::Method::OPTIONS,
            format!("{base}{}", uploaded_att.url),
        )
        .header("Origin", &base)
        .header("Access-Control-Request-Method", "GET")
        .header("Access-Control-Request-Headers", "authorization, range")
        .send()
        .await
        .unwrap();
    assert_eq!(att_preflight.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        att_preflight
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some(base.as_str())
    );
    assert!(
        att_preflight
            .headers()
            .get("access-control-allow-headers")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .contains("Range")
    );
    assert!(
        att_preflight
            .headers()
            .get("access-control-expose-headers")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .contains("Content-Disposition")
    );

    // Query-string tokens (?token= / ?access_token=) MUST be rejected on attachment download
    let query_tok_dl = http
        .get(format!("{base}{}?token={vis_tok}", uploaded_att.url))
        .send()
        .await
        .unwrap();
    assert_eq!(query_tok_dl.status(), StatusCode::UNAUTHORIZED);
    let query_jwt_dl = http
        .get(format!(
            "{base}{}?access_token={alice_tok}",
            uploaded_att.url
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(query_jwt_dl.status(), StatusCode::UNAUTHORIZED);

    // Visitor navigates to /security without sending a message -> Page Trail updates live
    let page_resp = http
        .post(format!("{base}/v1/support/sessions/{sid}/page"))
        .header("Origin", "https://acme.example")
        .bearer_auth(&vis_tok)
        .json(&PublicSupportPageUpdateRequest {
            current_page: "/security".into(),
            page_full: "https://acme.example/security".into(),
            referrer: String::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(page_resp.status(), StatusCode::NO_CONTENT);

    let updated_list: SupportSessionsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/support/sessions"))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let updated_sess = updated_list
        .sessions
        .iter()
        .find(|s| s.id == sid)
        .expect("session present");
    assert_eq!(updated_sess.current_page, "/security");
    assert!(
        updated_sess
            .page_trail
            .iter()
            .any(|p| p.path == "/security")
    );

    // Mark visitor offline and set en-US locale so offline reply mail renders English template
    sqlx::query(
        "UPDATE support_sessions SET visitor_online = FALSE, location = 'en-US' WHERE id = $1",
    )
    .bind(sid)
    .execute(&tdb.pool)
    .await
    .unwrap();

    let public_reply: SupportMessageDto = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}/messages"
        ))
        .bearer_auth(&alice_tok)
        .json(&SendSupportMessageRequest {
            body: "Yes, SAML 2.0 and OIDC are both included in Business.".into(),
            is_internal: false,
            attachments: vec![uploaded_att.clone()],
            mentioned_user_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!public_reply.is_internal);
    assert_eq!(public_reply.attachments.len(), 1);

    // Once attached to a public reply, visitor downloads it via Authorization: Bearer header
    // and receives sandboxed CSP + no-referrer headers.
    let dl_resp = http
        .get(format!("{base}{}", uploaded_att.url))
        .header("Origin", "https://acme.example")
        .bearer_auth(&vis_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(dl_resp.status(), StatusCode::OK);
    assert_eq!(
        dl_resp
            .headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok()),
        Some("default-src 'none'; sandbox")
    );
    assert_eq!(
        dl_resp
            .headers()
            .get("referrer-policy")
            .and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    assert_eq!(
        dl_resp.bytes().await.unwrap().as_ref(),
        png_bytes.as_slice()
    );

    // Verify bilingual (en-US) offline reply email was enqueued in mail_outbox with locale,
    // pure English HTML (<html lang="en">), and zero Chinese strings.
    let mail_payload: Value = sqlx::query_scalar(
        "SELECT payload FROM mail_outbox WHERE kind = 'support_offline_reply' AND email = 'zhiyuan@nova-labs.example' LIMIT 1",
    )
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert_eq!(mail_payload["locale"], "en-US");
    let rendered_en = oarchat_server::mail_templates::render_support_offline_reply(
        mail_payload["brand_name"].as_str().unwrap_or(""),
        mail_payload["visitor_name"].as_str().unwrap_or(""),
        mail_payload["agent_name"].as_str().unwrap_or(""),
        mail_payload["reply_preview"].as_str().unwrap_or(""),
        mail_payload["resume_url"].as_str().unwrap_or(""),
        mail_payload["locale"].as_str().unwrap_or("en"),
    );
    assert!(
        rendered_en.text.contains("replied to your conversation")
            && rendered_en.html.contains("New reply from")
            && rendered_en.html.contains("<html lang=\"en\">")
            && !rendered_en.html.contains("系统通知")
            && !rendered_en.html.contains("无法点击"),
        "expected pure English offline reply email for en-US visitor, got text={} html={}",
        rendered_en.text,
        rendered_en.html
    );

    // Agent sees all 5 messages (visitor + 3 internal notes + public reply)
    let agent_msgs: SupportMessagesResponse = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}/messages"
        ))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(agent_msgs.messages.len(), 5);

    // Visitor strictly sees ONLY 2 public messages — internal notes & internal fields are NEVER exposed
    let visitor_msgs_raw: Value = http
        .get(format!("{base}/v1/support/sessions/{sid}/messages"))
        .header("Origin", "https://acme.example")
        .bearer_auth(&vis_tok)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    for msg_val in visitor_msgs_raw["messages"].as_array().unwrap() {
        let obj = msg_val.as_object().unwrap();
        for forbidden in [
            "workspace_id",
            "agent_user_id",
            "mentioned_user_ids",
            "is_internal",
        ] {
            assert!(
                !obj.contains_key(forbidden),
                "public support message JSON must not leak `{forbidden}`"
            );
        }
    }
    let visitor_msgs: PublicSupportMessagesResponse =
        serde_json::from_value(visitor_msgs_raw).unwrap();
    assert_eq!(visitor_msgs.messages.len(), 2);
    assert!(visitor_msgs.messages.iter().all(
        |m| !m.body.contains("20% annual discount") && !m.body.contains("Internal cost sheet")
    ));

    // 8. Test assign -> resolve (preserves assignee) -> unassign (returns to pool)
    let assigned: SupportSessionDto = http
        .patch(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}"
        ))
        .bearer_auth(&alice_tok)
        .json(&UpdateSupportSessionRequest {
            assignee_id: Some(Some(bob_id)),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(assigned.assignee_id, Some(bob_id));

    let resolved: SupportSessionDto = http
        .patch(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}"
        ))
        .bearer_auth(&alice_tok)
        .json(&UpdateSupportSessionRequest {
            status: Some(SupportSessionStatus::Resolved),
            assignee_id: None,
            tags: None,
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resolved.status, SupportSessionStatus::Resolved);
    assert_eq!(
        resolved.assignee_id,
        Some(bob_id),
        "resolving without assignee_id must preserve existing assignee"
    );

    let unassigned: SupportSessionDto = http
        .patch(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}"
        ))
        .bearer_auth(&alice_tok)
        .json(&UpdateSupportSessionRequest {
            assignee_id: Some(None),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        unassigned.assignee_id, None,
        "explicit null assignee_id must return conversation to unassigned pool"
    );

    // 9. Verified returning identify() visitor reuses & reopens the resolved session with history
    let reopened: CreateSupportSessionResponse = http
        .post(format!("{base}/v1/support/sessions"))
        .header("Origin", "https://acme.example")
        .json(&CreateSupportSessionRequest {
            site_key: cfg_resp.site_key.clone(),
            visitor_name: "Lin Zhiyuan".into(),
            visitor_email: "zhiyuan@nova-labs.example".into(),
            external_id: Some(ext_id.into()),
            identity_hash: Some(valid_hash),
            resume_session_id: None,
            resume_visitor_token: None,
            initial_message: String::new(),
            current_page: "/docs".into(),
            page_full: String::new(),
            referrer: String::new(),
            device: String::new(),
            location: String::new(),
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(reopened.session_id, sid);
    assert_eq!(reopened.messages.len(), 2);

    // 10. Anonymous instant chat (`require_prechat = false`) works with empty name & email
    let _ = http
        .put(format!("{base}/v1/workspaces/{ws_id}/support/config"))
        .bearer_auth(&alice_tok)
        .json(&UpdateSupportConfigRequest {
            require_prechat: Some(false),
            routing_mode: Some(SupportRoutingMode::Pool),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let anon_created: CreateSupportSessionResponse = http
        .post(format!("{base}/v1/support/sessions"))
        .header("Origin", "https://acme.example")
        .json(&CreateSupportSessionRequest {
            site_key: cfg_resp.site_key.clone(),
            visitor_name: String::new(),
            visitor_email: String::new(),
            external_id: None,
            identity_hash: None,
            resume_session_id: None,
            resume_visitor_token: None,
            initial_message: "Quick anonymous question".into(),
            current_page: "/".into(),
            page_full: String::new(),
            referrer: String::new(),
            device: String::new(),
            location: String::new(),
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(anon_created.visitor_name.is_empty());

    let sessions_list: SupportSessionsResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/support/sessions"))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(sessions_list.sessions.len(), 3);

    // 10b. Removing an agent clears their assignee_id on BOTH open and resolved sessions
    let _ = http
        .patch(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}"
        ))
        .bearer_auth(&alice_tok)
        .json(&UpdateSupportSessionRequest {
            status: Some(SupportSessionStatus::Resolved),
            assignee_id: Some(Some(bob_id)),
            tags: None,
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let _ = http
        .put(format!(
            "{base}/v1/workspaces/{ws_id}/support/agents/{bob_id}"
        ))
        .bearer_auth(&alice_tok)
        .json(&SetSupportAgentRequest {
            is_agent: false,
            duty_online: None,
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let resolved_assignee_after_remove: Option<Uuid> =
        sqlx::query_scalar("SELECT assignee_id FROM support_sessions WHERE id = $1")
            .bind(sid)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert!(
        resolved_assignee_after_remove.is_none(),
        "removing a support agent must clear assignee_id on resolved sessions too"
    );

    // 10c. Round 2 regression (Item 3): deactivating a member in `memberships` fires the SQL
    // trigger to remove them from `workspace_support_agents` and clear `assignee_id`.
    let _ = http
        .put(format!(
            "{base}/v1/workspaces/{ws_id}/support/agents/{bob_id}"
        ))
        .bearer_auth(&alice_tok)
        .json(&SetSupportAgentRequest {
            is_agent: true,
            duty_online: Some(true),
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let _ = http
        .patch(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}"
        ))
        .bearer_auth(&alice_tok)
        .json(&UpdateSupportSessionRequest {
            assignee_id: Some(Some(bob_id)),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    sqlx::query(
        "UPDATE memberships SET deactivated_at = now() WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws_id)
    .bind(bob_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let bob_still_agent: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM workspace_support_agents WHERE workspace_id = $1 AND user_id = $2)",
    )
    .bind(ws_id)
    .bind(bob_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let assignee_after_deactivate: Option<Uuid> =
        sqlx::query_scalar("SELECT assignee_id FROM support_sessions WHERE id = $1")
            .bind(sid)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert!(
        !bob_still_agent && assignee_after_deactivate.is_none(),
        "deactivating membership must trigger cleanup of support agent row and session assignee"
    );

    // 10d. Round 3 regression (Item 3): write-ahead cleanup intent was disarmed in-tx on upload,
    // and `read_only_frozen` billing status blocks Live Support writes while keeping reads allowed.
    let pending_intents: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM deleted_storage_objects WHERE file_id = $1 AND completed_at IS NULL",
    )
    .bind(uploaded_att.id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert_eq!(
        pending_intents, 0,
        "committed support attachment must disarm its write-ahead cleanup intent"
    );
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, lifecycle_status)
         VALUES ($1, 'free', 'read_only_frozen')
         ON CONFLICT (workspace_id) DO UPDATE SET lifecycle_status = 'read_only_frozen'",
    )
    .bind(ws_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let frozen_read = http
        .get(format!("{base}/v1/workspaces/{ws_id}/support/sessions"))
        .bearer_auth(&alice_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(
        frozen_read.status(),
        StatusCode::OK,
        "frozen workspace must still permit reading support sessions"
    );
    let frozen_write = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/support/sessions/{sid}/messages"
        ))
        .bearer_auth(&alice_tok)
        .json(&SendSupportMessageRequest {
            body: "Should be blocked while frozen".into(),
            is_internal: false,
            attachments: Vec::new(),
            mentioned_user_ids: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(
        frozen_write.status(),
        StatusCode::FORBIDDEN,
        "frozen workspace must block Live Support agent replies"
    );
    let frozen_public = http
        .post(format!(
            "{base}/v1/support/sessions/{}/messages",
            anon_created.session_id
        ))
        .header("Origin", "https://acme.example")
        .bearer_auth(&anon_created.visitor_token)
        .json(&PublicSupportMessageRequest {
            body: "Visitor write while frozen".into(),
            current_page: "/".into(),
            page_full: String::new(),
            attachments: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(
        frozen_public.status(),
        StatusCode::FORBIDDEN,
        "frozen workspace must block public visitor messages"
    );
    sqlx::query("UPDATE workspace_quotas SET lifecycle_status = 'active' WHERE workspace_id = $1")
        .bind(ws_id)
        .execute(&tdb.pool)
        .await
        .unwrap();

    // 11. Remote master switch kill (`enabled = false`) immediately blocks public widget & messages
    // while still returning Access-Control-Allow-Origin to authorized origins so widget reads error code.
    let _ = http
        .put(format!("{base}/v1/workspaces/{ws_id}/support/config"))
        .bearer_auth(&alice_tok)
        .json(&UpdateSupportConfigRequest {
            enabled: Some(false),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();

    let disabled_send = http
        .post(format!(
            "{base}/v1/support/sessions/{}/messages",
            anon_created.session_id
        ))
        .header("Origin", "https://acme.example")
        .bearer_auth(&anon_created.visitor_token)
        .json(&PublicSupportMessageRequest {
            body: "Should be rejected".into(),
            current_page: "/".into(),
            page_full: String::new(),
            attachments: Vec::new(),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(disabled_send.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        disabled_send
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("https://acme.example"),
        "authorized origin error responses must include CORS header"
    );
    let disabled_json: Value = disabled_send.json().await.unwrap();
    assert_eq!(disabled_json["code"], "support_disabled");

    srv.abort();
}
