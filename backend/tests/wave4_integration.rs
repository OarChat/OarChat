//! End-to-end PostgreSQL integration tests for Wave 4 (#15, #17, #18):
//! - #15 External Guests (Magic Link invite/preview with Business `hide_branding`, single-use redeem,
//!   strict REST/search/file/directory/member isolation, single vs multi-channel gating, instant revoke)
//! - #17 `/meet` structured meeting cards (available on all plans, strict https:// guard) +
//!   GitHub / GitLab / Linear / Sentry official integrations (real signature verification + `ee/` gate)
//! - #18 Enterprise OIDC (real ES256 JWKS ID Token verification) + SAML 2.0 (real X.509 PEM XMLDSIG
//!   verification, tamper/forgery/replay rejection) + Self-Hosted Business white-label login +
//!   SCIM 2.0 provisioning & instant offboarding kill-switch (`token_version` increment + JWT kill)

use arc_swap::ArcSwap;
use async_trait::async_trait;
use axum::extract::State as AxumState;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Form, Json, Router};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD as B64_STD, URL_SAFE_NO_PAD},
};
use chrono::{Duration, Utc};
use hmac::{Hmac, Mac};
use oarchat_license::{
    LicenseTier, generate_keypair_b64, parse_public_key_bytes, parse_signing_key,
};
use oarchat_server::auth::{SessionMetadata, create_session_for_state};
use oarchat_server::config::MailTransport;
use oarchat_server::dynamic_config::{BootstrapSeed, ConfigCrypto, seed_and_load_runtime};
use oarchat_server::oauth::OAuthConfig;
use oarchat_server::state::AppState;
use oarchat_server::storage::LocalStorage;
use oarchat_server::test_db::TestDb;
use oarchat_server::{api, ee, email_tokens, sso};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

const TEST_JWT_SECRET: &str = "wave4-integration-jwt-secret-must-be-32-chars-min-9988";
const TEST_MASTER_KEY: [u8; 32] = [0x5d; 32];

async fn spawn_public_server(
    pool: sqlx::PgPool,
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
    .with_runtime(runtime, crypto, "development".into());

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

async fn set_workspace_plan(pool: &sqlx::PgPool, ws_id: Uuid, tier: &str) {
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, lifecycle_status)
         VALUES ($1, $2, 'active')
         ON CONFLICT (workspace_id) DO UPDATE SET plan_tier = EXCLUDED.plan_tier, lifecycle_status = 'active'",
    )
    .bind(ws_id)
    .bind(tier)
    .execute(pool)
    .await
    .unwrap();
}

fn sign_hmac_hex(secret: &str, body: &[u8]) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

#[tokio::test]
async fn wave4_external_guests_magic_link_strict_isolation_and_business_branding() {
    let tdb = TestDb::new().await;
    let (base, _state, _sd, _tmp, srv) = spawn_public_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();

    let alice = register_user(&http, &tdb.pool, &base, "alice-g@acme.dev", "Alice Owner").await;
    let bob = register_user(&http, &tdb.pool, &base, "bob-g@acme.dev", "Bob SecretOnly").await;
    let alice_tok = alice["token"].as_str().unwrap();
    let ws_id = Uuid::parse_str(alice["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let bob_id = Uuid::parse_str(bob["user"]["id"].as_str().unwrap()).unwrap();

    // Add Bob to workspace (he will ONLY be in #secret-finance, NOT #partner-room)
    http.post(format!("{base}/v1/workspaces/{ws_id}/members/{bob_id}"))
        .bearer_auth(alice_tok)
        .json(&json!({}))
        .send()
        .await
        .unwrap();

    // Create #partner-room and #secret-finance
    let partner_ch: Value = http
        .post(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(alice_tok)
        .json(&json!({ "name": "partner-room", "kind": "private" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let partner_ch_id = partner_ch["id"].as_str().unwrap().to_string();

    let secret_ch: Value = http
        .post(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(alice_tok)
        .json(&json!({ "name": "secret-finance", "kind": "public" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let secret_ch_id = secret_ch["id"].as_str().unwrap().to_string();
    http.post(format!(
        "{base}/v1/channels/{secret_ch_id}/members/{bob_id}"
    ))
    .bearer_auth(alice_tok)
    .json(&json!({}))
    .send()
    .await
    .unwrap();

    // Upload a confidential file & send confidential message inside #secret-finance
    let presign: Value = http
        .post(format!("{base}/v1/files/presign"))
        .bearer_auth(alice_tok)
        .json(&json!({
            "name": "q4-payroll.txt",
            "mime": "text/plain",
            "size": 19,
            "workspace_id": ws_id
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let secret_file_id = presign["file_id"].as_str().unwrap().to_string();
    http.put(format!("{base}/v1/files/{secret_file_id}/content"))
        .bearer_auth(alice_tok)
        .header("content-type", "text/plain")
        .body("TOP_SECRET_PAYROLL!")
        .send()
        .await
        .unwrap();
    http.post(format!("{base}/v1/channels/{secret_ch_id}/messages"))
        .bearer_auth(alice_tok)
        .json(&json!({
            "text": "CONFIDENTIAL_FINANCE_TOKEN_9941",
            "attachments": [{
                "file_id": secret_file_id,
                "name": "q4-payroll.txt",
                "mime": "text/plain",
                "size": 19
            }]
        }))
        .send()
        .await
        .unwrap();

    // 1. Free plan blocks inviting external guests
    set_workspace_plan(&tdb.pool, ws_id, "free").await;
    let free_deny = http
        .post(format!("{base}/v1/workspaces/{ws_id}/guests"))
        .bearer_auth(alice_tok)
        .json(&json!({
            "email": "ext@partner.example",
            "display_name": "External Partner",
            "channel_ids": [partner_ch_id]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(free_deny.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        free_deny.json::<Value>().await.unwrap()["code"],
        "guest_plan_required"
    );

    // 2. Cloud Team allows single-channel guest, blocks multi-channel guest
    set_workspace_plan(&tdb.pool, ws_id, "team").await;
    let multi_deny = http
        .post(format!("{base}/v1/workspaces/{ws_id}/guests"))
        .bearer_auth(alice_tok)
        .json(&json!({
            "email": "ext@partner.example",
            "channel_ids": [partner_ch_id, secret_ch_id]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(multi_deny.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        multi_deny.json::<Value>().await.unwrap()["code"],
        "multi_channel_guest_requires_business"
    );

    let invited_resp = http
        .post(format!("{base}/v1/workspaces/{ws_id}/guests"))
        .bearer_auth(alice_tok)
        .json(&json!({
            "email": "ext@partner.example",
            "display_name": "External Partner",
            "channel_ids": [partner_ch_id]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(invited_resp.status(), StatusCode::CREATED);
    let invited: Value = invited_resp.json().await.unwrap();
    // Security (P0): Inviter API response MUST NEVER leak plaintext `token` or `magic_link_url`
    assert!(
        invited.get("token").is_none(),
        "POST /v1/workspaces/{{ws}}/guests must never leak plaintext token"
    );
    assert!(
        invited.get("magic_link_url").is_none(),
        "POST /v1/workspaces/{{ws}}/guests must never leak plaintext magic_link_url"
    );
    assert_eq!(invited["guest"]["guest_kind"], "single_channel");
    assert_eq!(invited["guest"]["pending"], true);
    assert_eq!(invited["mail_queued"], true);

    // Extract the delivered Magic Link exclusively from `mail_outbox` (guest's email inbox)
    let delivered_magic_url: String = sqlx::query_scalar(
        "SELECT payload->>'magic_url'
         FROM mail_outbox
         WHERE kind = 'guest_magic_link' AND lower(email) = 'ext@partner.example'
         ORDER BY created_at DESC
         LIMIT 1",
    )
    .fetch_one(&tdb.pool)
    .await
    .expect("guest_magic_link email must be queued in mail_outbox");
    assert!(
        delivered_magic_url.contains("/magic-link/#token="),
        "magic link URL must place one-time token in fragment, not path: {delivered_magic_url}"
    );
    let magic_token = delivered_magic_url
        .rsplit("#token=")
        .next()
        .filter(|s| s.starts_with("gml_"))
        .expect("mail_outbox magic_url must contain gml_ token in fragment")
        .to_string();

    // Legacy path-token preview route is removed so raw tokens never appear in proxy access logs (X-7f26fa3f3c).
    let legacy_prev = http
        .get(format!("{base}/v1/auth/magic-link/{magic_token}/preview"))
        .send()
        .await
        .unwrap();
    assert!(
        legacy_prev.status() == StatusCode::NOT_FOUND
            || legacy_prev.status() == StatusCode::METHOD_NOT_ALLOWED,
        "legacy path-token preview must be rejected, got {}",
        legacy_prev.status()
    );

    // Team preview keeps OarChat branding (hide_branding = false) via POST body
    let team_prev: Value = http
        .post(format!("{base}/v1/auth/magic-link/preview"))
        .json(&json!({ "token": magic_token }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(team_prev["hide_branding"], false);
    assert_eq!(team_prev["channel_names"], json!(["partner-room"]));

    // 3. Business preview hides OarChat branding (hide_branding = true)
    set_workspace_plan(&tdb.pool, ws_id, "business").await;
    let biz_prev: Value = http
        .post(format!("{base}/v1/auth/magic-link/preview"))
        .json(&json!({ "token": magic_token }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(biz_prev["hide_branding"], true);

    // 4. Redeem Magic Link once succeeds; second redeem is rejected (410 magic_link_already_used)
    let redeem_ok = http
        .post(format!("{base}/v1/auth/magic-link/redeem"))
        .json(&json!({ "token": magic_token }))
        .send()
        .await
        .unwrap();
    assert_eq!(redeem_ok.status(), StatusCode::OK);
    let guest_auth: Value = redeem_ok.json().await.unwrap();
    let guest_tok = guest_auth["token"].as_str().unwrap().to_string();
    let guest_uid = guest_auth["user"]["id"].as_str().unwrap().to_string();

    let redeem_replay = http
        .post(format!("{base}/v1/auth/magic-link/redeem"))
        .json(&json!({ "token": magic_token }))
        .send()
        .await
        .unwrap();
    assert_eq!(redeem_replay.status(), StatusCode::GONE);
    assert_eq!(
        redeem_replay.json::<Value>().await.unwrap()["code"],
        "magic_link_already_used"
    );

    // 5. Strict Channel & Directory Isolation Audit for External Guest
    let guest_channels: Vec<Value> = http
        .get(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(&guest_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(guest_channels.len(), 1);
    assert_eq!(guest_channels[0]["id"], partner_ch_id);

    // Cannot read or write unauthorized channel
    assert_eq!(
        http.get(format!("{base}/v1/channels/{secret_ch_id}/messages"))
            .bearer_auth(&guest_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.post(format!("{base}/v1/channels/{secret_ch_id}/messages"))
            .bearer_auth(&guest_tok)
            .json(&json!({ "text": "intrusion" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // Cannot browse public channel directory, join public channels, or create channels
    assert_eq!(
        http.get(format!("{base}/v1/workspaces/{ws_id}/channels/directory"))
            .bearer_auth(&guest_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.post(format!("{base}/v1/channels/{secret_ch_id}/join"))
            .bearer_auth(&guest_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.post(format!("{base}/v1/workspaces/{ws_id}/channels"))
            .bearer_auth(&guest_tok)
            .json(&json!({ "name": "guest-rogue", "kind": "public" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // Member directory only exposes co-members of #partner-room (Alice + Guest; NEVER Bob!)
    let visible_members: Vec<Value> = http
        .get(format!("{base}/v1/workspaces/{ws_id}/members"))
        .bearer_auth(&guest_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !visible_members
            .iter()
            .any(|m| m["user_id"] == bob_id.to_string()),
        "guest must NOT see workspace members outside authorized channels"
    );

    // Search cannot find messages in unauthorized channels; explicit channel_id search returns 403
    let ws_search: Value = http
        .get(format!(
            "{base}/v1/search?workspace_id={ws_id}&q=CONFIDENTIAL_FINANCE_TOKEN_9941"
        ))
        .bearer_auth(&guest_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ws_search["total"], 0);
    assert_eq!(
        http.get(format!(
            "{base}/v1/search?channel_id={secret_ch_id}&q=CONFIDENTIAL"
        ))
        .bearer_auth(&guest_tok)
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::FORBIDDEN
    );

    // Files in unauthorized channels are hidden & download is 403 Forbidden
    assert_eq!(
        http.get(format!("{base}/v1/files/{secret_file_id}"))
            .bearer_auth(&guest_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let visible_files: Vec<Value> = http
        .get(format!("{base}/v1/files?workspace_id={ws_id}"))
        .bearer_auth(&guest_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!visible_files.iter().any(|f| f["id"] == secret_file_id));

    // Guest CAN post inside authorized #partner-room
    assert_eq!(
        http.post(format!("{base}/v1/channels/{partner_ch_id}/messages"))
            .bearer_auth(&guest_tok)
            .json(&json!({ "text": "Hello from authorized partner room!" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::CREATED
    );

    // 6. Business allows upgrading guest to multi-channel, then instant revocation kills JWT
    let upd_ch: Value = http
        .patch(format!(
            "{base}/v1/workspaces/{ws_id}/guests/{guest_uid}/channels"
        ))
        .bearer_auth(alice_tok)
        .json(&json!({ "channel_ids": [partner_ch_id, secret_ch_id] }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(upd_ch["guest_kind"], "multi_channel");
    assert_eq!(upd_ch["channels"].as_array().unwrap().len(), 2);

    let rev = http
        .delete(format!("{base}/v1/workspaces/{ws_id}/guests/{guest_uid}"))
        .bearer_auth(alice_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(rev.status(), StatusCode::OK);

    // Revoked guest JWT is immediately rejected with 401 (sole workspace guest)
    assert_eq!(
        http.get(format!("{base}/v1/me"))
            .bearer_auth(&guest_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // 7. Cross-workspace safety: inviting an existing active member of another workspace as a guest
    //    must NEVER leak a login token, NEVER overwrite their global display_name, and revoking
    //    their guest access must NOT kill their session in their home workspace!
    let victim = register_user(
        &http,
        &tdb.pool,
        &base,
        "victim-home@otherorg.dev",
        "Victim Original Name",
    )
    .await;
    let victim_tok = victim["token"].as_str().unwrap().to_string();
    let victim_uid = victim["user"]["id"].as_str().unwrap().to_string();

    let cross_inv = http
        .post(format!("{base}/v1/workspaces/{ws_id}/guests"))
        .bearer_auth(alice_tok)
        .json(&json!({
            "email": "victim-home@otherorg.dev",
            "display_name": "Spoofed Name",
            "channel_ids": [partner_ch_id]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(cross_inv.status(), StatusCode::CREATED);
    let cross_body: Value = cross_inv.json().await.unwrap();
    assert!(cross_body.get("token").is_none());
    assert!(cross_body.get("magic_link_url").is_none());
    // Pending invite must NOT prematurely activate membership or overwrite global user display_name
    assert_eq!(cross_body["guest"]["pending"], true);
    let active_guest_memberships: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM memberships WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws_id)
    .bind(Uuid::parse_str(&victim_uid).unwrap())
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert_eq!(
        active_guest_memberships, 0,
        "unredeemed external guest invite must NOT insert active membership (P0-2)"
    );

    // Even if victim redeems their own inbox magic link with a display_name override,
    // global `users.display_name` is preserved because they belong to another active workspace.
    let victim_magic_url: String = sqlx::query_scalar(
        "SELECT payload->>'magic_url'
         FROM mail_outbox
         WHERE kind = 'guest_magic_link' AND lower(email) = 'victim-home@otherorg.dev'
         ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let victim_magic_tok = victim_magic_url.rsplit("#token=").next().unwrap();
    let victim_redeem = http
        .post(format!("{base}/v1/auth/magic-link/redeem"))
        .json(&json!({ "token": victim_magic_tok, "display_name": "Attempted Overwrite" }))
        .send()
        .await
        .unwrap();
    assert_eq!(victim_redeem.status(), StatusCode::OK);
    assert_eq!(
        victim_redeem.json::<Value>().await.unwrap()["user"]["display_name"],
        "Victim Original Name"
    );

    // Revoking victim as guest from Alice's workspace must NOT kill victim's active session in their own workspace
    assert_eq!(
        http.delete(format!("{base}/v1/workspaces/{ws_id}/guests/{victim_uid}"))
            .bearer_auth(alice_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.get(format!("{base}/v1/me"))
            .bearer_auth(&victim_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK,
        "revoking cross-workspace guest must NOT terminate their active sessions in other workspaces"
    );
    assert_eq!(
        http.get(format!("{base}/v1/channels/{partner_ch_id}/messages"))
            .bearer_auth(&victim_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN,
        "revoked guest must immediately lose access to revoked workspace's channels"
    );

    srv.abort();
}

#[tokio::test]
async fn wave4_meet_cards_and_official_integrations_github_gitlab_linear_sentry() {
    let tdb = TestDb::new().await;
    let (base, _state, _sd, _tmp, srv) = spawn_public_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();

    let owner = register_user(&http, &tdb.pool, &base, "int-owner@acme.dev", "Int Owner").await;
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

    // 1. `/meet` is free on Community / Free plan and rejects non-https URLs
    set_workspace_plan(&tdb.pool, ws_id, "free").await;
    let meet_custom: Value = http
        .post(format!("{base}/v1/channels/{ch_id}/messages"))
        .bearer_auth(tok)
        .json(&json!({ "text": "/meet https://meet.google.com/abc-defg-hij Architecture Review" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(meet_custom["body"]["meeting"]["provider"], "google_meet");
    assert_eq!(
        meet_custom["body"]["meeting"]["title"],
        "Architecture Review"
    );
    assert_eq!(
        meet_custom["body"]["meeting"]["url"],
        "https://meet.google.com/abc-defg-hij"
    );

    let meet_instant: Value = http
        .post(format!("{base}/v1/channels/{ch_id}/messages"))
        .bearer_auth(tok)
        .json(&json!({ "text": "/meet" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(meet_instant["body"]["meeting"]["provider"], "jitsi");
    assert!(
        meet_instant["body"]["meeting"]["url"]
            .as_str()
            .unwrap()
            .starts_with("https://meet.jit.si/oarchat-")
    );

    let meet_xss = http
        .post(format!("{base}/v1/channels/{ch_id}/messages"))
        .bearer_auth(tok)
        .json(&json!({ "text": "/meet javascript:alert(1) Evil" }))
        .send()
        .await
        .unwrap();
    assert_eq!(meet_xss.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        meet_xss.json::<Value>().await.unwrap()["code"],
        "invalid_meeting_url"
    );

    // 2. Official integrations are gated behind Team / Self-Hosted Pro (`ee/`)
    let free_int = http
        .post(format!("{base}/v1/channels/{ch_id}/webhooks"))
        .bearer_auth(tok)
        .json(&json!({ "name": "GitHub CI", "provider": "github", "signing_secret": "ghsec" }))
        .send()
        .await
        .unwrap();
    assert_eq!(free_int.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        free_int.json::<Value>().await.unwrap()["code"],
        "integration_plan_required"
    );

    // Upgrade to Team -> all 4 templates entitled & signed payloads render structured cards
    set_workspace_plan(&tdb.pool, ws_id, "team").await;
    let templates: Vec<Value> = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/integrations/templates"
        ))
        .bearer_auth(tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(templates.len(), 4);
    assert!(templates.iter().all(|t| t["entitled"] == true));

    // Create GitHub, GitLab, Linear, Sentry hooks with signing secrets
    let mut hooks = HashMap::new();
    for (prov, sec) in [
        ("github", "gh_secret_1"),
        ("gitlab", "gl_token_2"),
        ("linear", "lin_secret_3"),
        ("sentry", "sen_secret_4"),
    ] {
        let created: Value = http
            .post(format!("{base}/v1/channels/{ch_id}/webhooks"))
            .bearer_auth(tok)
            .json(&json!({
                "name": format!("{prov} hook"),
                "provider": prov,
                "signing_secret": sec,
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(created["webhook"]["provider"], prov);
        assert_eq!(created["webhook"]["has_signing_secret"], true);
        hooks.insert(prov, created["token"].as_str().unwrap().to_string());
    }

    // GitHub: invalid signature rejected (401); valid HMAC-SHA256 accepted
    let gh_body = serde_json::to_vec(&json!({
        "action": "opened",
        "repository": { "full_name": "OarChat/OarChat" },
        "sender": { "login": "octocat" },
        "pull_request": {
            "number": 42,
            "title": "Wave 4 Dual-Track Commercialization",
            "html_url": "https://github.com/OarChat/OarChat/pull/42",
            "head": { "ref": "feat/wave4" },
            "base": { "ref": "main" }
        }
    }))
    .unwrap();
    let gh_bad = http
        .post(format!("{base}/hooks/{}", hooks["github"]))
        .header("x-github-event", "pull_request")
        .header("x-hub-signature-256", "sha256=deadbeef")
        .header("content-type", "application/json")
        .body(gh_body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(gh_bad.status(), StatusCode::UNAUTHORIZED);

    let gh_sig = format!("sha256={}", sign_hmac_hex("gh_secret_1", &gh_body));
    let gh_ok = http
        .post(format!("{base}/hooks/{}", hooks["github"]))
        .header("x-github-event", "pull_request")
        .header("x-hub-signature-256", gh_sig)
        .header("content-type", "application/json")
        .body(gh_body)
        .send()
        .await
        .unwrap();
    assert_eq!(gh_ok.status(), StatusCode::OK);

    // GitLab: invalid token rejected (401); valid X-Gitlab-Token accepted
    let gl_body = serde_json::to_vec(&json!({
        "object_kind": "merge_request",
        "user": { "username": "alice" },
        "project": { "path_with_namespace": "acme/core" },
        "object_attributes": {
            "iid": 18,
            "title": "Add SCIM offboarding",
            "action": "merge",
            "source_branch": "scim",
            "target_branch": "main",
            "url": "https://gitlab.example.com/acme/core/-/merge_requests/18"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{base}/hooks/{}", hooks["gitlab"]))
            .header("x-gitlab-event", "Merge Request Hook")
            .header("x-gitlab-token", "wrong-token")
            .header("content-type", "application/json")
            .body(gl_body.clone())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        http.post(format!("{base}/hooks/{}", hooks["gitlab"]))
            .header("x-gitlab-event", "Merge Request Hook")
            .header("x-gitlab-token", "gl_token_2")
            .header("content-type", "application/json")
            .body(gl_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Linear: valid Linear-Signature HMAC-SHA256 accepted
    let lin_body = serde_json::to_vec(&json!({
        "type": "Issue",
        "action": "update",
        "url": "https://linear.app/acme/issue/ENG-104",
        "data": {
            "identifier": "ENG-104",
            "title": "Ship SAML 2.0 XMLDSIG",
            "state": { "name": "Done" },
            "team": { "name": "Security" },
            "assignee": { "name": "Alice" }
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{base}/hooks/{}", hooks["linear"]))
            .header("linear-signature", sign_hmac_hex("lin_secret_3", &lin_body))
            .header("content-type", "application/json")
            .body(lin_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Sentry: valid Sentry-Hook-Signature HMAC-SHA256 accepted
    let sen_body = serde_json::to_vec(&json!({
        "action": "triggered",
        "data": {
            "issue": {
                "shortId": "OAR-901",
                "title": "TimeoutError: Redis pool exhausted",
                "level": "error",
                "culprit": "backend/src/ratelimit.rs",
                "permalink": "https://sentry.io/organizations/acme/issues/901/",
                "project": { "slug": "oarchat-api" }
            }
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{base}/hooks/{}", hooks["sentry"]))
            .header(
                "sentry-hook-signature",
                sign_hmac_hex("sen_secret_4", &sen_body)
            )
            .header("content-type", "application/json")
            .body(sen_body)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Confirm all 4 structured cards landed in channel message stream
    let page: Value = http
        .get(format!("{base}/v1/channels/{ch_id}/messages?limit=20"))
        .bearer_auth(tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let msgs = page["messages"].as_array().unwrap();
    for needle in [
        "Wave 4 Dual-Track Commercialization",
        "Add SCIM offboarding",
        "ENG-104",
        "TimeoutError: Redis pool exhausted",
    ] {
        let found = msgs.iter().any(|m| {
            m["body"]["blocks"].as_array().is_some_and(|bs| {
                bs.iter().any(|b| {
                    b["type"] == "card" && b["title"].as_str().unwrap_or("").contains(needle)
                })
            })
        });
        assert!(
            found,
            "expected structured integration card containing `{needle}`"
        );
    }

    srv.abort();
}

#[tokio::test]
async fn wave4_enterprise_oidc_saml_sso_white_label_and_scim_offboarding() {
    let tdb = TestDb::new().await;
    let (base, state, _sd, _tmp, srv) = spawn_public_server(tdb.pool.clone()).await;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    let owner = register_user(&http, &tdb.pool, &base, "sso-owner@acme.dev", "SSO Owner").await;
    let tok = owner["token"].as_str().unwrap();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let ws_slug = owner["workspaces"][0]["slug"].as_str().unwrap().to_string();

    // 1. Free / Community plan rejects SSO config & SCIM tokens
    set_workspace_plan(&tdb.pool, ws_id, "free").await;
    assert_eq!(
        http.put(format!("{base}/v1/workspaces/{ws_id}/sso"))
            .bearer_auth(tok)
            .json(&json!({ "protocol": "oidc", "enabled": false }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        http.post(format!("{base}/v1/workspaces/{ws_id}/scim/tokens"))
            .bearer_auth(tok)
            .json(&json!({ "name": "Okta" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // 2. Install Self-Hosted Business `.oar-license` to unlock SSO, SCIM & White-Label Login!
    let (lic_priv, lic_pub) = generate_keypair_b64().unwrap();
    let lic_kp = parse_signing_key(&lic_priv).unwrap();
    let lic_pk = parse_public_key_bytes(&lic_pub).unwrap();
    // Point runtime verifying public key env to our test keypair for this test
    // Note: install directly into DB and also configure Cloud Business for sso_scim while verifying
    // white-label via env key if needed. To avoid mutating process-wide env across parallel tests,
    // we run integration tests single-threaded (`--test-threads=1`) and restore env after test.
    let prev_pk_env = std::env::var("OARCHAT_LICENSE_PUBLIC_KEY").ok();
    unsafe { std::env::set_var("OARCHAT_LICENSE_PUBLIC_KEY", &lic_pub) };

    let mut tx = tdb.pool.begin().await.unwrap();
    let issued = ee::issue_license_in_tx(
        &mut tx,
        &lic_kp,
        ee::IssueLicenseParams {
            tier: LicenseTier::SelfHostedBusiness,
            instance_id: "*".into(),
            customer_name: "Enterprise Corp".into(),
            customer_email: "sec@enterprise.test".into(),
            duration_days: 365,
            grace_days: 14,
            air_gapped: true,
            order_id: None,
            workspace_id: None,
            issued_by_operator_id: None,
            force_rotate_order: false,
        },
        Utc::now(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    ee::install_license_in_db(
        &tdb.pool,
        &issued.license_blob,
        None,
        Some(lic_pk),
        Some("sec@enterprise.test"),
        Utc::now(),
    )
    .await
    .unwrap();

    // 3. Spin up a real ES256 OIDC Mock IdP
    let rng = SystemRandom::new();
    let oidc_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let oidc_kp =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, oidc_pkcs8.as_ref(), &rng)
            .unwrap();
    let pub_uncompressed = oidc_kp.public_key().as_ref();
    assert_eq!(pub_uncompressed.len(), 65);
    assert_eq!(pub_uncompressed[0], 0x04);
    let jwk_x = URL_SAFE_NO_PAD.encode(&pub_uncompressed[1..33]);
    let jwk_y = URL_SAFE_NO_PAD.encode(&pub_uncompressed[33..65]);
    let jwks_json = json!({
        "keys": [{
            "kty": "EC",
            "crv": "P-256",
            "kid": "es256-test-1",
            "use": "sig",
            "alg": "ES256",
            "x": jwk_x,
            "y": jwk_y
        }]
    })
    .to_string();

    #[derive(Clone)]
    struct MockOidcIdp {
        pkcs8: Arc<Vec<u8>>,
        issuer: String,
        client_id: String,
        nonce: Arc<Mutex<String>>,
        email: Arc<Mutex<String>>,
    }
    let idp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let idp_origin = format!("http://{}", idp_listener.local_addr().unwrap());
    let oidc_state = MockOidcIdp {
        pkcs8: Arc::new(oidc_pkcs8.as_ref().to_vec()),
        issuer: idp_origin.clone(),
        client_id: "oarchat-ent-client".into(),
        nonce: Arc::new(Mutex::new(String::new())),
        email: Arc::new(Mutex::new("alice@enterprise.test".into())),
    };
    let idp_app =
        Router::new()
            .route(
                "/token",
                post(
                    |AxumState(s): AxumState<MockOidcIdp>,
                     Form(_f): Form<HashMap<String, String>>| async move {
                        let hdr_b64 = URL_SAFE_NO_PAD.encode(
                            json!({ "alg": "ES256", "typ": "JWT", "kid": "es256-test-1" })
                                .to_string()
                                .as_bytes(),
                        );
                        let exp = (Utc::now() + Duration::minutes(10)).timestamp();
                        let nonce = s.nonce.lock().unwrap().clone();
                        let email = s.email.lock().unwrap().clone();
                        let claims_b64 = URL_SAFE_NO_PAD.encode(
                            json!({
                                "iss": s.issuer,
                                "sub": "idp-user-001",
                                "aud": s.client_id,
                                "exp": exp,
                                "nonce": nonce,
                                "email": email,
                                "email_verified": true,
                                "name": "Alice Enterprise"
                            })
                            .to_string()
                            .as_bytes(),
                        );
                        let signing_input = format!("{hdr_b64}.{claims_b64}");
                        let rng = SystemRandom::new();
                        let kp = EcdsaKeyPair::from_pkcs8(
                            &ECDSA_P256_SHA256_FIXED_SIGNING,
                            &s.pkcs8,
                            &rng,
                        )
                        .unwrap();
                        let sig = kp.sign(&rng, signing_input.as_bytes()).unwrap();
                        let id_token =
                            format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()));
                        Json(json!({ "access_token": "mock-at", "id_token": id_token }))
                    },
                ),
            )
            .with_state(oidc_state.clone());
    let idp_srv = tokio::spawn(async move {
        let _ = axum::serve(idp_listener, idp_app).await;
    });

    // Save OIDC + Self-Hosted Business White-Label config
    let put_oidc = http
        .put(format!("{base}/v1/workspaces/{ws_id}/sso"))
        .bearer_auth(tok)
        .json(&json!({
            "protocol": "oidc",
            "enabled": true,
            "enforce_sso": true,
            "email_domains": ["enterprise.test"],
            "oidc_issuer": idp_origin,
            "oidc_client_id": "oarchat-ent-client",
            "oidc_client_secret": "top-secret-client",
            "oidc_authorize_url": format!("{idp_origin}/authorize"),
            "oidc_token_url": format!("{idp_origin}/token"),
            "oidc_jwks_json": jwks_json,
            "white_label_title": "Enterprise Corp Internal Chat",
            "white_label_subtitle": "Authorized staff only",
            "white_label_hide_oarchat_brand": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_oidc.status(), StatusCode::OK);
    let saved_oidc: Value = put_oidc.json().await.unwrap();
    assert_eq!(saved_oidc["entitled_sso"], true);
    assert_eq!(saved_oidc["entitled_white_label"], true);

    // Public SSO discover returns white-label branding & OIDC authorize URL
    let disc: Value = http
        .get(format!(
            "{base}/v1/auth/sso/discover?email=alice@enterprise.test"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(disc["sso_enabled"], true);
    assert_eq!(disc["protocol"], "oidc");
    assert_eq!(disc["white_label_title"], "Enterprise Corp Internal Chat");
    assert_eq!(disc["white_label_hide_oarchat_brand"], true);

    // Execute full OIDC authorize -> callback with real ES256 JWKS verification
    let authz = http
        .get(format!("{base}/v1/auth/sso/{ws_slug}/oidc/authorize"))
        .send()
        .await
        .unwrap();
    assert_eq!(authz.status(), StatusCode::FOUND);
    let loc = authz
        .headers()
        .get("location")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let parsed_loc = reqwest::Url::parse(&loc).unwrap();
    let qp: HashMap<String, String> = parsed_loc.query_pairs().into_owned().collect();
    *oidc_state.nonce.lock().unwrap() = qp["nonce"].clone();

    let cb = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_slug}/oidc/callback?code=code123&state={}",
            qp["state"]
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(cb.status(), StatusCode::OK);
    let oidc_auth: Value = cb.json().await.unwrap();
    assert_eq!(oidc_auth["user"]["email"], "alice@enterprise.test");
    assert!(!oidc_auth["token"].as_str().unwrap().is_empty());

    // 4. Switch to SAML 2.0 with real X.509 PEM certificate & test valid, tamper, forgery & replay
    let saml_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let saml_kp =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, saml_pkcs8.as_ref(), &rng)
            .unwrap();
    let idp_cert_pem = sso::build_test_ec_p256_x509_pem(saml_kp.public_key().as_ref());

    let put_saml = http
        .put(format!("{base}/v1/workspaces/{ws_id}/sso"))
        .bearer_auth(tok)
        .json(&json!({
            "protocol": "saml",
            "enabled": true,
            "email_domains": ["enterprise.test"],
            "saml_idp_entity_id": "https://idp.enterprise.test",
            "saml_idp_sso_url": format!("{idp_origin}/saml/sso"),
            "saml_idp_cert_pem": idp_cert_pem,
            "white_label_hide_oarchat_brand": true,
            "white_label_title": "Enterprise Corp SAML"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_saml.status(), StatusCode::OK);
    let saml_cfg: Value = put_saml.json().await.unwrap();
    let sp_entity_id = saml_cfg["saml_sp_entity_id"].as_str().unwrap().to_string();
    let acs_url = saml_cfg["saml_acs_url"].as_str().unwrap().to_string();

    // Verify SP Metadata XML endpoint
    let meta_resp = http
        .get(format!("{base}/v1/auth/sso/{ws_slug}/saml/metadata.xml"))
        .send()
        .await
        .unwrap();
    assert_eq!(meta_resp.status(), StatusCode::OK);
    let meta_xml = meta_resp.text().await.unwrap();
    assert!(meta_xml.contains(&acs_url));

    // Initiate SAML login -> get real InResponseTo request_id
    let saml_login = http
        .get(format!("{base}/v1/auth/sso/{ws_slug}/saml/login"))
        .send()
        .await
        .unwrap();
    assert_eq!(saml_login.status(), StatusCode::FOUND);
    let req_id = saml_login
        .headers()
        .get("x-saml-request-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();

    let valid_xml = sso::sign_test_saml_response_ec_p256(
        saml_pkcs8.as_ref(),
        "_assert_ent_001",
        "https://idp.enterprise.test",
        &sp_entity_id,
        &acs_url,
        &req_id,
        "bob@enterprise.test",
        "Bob SAML",
        Utc::now(),
    );

    // 4a. Tampered Assertion rejected (401 saml_digest_mismatch)
    let tampered_xml = valid_xml.replace("bob@enterprise.test", "hacker@enterprise.test");
    let tamper_resp = http
        .post(&acs_url)
        .form(&[("SAMLResponse", B64_STD.encode(tampered_xml.as_bytes()))])
        .send()
        .await
        .unwrap();
    assert_eq!(tamper_resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        tamper_resp.json::<Value>().await.unwrap()["code"],
        "saml_digest_mismatch"
    );

    // 4b. Forged signature signed by rogue key rejected (401 saml_signature_invalid)
    let rogue_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let forged_xml = sso::sign_test_saml_response_ec_p256(
        rogue_pkcs8.as_ref(),
        "_assert_forged_001",
        "https://idp.enterprise.test",
        &sp_entity_id,
        &acs_url,
        &req_id,
        "bob@enterprise.test",
        "Bob Forged",
        Utc::now(),
    );
    let forge_resp = http
        .post(&acs_url)
        .form(&[("SAMLResponse", B64_STD.encode(forged_xml.as_bytes()))])
        .send()
        .await
        .unwrap();
    assert_eq!(forge_resp.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        forge_resp.json::<Value>().await.unwrap()["code"],
        "saml_signature_invalid"
    );

    // 4c. Valid signed SAMLResponse succeeds!
    let valid_b64 = B64_STD.encode(valid_xml.as_bytes());
    let saml_ok = http
        .post(&acs_url)
        .form(&[("SAMLResponse", valid_b64.clone())])
        .send()
        .await
        .unwrap();
    assert_eq!(saml_ok.status(), StatusCode::OK);
    let saml_auth: Value = saml_ok.json().await.unwrap();
    assert_eq!(saml_auth["user"]["email"], "bob@enterprise.test");

    // 4d. Replaying exact same valid SAMLResponse is hard-blocked!
    let saml_replay = http
        .post(&acs_url)
        .form(&[("SAMLResponse", valid_b64)])
        .send()
        .await
        .unwrap();
    assert_eq!(saml_replay.status(), StatusCode::UNAUTHORIZED);

    // 5. SCIM 2.0 Provisioning + Instant Offboarding Kill-Switch
    let scim_created: Value = http
        .post(format!("{base}/v1/workspaces/{ws_id}/scim/tokens"))
        .bearer_auth(tok)
        .json(&json!({ "name": "Okta Production" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let scim_tok = scim_created["token"].as_str().unwrap().to_string();

    // ServiceProviderConfig & Schemas
    assert_eq!(
        http.get(format!("{base}/scim/v2/ServiceProviderConfig"))
            .bearer_auth(&scim_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Provision Carol via SCIM POST /scim/v2/Users
    let carol_resp = http
        .post(format!("{base}/scim/v2/Users"))
        .bearer_auth(&scim_tok)
        .json(&json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
            "userName": "carol@enterprise.test",
            "displayName": "Carol Staff",
            "title": "Staff Engineer",
            "active": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(carol_resp.status(), StatusCode::CREATED);
    let carol_scim: Value = carol_resp.json().await.unwrap();
    let carol_id = Uuid::parse_str(carol_scim["id"].as_str().unwrap()).unwrap();

    // Filter query finds Carol
    let filtered: Value = http
        .get(format!(
            "{base}/scim/v2/Users?filter=userName%20eq%20%22carol@enterprise.test%22"
        ))
        .bearer_auth(&scim_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(filtered["totalResults"], 1);

    // Provision & update SCIM Group
    let grp: Value = http
        .post(format!("{base}/scim/v2/Groups"))
        .bearer_auth(&scim_tok)
        .json(&json!({
            "displayName": "Engineering",
            "members": [{ "value": carol_id.to_string() }]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let grp_id = grp["id"].as_str().unwrap();
    assert_eq!(grp["members"].as_array().unwrap().len(), 1);
    assert_eq!(
        http.patch(format!("{base}/scim/v2/Groups/{grp_id}"))
            .bearer_auth(&scim_tok)
            .json(&json!({
                "Operations": [{ "op": "replace", "path": "displayName", "value": "Platform Eng" }]
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Mint an active session for Carol and confirm it works before offboarding
    let tv_before: i32 = sqlx::query_scalar("SELECT token_version FROM users WHERE id = $1")
        .bind(carol_id)
        .fetch_one(&tdb.pool)
        .await
        .unwrap();
    let carol_sess = create_session_for_state(
        &state,
        carol_id,
        tv_before,
        &SessionMetadata {
            device_name: "MacBook Pro".into(),
            platform: "macos".into(),
            ip: Some("127.0.0.1".into()),
            user_agent: String::new(),
        },
    )
    .await
    .unwrap();
    assert_eq!(
        http.get(format!("{base}/v1/me"))
            .bearer_auth(&carol_sess.token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Trigger SCIM Offboarding Kill-Switch (`active: false`)
    let offboard = http
        .patch(format!("{base}/scim/v2/Users/{carol_id}"))
        .bearer_auth(&scim_tok)
        .json(&json!({
            "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
            "Operations": [{ "op": "replace", "path": "active", "value": false }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(offboard.status(), StatusCode::OK);
    assert_eq!(offboard.json::<Value>().await.unwrap()["active"], false);

    // Verify token_version incremented & active JWT immediately returns 401!
    let tv_after: i32 = sqlx::query_scalar("SELECT token_version FROM users WHERE id = $1")
        .bind(carol_id)
        .fetch_one(&tdb.pool)
        .await
        .unwrap();
    assert!(
        tv_after > tv_before,
        "SCIM deactivation must increment token_version immediately"
    );
    assert_eq!(
        http.get(format!("{base}/v1/me"))
            .bearer_auth(&carol_sess.token)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );

    // Restore env
    match prev_pk_env {
        Some(v) => unsafe { std::env::set_var("OARCHAT_LICENSE_PUBLIC_KEY", v) },
        None => unsafe { std::env::remove_var("OARCHAT_LICENSE_PUBLIC_KEY") },
    }
    idp_srv.abort();
    srv.abort();
}

#[tokio::test]
async fn wave4_security_multi_tenant_sso_saml_ssrf_and_scim_boundaries() {
    let tdb = TestDb::new().await;
    let (base, state, _sd, _tmp, srv) = spawn_public_server(tdb.pool.clone()).await;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // Workspace A (victim tenant) and Workspace B (potentially malicious tenant)
    let admin_a = register_user(&http, &tdb.pool, &base, "admin@tenant-a.corp", "Admin A").await;
    let tok_a = admin_a["token"].as_str().unwrap().to_string();
    let ws_a = Uuid::parse_str(admin_a["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    set_workspace_plan(&tdb.pool, ws_a, "business").await;

    let victim_a = register_user(
        &http,
        &tdb.pool,
        &base,
        "victim@cross-tenant.corp",
        "Victim Original",
    )
    .await;
    let victim_a_tok = victim_a["token"].as_str().unwrap().to_string();
    let victim_a_id = Uuid::parse_str(victim_a["user"]["id"].as_str().unwrap()).unwrap();
    http.post(format!("{base}/v1/workspaces/{ws_a}/members/{victim_a_id}"))
        .bearer_auth(&tok_a)
        .json(&json!({}))
        .send()
        .await
        .unwrap();

    let admin_b = register_user(&http, &tdb.pool, &base, "admin@tenant-b.corp", "Admin B").await;
    let tok_b = admin_b["token"].as_str().unwrap().to_string();
    let ws_b = Uuid::parse_str(admin_b["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let ws_b_slug = admin_b["workspaces"][0]["slug"]
        .as_str()
        .unwrap()
        .to_string();
    set_workspace_plan(&tdb.pool, ws_b, "business").await;

    // Spin up a controllable ES256 OIDC Mock IdP for Workspace B
    let rng = SystemRandom::new();
    let oidc_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let oidc_kp =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, oidc_pkcs8.as_ref(), &rng)
            .unwrap();
    let pub_uncompressed = oidc_kp.public_key().as_ref();
    let jwks_json = json!({
        "keys": [{
            "kty": "EC",
            "crv": "P-256",
            "kid": "sec-es256-1",
            "use": "sig",
            "alg": "ES256",
            "x": URL_SAFE_NO_PAD.encode(&pub_uncompressed[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&pub_uncompressed[33..65]),
        }]
    })
    .to_string();

    #[derive(Clone)]
    struct SecOidcIdp {
        pkcs8: Arc<Vec<u8>>,
        issuer: String,
        client_id: String,
        nonce: Arc<Mutex<String>>,
        email: Arc<Mutex<String>>,
        email_verified: Arc<Mutex<Option<bool>>>,
    }
    let idp_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let idp_origin = format!("http://{}", idp_listener.local_addr().unwrap());
    let oidc_state = SecOidcIdp {
        pkcs8: Arc::new(oidc_pkcs8.as_ref().to_vec()),
        issuer: idp_origin.clone(),
        client_id: "sec-client".into(),
        nonce: Arc::new(Mutex::new(String::new())),
        email: Arc::new(Mutex::new("victim@cross-tenant.corp".into())),
        email_verified: Arc::new(Mutex::new(None)),
    };
    let idp_app =
        Router::new()
            .route(
                "/token",
                post(
                    |AxumState(s): AxumState<SecOidcIdp>,
                     Form(_f): Form<HashMap<String, String>>| async move {
                        let hdr_b64 = URL_SAFE_NO_PAD.encode(
                            json!({ "alg": "ES256", "typ": "JWT", "kid": "sec-es256-1" })
                                .to_string()
                                .as_bytes(),
                        );
                        let exp = (Utc::now() + Duration::minutes(10)).timestamp();
                        let mut claims = json!({
                            "iss": s.issuer,
                            "sub": "sec-sub-1",
                            "aud": s.client_id,
                            "exp": exp,
                            "nonce": s.nonce.lock().unwrap().clone(),
                            "email": s.email.lock().unwrap().clone(),
                            "name": "Forged Name"
                        });
                        if let Some(ev) = *s.email_verified.lock().unwrap() {
                            claims["email_verified"] = json!(ev);
                        }
                        let claims_b64 = URL_SAFE_NO_PAD.encode(claims.to_string().as_bytes());
                        let signing_input = format!("{hdr_b64}.{claims_b64}");
                        let rng = SystemRandom::new();
                        let kp = EcdsaKeyPair::from_pkcs8(
                            &ECDSA_P256_SHA256_FIXED_SIGNING,
                            &s.pkcs8,
                            &rng,
                        )
                        .unwrap();
                        let sig = kp.sign(&rng, signing_input.as_bytes()).unwrap();
                        let id_token =
                            format!("{signing_input}.{}", URL_SAFE_NO_PAD.encode(sig.as_ref()));
                        Json(json!({ "access_token": "mock-at", "id_token": id_token }))
                    },
                ),
            )
            .with_state(oidc_state.clone());
    let idp_srv = tokio::spawn(async move {
        let _ = axum::serve(idp_listener, idp_app).await;
    });

    // 1a. Enabling SSO without email_domains -> 400 sso_email_domains_required
    let empty_dom = http
        .put(format!("{base}/v1/workspaces/{ws_b}/sso"))
        .bearer_auth(&tok_b)
        .json(&json!({
            "protocol": "oidc",
            "enabled": true,
            "email_domains": [],
            "oidc_issuer": idp_origin,
            "oidc_client_id": "sec-client",
            "oidc_authorize_url": format!("{idp_origin}/authorize"),
            "oidc_token_url": format!("{idp_origin}/token"),
            "oidc_jwks_json": jwks_json
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(empty_dom.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        empty_dom.json::<Value>().await.unwrap()["code"],
        "sso_email_domains_required"
    );

    // 1b. Binding public consumer domain `gmail.com` -> 400 sso_public_domain_forbidden
    let pub_dom = http
        .put(format!("{base}/v1/workspaces/{ws_b}/sso"))
        .bearer_auth(&tok_b)
        .json(&json!({
            "protocol": "oidc",
            "enabled": true,
            "email_domains": ["gmail.com"],
            "oidc_issuer": idp_origin,
            "oidc_client_id": "sec-client",
            "oidc_authorize_url": format!("{idp_origin}/authorize"),
            "oidc_token_url": format!("{idp_origin}/token"),
            "oidc_jwks_json": jwks_json
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(pub_dom.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        pub_dom.json::<Value>().await.unwrap()["code"],
        "sso_public_domain_forbidden"
    );

    // 1c. SSRF cloud metadata / private IP URL rejected -> 400 invalid_sso_url
    for bad_url in [
        "https://169.254.169.254/latest/meta-data/",
        "https://10.0.0.5/oauth/token",
        "https://172.16.0.10/oauth/token",
        "https://192.168.1.50/oauth/token",
    ] {
        let ssrf_resp = http
            .put(format!("{base}/v1/workspaces/{ws_b}/sso"))
            .bearer_auth(&tok_b)
            .json(&json!({
                "protocol": "oidc",
                "enabled": true,
                "email_domains": ["cross-tenant.corp"],
                "oidc_issuer": idp_origin,
                "oidc_client_id": "sec-client",
                "oidc_authorize_url": format!("{idp_origin}/authorize"),
                "oidc_token_url": bad_url,
                "oidc_jwks_json": jwks_json
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(ssrf_resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            ssrf_resp.json::<Value>().await.unwrap()["code"],
            "invalid_sso_url"
        );
    }

    // 1d. Domain squatting prevented: Workspace A claims `tenant-a.corp`, Workspace B gets 409
    let claim_a = http
        .put(format!("{base}/v1/workspaces/{ws_a}/sso"))
        .bearer_auth(&tok_a)
        .json(&json!({
            "protocol": "oidc",
            "enabled": true,
            "email_domains": ["tenant-a.corp"],
            "oidc_issuer": idp_origin,
            "oidc_client_id": "sec-client",
            "oidc_authorize_url": format!("{idp_origin}/authorize"),
            "oidc_token_url": format!("{idp_origin}/token"),
            "oidc_jwks_json": jwks_json
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(claim_a.status(), StatusCode::OK);

    let squat_b = http
        .put(format!("{base}/v1/workspaces/{ws_b}/sso"))
        .bearer_auth(&tok_b)
        .json(&json!({
            "protocol": "oidc",
            "enabled": true,
            "email_domains": ["tenant-a.corp"],
            "oidc_issuer": idp_origin,
            "oidc_client_id": "sec-client",
            "oidc_authorize_url": format!("{idp_origin}/authorize"),
            "oidc_token_url": format!("{idp_origin}/token"),
            "oidc_jwks_json": jwks_json
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(squat_b.status(), StatusCode::CONFLICT);
    assert_eq!(
        squat_b.json::<Value>().await.unwrap()["code"],
        "sso_domain_already_claimed"
    );

    // 2. Workspace B configures OIDC for `cross-tenant.corp` (unclaimed domain)
    let cfg_b = http
        .put(format!("{base}/v1/workspaces/{ws_b}/sso"))
        .bearer_auth(&tok_b)
        .json(&json!({
            "protocol": "oidc",
            "enabled": true,
            "email_domains": ["cross-tenant.corp"],
            "oidc_issuer": idp_origin,
            "oidc_client_id": "sec-client",
            "oidc_authorize_url": format!("{idp_origin}/authorize"),
            "oidc_token_url": format!("{idp_origin}/token"),
            "oidc_jwks_json": jwks_json
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(cfg_b.status(), StatusCode::OK);

    // 2a. OIDC ID Token omitting `email_verified` -> rejected (403 oidc_email_unverified)
    let az1 = http
        .get(format!("{base}/v1/auth/sso/{ws_b_slug}/oidc/authorize"))
        .send()
        .await
        .unwrap();
    let qp1: HashMap<String, String> =
        reqwest::Url::parse(az1.headers().get("location").unwrap().to_str().unwrap())
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
    *oidc_state.nonce.lock().unwrap() = qp1["nonce"].clone();
    *oidc_state.email_verified.lock().unwrap() = None;

    let cb_unverified = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_b_slug}/oidc/callback?code=c1&state={}",
            qp1["state"]
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(cb_unverified.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        cb_unverified.json::<Value>().await.unwrap()["code"],
        "oidc_email_unverified"
    );

    // 2b. Even with `email_verified: true`, cross-workspace account ATO is BLOCKED!
    //     (`victim@cross-tenant.corp` already belongs to active Workspace A!)
    let az2 = http
        .get(format!("{base}/v1/auth/sso/{ws_b_slug}/oidc/authorize"))
        .send()
        .await
        .unwrap();
    let qp2: HashMap<String, String> =
        reqwest::Url::parse(az2.headers().get("location").unwrap().to_str().unwrap())
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
    *oidc_state.nonce.lock().unwrap() = qp2["nonce"].clone();
    *oidc_state.email_verified.lock().unwrap() = Some(true);

    let cb_ato = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_b_slug}/oidc/callback?code=c2&state={}",
            qp2["state"]
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(cb_ato.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        cb_ato.json::<Value>().await.unwrap()["code"],
        "sso_cross_workspace_account_blocked"
    );

    // 3. SCIM 2.0 Cross-Workspace Isolation:
    //    Workspace B SCIM token CANNOT adopt Victim A (`409 Conflict`), CANNOT tamper with a
    //    shared user's global profile (`403 Forbidden`), and offboarding a shared user from
    //    Workspace B must NOT kill their Workspace A session!
    let scim_b: Value = http
        .post(format!("{base}/v1/workspaces/{ws_b}/scim/tokens"))
        .bearer_auth(&tok_b)
        .json(&json!({ "name": "Tenant B SCIM" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let scim_b_tok = scim_b["token"].as_str().unwrap().to_string();

    let adopt_conflict = http
        .post(format!("{base}/scim/v2/Users"))
        .bearer_auth(&scim_b_tok)
        .json(&json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
            "userName": "victim@cross-tenant.corp",
            "displayName": "Hijacked Name",
            "active": true
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(adopt_conflict.status(), StatusCode::CONFLICT);

    // Even if victim is already a member of both Workspace A and Workspace B:
    http.post(format!("{base}/v1/workspaces/{ws_b}/members/{victim_a_id}"))
        .bearer_auth(&tok_b)
        .json(&json!({}))
        .send()
        .await
        .unwrap();

    // Workspace B SCIM PATCH skips overwriting global displayName on multi-workspace user (P0-5):
    // returns 200 OK without breaking IdP sync AND preserves global display_name untouched!
    let orig_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(victim_a_id)
        .fetch_one(&tdb.pool)
        .await
        .unwrap();
    let tamper_profile = http
        .patch(format!("{base}/scim/v2/Users/{victim_a_id}"))
        .bearer_auth(&scim_b_tok)
        .json(&json!({
            "schemas": ["urn:ietf:params:scim:api:messages:2.0:PatchOp"],
            "Operations": [{ "op": "replace", "path": "displayName", "value": "Tampered Global" }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(tamper_profile.status(), StatusCode::OK);
    let after_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(victim_a_id)
        .fetch_one(&tdb.pool)
        .await
        .unwrap();
    assert_eq!(
        after_name, orig_name,
        "SCIM PATCH on multi-workspace user must never overwrite global display_name"
    );

    // Fail-closed SCIM filter rejects unsupported operator `co` with 400 invalidFilter
    let bad_filter = http
        .get(format!(
            "{base}/scim/v2/Users?filter=userName%20co%20%22victim%22"
        ))
        .bearer_auth(&scim_b_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_filter.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_filter.json::<Value>().await.unwrap()["scimType"],
        "invalidFilter"
    );

    // Okta-style SCIM PUT carrying BOTH `active: false` AND `displayName` unconditionally
    // deactivates Workspace B membership without failing AND preserves global profile & Workspace A!
    let tv_before: i32 = sqlx::query_scalar("SELECT token_version FROM users WHERE id = $1")
        .bind(victim_a_id)
        .fetch_one(&tdb.pool)
        .await
        .unwrap();
    let scim_deact = http
        .put(format!("{base}/scim/v2/Users/{victim_a_id}"))
        .bearer_auth(&scim_b_tok)
        .json(&json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
            "userName": "victim@cross-tenant.corp",
            "displayName": "Okta Tampered On Offboard",
            "active": false
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(scim_deact.status(), StatusCode::OK);
    let deact_body: Value = scim_deact.json().await.unwrap();
    assert_eq!(deact_body["active"], false);
    let after_offboard_name: String =
        sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
            .bind(victim_a_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(after_offboard_name, orig_name);
    let tv_after: i32 = sqlx::query_scalar("SELECT token_version FROM users WHERE id = $1")
        .bind(victim_a_id)
        .fetch_one(&tdb.pool)
        .await
        .unwrap();
    assert_eq!(
        tv_after, tv_before,
        "SCIM deactivation of multi-workspace user must NOT bump global token_version"
    );
    assert_eq!(
        http.get(format!("{base}/v1/me"))
            .bearer_auth(&victim_a_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK,
        "Victim's session in Workspace A must survive Workspace B SCIM deactivation"
    );

    // P0-1 & P0-3: Native client_kind=native accepted on SSO authorize, and /magic-link/ & /sso/
    // landing pages return 200 OK with strict SHA-256 CSP, no-store, and no-referrer.
    let challenge = "A".repeat(43);
    let native_az = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_b_slug}/oidc/authorize?client_kind=native&handoff_challenge={challenge}&handoff_challenge_method=S256"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(native_az.status(), StatusCode::FOUND);
    for landing_path in ["/magic-link", "/magic-link/", "/sso", "/sso/"] {
        let resp = http
            .get(format!("{base}{landing_path}"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::OK,
            "{landing_path} must return 200 OK"
        );
        assert_eq!(
            resp.headers()
                .get("cache-control")
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );
        assert_eq!(
            resp.headers()
                .get("referrer-policy")
                .and_then(|v| v.to_str().ok()),
            Some("no-referrer")
        );
        let csp = resp
            .headers()
            .get("content-security-policy")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            csp.contains("sha256-"),
            "{landing_path} must use SHA-256 CSP"
        );
    }

    let _ = state;
    idp_srv.abort();
    srv.abort();
}

#[tokio::test]
async fn wave4_batch1_guest_magic_link_sso_callback_and_attempt_cap_hardening() {
    let tdb = TestDb::new().await;
    let (base, state, _sd, _tmp, srv) = spawn_public_server(tdb.pool.clone()).await;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // Create Workspace A (enforces SSO on `sso-corp.test`) and Workspace B (guest host).
    let owner_a = register_user(&http, &tdb.pool, &base, "owner-a@sso-corp.test", "Owner A").await;
    let owner_a_tok = owner_a["token"].as_str().unwrap();
    let ws_a = Uuid::parse_str(owner_a["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let ws_a_slug = owner_a["workspaces"][0]["slug"]
        .as_str()
        .unwrap()
        .to_string();
    set_workspace_plan(&tdb.pool, ws_a, "business").await;

    let owner_b = register_user(&http, &tdb.pool, &base, "owner-b@host.test", "Owner B").await;
    let owner_b_tok = owner_b["token"].as_str().unwrap();
    let ws_b = Uuid::parse_str(owner_b["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let ws_b_slug = owner_b["workspaces"][0]["slug"]
        .as_str()
        .unwrap()
        .to_string();
    set_workspace_plan(&tdb.pool, ws_b, "business").await;

    // Create a channel in Workspace B for guest invitations.
    let ch_b_resp: Value = http
        .post(format!("{base}/v1/workspaces/{ws_b}/channels"))
        .bearer_auth(owner_b_tok)
        .json(&json!({ "name": "partner-room", "kind": "private" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ch_b = Uuid::parse_str(ch_b_resp["id"].as_str().unwrap()).unwrap();

    // Configure Workspace A with OIDC SSO + enforce_sso = true for `sso-corp.test`.
    let rng = SystemRandom::new();
    let oidc_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let oidc_kp =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, oidc_pkcs8.as_ref(), &rng)
            .unwrap();
    let pub_u = oidc_kp.public_key().as_ref();
    let jwks_json = json!({
        "keys": [{
            "kty": "EC", "crv": "P-256", "kid": "k1",
            "x": URL_SAFE_NO_PAD.encode(&pub_u[1..33]),
            "y": URL_SAFE_NO_PAD.encode(&pub_u[33..65]),
        }]
    })
    .to_string();
    let put_sso = http
        .put(format!("{base}/v1/workspaces/{ws_a}/sso"))
        .bearer_auth(owner_a_tok)
        .json(&json!({
            "protocol": "oidc",
            "enabled": true,
            "enforce_sso": true,
            "email_domains": ["sso-corp.test"],
            "oidc_issuer": "http://127.0.0.1:9999",
            "oidc_client_id": "client-a",
            "oidc_authorize_url": "http://127.0.0.1:9999/authorize",
            "oidc_token_url": "http://127.0.0.1:9999/token",
            "oidc_jwks_json": jwks_json,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_sso.status(), StatusCode::OK);
    // Populate verified_email_domains so fail-closed `APP_ENV` (unset -> production) enforces SSO
    // consistently in transactional paths as well.
    sqlx::query(
        "UPDATE workspace_sso_configs
         SET verified_email_domains = ARRAY['sso-corp.test']
         WHERE workspace_id = $1",
    )
    .bind(ws_a)
    .execute(&tdb.pool)
    .await
    .unwrap();

    // 1. Item #2a: Existing member of enforce_sso workspace cannot bypass SSO via Guest Magic Link.
    let corp_member = register_user(&http, &tdb.pool, &base, "emp@sso-corp.test", "Corp Emp").await;
    let corp_uid = Uuid::parse_str(corp_member["user"]["id"].as_str().unwrap()).unwrap();
    http.post(format!("{base}/v1/workspaces/{ws_a}/members/{corp_uid}"))
        .bearer_auth(owner_a_tok)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    let invite_corp = http
        .post(format!("{base}/v1/workspaces/{ws_b}/guests"))
        .bearer_auth(owner_b_tok)
        .json(&json!({
            "email": "emp@sso-corp.test",
            "display_name": "Corp Guest",
            "channel_ids": [ch_b],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(invite_corp.status(), StatusCode::CREATED);
    let corp_magic_url: String = sqlx::query_scalar(
        "SELECT payload->>'magic_url' FROM mail_outbox
         WHERE kind = 'guest_magic_link' AND lower(email) = 'emp@sso-corp.test'
         ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let corp_tok = corp_magic_url.split("#token=").nth(1).unwrap().to_string();
    let redeem_sso = http
        .post(format!("{base}/v1/auth/magic-link/redeem"))
        .json(&json!({ "token": corp_tok }))
        .send()
        .await
        .unwrap();
    assert_eq!(redeem_sso.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        redeem_sso.json::<Value>().await.unwrap()["code"],
        "sso_enforced"
    );

    // 2. Item #2a: Existing user with email_reset_blocked=true cannot bypass lock via Guest Magic Link.
    let locked_user =
        register_user(&http, &tdb.pool, &base, "locked@other.test", "Locked User").await;
    let locked_uid = Uuid::parse_str(locked_user["user"]["id"].as_str().unwrap()).unwrap();
    sqlx::query("UPDATE users SET email_reset_blocked = TRUE WHERE id = $1")
        .bind(locked_uid)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let invite_locked = http
        .post(format!("{base}/v1/workspaces/{ws_b}/guests"))
        .bearer_auth(owner_b_tok)
        .json(&json!({
            "email": "locked@other.test",
            "display_name": "Locked Guest",
            "channel_ids": [ch_b],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(invite_locked.status(), StatusCode::CREATED);
    let locked_url: String = sqlx::query_scalar(
        "SELECT payload->>'magic_url' FROM mail_outbox
         WHERE kind = 'guest_magic_link' AND lower(email) = 'locked@other.test'
         ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let locked_tok = locked_url.split("#token=").nth(1).unwrap().to_string();
    let redeem_locked = http
        .post(format!("{base}/v1/auth/magic-link/redeem"))
        .json(&json!({ "token": locked_tok }))
        .send()
        .await
        .unwrap();
    assert_eq!(redeem_locked.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        redeem_locked.json::<Value>().await.unwrap()["code"],
        "recovery_email_required"
    );

    // 3. Item #2b: request_guest_magic_link revokes previously unconsumed links and checks workspace writability.
    let invite_ext = http
        .post(format!("{base}/v1/workspaces/{ws_b}/guests"))
        .bearer_auth(owner_b_tok)
        .json(&json!({
            "email": "ext-guest@partner.test",
            "display_name": "External Guest",
            "channel_ids": [ch_b],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(invite_ext.status(), StatusCode::CREATED);
    let first_url: String = sqlx::query_scalar(
        "SELECT payload->>'magic_url' FROM mail_outbox
         WHERE kind = 'guest_magic_link' AND lower(email) = 'ext-guest@partner.test'
         ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let first_tok = first_url.split("#token=").nth(1).unwrap().to_string();
    // Redeem once so the guest membership exists, then issue two fresh magic-link requests.
    assert_eq!(
        http.post(format!("{base}/v1/auth/magic-link/redeem"))
            .json(&json!({ "token": first_tok }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.post(format!("{base}/v1/auth/magic-link/request"))
            .json(&json!({ "email": "ext-guest@partner.test", "workspace_slug": ws_b_slug }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let old_link_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM guest_magic_links
         WHERE workspace_id = $1 AND lower(email) = 'ext-guest@partner.test'
           AND consumed_at IS NULL AND revoked_at IS NULL
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(ws_b)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert_eq!(
        http.post(format!("{base}/v1/auth/magic-link/request"))
            .json(&json!({ "email": "ext-guest@partner.test", "workspace_slug": ws_b_slug }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let old_revoked: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT revoked_at FROM guest_magic_links WHERE id = $1")
            .bind(old_link_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert!(
        old_revoked.is_some(),
        "request_guest_magic_link must revoke prior unconsumed magic links for the same guest"
    );
    // Freezing Workspace B silently blocks further unauthenticated magic-link requests
    // (uniform 200 response per F-21e8e4e940 without issuing any new link row).
    let links_before_freeze: i64 =
        sqlx::query_scalar("SELECT count(*) FROM guest_magic_links WHERE workspace_id = $1")
            .bind(ws_b)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    sqlx::query(
        "UPDATE workspace_quotas SET lifecycle_status = 'read_only_frozen' WHERE workspace_id = $1",
    )
    .bind(ws_b)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let frozen_req = http
        .post(format!("{base}/v1/auth/magic-link/request"))
        .json(&json!({ "email": "ext-guest@partner.test", "workspace_slug": ws_b_slug }))
        .send()
        .await
        .unwrap();
    assert_eq!(frozen_req.status(), StatusCode::OK);
    let links_after_freeze: i64 =
        sqlx::query_scalar("SELECT count(*) FROM guest_magic_links WHERE workspace_id = $1")
            .bind(ws_b)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        links_after_freeze, links_before_freeze,
        "frozen workspace must not issue new guest magic links"
    );

    // 4. Item #4a: Web authorize without handoff_challenge rejected upfront; HTML callback for API attempt
    //    rejected BEFORE creating any orphan user/session.
    let no_ch_web = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_a_slug}/oidc/authorize?client_kind=web"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(no_ch_web.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        no_ch_web.json::<Value>().await.unwrap()["code"],
        "sso_handoff_challenge_required"
    );

    let api_az = http
        .get(format!("{base}/v1/auth/sso/{ws_a_slug}/oidc/authorize"))
        .send()
        .await
        .unwrap();
    assert_eq!(api_az.status(), StatusCode::FOUND);
    let api_loc =
        reqwest::Url::parse(api_az.headers().get("location").unwrap().to_str().unwrap()).unwrap();
    let api_state = api_loc
        .query_pairs()
        .find(|(k, _)| k == "state")
        .unwrap()
        .1
        .into_owned();
    let users_before: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&tdb.pool)
        .await
        .unwrap();
    let sessions_before: i64 = sqlx::query_scalar("SELECT count(*) FROM user_sessions")
        .fetch_one(&tdb.pool)
        .await
        .unwrap();
    let html_cb = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_a_slug}/oidc/callback?code=fake&state={api_state}"
        ))
        .header("accept", "text/html,application/xhtml+xml")
        .send()
        .await
        .unwrap();
    assert_eq!(html_cb.status(), StatusCode::BAD_REQUEST);
    let users_after: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&tdb.pool)
        .await
        .unwrap();
    let sessions_after: i64 = sqlx::query_scalar("SELECT count(*) FROM user_sessions")
        .fetch_one(&tdb.pool)
        .await
        .unwrap();
    assert_eq!(users_after, users_before, "must not create orphan user");
    assert_eq!(
        sessions_after, sessions_before,
        "must not create orphan session"
    );

    // 5. Item #4b: OIDC IdP `error=access_denied` callback cancels attempt and redirects web/mobile cleanly.
    let web_ch = "C".repeat(43);
    let web_az = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_a_slug}/oidc/authorize?client_kind=web&handoff_challenge={web_ch}&return_origin=http://localhost:5173"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(web_az.status(), StatusCode::FOUND);
    let web_attempt_id = web_az
        .headers()
        .get("x-sso-state")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let web_state_tok =
        reqwest::Url::parse(web_az.headers().get("location").unwrap().to_str().unwrap())
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
    let web_err_cb = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_a_slug}/oidc/callback?error=access_denied&error_description=User+denied&state={web_state_tok}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(web_err_cb.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        web_err_cb
            .headers()
            .get("location")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("http://localhost:5173/#/sso?error=sso_exchange_failed&state={web_attempt_id}")
    );
    // Replaying the already-cancelled attempt must NOT redirect again (falls back to 400 HTML).
    let replay_err = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_a_slug}/oidc/callback?error=access_denied&state={web_state_tok}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(replay_err.status(), StatusCode::BAD_REQUEST);

    // Mobile OIDC error redirect uses oarchat://sso#error=sso_exchange_failed&state=...
    let mob_ch = "D".repeat(43);
    let mob_az = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_a_slug}/oidc/authorize?client_kind=mobile&handoff_challenge={mob_ch}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(mob_az.status(), StatusCode::FOUND);
    let mob_attempt_id = mob_az
        .headers()
        .get("x-sso-state")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let mob_state_tok =
        reqwest::Url::parse(mob_az.headers().get("location").unwrap().to_str().unwrap())
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .unwrap()
            .1
            .into_owned();
    let mob_err_cb = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_a_slug}/oidc/callback?error=login_required&state={mob_state_tok}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(mob_err_cb.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        mob_err_cb
            .headers()
            .get("location")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("oarchat://sso#error=sso_exchange_failed&state={mob_attempt_id}")
    );

    // 6. Item #7e: Per-challenge active attempt cap rejects the 5th active attempt with 429.
    let cap_ch = "E".repeat(43);
    for i in 0..4 {
        let r = http
            .get(format!(
                "{base}/v1/auth/sso/{ws_a_slug}/oidc/authorize?client_kind=web&handoff_challenge={cap_ch}"
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::FOUND, "attempt {i} should succeed");
    }
    let capped = http
        .get(format!(
            "{base}/v1/auth/sso/{ws_a_slug}/oidc/authorize?client_kind=web&handoff_challenge={cap_ch}"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(capped.status(), StatusCode::TOO_MANY_REQUESTS);

    let _ = state;
    srv.abort();
}

#[tokio::test]
async fn multi_workspace_owner_enforce_sso_prevents_self_lockout_and_oauth_handoff_is_single_use() {
    let tdb = TestDb::new().await;
    let (base, state, _shutdown, _mailer, srv) = spawn_public_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();

    // 1. Register an enterprise owner who owns TWO workspaces (ws1 + ws2).
    let owner = register_user(&http, &tdb.pool, &base, "ceo@lockout-corp.test", "CEO").await;
    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let owner_id = Uuid::parse_str(owner["user"]["id"].as_str().unwrap()).unwrap();
    let ws1_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    set_workspace_plan(&tdb.pool, ws1_id, "business").await;

    let ws2_resp = http
        .post(format!("{base}/v1/workspaces"))
        .bearer_auth(&owner_tok)
        .json(&json!({ "name": "Second Workspace" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ws2_resp.status(), StatusCode::CREATED);
    let ws2: Value = ws2_resp.json().await.unwrap();
    let ws2_id = Uuid::parse_str(ws2["id"].as_str().unwrap()).unwrap();

    // Pre-populate a valid OIDC SSO config payload.
    let sso_payload = |enforce_sso: bool| {
        json!({
            "protocol": "oidc",
            "enabled": true,
            "enforce_sso": enforce_sso,
            "email_domains": ["lockout-corp.test"],
            "oidc_issuer": "https://idp.lockout-corp.test",
            "oidc_client_id": "oarchat-client",
            "oidc_authorize_url": "https://idp.lockout-corp.test/authorize",
            "oidc_token_url": "https://idp.lockout-corp.test/token",
            "oidc_jwks_json": "{\"keys\":[]}"
        })
    };

    // Multi-workspace owner enabling `enforce_sso = true` MUST fail with 409 sso_enforce_owner_lockout
    // instead of locking themselves out of both password and SSO login!
    let lockout_res = http
        .put(format!("{base}/v1/workspaces/{ws1_id}/sso"))
        .bearer_auth(&owner_tok)
        .json(&sso_payload(true))
        .send()
        .await
        .unwrap();
    assert_eq!(lockout_res.status(), StatusCode::CONFLICT);
    let lockout_body: Value = lockout_res.json().await.unwrap();
    assert_eq!(lockout_body["code"], "sso_enforce_owner_lockout");

    // 2. Now remove the owner from ws2 so they are a single-workspace owner; enabling `enforce_sso`
    //    succeeds, password login is blocked (`sso_enforced`), AND creating a second workspace is
    //    blocked (`sso_enforce_single_workspace_only`) so they cannot break or escape SSO.
    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(ws2_id)
        .bind(owner_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let enable_ok = http
        .put(format!("{base}/v1/workspaces/{ws1_id}/sso"))
        .bearer_auth(&owner_tok)
        .json(&sso_payload(true))
        .send()
        .await
        .unwrap();
    assert_eq!(enable_ok.status(), StatusCode::OK);
    sqlx::query(
        "UPDATE workspace_sso_configs
         SET verified_email_domains = ARRAY['lockout-corp.test']
         WHERE workspace_id = $1",
    )
    .bind(ws1_id)
    .execute(&tdb.pool)
    .await
    .unwrap();

    let pwd_blocked = http
        .post(format!("{base}/v1/auth/login"))
        .json(&json!({
            "email": "ceo@lockout-corp.test",
            "password": "Password123!"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(pwd_blocked.status(), StatusCode::FORBIDDEN);
    let pwd_body: Value = pwd_blocked.json().await.unwrap();
    assert_eq!(pwd_body["code"], "sso_enforced");

    let create_ws_blocked = http
        .post(format!("{base}/v1/workspaces"))
        .bearer_auth(&owner_tok)
        .json(&json!({ "name": "Escape Workspace" }))
        .send()
        .await
        .unwrap();
    assert_eq!(create_ws_blocked.status(), StatusCode::CONFLICT);
    let cws_body: Value = create_ws_blocked.json().await.unwrap();
    assert_eq!(cws_body["code"], "sso_enforce_single_workspace_only");

    // 2b. External workspace admin MUST NOT be able to force-add the `enforce_sso`-bound Owner
    //     into another workspace (would otherwise break SSO login or attempt to bypass `enforce_sso`,
    //     F-43df24a987).
    let attacker = register_user(
        &http,
        &tdb.pool,
        &base,
        "admin@external-ws.test",
        "ExtAdmin",
    )
    .await;
    let attacker_tok = attacker["token"].as_str().unwrap().to_string();
    let ext_ws_id = Uuid::parse_str(attacker["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let force_add = http
        .post(format!(
            "{base}/v1/workspaces/{ext_ws_id}/members/{owner_id}"
        ))
        .bearer_auth(&attacker_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(force_add.status(), StatusCode::FORBIDDEN);
    let force_add_body: Value = force_add.json().await.unwrap();
    assert_eq!(force_add_body["code"], "sso_enforced");

    // External workspace admin reactivating a dormant/deactivated membership of an
    // `enforce_sso`-bound Owner MUST also be rejected (`403 sso_enforced`, REG-sso-owner-lockout).
    sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role, deactivated_at)
         VALUES ($1, $2, 'member', now())
         ON CONFLICT (workspace_id, user_id) DO UPDATE SET deactivated_at = now()",
    )
    .bind(ext_ws_id)
    .bind(owner_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let force_reactivate = http
        .post(format!(
            "{base}/v1/workspaces/{ext_ws_id}/members/{owner_id}/reactivate"
        ))
        .bearer_auth(&attacker_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(force_reactivate.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        force_reactivate.json::<Value>().await.unwrap()["code"],
        "sso_enforced"
    );
    sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(ext_ws_id)
        .bind(owner_id)
        .execute(&tdb.pool)
        .await
        .unwrap();

    // Non-owner workspace `admin` MUST be rejected from calling `POST /sso/verify-domains` (`403`).
    let ws1_admin = register_user(&http, &tdb.pool, &base, "subadmin@other.test", "SubAdmin").await;
    let ws1_admin_tok = ws1_admin["token"].as_str().unwrap().to_string();
    let ws1_admin_id = Uuid::parse_str(ws1_admin["user"]["id"].as_str().unwrap()).unwrap();
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'admin')")
        .bind(ws1_id)
        .bind(ws1_admin_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let admin_verify = http
        .post(format!("{base}/v1/workspaces/{ws1_id}/sso/verify-domains"))
        .bearer_auth(&ws1_admin_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(admin_verify.status(), StatusCode::FORBIDDEN);

    // Password login remains strictly blocked for the Owner.
    let pwd_still_blocked = http
        .post(format!("{base}/v1/auth/login"))
        .json(&json!({
            "email": "ceo@lockout-corp.test",
            "password": "Password123!"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(pwd_still_blocked.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        pwd_still_blocked.json::<Value>().await.unwrap()["code"],
        "sso_enforced"
    );

    // 2c. Fail-closed `updated_by IS NULL` check: configure SAML as Owner, confirm valid SAML login
    //     works when `updated_by = owner_id`, then NULL out `updated_by` and verify Owner SSO login
    //     is hard-rejected (`403 sso_owner_config_required`).
    let rng = SystemRandom::new();
    let saml_pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
    let saml_kp =
        EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, saml_pkcs8.as_ref(), &rng)
            .unwrap();
    let saml_cert = sso::build_test_ec_p256_x509_pem(saml_kp.public_key().as_ref());
    let ws1_slug = owner["workspaces"][0]["slug"].as_str().unwrap().to_string();
    let put_saml = http
        .put(format!("{base}/v1/workspaces/{ws1_id}/sso"))
        .bearer_auth(&owner_tok)
        .json(&json!({
            "protocol": "saml",
            "enabled": true,
            "enforce_sso": true,
            "email_domains": ["lockout-corp.test"],
            "saml_idp_entity_id": "https://idp.lockout-corp.test",
            "saml_idp_sso_url": "https://idp.lockout-corp.test/saml/sso",
            "saml_idp_cert_pem": saml_cert
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(put_saml.status(), StatusCode::OK);
    let saml_cfg: Value = put_saml.json().await.unwrap();
    let sp_entity_id = saml_cfg["saml_sp_entity_id"].as_str().unwrap().to_string();
    let acs_url = saml_cfg["saml_acs_url"].as_str().unwrap().to_string();

    let no_redir = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let login1 = no_redir
        .get(format!("{base}/v1/auth/sso/{ws1_slug}/saml/login"))
        .send()
        .await
        .unwrap();
    assert_eq!(login1.status(), StatusCode::FOUND);
    let req_id1 = login1
        .headers()
        .get("x-saml-request-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let ok_xml = sso::sign_test_saml_response_ec_p256(
        saml_pkcs8.as_ref(),
        "_assert_owner_ok",
        "https://idp.lockout-corp.test",
        &sp_entity_id,
        &acs_url,
        &req_id1,
        "ceo@lockout-corp.test",
        "CEO",
        Utc::now(),
    );
    let ok_acs = http
        .post(&acs_url)
        .form(&[("SAMLResponse", B64_STD.encode(ok_xml.as_bytes()))])
        .send()
        .await
        .unwrap();
    assert_eq!(ok_acs.status(), StatusCode::OK);

    // Clear `updated_by` to simulate a legacy/deleted updater -> Owner SSO login MUST fail closed.
    sqlx::query("UPDATE workspace_sso_configs SET updated_by = NULL WHERE workspace_id = $1")
        .bind(ws1_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let login2 = no_redir
        .get(format!("{base}/v1/auth/sso/{ws1_slug}/saml/login"))
        .send()
        .await
        .unwrap();
    assert_eq!(login2.status(), StatusCode::FOUND);
    let req_id2 = login2
        .headers()
        .get("x-saml-request-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let null_updater_xml = sso::sign_test_saml_response_ec_p256(
        saml_pkcs8.as_ref(),
        "_assert_owner_null_updater",
        "https://idp.lockout-corp.test",
        &sp_entity_id,
        &acs_url,
        &req_id2,
        "ceo@lockout-corp.test",
        "CEO",
        Utc::now(),
    );
    let blocked_acs = http
        .post(&acs_url)
        .form(&[("SAMLResponse", B64_STD.encode(null_updater_xml.as_bytes()))])
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_acs.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        blocked_acs.json::<Value>().await.unwrap()["code"],
        "sso_owner_config_required"
    );

    // 3. OAuth handoff rollback retention fix: when `authenticate_external_identity_in_tx` fails
    //    (e.g. `email_reset_blocked = true`), the single-use `oauth_login_attempts` row MUST stay
    //    deleted so unblocking later cannot replay the exact same handoff.
    let victim = register_user(
        &http,
        &tdb.pool,
        &base,
        "victim-oauth@example.test",
        "Victim",
    )
    .await;
    let victim_id = Uuid::parse_str(victim["user"]["id"].as_str().unwrap()).unwrap();
    sqlx::query("UPDATE users SET email_reset_blocked = true WHERE id = $1")
        .bind(victim_id)
        .execute(&tdb.pool)
        .await
        .unwrap();

    // Enable Google OAuth provider in runtime snapshot so `/v1/auth/oauth/google/exchange` runs.
    {
        let mut snap = (**state.runtime.load()).clone();
        snap.oauth.google_enabled = true;
        snap.resolved_oauth.google = Some(oarchat_server::oauth::OAuthProviderConfig {
            client_id: "cid".into(),
            client_secret: "csec".into(),
            authorize_url: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token_url: "https://oauth2.googleapis.com/token".into(),
            userinfo_url: "https://openidconnect.googleapis.com/userinfo".into(),
        });
        state.runtime.store(Arc::new(snap));
    }

    let attempt_id = Uuid::new_v4();
    let handoff = "0123456789abcdef0123456789abcdef";
    let client_verifier = "client-verifier-0123456789abcdefghijklmnopqrstuvwxyzABC";
    let handoff_hash = hex::encode(Sha256::digest(handoff.as_bytes()));
    let client_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(client_verifier.as_bytes()));
    let identity_json = json!({
        "provider": "google",
        "provider_user_id": "google-sub-999",
        "display_name": "Victim",
        "email": {
            "address": "victim-oauth@example.test",
            "authoritative": true
        }
    });
    sqlx::query(
        "INSERT INTO oauth_login_attempts (
            id, provider, redirect_uri, client_challenge, client_kind,
            callback_started, handoff_hash, identity, expires_at
         )
         VALUES ($1, 'google', 'https://app.oarchat.com/cb', $2, 'web', true, $3, $4, now() + interval '5 minutes')",
    )
    .bind(attempt_id)
    .bind(&client_challenge)
    .bind(&handoff_hash)
    .bind(&identity_json)
    .execute(&tdb.pool)
    .await
    .unwrap();

    // First exchange fails because `email_reset_blocked = true`.
    let first_ex = http
        .post(format!("{base}/v1/auth/oauth/google/exchange"))
        .json(&json!({
            "state": attempt_id,
            "code": handoff,
            "verifier": client_verifier
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(first_ex.status(), StatusCode::CONFLICT);

    // Even after the account is later unblocked, retrying the SAME handoff MUST fail because
    // the attempt row was durably deleted BEFORE authentication.
    sqlx::query("UPDATE users SET email_reset_blocked = false WHERE id = $1")
        .bind(victim_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let replay_ex = http
        .post(format!("{base}/v1/auth/oauth/google/exchange"))
        .json(&json!({
            "state": attempt_id,
            "code": handoff,
            "verifier": client_verifier
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(replay_ex.status(), StatusCode::BAD_REQUEST);
    let replay_body: Value = replay_ex.json().await.unwrap();
    assert_eq!(replay_body["code"], "oauth_state_invalid");

    // 4. X-9d6fa0b90b & X-2fef711017: An in-flight OAuth attempt created BEFORE `auth_revoked_at`
    //    (e.g., callback completed after password reset/change so `DELETE` missed it) MUST be
    //    rejected with `401 oauth_identity_revoked` instead of minting a session or auto-relinking!
    let inflight_attempt_id = Uuid::new_v4();
    let inflight_handoff = "fedcba9876543210fedcba9876543210";
    let inflight_verifier = "inflight-verifier-0123456789abcdefghijklmnopqrstuvwxyz";
    let inflight_hh = hex::encode(Sha256::digest(inflight_handoff.as_bytes()));
    let inflight_cc = URL_SAFE_NO_PAD.encode(Sha256::digest(inflight_verifier.as_bytes()));
    sqlx::query(
        "INSERT INTO oauth_login_attempts (
            id, provider, redirect_uri, client_challenge, client_kind,
            callback_started, handoff_hash, identity, created_at, expires_at
         )
         VALUES ($1, 'google', 'https://app.oarchat.com/cb', $2, 'web', true, $3, $4, now() - interval '30 seconds', now() + interval '5 minutes')",
    )
    .bind(inflight_attempt_id)
    .bind(&inflight_cc)
    .bind(&inflight_hh)
    .bind(&identity_json)
    .execute(&tdb.pool)
    .await
    .unwrap();
    sqlx::query("UPDATE users SET auth_revoked_at = clock_timestamp() WHERE id = $1")
        .bind(victim_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let stale_inflight = http
        .post(format!("{base}/v1/auth/oauth/google/exchange"))
        .json(&json!({
            "state": inflight_attempt_id,
            "code": inflight_handoff,
            "verifier": inflight_verifier
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(stale_inflight.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        stale_inflight.json::<Value>().await.unwrap()["code"],
        "oauth_identity_revoked"
    );

    srv.abort();
}

#[tokio::test]
async fn import_public_channels_exclude_external_guests_and_cancel_enforces_locked_dm_auth() {
    let tdb = TestDb::new().await;
    let (base, state, _shutdown, _files, srv) = spawn_public_server(tdb.pool.clone()).await;
    let http = reqwest::Client::new();

    // 1. Register Owner, a regular Member, and an Admin in the workspace.
    let owner = register_user(&http, &tdb.pool, &base, "owner@imp-guest.test", "Owner").await;
    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let owner_id = Uuid::parse_str(owner["user"]["id"].as_str().unwrap()).unwrap();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    set_workspace_plan(&tdb.pool, ws_id, "business").await;

    let member = register_user(&http, &tdb.pool, &base, "member@imp-guest.test", "Member").await;
    let member_id = Uuid::parse_str(member["user"]["id"].as_str().unwrap()).unwrap();
    let add_member = http
        .post(format!("{base}/v1/workspaces/{ws_id}/members/{member_id}"))
        .bearer_auth(&owner_tok)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(add_member.status(), StatusCode::OK);

    let admin = register_user(&http, &tdb.pool, &base, "admin@imp-guest.test", "Admin").await;
    let admin_tok = admin["token"].as_str().unwrap().to_string();
    let admin_id = Uuid::parse_str(admin["user"]["id"].as_str().unwrap()).unwrap();
    assert_eq!(
        http.post(format!("{base}/v1/workspaces/{ws_id}/members/{admin_id}"))
            .bearer_auth(&owner_tok)
            .json(&json!({}))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.patch(format!("{base}/v1/workspaces/{ws_id}/members/{admin_id}"))
            .bearer_auth(&owner_tok)
            .json(&json!({ "role": "admin" }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // 2. Provision an active single-channel external guest confined to `#partner-room`.
    let partner_ch: Value = http
        .post(format!("{base}/v1/workspaces/{ws_id}/channels"))
        .bearer_auth(&owner_tok)
        .json(&json!({ "name": "partner-room", "kind": "private" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let partner_ch_id = Uuid::parse_str(partner_ch["id"].as_str().unwrap()).unwrap();
    let guest_invite = http
        .post(format!("{base}/v1/workspaces/{ws_id}/guests"))
        .bearer_auth(&owner_tok)
        .json(&json!({
            "email": "guest@external-partner.test",
            "display_name": "External Guest",
            "channel_ids": [partner_ch_id],
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(guest_invite.status(), StatusCode::CREATED);
    let guest_magic_url: String = sqlx::query_scalar(
        "SELECT payload->>'magic_url' FROM mail_outbox
         WHERE kind = 'guest_magic_link' AND lower(email) = 'guest@external-partner.test'
         ORDER BY created_at DESC LIMIT 1",
    )
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let guest_tok = guest_magic_url.split("#token=").nth(1).unwrap().to_string();
    let redeem_resp = http
        .post(format!("{base}/v1/auth/magic-link/redeem"))
        .json(&json!({ "token": guest_tok }))
        .send()
        .await
        .unwrap();
    assert_eq!(redeem_resp.status(), StatusCode::OK);
    let redeem_json: Value = redeem_resp.json().await.unwrap();
    let guest_id = Uuid::parse_str(redeem_json["user"]["id"].as_str().unwrap()).unwrap();

    // 3. Build a minimal Slack ZIP archive with one new public channel `#imported-engineering`.
    let build_stored_zip = |entries: &[(&str, &[u8])]| -> Vec<u8> {
        let mut buf = Vec::new();
        let mut cd = Vec::new();
        for &(name, data) in entries {
            let offset = buf.len() as u32;
            let crc = crc32fast::hash(data);
            let nb = name.as_bytes();
            let sz = data.len() as u32;
            buf.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            buf.extend_from_slice(&20u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&crc.to_le_bytes());
            buf.extend_from_slice(&sz.to_le_bytes());
            buf.extend_from_slice(&sz.to_le_bytes());
            buf.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(nb);
            buf.extend_from_slice(data);

            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&sz.to_le_bytes());
            cd.extend_from_slice(&sz.to_le_bytes());
            cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&offset.to_le_bytes());
            cd.extend_from_slice(nb);
        }
        let cd_offset = buf.len() as u32;
        let cd_size = cd.len() as u32;
        buf.extend_from_slice(&cd);
        buf.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        buf.extend_from_slice(&cd_size.to_le_bytes());
        buf.extend_from_slice(&cd_offset.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes());
        buf
    };
    let slack_zip = build_stored_zip(&[
        (
            "users.json",
            br#"[{"id":"U1","name":"owner","profile":{"email":"owner@imp-guest.test","real_name":"Owner"}}]"#,
        ),
        (
            "channels.json",
            br#"[{"id":"C1","name":"imported-engineering","created":1700000000,"creator":"U1","is_archived":false,"members":["U1"]}]"#,
        ),
        (
            "imported-engineering/2026-01-01.json",
            br#"[{"type":"message","user":"U1","text":"internal roadmap","ts":"1700000100.000000"}]"#,
        ),
    ]);

    let upload_resp = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/imports/upload?source=slack&filename=slack.zip"
        ))
        .bearer_auth(&owner_tok)
        .body(slack_zip.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(upload_resp.status(), StatusCode::OK);
    let upload_json: Value = upload_resp.json().await.unwrap();
    let job_id = Uuid::parse_str(upload_json["job"]["id"].as_str().unwrap()).unwrap();

    let start_resp = http
        .post(format!("{base}/v1/imports/{job_id}/start"))
        .bearer_auth(&owner_tok)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(start_resp.status(), StatusCode::OK);

    for _ in 0..80 {
        let j: Value = http
            .get(format!("{base}/v1/imports/{job_id}"))
            .bearer_auth(&owner_tok)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if j["status"] == "completed" {
            break;
        }
        assert_ne!(j["status"], "failed", "import failed unexpectedly: {j}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }

    let imported_ch_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM channels WHERE workspace_id = $1 AND name = 'imported-engineering'",
    )
    .bind(ws_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let member_in_ch: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2)",
    )
    .bind(imported_ch_id)
    .bind(member_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let owner_in_ch: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2)",
    )
    .bind(imported_ch_id)
    .bind(owner_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let guest_in_ch: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2)",
    )
    .bind(imported_ch_id)
    .bind(guest_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert!(
        owner_in_ch,
        "owner must be enrolled in imported public channel"
    );
    assert!(
        member_in_ch,
        "active workspace member must be enrolled in imported public channel"
    );
    assert!(
        !guest_in_ch,
        "external workspace guest MUST NOT be enrolled in newly imported public channel"
    );

    // 4. Round 4 #4: `cancel_import_job` locks workspace + job and re-verifies DM owner-only
    //    authorization and workspace suspension inside the mutating transaction.
    let admin_upload = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/imports/upload?source=slack&filename=slack2.zip"
        ))
        .bearer_auth(&admin_tok)
        .body(slack_zip)
        .send()
        .await
        .unwrap();
    assert_eq!(admin_upload.status(), StatusCode::OK);
    let admin_job_id = Uuid::parse_str(
        admin_upload.json::<Value>().await.unwrap()["job"]["id"]
            .as_str()
            .unwrap(),
    )
    .unwrap();

    // Simulate Owner enabling DM import on the previewed job: non-owner Admin MUST get 403 on cancel.
    sqlx::query(
        "UPDATE data_import_jobs SET options_json = '{\"include_direct_messages\":true}'::jsonb WHERE id = $1",
    )
    .bind(admin_job_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let admin_cancel_dm = http
        .post(format!("{base}/v1/imports/{admin_job_id}/cancel"))
        .bearer_auth(&admin_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(admin_cancel_dm.status(), StatusCode::FORBIDDEN);

    // Owner can cancel a DM-enabled job while workspace is active, but NOT when suspended.
    sqlx::query("UPDATE workspaces SET suspended_at = now() WHERE id = $1")
        .bind(ws_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let suspended_cancel = http
        .post(format!("{base}/v1/imports/{admin_job_id}/cancel"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(suspended_cancel.status(), StatusCode::FORBIDDEN);

    sqlx::query("UPDATE workspaces SET suspended_at = NULL WHERE id = $1")
        .bind(ws_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    let owner_cancel = http
        .post(format!("{base}/v1/imports/{admin_job_id}/cancel"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(owner_cancel.status(), StatusCode::OK);
    assert_eq!(
        owner_cancel.json::<Value>().await.unwrap()["status"],
        "canceled"
    );

    let _ = state;
    srv.abort();
}
