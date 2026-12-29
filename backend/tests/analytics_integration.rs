//! End-to-end PostgreSQL integration tests for OarChat Pulse:
//! - Migration `0082_analytics_pulse.sql` + daily partition pre-creation (no PG `DEFAULT` partition)
//! - Dual-topology public ingest (`/_pulse/f.js`, `/_pulse/in`, `/_pulse/{site_id}/in`, `/_pulse/{site_id}/v`)
//!   with credential-free CORS outside main IM `build_cors_layer`
//! - P0-1: Anti-forgery on `POST /v1/channels/{cid}/messages` + server-controlled `POST /share-card`
//!   + airtight Guest redaction on `GET /v1/channels/{cid}/messages` + alert-channel Guest rejection
//! - P0-2: Site-bound constant-time `X-Oar-Proxy-Token` verification (cross-tenant spoofing ignored)
//! - P0-3: Site-scoped composite `(ip_subnet_hash, fp_hash)` blocklist with `<=72h` TTL clamping &
//!   rejection of standalone/placeholder `fp_hash`
//! - P0-4: Anti-replay `_pv_v` signed token carried in POST JSON body `state`
//! - P1-6: Host-isolated zero-inline-JS public read-only share (`/p/{site_id}/{token}`)
//! - P1-8 & P1-10: Rollup + override accounting (`clean + suspect + bot + crawler == pv`),
//!   GDPR `consent_free` stripping, and GDPR Crypto-Shredding on site deletion
//! - Strict 4-Role RBAC (Owner/Admin vs Member vs Guest) & read-only `oca_live_*` API Token.

use arc_swap::ArcSwap;
use async_trait::async_trait;
use axum::http::StatusCode;
use oarchat_protocol::{
    AddAnalyticsBlocklistRequest, AnalyticsBlocklistEntryDto, AnalyticsOverviewResponse,
    AnalyticsPublicShareResponse, AnalyticsSiteListResponse, CreateAnalyticsApiTokenRequest,
    CreateAnalyticsSiteRequest, CreateAnalyticsSiteResponse, CreatedAnalyticsApiTokenResponse,
    MessageDto, ShareAnalyticsCardRequest, UpdateAnalyticsSiteRequest,
};
use oarchat_server::analytics::config::AnalyticsConfig;
use oarchat_server::analytics::{AnalyticsRuntime, ingest, jobs};
use oarchat_server::config::MailTransport;
use oarchat_server::dynamic_config::{BootstrapSeed, ConfigCrypto, seed_and_load_runtime};
use oarchat_server::oauth::OAuthConfig;
use oarchat_server::state::AppState;
use oarchat_server::storage::LocalStorage;
use oarchat_server::test_db::TestDb;
use oarchat_server::{api, email_tokens};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

const TEST_JWT_SECRET: &str = "pulse-integration-jwt-secret-must-be-32-chars-minimum-2026";
const TEST_MASTER_KEY: [u8; 32] = [0x5a; 32];

struct TestHarness {
    base_url: String,
    state: AppState,
    shutdown_tx: watch::Sender<bool>,
    _files_dir: tempfile::TempDir,
    server_handle: tokio::task::JoinHandle<()>,
    writer_handle: tokio::task::JoinHandle<()>,
}

async fn spawn_pulse_server(pool: sqlx::PgPool, public_share_host: Option<&str>) -> TestHarness {
    jobs::ensure_future_daily_partitions(&pool)
        .await
        .expect("pre-create daily partitions");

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

    let analytics_cfg = AnalyticsConfig {
        public_share_host: public_share_host.map(str::to_string),
        ..AnalyticsConfig::default()
    };
    let (analytics_rt, analytics_rx) =
        AnalyticsRuntime::new(analytics_cfg, pool.clone(), pool.clone());
    let writer_handle =
        ingest::spawn_batch_writer(analytics_rt.clone(), analytics_rx, shutdown_rx.clone());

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
    .with_analytics(analytics_rt);

    let app = api::router(state.clone());
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    TestHarness {
        base_url,
        state,
        shutdown_tx,
        _files_dir: files_dir,
        server_handle,
        writer_handle,
    }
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
async fn pulse_full_postgres_lifecycle_security_rbac_ingest_adguard_and_public_share() {
    let tdb = TestDb::new().await;
    let h = spawn_pulse_server(tdb.pool.clone(), Some("share.oarchat.test")).await;
    let http = reqwest::Client::new();
    let base = &h.base_url;

    // 1. Register Owner, Member, and Guest
    let owner = register_user(&http, &tdb.pool, base, "owner-pulse@acme.dev", "Owner").await;
    let member = register_user(&http, &tdb.pool, base, "member-pulse@acme.dev", "Member").await;
    let guest = register_user(&http, &tdb.pool, base, "guest-pulse@acme.dev", "Guest").await;

    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let member_tok = member["token"].as_str().unwrap().to_string();
    let guest_tok = guest["token"].as_str().unwrap().to_string();
    let member_id = Uuid::parse_str(member["user"]["id"].as_str().unwrap()).unwrap();
    let guest_id = Uuid::parse_str(guest["user"]["id"].as_str().unwrap()).unwrap();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    let general_ch_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM channels WHERE workspace_id = $1 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(ws_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();

    // Add Member and Guest to workspace and general channel
    sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member') ON CONFLICT DO NOTHING",
    )
    .bind(ws_id)
    .bind(member_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'guest') ON CONFLICT DO NOTHING",
    )
    .bind(ws_id)
    .bind(guest_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    for uid in [member_id, guest_id] {
        sqlx::query(
            "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(general_ch_id)
        .bind(uid)
        .execute(&tdb.pool)
        .await
        .unwrap();
    }

    // 2. RBAC: Guest receives 403 on ALL Pulse endpoints; Member cannot create sites
    let r = http
        .get(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&guest_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    let r = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&member_tok)
        .json(&CreateAnalyticsSiteRequest {
            name: "Member Forbidden".into(),
            allowed_domains: vec!["member.example.com".into()],
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::FORBIDDEN);

    // 3. Auto-alert channel with external Guest MUST be rejected (P0-1)
    let r = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&owner_tok)
        .json(&CreateAnalyticsSiteRequest {
            name: "Guest Alert Blocked".into(),
            allowed_domains: vec!["blocked.example.com".into()],
            linked_channel_id: Some(general_ch_id),
            push_alerts_enabled: true,
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);

    // 4. Owner creates two sites (Site A with XSS-bait name to verify public HTML escaping, Site B for cross-tenant proxy test)
    let r = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&owner_tok)
        .json(&CreateAnalyticsSiteRequest {
            name: "Acme <script>alert(1)</script>".into(),
            allowed_domains: vec!["example.com".into()],
            adguard_mode: "balanced".into(),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let created_a: CreateAnalyticsSiteResponse = r.json().await.unwrap();
    let site_a_id = created_a.site.id.clone();
    let site_a_proxy_secret = created_a.proxy_secret.clone();
    assert!(site_a_proxy_secret.starts_with("prx_"));
    assert!(site_a_proxy_secret.len() >= 32);

    let r = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&owner_tok)
        .json(&CreateAnalyticsSiteRequest {
            name: "Site B".into(),
            allowed_domains: vec!["siteb.example.com".into()],
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let created_b: CreateAnalyticsSiteResponse = r.json().await.unwrap();
    let site_b_proxy_secret = created_b.proxy_secret.clone();

    // 5. Public tracker `/_pulse/f.js` & external-origin credential-free CORS preflight
    let r = http
        .get(format!("{base}/_pulse/f.js"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let js_body = r.text().await.unwrap();
    assert!(js_body.contains("OarChat Pulse"));

    let preflight = http
        .request(reqwest::Method::OPTIONS, format!("{base}/_pulse/in"))
        .header("Origin", "https://example.com")
        .header("Access-Control-Request-Method", "POST")
        .send()
        .await
        .unwrap();
    assert_eq!(preflight.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        preflight
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("https://example.com")
    );
    assert!(
        preflight
            .headers()
            .get("access-control-allow-credentials")
            .is_none(),
        "public ingest CORS MUST be credential-free"
    );

    // 6. Send clean human pageview + datacenter bot pageview via site-bound proxy token,
    //    AND send a cross-tenant spoof attempt (Site B's token targeting Site A -> must be ignored!)
    let human_ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
    let r = http
        .post(format!("{base}/_pulse/{site_a_id}/in"))
        .header("Origin", "https://example.com")
        .header("User-Agent", human_ua)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("X-Oar-Proxy-Token", &site_a_proxy_secret)
        .header("X-Oar-Client-IP", "198.51.100.42")
        .json(&json!({
            "events": [{
                "kind": "pageview",
                "vid": "v_human_1",
                "sid": "s_human_1",
                "path": "/pricing?token=secret123",
                "ref": "https://www.google.com/search?q=oarchat",
                "fp": "fp_clean_mac_001",
                "hi": 1,
                "x": { "x1": 0, "x2": 0, "x3": 0, "x5": "America/New_York" }
            }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::ACCEPTED);

    // Bot via Site A's valid proxy token (AWS datacenter IP 54.80.10.22 + webdriver x1=1 + headless x2=1)
    let r = http
        .post(format!("{base}/_pulse/{site_a_id}/in"))
        .header("Origin", "https://example.com")
        .header("User-Agent", human_ua)
        .header("X-Oar-Proxy-Token", &site_a_proxy_secret)
        .header("X-Oar-Client-IP", "54.80.10.22")
        .json(&json!({
            "events": [{
                "kind": "pageview",
                "vid": "v_bot_1",
                "sid": "s_bot_1",
                "path": "/docs/api",
                "fp": "fp_bot_farm_999",
                "x": { "x1": 1, "x2": 1, "x3": 1, "x7": 1 }
            }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::ACCEPTED);

    // Cross-tenant spoofing: using Site B's proxy_secret on Site A to spoof a datacenter IP
    // MUST NOT trust `X-Oar-Client-IP` (falls back to 127.0.0.1 peer -> clean!)
    let r = http
        .post(format!("{base}/_pulse/{site_a_id}/in"))
        .header("Origin", "https://example.com")
        .header("User-Agent", human_ua)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("X-Oar-Proxy-Token", &site_b_proxy_secret)
        .header("X-Oar-Client-IP", "54.80.10.99")
        .json(&json!({
            "events": [{
                "kind": "pageview",
                "vid": "v_spoof_test",
                "sid": "s_spoof_test",
                "path": "/features",
                "fp": "fp_spoof_test",
                "hi": 1,
                "x": { "x1": 0, "x2": 0, "x3": 0, "x5": "UTC" }
            }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::ACCEPTED);

    // Wait for batch writer flush (500ms interval) and run incremental rollup
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    let rolled = jobs::run_incremental_rollup(&tdb.pool)
        .await
        .expect("incremental rollup");
    assert!(rolled >= 1, "expected at least one dirty bucket rolled up");

    // 7. Verify overview accounting closure & Member read access
    let r = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_a_id}/overview?period=today"
        ))
        .bearer_auth(&member_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let ov: AnalyticsOverviewResponse = r.json().await.unwrap();
    assert_eq!(ov.pv, 3);
    assert_eq!(
        ov.clean_pv + ov.suspect_pv + ov.bot_pv + ov.crawler_pv,
        ov.pv,
        "verdict accounting MUST be strictly closed at 100%"
    );
    assert_eq!(ov.bot_pv, 1, "datacenter + webdriver visitor must be bot");
    assert_eq!(
        ov.dc_count, 1,
        "cross-tenant proxy token MUST be ignored so spoofed AWS IP 54.80.10.99 is NOT counted as datacenter"
    );
    assert_eq!(
        ov.clean_pv, 1,
        "proxied human skips HTTP1_MODERN_BROWSER and scores clean (P1-7)"
    );
    assert_eq!(
        ov.suspect_pv, 1,
        "rejected cross-tenant proxy falls back to direct HTTP/1.1 without Sec-Fetch -> suspect (not bot)"
    );
    assert!(ov.uv >= 1);

    // 8. End Shadow Mode and test AdGuard `/_pulse/{site_id}/v` + Anti-Replay `_pv_v` (P0-4)
    let r = http
        .patch(format!("{base}/v1/analytics/sites/{site_a_id}"))
        .bearer_auth(&owner_tok)
        .json(&UpdateAnalyticsSiteRequest {
            end_shadow_mode: Some(true),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);

    let v_human = http
        .post(format!("{base}/_pulse/{site_a_id}/v"))
        .header("Origin", "https://example.com")
        .header("User-Agent", human_ua)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("X-Oar-Proxy-Token", &site_a_proxy_secret)
        .header("X-Oar-Client-IP", "198.51.100.42")
        .json(&json!({
            "vid": "v_human_1",
            "fp": "fp_clean_mac_001",
            "hi": 1,
            "x": { "x1": 0, "x2": 0, "x3": 0, "x5": "America/New_York" }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(v_human.status(), StatusCode::OK);
    let v_human_json: Value = v_human.json().await.unwrap();
    assert_eq!(v_human_json["ok"], json!(true));
    let pv_v_state = v_human_json["state"]
        .as_str()
        .expect("human /v must return signed _pv_v state")
        .to_string();

    // Same subnet + same UA presenting valid `_pv_v` state hits fast-path `cached: true`
    let v_cached = http
        .post(format!("{base}/_pulse/{site_a_id}/v"))
        .header("Origin", "https://example.com")
        .header("User-Agent", human_ua)
        .header("X-Oar-Proxy-Token", &site_a_proxy_secret)
        .header("X-Oar-Client-IP", "198.51.100.77") // same /24 subnet 198.51.100.0/24
        .json(&json!({
            "vid": "v_human_1",
            "fp": "fp_clean_mac_001",
            "state": pv_v_state
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(v_cached.status(), StatusCode::OK);
    let v_cached_json: Value = v_cached.json().await.unwrap();
    assert_eq!(v_cached_json["ok"], json!(true));
    assert_eq!(v_cached_json["cached"], json!(true));

    // Replay that clean `_pv_v` state from a DIFFERENT subnet (AWS datacenter bot!) -> MUST be rejected & blocked!
    let v_replay = http
        .post(format!("{base}/_pulse/{site_a_id}/v"))
        .header("Origin", "https://example.com")
        .header("User-Agent", human_ua)
        .header("X-Oar-Proxy-Token", &site_a_proxy_secret)
        .header("X-Oar-Client-IP", "54.80.10.22")
        .json(&json!({
            "vid": "v_bot_farm",
            "fp": "fp_bot_farm_999",
            "state": pv_v_state,
            "x": { "x1": 1, "x2": 1, "x3": 1, "x7": 1 }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(v_replay.status(), StatusCode::OK);
    let v_replay_json: Value = v_replay.json().await.unwrap();
    assert_ne!(
        v_replay_json["cached"],
        json!(true),
        "replayed _pv_v from another subnet MUST NOT hit cached fast path"
    );
    assert_eq!(
        v_replay_json["ok"],
        json!(false),
        "replayed _pv_v from another subnet MUST be rejected and bot blocked"
    );

    // 9. Composite Blocklist (P0-3): rejects bare fp_hash (missing subnet), rejects placeholder fp_hash, clamps TTL <= 72h
    let r_bare_fp = http
        .post(format!("{base}/v1/analytics/sites/{site_a_id}/blocklist"))
        .bearer_auth(&owner_tok)
        .json(&AddAnalyticsBlocklistRequest {
            ip_subnet_hash: "".into(),
            fp_hash: "fp_bot_farm_999".into(),
            subnet_kind: "ipv4_24".into(),
            reason: "bare fp must be rejected".into(),
            ttl_hours: 24,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_bare_fp.status(), StatusCode::BAD_REQUEST);

    let r_bad_fp = http
        .post(format!("{base}/v1/analytics/sites/{site_a_id}/blocklist"))
        .bearer_auth(&owner_tok)
        .json(&AddAnalyticsBlocklistRequest {
            ip_subnet_hash: "sub_abc1234567".into(),
            fp_hash: "—".into(),
            subnet_kind: "ipv4_24".into(),
            reason: "invalid placeholder fp".into(),
            ttl_hours: 24,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_bad_fp.status(), StatusCode::BAD_REQUEST);

    let r_blk = http
        .post(format!("{base}/v1/analytics/sites/{site_a_id}/blocklist"))
        .bearer_auth(&owner_tok)
        .json(&AddAnalyticsBlocklistRequest {
            ip_subnet_hash: "sub_abc1234567".into(),
            fp_hash: "fp_bot_farm_999".into(),
            subnet_kind: "ipv4_24".into(),
            reason: "Bot cluster".into(),
            ttl_hours: 9999, // MUST be clamped to <= 72h
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_blk.status(), StatusCode::OK);
    let blk_entry: AnalyticsBlocklistEntryDto = r_blk.json().await.unwrap();
    let ttl_secs = (blk_entry.expires_at - blk_entry.created_at).num_seconds();
    assert!(
        ttl_secs <= 72 * 3600 + 5,
        "blocklist TTL MUST be clamped to <= 72h, got {ttl_secs}s"
    );

    // 10. P0-1 Anti-Forgery & Airtight Guest Redaction on channel messages
    // 10a. Attempt to forge `analytics_card` via regular POST /v1/channels/{cid}/messages
    let r_forge = http
        .post(format!("{base}/v1/channels/{general_ch_id}/messages"))
        .bearer_auth(&member_tok)
        .json(&json!({
            "text": "trying to forge card",
            "analytics_card": {
                "card_kind": "alert",
                "title": "FORGED OFFICIAL ALERT",
                "summary": "fake revenue drop"
            }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_forge.status(), StatusCode::CREATED);
    let forged_msg: MessageDto = r_forge.json().await.unwrap();
    assert!(
        forged_msg.body.get("analytics_card").is_none(),
        "SendMessageRequest MUST NEVER accept or persist analytics_card"
    );

    // 10b. Server-controlled share-card by Member -> visible to Member, REDACTED for Guest!
    let r_share = http
        .post(format!("{base}/v1/analytics/sites/{site_a_id}/share-card"))
        .bearer_auth(&member_tok)
        .json(&ShareAnalyticsCardRequest {
            channel_id: general_ch_id,
            card_kind: "snapshot".into(),
            visitor_id: None,
            note: Some("Today traffic check".into()),
            period: Some("today".into()),
            lang: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_share.status(), StatusCode::OK);
    let shared_msg: MessageDto = r_share.json().await.unwrap();
    let shared_card: oarchat_protocol::AnalyticsCardDto = serde_json::from_value(
        shared_msg
            .body
            .get("analytics_card")
            .cloned()
            .expect("share-card must attach analytics_card"),
    )
    .unwrap();
    assert!(!shared_card.redacted);

    // Member fetches channel messages -> sees full card
    let r_mem_msgs = http
        .get(format!("{base}/v1/channels/{general_ch_id}/messages"))
        .bearer_auth(&member_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_mem_msgs.status(), StatusCode::OK);
    let mem_payload: Value = r_mem_msgs.json().await.unwrap();
    let mem_msgs: Vec<MessageDto> =
        serde_json::from_value(mem_payload["messages"].clone()).unwrap();
    let mem_card_msg = mem_msgs
        .iter()
        .find(|m| m.id == shared_msg.id)
        .expect("member sees shared card message");
    let mem_card: oarchat_protocol::AnalyticsCardDto = serde_json::from_value(
        mem_card_msg
            .body
            .get("analytics_card")
            .cloned()
            .expect("member sees full analytics_card"),
    )
    .unwrap();
    assert!(!mem_card.redacted);
    assert!(mem_card.site_id.is_some());

    // Guest fetches SAME channel messages -> card MUST be redacted (no site_id, no title, no summary)!
    let r_guest_msgs = http
        .get(format!("{base}/v1/channels/{general_ch_id}/messages"))
        .bearer_auth(&guest_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_guest_msgs.status(), StatusCode::OK);
    let guest_payload: Value = r_guest_msgs.json().await.unwrap();
    let guest_msgs: Vec<MessageDto> =
        serde_json::from_value(guest_payload["messages"].clone()).unwrap();
    let guest_card_msg = guest_msgs
        .iter()
        .find(|m| m.id == shared_msg.id)
        .expect("guest sees placeholder message");
    let guest_card: oarchat_protocol::AnalyticsCardDto = serde_json::from_value(
        guest_card_msg
            .body
            .get("analytics_card")
            .cloned()
            .expect("guest receives redacted placeholder"),
    )
    .unwrap();
    assert!(guest_card.redacted, "Guest MUST receive redacted=true");
    assert!(guest_card.site_id.is_none());
    assert!(guest_card.site_name.is_none());
    assert!(guest_card.title.is_empty());
    assert!(guest_card.summary.is_empty());

    // 11. Read-only `oca_live_*` API Token: can read sites & overview, blocked from writes
    let r_tok = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/tokens"))
        .bearer_auth(&owner_tok)
        .json(&CreateAnalyticsApiTokenRequest {
            name: "MCP ReadOnly".into(),
            site_id: Some(site_a_id.clone()),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_tok.status(), StatusCode::OK);
    let tok_resp: CreatedAnalyticsApiTokenResponse = r_tok.json().await.unwrap();
    assert!(tok_resp.token.starts_with("oca_live_"));

    let r_tok_list = http
        .get(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&tok_resp.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r_tok_list.status(), StatusCode::OK);
    let tok_sites: AnalyticsSiteListResponse = r_tok_list.json().await.unwrap();
    assert_eq!(tok_sites.sites.len(), 1); // scoped to site_a_id

    let r_tok_write = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&tok_resp.token)
        .json(&CreateAnalyticsSiteRequest {
            name: "Should Fail".into(),
            allowed_domains: vec!["nope.example.com".into()],
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_tok_write.status(), StatusCode::FORBIDDEN);

    // 12. Host-Isolated Zero-Inline-JS Public Read-Only Share (P0-2, P1-6)
    let r_pub = http
        .put(format!(
            "{base}/v1/analytics/sites/{site_a_id}/public-share"
        ))
        .bearer_auth(&owner_tok)
        .json(&json!({ "enabled": true, "rotate": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_pub.status(), StatusCode::OK);
    let pub_resp: AnalyticsPublicShareResponse = r_pub.json().await.unwrap();
    assert!(pub_resp.enabled);
    let share_url = pub_resp.share_url.expect("share_url");
    let pub_path = share_url
        .strip_prefix("https://share.oarchat.test")
        .expect("share url anchored on ANALYTICS_PUBLIC_HOST");

    // Same-origin / wrong Host header MUST return 421 Misdirected Request
    let r_wrong_host = http
        .get(format!("{base}{pub_path}"))
        .header("Host", "app.oarchat.com")
        .send()
        .await
        .unwrap();
    assert_eq!(r_wrong_host.status(), StatusCode::MISDIRECTED_REQUEST);

    // Matching Host returns 200 OK zero-JS escaped HTML with strict CSP
    let r_ok_host = http
        .get(format!("{base}{pub_path}"))
        .header("Host", "share.oarchat.test")
        .send()
        .await
        .unwrap();
    assert_eq!(r_ok_host.status(), StatusCode::OK);
    let csp = r_ok_host
        .headers()
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        csp.contains("default-src 'none'"),
        "public share MUST enforce strict CSP, got: {csp}"
    );
    let html = r_ok_host.text().await.unwrap();
    assert!(
        !html.contains("<script>"),
        "public share HTML MUST NOT contain unescaped <script> tags"
    );
    assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));

    // 13. GDPR Crypto-Shredding on Site Deletion (P1-8)
    let r_del = http
        .delete(format!("{base}/v1/analytics/sites/{site_a_id}"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_del.status(), StatusCode::OK);

    let (salt_enc, deleted_at): (String, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT crypto_salt_enc, deleted_at FROM analytics_sites WHERE id = $1")
            .bind(&site_a_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert!(deleted_at.is_some(), "site must be tombstoned");
    assert_eq!(
        salt_enc, "SHREDDED",
        "crypto_salt_enc MUST be overwritten with SHREDDED (GDPR Crypto-Shredding)"
    );

    let r_after_del = http
        .get(format!("{base}/v1/analytics/sites/{site_a_id}/overview"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_after_del.status(), StatusCode::NOT_FOUND);

    // Graceful shutdown drains batch writer cleanly
    let _ = h.shutdown_tx.send(true);
    let _ = h.writer_handle.await;
    h.server_handle.abort();
    let _ = h.state;
}

#[tokio::test]
async fn pulse_consent_free_all_query_endpoints_overrides_and_metrics() {
    let tdb = TestDb::new().await;
    let h = spawn_pulse_server(tdb.pool.clone(), None).await;
    let http = reqwest::Client::new();
    let base = &h.base_url;

    let owner = register_user(&http, &tdb.pool, base, "owner-q@acme.dev", "OwnerQ").await;
    let tok = owner["token"].as_str().unwrap().to_string();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    // 1. Create a GDPR consent_free=true site
    let r = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&tok)
        .json(&CreateAnalyticsSiteRequest {
            name: "EU Docs".into(),
            allowed_domains: vec!["docs.example.eu".into()],
            consent_free: true,
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let created: CreateAnalyticsSiteResponse = r.json().await.unwrap();
    let site_id = created.site.id.clone();
    let proxy_secret = created.proxy_secret.clone();

    // 2. Public share MUST be rejected when ANALYTICS_PUBLIC_HOST is not configured (P1-6)
    let r_pub = http
        .put(format!("{base}/v1/analytics/sites/{site_id}/public-share"))
        .bearer_auth(&tok)
        .json(&json!({ "enabled": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_pub.status(), StatusCode::BAD_REQUEST);

    // 3. SSRF-unsafe AI Base URL MUST be rejected (P0-4)
    let r_ssrf = http
        .patch(format!("{base}/v1/analytics/sites/{site_id}"))
        .bearer_auth(&tok)
        .json(&UpdateAnalyticsSiteRequest {
            ai_base_url: Some("http://169.254.169.254/latest/meta-data".into()),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_ssrf.status(), StatusCode::BAD_REQUEST);

    // 4. Ingest pageview + event + vitals + leave + edge-ingest on consent_free site
    let ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
    let r_in = http
        .post(format!("{base}/_pulse/{site_id}/in"))
        .header("Origin", "https://docs.example.eu")
        .header("User-Agent", ua)
        .header("Accept-Language", "de-DE,de;q=0.9")
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "198.51.100.88")
        .json(&json!({
            "events": [
                {
                    "kind": "pageview",
                    "vid": "v_eu_1",
                    "sid": "s_eu_1",
                    "path": "/docs/alice@example.com/reset/abcdef1234567890abcdef1234567890",
                    "ref": "https://www.google.de/",
                    "ft": { "s": "google", "m": "organic", "c": "spring", "r": "google.de" },
                    "fp": "should_be_dropped_in_consent_free",
                    "hi": 1,
                    "x": { "x1": 0, "x2": 0, "x3": 0, "x5": "Europe/Berlin" }
                },
                {
                    "kind": "event",
                    "vid": "v_eu_1",
                    "sid": "s_eu_1",
                    "path": "/docs/start",
                    "ev": "signup",
                    "rev": 4900,
                    "hi": 1
                },
                {
                    "kind": "vitals",
                    "vid": "v_eu_1",
                    "sid": "s_eu_1",
                    "path": "/docs/start",
                    "lcp": 1450.0,
                    "inp": 85.0,
                    "cls": 0.04,
                    "fcp": 720.0,
                    "ttfb": 180.0
                },
                {
                    "kind": "leave",
                    "vid": "v_eu_1",
                    "sid": "s_eu_1",
                    "path": "/docs/start",
                    "eng": 18000,
                    "scr": 85,
                    "hi": 1
                }
            ]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_in.status(), StatusCode::ACCEPTED);

    // Edge ingest (server HTML hits vs browser PV)
    let r_edge = http
        .post(format!("{base}/_pulse/{site_id}/edge-ingest"))
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .json(&json!({
            "html_requests": 120,
            "agents": [{ "ua": "GPTBot/1.2", "requests": 42 }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_edge.status(), StatusCode::ACCEPTED);

    // `/v` on consent_free site MUST NOT return persistent `_pv_v` state
    let r_v = http
        .post(format!("{base}/_pulse/{site_id}/v"))
        .header("Origin", "https://docs.example.eu")
        .header("User-Agent", ua)
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "198.51.100.88")
        .json(&json!({ "vid": "v_eu_1", "hi": 1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_v.status(), StatusCode::OK);
    let v_json: Value = r_v.json().await.unwrap();
    assert!(
        v_json["state"].is_null(),
        "consent_free site MUST NOT issue persistent _pv_v state"
    );

    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    jobs::run_incremental_rollup(&tdb.pool).await.unwrap();

    // 5. Verify GDPR consent_free stripped ft_source, fp_hash, static ip_subnet_hash, and scrubbed Path PII
    let row: (Option<String>, Option<String>, Option<String>, String) = sqlx::query_as(
        "SELECT ft_source, fp_hash, ip_subnet_hash, path
         FROM analytics_events
         WHERE site_id = $1 AND kind = 'pageview'
         LIMIT 1",
    )
    .bind(&site_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert!(row.0.is_none(), "consent_free MUST strip ft_source");
    assert!(row.1.is_none(), "consent_free MUST strip fp_hash");
    assert!(
        row.2.is_none(),
        "consent_free MUST strip static ip_subnet_hash"
    );
    assert!(
        !row.3.contains("alice@example.com"),
        "URL path PII (email) MUST be scrubbed: {}",
        row.3
    );

    // 6. Exercise EVERY single query & management endpoint against real Postgres!
    // Breakdown `ft_source` reports disabled_by_consent_free=true
    let r_bd_ft = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/breakdown?period=today&dimension=ft_source"
        ))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_bd_ft.status(), StatusCode::OK);
    let bd_ft: oarchat_protocol::AnalyticsBreakdownResponse = r_bd_ft.json().await.unwrap();
    assert!(bd_ft.disabled_by_consent_free);

    // Breakdown `page`
    let r_bd_pg = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/breakdown?period=today&dimension=page"
        ))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_bd_pg.status(), StatusCode::OK);
    let bd_pg: oarchat_protocol::AnalyticsBreakdownResponse = r_bd_pg.json().await.unwrap();
    assert!(!bd_pg.rows.is_empty());

    // Quality
    let r_q = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/quality?period=today"
        ))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_q.status(), StatusCode::OK);
    let q_resp: oarchat_protocol::AnalyticsQualityResponse = r_q.json().await.unwrap();
    assert_eq!(q_resp.edge_html_requests, 120);
    assert_eq!(q_resp.edge_agents.len(), 1);

    // AdGuard
    let r_ag = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/adguard?period=today"
        ))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_ag.status(), StatusCode::OK);
    let ag_resp: oarchat_protocol::AnalyticsAdguardResponse = r_ag.json().await.unwrap();
    assert!(ag_resp.consent_free);
    assert_eq!(ag_resp.tiers.len(), 3);

    // Vitals
    let r_vit = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/vitals?period=today"
        ))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_vit.status(), StatusCode::OK);
    let vit_resp: oarchat_protocol::AnalyticsVitalsResponse = r_vit.json().await.unwrap();
    assert_eq!(vit_resp.metrics.len(), 5);

    // Visitors & Visitor detail
    let r_vis = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/visitors?period=today"
        ))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_vis.status(), StatusCode::OK);
    let vis_resp: oarchat_protocol::AnalyticsVisitorsResponse = r_vis.json().await.unwrap();
    assert_eq!(vis_resp.visitors.len(), 1);
    let vid = &vis_resp.visitors[0].visitor_id;

    let r_vd = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/visitors/{vid}?period=today"
        ))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_vd.status(), StatusCode::OK);
    let vd_resp: oarchat_protocol::AnalyticsVisitorDetailResponse = r_vd.json().await.unwrap();
    assert!(!vd_resp.timeline.is_empty());

    // Funnels: create, list, evaluate, delete
    let r_fc = http
        .post(format!("{base}/v1/analytics/sites/{site_id}/funnels"))
        .bearer_auth(&tok)
        .json(&oarchat_protocol::SaveAnalyticsFunnelRequest {
            name: "Docs -> Signup".into(),
            steps: vec![
                oarchat_protocol::AnalyticsFunnelStepInput {
                    step_type: "page".into(),
                    value: "/docs".into(),
                },
                oarchat_protocol::AnalyticsFunnelStepInput {
                    step_type: "event".into(),
                    value: "signup".into(),
                },
            ],
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_fc.status(), StatusCode::OK);
    let created_f: oarchat_protocol::AnalyticsFunnelDto = r_fc.json().await.unwrap();

    let r_fe = http
        .post(format!(
            "{base}/v1/analytics/sites/{site_id}/funnels/evaluate"
        ))
        .bearer_auth(&tok)
        .json(&json!({
            "period": "today",
            "steps": [
                { "step_type": "page", "value": "/docs" },
                { "step_type": "event", "value": "signup" }
            ]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_fe.status(), StatusCode::OK);
    let fe_resp: oarchat_protocol::AnalyticsFunnelEvaluateResponse = r_fe.json().await.unwrap();
    assert_eq!(fe_resp.steps.len(), 2);

    let r_fd = http
        .delete(format!(
            "{base}/v1/analytics/sites/{site_id}/funnels/{}",
            created_f.id
        ))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_fd.status(), StatusCode::OK);

    // AI report offline deterministic fallback & Self-check & Multi-site ranking & Settings
    let r_ai = http
        .post(format!("{base}/v1/analytics/sites/{site_id}/ai-reports"))
        .bearer_auth(&tok)
        .json(&json!({ "period": "today" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_ai.status(), StatusCode::OK);
    let ai_resp: oarchat_protocol::AnalyticsAiReportDto = r_ai.json().await.unwrap();
    assert!(!ai_resp.bullets.is_empty());

    let r_sc = http
        .get(format!("{base}/v1/analytics/sites/{site_id}/self-check"))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_sc.status(), StatusCode::OK);
    let sc_resp: oarchat_protocol::AnalyticsSelfCheckResponse = r_sc.json().await.unwrap();
    assert_eq!(sc_resp.steps.len(), 4);

    let r_rk = http
        .get(format!(
            "{base}/v1/workspaces/{ws_id}/analytics/ranking?period=today"
        ))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_rk.status(), StatusCode::OK);
    let rk_resp: oarchat_protocol::AnalyticsMultiSiteRankingResponse = r_rk.json().await.unwrap();
    assert_eq!(rk_resp.rows.len(), 1);

    let r_st = http
        .get(format!("{base}/v1/analytics/sites/{site_id}/settings"))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_st.status(), StatusCode::OK);

    // 7. Layer-2/3 Append-Only Verdict Override keeps Rollup accounting 100% consistent (P1-8)
    let today = chrono::Utc::now().date_naive();
    let cur_hour = chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(
        chrono::Utc::now()
            .naive_utc()
            .date()
            .and_hms_opt(chrono::Timelike::hour(&chrono::Utc::now()), 0, 0)
            .unwrap(),
        chrono::Utc,
    );
    sqlx::query(
        "INSERT INTO analytics_verdict_overrides (site_id, visitor_id, bucket_date, verdict, bot_score, reason)
         VALUES ($1, $2, $3, 'bot', 92, 'cluster_test')
         ON CONFLICT (site_id, visitor_id, bucket_date) DO UPDATE SET verdict = 'bot', bot_score = 92",
    )
    .bind(&site_id)
    .bind(vid)
    .bind(today)
    .execute(&tdb.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO analytics_rollup_dirty (site_id, bucket_hour, marked_at)
         VALUES ($1, $2, now())
         ON CONFLICT (site_id, bucket_hour) DO UPDATE SET marked_at = now()",
    )
    .bind(&site_id)
    .bind(cur_hour)
    .execute(&tdb.pool)
    .await
    .unwrap();
    jobs::run_incremental_rollup(&tdb.pool).await.unwrap();

    let ov_after: AnalyticsOverviewResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/overview?period=today"
        ))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_after.pv, 1);
    assert_eq!(
        ov_after.bot_pv, 1,
        "append-only override MUST flow into rollup"
    );
    assert_eq!(ov_after.clean_pv, 0);
    assert_eq!(
        ov_after.clean_pv + ov_after.suspect_pv + ov_after.bot_pv + ov_after.crawler_pv,
        ov_after.pv
    );

    // 8. Prometheus `/metrics` exposes Pulse counters
    let metrics_txt = http
        .get(format!("{base}/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(metrics_txt.contains("oarchat_pulse_events_ingested_total"));
    assert!(metrics_txt.contains("oarchat_pulse_verify_requests_total"));

    let _ = h.shutdown_tx.send(true);
    let _ = h.writer_handle.await;
    h.server_handle.abort();
    let _ = h.state;
}

#[tokio::test]
async fn pulse_security_audit_regressions_host_isolation_unlink_renewal_ai_key_and_idor() {
    let tdb = TestDb::new().await;
    let h = spawn_pulse_server(tdb.pool.clone(), Some("share.oarchat.test")).await;
    let http = reqwest::Client::new();
    let base = &h.base_url;

    let owner = register_user(&http, &tdb.pool, base, "audit-owner@acme.dev", "AuditOwner").await;
    let tok = owner["token"].as_str().unwrap().to_string();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let general_ch_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM channels WHERE workspace_id = $1 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(ws_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();

    // High #8: IM endpoints MUST reject `Host: <ANALYTICS_PUBLIC_HOST>` with 421 Misdirected Request
    let r_im_on_share = http
        .get(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .header("Host", "share.oarchat.test")
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_im_on_share.status(), StatusCode::MISDIRECTED_REQUEST);

    // Item #42: Unauthenticated request to nonexistent site MUST return 401 (no 404 enumeration oracle)
    let r_unauth_site = http
        .get(format!(
            "{base}/v1/analytics/sites/nonexistent-site-xyz/overview"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r_unauth_site.status(), StatusCode::UNAUTHORIZED);

    // Create site bound to clean regular channel
    let created: CreateAnalyticsSiteResponse = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&tok)
        .json(&CreateAnalyticsSiteRequest {
            name: "Audit Site".into(),
            allowed_domains: vec!["audit.example.com".into()],
            linked_channel_id: Some(general_ch_id),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let site_id = created.site.id.clone();
    assert_eq!(created.site.linked_channel_id, Some(general_ch_id));

    // High #6: `{"linked_channel_id": null}` MUST unbind alert channel via deserialize_double_option
    let r_unlink = http
        .patch(format!("{base}/v1/analytics/sites/{site_id}"))
        .bearer_auth(&tok)
        .json(&json!({ "linked_channel_id": null }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_unlink.status(), StatusCode::OK);
    let unlinked: oarchat_protocol::AnalyticsSiteDto = r_unlink.json().await.unwrap();
    assert_eq!(unlinked.linked_channel_id, None);

    // Item #44: clean_max_score >= suspect_max_score MUST return 400 Bad Request
    let r_bad_thresh = http
        .patch(format!("{base}/v1/analytics/sites/{site_id}"))
        .bearer_auth(&tok)
        .json(&UpdateAnalyticsSiteRequest {
            clean_max_score: Some(70),
            suspect_max_score: Some(50),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_bad_thresh.status(), StatusCode::BAD_REQUEST);

    // High #19: Setting AI API key then changing `ai_base_url` without a new key MUST clear stored key
    let r_set_key = http
        .patch(format!("{base}/v1/analytics/sites/{site_id}"))
        .bearer_auth(&tok)
        .json(&UpdateAnalyticsSiteRequest {
            ai_base_url: Some("https://api.openai.com/v1".into()),
            ai_api_key: Some("sk-secret-original-key".into()),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_set_key.status(), StatusCode::OK);
    let st1: oarchat_protocol::AnalyticsSiteSettingsDto = http
        .get(format!("{base}/v1/analytics/sites/{site_id}/settings"))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(st1.ai_has_api_key);

    let r_change_url = http
        .patch(format!("{base}/v1/analytics/sites/{site_id}"))
        .bearer_auth(&tok)
        .json(&UpdateAnalyticsSiteRequest {
            ai_base_url: Some("https://api.anthropic.com/v1".into()),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_change_url.status(), StatusCode::OK);
    let st2: oarchat_protocol::AnalyticsSiteSettingsDto = http
        .get(format!("{base}/v1/analytics/sites/{site_id}/settings"))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !st2.ai_has_api_key,
        "changing ai_base_url without supplying a new key MUST clear stored ai_api_key_enc"
    );

    // High #7: Renewing an existing blocklist entry at 72h MUST succeed without CHECK constraint 500
    for _ in 0..2 {
        let r_bl = http
            .post(format!("{base}/v1/analytics/sites/{site_id}/blocklist"))
            .bearer_auth(&tok)
            .json(&AddAnalyticsBlocklistRequest {
                ip_subnet_hash: "sub_renew_01".into(),
                fp_hash: "fp_renew_01".into(),
                subnet_kind: "v4_24".into(),
                reason: "renewal check".into(),
                ttl_hours: 72,
            })
            .send()
            .await
            .unwrap();
        assert_eq!(r_bl.status(), StatusCode::OK);
    }

    // High #18: Site-scoped API token MUST be rejected (403) on workspace-wide multi-site ranking
    let scoped_tok: CreatedAnalyticsApiTokenResponse = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/tokens"))
        .bearer_auth(&tok)
        .json(&CreateAnalyticsApiTokenRequest {
            name: "Site-Scoped MCP".into(),
            site_id: Some(site_id.clone()),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let r_rank_idor = http
        .get(format!("{base}/v1/workspaces/{ws_id}/analytics/ranking"))
        .bearer_auth(&scoped_tok.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r_rank_idor.status(), StatusCode::FORBIDDEN);

    // High #21: `share-card` normalizes raw period and rejects fabricated `visitor_id` for `visitor_evidence`
    let r_bad_vid = http
        .post(format!("{base}/v1/analytics/sites/{site_id}/share-card"))
        .bearer_auth(&tok)
        .json(&ShareAnalyticsCardRequest {
            channel_id: general_ch_id,
            card_kind: "visitor_evidence".into(),
            visitor_id: Some("fabricated-vid-does-not-exist".into()),
            note: None,
            period: Some("7d".into()),
            lang: None,
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_bad_vid.status(), StatusCode::BAD_REQUEST);

    let r_norm_card: MessageDto = http
        .post(format!("{base}/v1/analytics/sites/{site_id}/share-card"))
        .bearer_auth(&tok)
        .json(&ShareAnalyticsCardRequest {
            channel_id: general_ch_id,
            card_kind: "snapshot".into(),
            visitor_id: Some("ignored-for-snapshot".into()),
            note: None,
            period: Some("FAKE_INJECTED_PERIOD".into()),
            lang: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let card_val = r_norm_card.body.get("analytics_card").unwrap();
    assert!(
        !card_val["title"]
            .as_str()
            .unwrap()
            .contains("FAKE_INJECTED_PERIOD")
    );
    assert!(card_val.get("visitor_id").is_none());

    // High #20: Deleting site immediately revokes site-scoped API token
    let r_del = http
        .delete(format!("{base}/v1/analytics/sites/{site_id}"))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_del.status(), StatusCode::OK);

    let r_revoked_tok = http
        .get(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&scoped_tok.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r_revoked_tok.status(), StatusCode::UNAUTHORIZED);

    let _ = h.shutdown_tx.send(true);
    let _ = h.writer_handle.await;
    h.server_handle.abort();
    let _ = h.state;
}

#[tokio::test]
async fn pulse_round2_regressions_crawler_pv_v_wildcard_fp_ratelimit_guest_unlink_and_h2_host() {
    let tdb = TestDb::new().await;
    let h = spawn_pulse_server(tdb.pool.clone(), Some("share.oarchat.test")).await;
    let base = &h.base_url;
    let http = reqwest::Client::new();

    // Register owner + guest users
    let owner = register_user(&http, &tdb.pool, base, "r2-owner@example.com", "R2 Owner").await;
    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let general_ch_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM channels WHERE workspace_id = $1 ORDER BY created_at ASC LIMIT 1",
    )
    .bind(ws_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let guest = register_user(&http, &tdb.pool, base, "r2-guest@example.com", "R2 Guest").await;
    let guest_id = Uuid::parse_str(guest["user"]["id"].as_str().unwrap()).unwrap();

    // Seed a guest membership in workspace (not yet in general_ch_id) and entitle
    // the workspace to `team` so single-channel guest membership checks pass (H2-2).
    sqlx::query(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier)
         VALUES ($1, 'team')
         ON CONFLICT (workspace_id) DO UPDATE SET plan_tier = 'team'",
    )
    .bind(ws_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO memberships (workspace_id, user_id, role, guest_kind)
         VALUES ($1, $2, 'guest', 'single_channel')
         ON CONFLICT (workspace_id, user_id) DO UPDATE SET role = 'guest', deactivated_at = NULL",
    )
    .bind(ws_id)
    .bind(guest_id)
    .execute(&tdb.pool)
    .await
    .unwrap();

    // Create site in Strict mode with Shadow Mode ended
    let created: CreateAnalyticsSiteResponse = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&owner_tok)
        .json(&CreateAnalyticsSiteRequest {
            name: "Round2 Site".into(),
            allowed_domains: vec!["r2.example.com".into()],
            timezone: "UTC".into(),
            adguard_mode: "strict".into(),
            adclient: None,
            consent_free: false,
            linked_channel_id: Some(general_ch_id),
            push_alerts_enabled: true,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let site_id = created.site.id.clone();
    let proxy_secret = created.proxy_secret.clone();

    let r_end_shadow = http
        .patch(format!("{base}/v1/analytics/sites/{site_id}"))
        .bearer_auth(&owner_tok)
        .json(&UpdateAnalyticsSiteRequest {
            end_shadow_mode: Some(true),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_end_shadow.status(), StatusCode::OK);

    // -----------------------------------------------------------------------
    // Round-2 High #1: Crawler `_pv_v` token MUST NOT bypass AdGuard on request #2
    // -----------------------------------------------------------------------
    let crawler_ua = "Slackbot-LinkExpanding 1.0 (+https://api.slack.com/robots)";
    let r_cr1 = http
        .post(format!("{base}/_pulse/{site_id}/v"))
        .header("Origin", "https://r2.example.com")
        .header("User-Agent", crawler_ua)
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "54.80.10.55")
        .json(&json!({ "vid": "v_slack", "fp": "fp_slack" }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_cr1.status(), StatusCode::OK);
    let cr1: Value = r_cr1.json().await.unwrap();
    assert_eq!(
        cr1["ok"],
        json!(false),
        "crawler must be blocked in strict mode"
    );
    assert!(
        cr1["state"].is_null(),
        "crawler MUST NOT be issued a _pv_v state token"
    );

    // Even if a pre-signed `_pv_v` token with `sc: 0, ok: true` is replayed by a crawler UA,
    // `crawlers.match_crawler` runs BEFORE fast-path so request #2 STILL returns `ok: false`!
    let site_meta = h
        .state
        .analytics
        .get_site_meta(&site_id, &h.state.config_crypto)
        .await
        .expect("site meta");
    let forged_clean_tok = oarchat_server::analytics::scoring::issue_pv_v_token(
        &site_meta.site_pepper,
        &site_id,
        "54.80.10.0/24",
        crawler_ua,
        0,
        true,
        false,
        1800,
    );
    let r_cr2 = http
        .post(format!("{base}/_pulse/{site_id}/v"))
        .header("Origin", "https://r2.example.com")
        .header("User-Agent", crawler_ua)
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "54.80.10.55")
        .json(&json!({
            "vid": "v_slack",
            "fp": "fp_slack",
            "state": forged_clean_tok
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_cr2.status(), StatusCode::OK);
    let cr2: Value = r_cr2.json().await.unwrap();
    assert_eq!(
        cr2["ok"],
        json!(false),
        "crawler MUST NOT bypass AdGuard via _pv_v fast-path on request #2"
    );
    assert_eq!(cr2["cached"], json!(false));

    // Unverified-CIDR declared crawler (`Slackbot`) triggering a low-score strong IVT signal
    // (`x1 = 1` -> score 40 < Balanced threshold 55) MUST STILL be blocked by AdGuard (never
    // flipping to `ok: true, reason: "clean"`) and MUST NEVER be issued a `_pv_v` pass token!
    assert_eq!(
        http.patch(format!("{base}/v1/analytics/sites/{site_id}"))
            .bearer_auth(&owner_tok)
            .json(&UpdateAnalyticsSiteRequest {
                adguard_mode: Some("balanced".into()),
                ..Default::default()
            })
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let r_cr_x1 = http
        .post(format!("{base}/_pulse/{site_id}/v"))
        .header("Origin", "https://r2.example.com")
        .header("User-Agent", crawler_ua)
        .header("Accept", "*/*")
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "198.51.100.55")
        .json(&json!({
            "vid": "v_slack_x1",
            "fp": "fp_slack_x1",
            "x": { "x1": 1 }
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_cr_x1.status(), StatusCode::OK);
    let cr_x1: Value = r_cr_x1.json().await.unwrap();
    assert_eq!(
        cr_x1["ok"],
        json!(false),
        "declared crawler with x1=1 below Balanced threshold MUST still be blocked: {cr_x1}"
    );
    assert_ne!(
        cr_x1["reason"],
        json!("clean"),
        "declared crawler with x1=1 MUST NOT report clean reason: {cr_x1}"
    );
    assert!(
        cr_x1["state"].is_null(),
        "declared crawler that falls through to standard scoring MUST NOT be issued _pv_v token: {cr_x1}"
    );
    assert_eq!(
        http.patch(format!("{base}/v1/analytics/sites/{site_id}"))
            .bearer_auth(&owner_tok)
            .json(&UpdateAnalyticsSiteRequest {
                adguard_mode: Some("strict".into()),
                ..Default::default()
            })
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // -----------------------------------------------------------------------
    // Round-2 High #2: `fp: "*"` + honeypot hit MUST NEVER write wildcard subnet ban
    // -----------------------------------------------------------------------
    let human_ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";
    let r_wild = http
        .post(format!("{base}/_pulse/{site_id}/in"))
        .header("Origin", "https://r2.example.com")
        .header("User-Agent", human_ua)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "203.0.113.42")
        .json(&json!({
            "events": [{
                "kind": "pageview",
                "vid": "v_wildcard_attacker",
                "sid": "s_wild",
                "path": "/",
                "fp": "*",
                "x": { "x8": 1 }
            }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_wild.status(), StatusCode::ACCEPTED);
    tokio::time::sleep(std::time::Duration::from_millis(750)).await;

    let wildcard_rows: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM analytics_blocklist WHERE site_id = $1 AND fp_hash = '*'",
    )
    .bind(&site_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert_eq!(
        wildcard_rows, 0,
        "client-supplied fp='*' MUST NEVER produce a wildcard subnet ban in analytics_blocklist"
    );

    // Legitimate human from the SAME /24 subnet is NOT blocked!
    let r_bystander = http
        .post(format!("{base}/_pulse/{site_id}/v"))
        .header("Origin", "https://r2.example.com")
        .header("User-Agent", human_ua)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "203.0.113.99")
        .json(&json!({
            "vid": "v_innocent",
            "fp": "fp_innocent_mac",
            "hi": 1
        }))
        .send()
        .await
        .unwrap();
    let bystander: Value = r_bystander.json().await.unwrap();
    assert_eq!(
        bystander["ok"],
        json!(true),
        "innocent visitor on same /24 MUST NOT be blocked by attacker sending fp='*'"
    );

    // -----------------------------------------------------------------------
    // Round-2 High #3: Random unknown site_ids share `__unknown__` bucket & cannot starve valid site
    // -----------------------------------------------------------------------
    for i in 0..40 {
        let _ = http
            .post(format!("{base}/_pulse/unknown_rand_{i}/in"))
            .header("User-Agent", human_ua)
            .json(&json!({ "kind": "pageview", "path": "/" }))
            .send()
            .await
            .unwrap();
    }
    let r_valid_after_flood = http
        .post(format!("{base}/_pulse/{site_id}/v"))
        .header("Origin", "https://r2.example.com")
        .header("User-Agent", human_ua)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "203.0.113.88")
        .json(&json!({ "vid": "v_ok", "fp": "fp_ok", "hi": 1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_valid_after_flood.status(), StatusCode::OK);

    // -----------------------------------------------------------------------
    // Round-2 High #6: `add_channel_member` & `reactivate_workspace_member` unlink Pulse channel
    // -----------------------------------------------------------------------
    // Warm site meta cache with linked_channel_id = Some(general_ch_id)
    let cached_before = h
        .state
        .analytics
        .get_site_meta(&site_id, &h.state.config_crypto)
        .await
        .unwrap();
    assert_eq!(cached_before.linked_channel_id, Some(general_ch_id));

    let r_add_guest = http
        .post(format!(
            "{base}/v1/channels/{general_ch_id}/members/{guest_id}"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_add_guest.status(), StatusCode::OK);

    // Both DB and invalidated cache must reflect linked_channel_id = NULL!
    let cached_after = h
        .state
        .analytics
        .get_site_meta(&site_id, &h.state.config_crypto)
        .await
        .unwrap();
    assert_eq!(
        cached_after.linked_channel_id, None,
        "adding a Guest via add_channel_member MUST unlink analytics_sites and invalidate site cache"
    );

    // Deactivate guest (retaining channel_members row), re-link channel, then reactivate guest -> MUST unlink again!
    sqlx::query(
        "UPDATE memberships SET deactivated_at = now() WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(ws_id)
    .bind(guest_id)
    .execute(&tdb.pool)
    .await
    .unwrap();
    let r_relink = http
        .patch(format!("{base}/v1/analytics/sites/{site_id}"))
        .bearer_auth(&owner_tok)
        .json(&UpdateAnalyticsSiteRequest {
            linked_channel_id: Some(Some(general_ch_id)),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_relink.status(), StatusCode::OK);

    let r_reactivate = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/members/{guest_id}/reactivate"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_reactivate.status(), StatusCode::OK);

    let cached_after_react = h
        .state
        .analytics
        .get_site_meta(&site_id, &h.state.config_crypto)
        .await
        .unwrap();
    assert_eq!(
        cached_after_react.linked_channel_id, None,
        "reactivating a Guest with retained channel membership MUST unlink analytics_sites and invalidate cache"
    );

    // -----------------------------------------------------------------------
    // Round-2 Medium #9: Host isolation on IM routes with port & HTTP/2 authority URI
    // -----------------------------------------------------------------------
    let r_im_port = http
        .post(format!("{base}/v1/auth/web-session"))
        .header("Host", "share.oarchat.test:8443")
        .send()
        .await
        .unwrap();
    assert_eq!(r_im_port.status(), StatusCode::MISDIRECTED_REQUEST);

    // Absolute-URI authority matching ANALYTICS_PUBLIC_HOST (same code path as HTTP/2 `:authority`)
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let addr = base.strip_prefix("http://").expect("http test base");
    let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
    tcp.write_all(
        b"POST https://share.oarchat.test/v1/auth/web-session HTTP/1.1\r\nHost: app.oarchat.test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    )
    .await
    .unwrap();
    let mut raw_resp = String::new();
    tcp.read_to_string(&mut raw_resp).await.unwrap();
    assert!(
        raw_resp.starts_with("HTTP/1.1 421"),
        "absolute-URI / HTTP/2 :authority matching ANALYTICS_PUBLIC_HOST MUST return 421, got: {raw_resp}"
    );

    // -----------------------------------------------------------------------
    // Round-2 High #5 & Medium #12: Retention sweep with detached connection & inhdetachpending query
    // -----------------------------------------------------------------------
    let old_day = chrono::Utc::now().date_naive() - chrono::Duration::days(120);
    let old_next = old_day + chrono::Duration::days(1);
    let old_part = format!("analytics_events_{}", old_day.format("%Y_%m_%d"));
    let create_old = format!(
        "CREATE TABLE IF NOT EXISTS {old_part} PARTITION OF analytics_events FOR VALUES FROM ('{} 00:00:00+00') TO ('{} 00:00:00+00')",
        old_day.format("%Y-%m-%d"),
        old_next.format("%Y-%m-%d")
    );
    sqlx::query(sqlx::AssertSqlSafe(create_old))
        .execute(&tdb.pool)
        .await
        .unwrap();
    let dropped = jobs::run_retention_sweep(&tdb.pool, 90)
        .await
        .expect("retention sweep must succeed cleanly");
    assert!(
        dropped >= 1,
        "expired daily partition must be detached and dropped"
    );

    // -----------------------------------------------------------------------
    // Round-3 Medium #4: Unauthenticated / invalid-token `edge-ingest` MUST NOT drain victim site bucket
    // or expose 404 vs 401 oracle
    // -----------------------------------------------------------------------
    let r_edge_missing_tok = http
        .post(format!("{base}/_pulse/{site_id}/edge-ingest"))
        .json(&json!({ "html_requests": 5, "agents": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_edge_missing_tok.status(), StatusCode::UNAUTHORIZED);

    let r_edge_unknown_site = http
        .post(format!("{base}/_pulse/nonexistent-edge-site/edge-ingest"))
        .header("X-Oar-Proxy-Token", "prx_invalid")
        .json(&json!({ "html_requests": 5, "agents": [] }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_edge_unknown_site.status(),
        StatusCode::UNAUTHORIZED,
        "unknown site on edge-ingest must return 401 (no 404 oracle)"
    );

    for _ in 0..35 {
        let r_bad = http
            .post(format!("{base}/_pulse/{site_id}/edge-ingest"))
            .header("X-Oar-Proxy-Token", "prx_wrong_attacker_token")
            .json(&json!({ "html_requests": 1, "agents": [] }))
            .send()
            .await
            .unwrap();
        assert!(
            matches!(
                r_bad.status(),
                StatusCode::UNAUTHORIZED | StatusCode::TOO_MANY_REQUESTS
            ),
            "bad proxy token must return 401/429, got {}",
            r_bad.status()
        );
    }
    // Real edge node with valid proxy token MUST still succeed immediately (victim bucket untouched!)
    let r_edge_valid = http
        .post(format!("{base}/_pulse/{site_id}/edge-ingest"))
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .json(&json!({
            "html_requests": 12,
            "agents": [{ "ua": "GPTBot/1.0", "requests": 12 }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_edge_valid.status(),
        StatusCode::ACCEPTED,
        "valid edge-ingest must succeed even after attacker flooded wrong tokens"
    );

    // -----------------------------------------------------------------------
    // Round-3 High #1: Cold unknown site_id flood hits pre-DB `__site_miss__` 429
    // without starving a cached legitimate site
    // -----------------------------------------------------------------------
    let mut saw_429 = false;
    for i in 0..110 {
        let r = http
            .post(format!("{base}/_pulse/cold_miss_flood_{i}/v"))
            .header("User-Agent", human_ua)
            .json(&json!({ "vid": "v_flood" }))
            .send()
            .await
            .unwrap();
        if r.status() == StatusCode::TOO_MANY_REQUESTS {
            saw_429 = true;
            break;
        }
    }
    assert!(
        saw_429,
        "cold unknown site_id flood must trigger pre-DB __site_miss__ 429 rate limit"
    );
    let r_legit_during_flood = http
        .post(format!("{base}/_pulse/{site_id}/v"))
        .header("Origin", "https://r2.example.com")
        .header("User-Agent", human_ua)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "203.0.113.77")
        .json(&json!({ "vid": "v_legit", "fp": "fp_legit", "hi": 1 }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_legit_during_flood.status(),
        StatusCode::OK,
        "cached legitimate site must remain unaffected when __site_miss__ is saturated"
    );

    let _ = h.shutdown_tx.send(true);
    let _ = h.writer_handle.await;
    h.server_handle.abort();
    let _ = h.state;
}

#[tokio::test]
async fn pulse_round4_hardening_flush_deleted_sites_layer3_marked_at_breakdown_funnel_and_token_throttle()
 {
    use chrono::{Timelike, Utc};
    use oarchat_protocol::{
        AnalyticsBreakdownResponse, AnalyticsFunnelEvaluateResponse, AnalyticsFunnelStepInput,
    };
    use oarchat_server::analytics::QueuedAnalyticsEvent;

    let tdb = TestDb::new().await;
    let h = spawn_pulse_server(tdb.pool.clone(), Some("share.oarchat.test")).await;
    let http = reqwest::Client::new();
    let base = &h.base_url;

    let owner = register_user(&http, &tdb.pool, base, "owner-r4@acme.dev", "Owner R4").await;
    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    // Create two sites: one stays active, one is soft-deleted before flush.
    let create_site = |name: &str, domain: &str| {
        let http = http.clone();
        let url = format!("{base}/v1/workspaces/{ws_id}/analytics/sites");
        let tok = owner_tok.clone();
        let name = name.to_string();
        let domain = domain.to_string();
        async move {
            let r = http
                .post(url)
                .bearer_auth(tok)
                .json(&CreateAnalyticsSiteRequest {
                    name,
                    allowed_domains: vec![domain],
                    consent_free: false,
                    ..Default::default()
                })
                .send()
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK);
            r.json::<CreateAnalyticsSiteResponse>().await.unwrap()
        }
    };

    let healthy = create_site("R4 Healthy", "healthy.r4.test").await;
    let soft_del = create_site("R4 SoftDeleted", "softdel.r4.test").await;
    let healthy_id = healthy.site.id.clone();
    let soft_del_id = soft_del.site.id.clone();
    let hard_del_id = "site-hard-deleted-nonexistent".to_string();

    // Soft-delete `soft_del` directly so it has deleted_at IS NOT NULL and has_data = false.
    sqlx::query("UPDATE analytics_sites SET deleted_at = now(), has_data = false WHERE id = $1")
        .bind(&soft_del_id)
        .execute(&tdb.pool)
        .await
        .unwrap();

    // -----------------------------------------------------------------------
    // Item 13: Mixed batch containing healthy + soft-deleted + hard-deleted sites
    // must persist healthy rows/dirty/has_data/blocklist without FK 23503 or resurrection.
    // -----------------------------------------------------------------------
    let now = Utc::now();
    let make_queued = |sid: &str, vid: &str, sub: &str, fp: &str| QueuedAnalyticsEvent {
        site_id: sid.to_string(),
        received_at: now,
        kind: "pageview".to_string(),
        visitor_id: vid.to_string(),
        session_id: format!("{vid}:s1"),
        path: "/landing".to_string(),
        referrer_host: Some("Direct".to_string()),
        channel_group: "Direct".to_string(),
        country: "US".to_string(),
        region: String::new(),
        city: String::new(),
        asn_label: String::new(),
        browser: "Chrome".to_string(),
        os: "macOS".to_string(),
        device: "Desktop".to_string(),
        screen_size: "1440x900".to_string(),
        utm_source: None,
        utm_campaign: None,
        utm_medium: None,
        ft_source: None,
        click_id: None,
        event_name: None,
        revenue_cents: 0,
        engaged_ms: 5000,
        scroll_pct: 50,
        rage_clicks: 0,
        dead_clicks: 0,
        js_errors: 0,
        lcp_ms: None,
        inp_ms: None,
        cls_score: None,
        fcp_ms: None,
        ttfb_ms: None,
        subnet_kind: Some("v4_24".to_string()),
        ip_subnet_hash: Some(sub.to_string()),
        fp_hash: Some(fp.to_string()),
        user_agent: "Mozilla/5.0 Chrome/131.0".to_string(),
        verdict: "clean".to_string(),
        crawler_category: None,
        crawler_verified: false,
        bot_score: 0,
        bot_flags: 0,
        proxied: false,
        auto_blocklist: Some(("v4_24".to_string(), sub.to_string(), fp.to_string())),
    };

    h.state
        .analytics
        .ingest_tx
        .send(make_queued(&healthy_id, "v_healthy", "sub_h", "fp_h"))
        .await
        .unwrap();
    h.state
        .analytics
        .ingest_tx
        .send(make_queued(&soft_del_id, "v_soft", "sub_sd", "fp_sd"))
        .await
        .unwrap();
    h.state
        .analytics
        .ingest_tx
        .send(make_queued(&hard_del_id, "v_hard", "sub_hd", "fp_hd"))
        .await
        .unwrap();

    // Wait for background batch writer flush tick (500ms interval).
    tokio::time::sleep(std::time::Duration::from_millis(850)).await;

    let healthy_has_data: bool =
        sqlx::query_scalar("SELECT has_data FROM analytics_sites WHERE id = $1")
            .bind(&healthy_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert!(healthy_has_data, "healthy site must get has_data = true");

    let healthy_dirty: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM analytics_rollup_dirty WHERE site_id = $1")
            .bind(&healthy_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        healthy_dirty, 1,
        "healthy site dirty bucket must survive mixed batch"
    );

    let healthy_bl: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM analytics_blocklist WHERE site_id = $1")
            .bind(&healthy_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        healthy_bl, 1,
        "healthy site auto-blocklist must survive mixed batch"
    );

    let soft_has_data: bool =
        sqlx::query_scalar("SELECT has_data FROM analytics_sites WHERE id = $1")
            .bind(&soft_del_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert!(
        !soft_has_data,
        "soft-deleted site must NEVER resurrect has_data = true"
    );

    let soft_dirty: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM analytics_rollup_dirty WHERE site_id = $1")
            .bind(&soft_del_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        soft_dirty, 0,
        "soft-deleted site must not write dirty rollups"
    );

    let soft_bl: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM analytics_blocklist WHERE site_id = $1")
            .bind(&soft_del_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        soft_bl, 0,
        "soft-deleted site must not write blocklist rows"
    );

    let deleted_events: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM analytics_events WHERE site_id IN ($1, $2)")
            .bind(&soft_del_id)
            .bind(&hard_del_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        deleted_events, 0,
        "deleted sites must not persist post-deletion events"
    );

    // -----------------------------------------------------------------------
    // Item 12 + Round-2 #1: Layer-3 cluster reclassification deduplicates same-hour events
    // before projecting `clock_timestamp()` (no PG `21000` error when a visitor has >= 2 events
    // in the same hour) AND advances `analytics_rollup_dirty.marked_at` monotonically.
    // -----------------------------------------------------------------------
    let cluster_now = Utc::now();
    let bucket_hour = cluster_now
        .with_minute(0)
        .and_then(|d| d.with_second(0))
        .and_then(|d| d.with_nanosecond(0))
        .unwrap();
    let in_hour_step_ms: i64 = if cluster_now.minute() == 0 && cluster_now.second() < 5 {
        100
    } else {
        -100
    };
    for i in 0..5 {
        for ev_idx in 0..3i64 {
            let ev_ts = cluster_now + chrono::Duration::milliseconds(in_hour_step_ms * ev_idx);
            sqlx::query(
                "INSERT INTO analytics_events (
                    site_id, received_at, kind, visitor_id, session_id, path,
                    ip_subnet_hash, fp_hash, verdict, bot_score
                 ) VALUES ($1, $2, 'pageview', $3, $4, $5, 'cluster_sub', 'cluster_fp', 'suspect', 45)",
            )
            .bind(&healthy_id)
            .bind(ev_ts)
            .bind(format!("cluster_v_{i}"))
            .bind(format!("cluster_s_{i}"))
            .bind(format!("/cluster/{ev_idx}"))
            .execute(&tdb.pool)
            .await
            .unwrap();
        }
    }
    let future_marked_at = Utc::now() + chrono::Duration::seconds(10);
    sqlx::query(
        "INSERT INTO analytics_rollup_dirty (site_id, bucket_hour, marked_at)
         VALUES ($1, $2, $3)
         ON CONFLICT (site_id, bucket_hour) DO UPDATE SET marked_at = $3",
    )
    .bind(&healthy_id)
    .bind(bucket_hour)
    .bind(future_marked_at)
    .execute(&tdb.pool)
    .await
    .unwrap();

    let overridden = jobs::run_layer3_cluster_reclassification(&tdb.pool)
        .await
        .expect("layer3 reclassification must succeed");
    assert!(overridden >= 5);

    let updated_marked_at: chrono::DateTime<Utc> = sqlx::query_scalar(
        "SELECT marked_at FROM analytics_rollup_dirty WHERE site_id = $1 AND bucket_hour = $2",
    )
    .bind(&healthy_id)
    .bind(bucket_hour)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert!(
        updated_marked_at > future_marked_at,
        "layer3 marked_at ({updated_marked_at}) must strictly advance past existing newer timestamp ({future_marked_at})"
    );

    // -----------------------------------------------------------------------
    // Item 14a: Cross-filtered 30d/90d breakdown on small dataset stays exact (`sampled = false`)
    // instead of hardcoded 50% sampling.
    // -----------------------------------------------------------------------
    for period in ["30d", "90d"] {
        let r = http
            .get(format!(
                "{base}/v1/analytics/sites/{healthy_id}/breakdown?period={period}&dimension=page&country=US"
            ))
            .bearer_auth(&owner_tok)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let bd: AnalyticsBreakdownResponse = r.json().await.unwrap();
        assert!(
            !bd.sampled,
            "{period} cross-filtered breakdown on small dataset must NOT be hardcoded 50% sampled"
        );
        assert!(
            bd.rows
                .iter()
                .any(|row| row.key == "/landing" && row.clean_pv == 1),
            "expected exact /landing row in {period} breakdown, got {:?}",
            bd.rows
        );
    }

    // -----------------------------------------------------------------------
    // Item 14b: Single-query `evaluate_funnel` enforces chronological order and zero tail steps.
    // -----------------------------------------------------------------------
    let t_base = Utc::now() - chrono::Duration::minutes(5);
    let funnel_events = [
        // f_v1 completes all 3 steps in chronological order
        ("f_v1", t_base, "pageview", "/f-home", None),
        (
            "f_v1",
            t_base + chrono::Duration::seconds(10),
            "pageview",
            "/f-pricing",
            None,
        ),
        (
            "f_v1",
            t_base + chrono::Duration::seconds(20),
            "event",
            "/f-pricing",
            Some("f_checkout"),
        ),
        // f_v2 reaches step 2 only
        ("f_v2", t_base, "pageview", "/f-home", None),
        (
            "f_v2",
            t_base + chrono::Duration::seconds(10),
            "pageview",
            "/f-pricing",
            None,
        ),
        // f_v3 fires f_checkout BEFORE /f-pricing -> must NOT count for step 3
        ("f_v3", t_base, "pageview", "/f-home", None),
        (
            "f_v3",
            t_base + chrono::Duration::seconds(5),
            "event",
            "/f-home",
            Some("f_checkout"),
        ),
        (
            "f_v3",
            t_base + chrono::Duration::seconds(15),
            "pageview",
            "/f-pricing",
            None,
        ),
    ];
    for (vid, ts, kind, path, ev_name) in funnel_events {
        sqlx::query(
            "INSERT INTO analytics_events (
                site_id, received_at, kind, visitor_id, session_id, path, event_name, verdict, bot_score
             ) VALUES ($1, $2, $3, $4, $5, $6, $7, 'clean', 0)",
        )
        .bind(&healthy_id)
        .bind(ts)
        .bind(kind)
        .bind(vid)
        .bind(format!("{vid}:s"))
        .bind(path)
        .bind(ev_name)
        .execute(&tdb.pool)
        .await
        .unwrap();
    }

    let r_funnel = http
        .post(format!(
            "{base}/v1/analytics/sites/{healthy_id}/funnels/evaluate"
        ))
        .bearer_auth(&owner_tok)
        .json(&json!({
            "period": "today",
            "steps": [
                AnalyticsFunnelStepInput { step_type: "page".into(), value: "/f-home".into() },
                AnalyticsFunnelStepInput { step_type: "page".into(), value: "/f-pricing".into() },
                AnalyticsFunnelStepInput { step_type: "event".into(), value: "f_checkout".into() },
                AnalyticsFunnelStepInput { step_type: "page".into(), value: "/f-never".into() },
            ]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_funnel.status(), StatusCode::OK);
    let funnel_resp: AnalyticsFunnelEvaluateResponse = r_funnel.json().await.unwrap();
    let counts: Vec<i64> = funnel_resp.steps.iter().map(|s| s.visitors).collect();
    assert_eq!(
        counts,
        vec![3, 3, 1, 0],
        "single-query funnel evaluation must preserve strict chronological order and zero tail"
    );

    // -----------------------------------------------------------------------
    // Item 15a: `oca_live_*` read-only API token throttles `last_used_at` updates to >=60s.
    // -----------------------------------------------------------------------
    let r_tok = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/tokens"))
        .bearer_auth(&owner_tok)
        .json(&CreateAnalyticsApiTokenRequest {
            name: "R4 Throttle Token".into(),
            site_id: Some(healthy_id.clone()),
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_tok.status(), StatusCode::OK);
    let tok_created: CreatedAnalyticsApiTokenResponse = r_tok.json().await.unwrap();

    // First request: `last_used_at` is NULL -> should be populated.
    let r1 = http
        .get(format!(
            "{base}/v1/analytics/sites/{healthy_id}/overview?period=today"
        ))
        .bearer_auth(&tok_created.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;

    let ts1: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT last_used_at FROM analytics_api_tokens WHERE id = $1")
            .bind(tok_created.info.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    let ts1 = ts1.expect("first API token use must set last_used_at");

    // Second request immediately after (<60s): `last_used_at` must remain unchanged.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let r2 = http
        .get(format!(
            "{base}/v1/analytics/sites/{healthy_id}/overview?period=today"
        ))
        .bearer_auth(&tok_created.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;

    let ts2: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT last_used_at FROM analytics_api_tokens WHERE id = $1")
            .bind(tok_created.info.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        ts2,
        Some(ts1),
        "repeated API token calls within 60s must NOT rewrite last_used_at"
    );

    // Backdate >60s: next request MUST update `last_used_at`.
    let old_ts = Utc::now() - chrono::Duration::seconds(65);
    sqlx::query("UPDATE analytics_api_tokens SET last_used_at = $2 WHERE id = $1")
        .bind(tok_created.info.id)
        .bind(old_ts)
        .execute(&tdb.pool)
        .await
        .unwrap();

    let r3 = http
        .get(format!(
            "{base}/v1/analytics/sites/{healthy_id}/overview?period=today"
        ))
        .bearer_auth(&tok_created.token)
        .send()
        .await
        .unwrap();
    assert_eq!(r3.status(), StatusCode::OK);
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;

    let ts3: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT last_used_at FROM analytics_api_tokens WHERE id = $1")
            .bind(tok_created.info.id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert!(
        ts3.is_some_and(|t| t > old_ts),
        "API token call after >=60s must refresh last_used_at"
    );

    let _ = h.shutdown_tx.send(true);
    let _ = h.writer_handle.await;
    h.server_handle.abort();
    let _ = h.state;
}

#[tokio::test]
async fn pulse_audit_remediation_end_to_end() {
    let tdb = TestDb::new().await;
    let h = spawn_pulse_server(tdb.pool.clone(), Some("share.oarchat.test")).await;
    let http = reqwest::Client::new();
    let base = &h.base_url;

    let owner = register_user(&http, &tdb.pool, base, "owner-rem@acme.dev", "Owner Rem").await;
    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();
    let general_ch_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM channels WHERE workspace_id = $1 AND name = 'general' LIMIT 1",
    )
    .bind(ws_id)
    .fetch_one(&tdb.pool)
    .await
    .unwrap();

    // Register an Admin and a regular Member in the same workspace.
    let admin = register_user(&http, &tdb.pool, base, "admin-rem@acme.dev", "Admin Rem").await;
    let admin_tok = admin["token"].as_str().unwrap().to_string();
    let admin_uid = Uuid::parse_str(admin["user"]["id"].as_str().unwrap()).unwrap();
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'admin')")
        .bind(ws_id)
        .bind(admin_uid)
        .execute(&tdb.pool)
        .await
        .unwrap();

    let member = register_user(&http, &tdb.pool, base, "member-rem@acme.dev", "Member Rem").await;
    let member_tok = member["token"].as_str().unwrap().to_string();
    let member_uid = Uuid::parse_str(member["user"]["id"].as_str().unwrap()).unwrap();
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
        .bind(ws_id)
        .bind(member_uid)
        .execute(&tdb.pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(general_ch_id)
    .bind(member_uid)
    .execute(&tdb.pool)
    .await
    .unwrap();

    // 1. Domain port stripping & timezone validation + consent-free MPA site creation.
    let r_bad_tz = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&owner_tok)
        .json(&CreateAnalyticsSiteRequest {
            name: "Bad TZ".into(),
            allowed_domains: vec!["docs.acme.test".into()],
            timezone: "Mars/Olympus_Mons".into(),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_bad_tz.status(), StatusCode::BAD_REQUEST);

    let r_bad_wild = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&owner_tok)
        .json(&CreateAnalyticsSiteRequest {
            name: "Bad Wildcard".into(),
            allowed_domains: vec!["*.com".into()],
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    assert_eq!(r_bad_wild.status(), StatusCode::BAD_REQUEST);

    let cf_created: CreateAnalyticsSiteResponse = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&owner_tok)
        .json(&CreateAnalyticsSiteRequest {
            name: "Acme Docs".into(),
            allowed_domains: vec![
                "https://docs.acme.test:8443/".into(),
                "sub.acme.test".into(),
            ],
            timezone: "Asia/Shanghai".into(),
            consent_free: true,
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let site_id = cf_created.site.id.clone();
    assert_eq!(
        cf_created.site.allowed_domains,
        vec!["docs.acme.test".to_string(), "sub.acme.test".to_string()]
    );
    assert_eq!(cf_created.site.timezone, "Asia/Shanghai");

    // 2. Secret redaction: enable public share -> Owner sees URL, Member & API Token get None!
    let pub_resp: oarchat_protocol::AnalyticsPublicShareResponse = http
        .put(format!("{base}/v1/analytics/sites/{site_id}/public-share"))
        .bearer_auth(&owner_tok)
        .json(&json!({ "enabled": true, "rotate": false }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let share_url = pub_resp.share_url.expect("owner must receive share_url");
    let share_path = reqwest::Url::parse(&share_url).unwrap().path().to_string();

    let admin_api_tok: CreatedAnalyticsApiTokenResponse = http
        .post(format!("{base}/v1/workspaces/{ws_id}/analytics/tokens"))
        .bearer_auth(&admin_tok)
        .json(&CreateAnalyticsApiTokenRequest {
            name: "Admin MCP Token".into(),
            site_id: None,
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    let owner_sites: AnalyticsSiteListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(owner_sites.sites[0].public_share_url.is_some());
    assert!(owner_sites.sites[0].proxy_token_preview.is_some());

    let member_sites: AnalyticsSiteListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&member_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        member_sites.sites[0].public_share_url.is_none(),
        "regular member must NEVER receive public_share_url secret token"
    );
    assert!(
        member_sites.sites[0].proxy_token_preview.is_none(),
        "regular member must NEVER receive proxy_token_preview"
    );

    let tok_sites: AnalyticsSiteListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&admin_api_tok.token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(tok_sites.sites[0].public_share_url.is_none());

    // 3. Demoting `admin` to `member` MUST immediately invalidate `admin_api_tok`!
    let r_demote = http
        .patch(format!(
            "{base}/v1/workspaces/{ws_id}/members/{admin_uid}/role"
        ))
        .bearer_auth(&owner_tok)
        .json(&json!({ "role": "member" }))
        .send()
        .await
        .unwrap();
    assert!(r_demote.status().is_success());

    let r_tok_after_demote = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/overview?period=today"
        ))
        .bearer_auth(&admin_api_tok.token)
        .send()
        .await
        .unwrap();
    assert_eq!(
        r_tok_after_demote.status(),
        StatusCode::UNAUTHORIZED,
        "oca_live_* token created by demoted admin MUST be revoked immediately"
    );

    // 4. Consent-free MPA session continuity (<100% bounce), `utm_source` attribution,
    //    multi-domain internal self-referral filtering, `identify` non-conversion, and funnel accuracy.
    let ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15";
    let r_in = http
        .post(format!("{base}/_pulse/{site_id}/in"))
        .header("Origin", "https://docs.acme.test:8443")
        .header("User-Agent", ua)
        .header("X-Oar-Proxy-Token", &cf_created.proxy_secret)
        .header("X-Oar-Client-IP", "10.0.0.1, 198.51.100.44")
        .json(&json!({
            "events": [
                {
                    "kind": "pageview",
                    "sid": "ephemeral_page_1",
                    "path": "/",
                    "ref": "",
                    "utm_s": "newsletter",
                    "utm_m": "email",
                    "utm_c": "spring_launch",
                    "sw": 1440,
                    "sh": 900
                },
                {
                    "kind": "leave",
                    "sid": "ephemeral_page_1",
                    "path": "/",
                    "eng": 18000,
                    "scr": 65
                },
                {
                    "kind": "pageview",
                    "sid": "ephemeral_page_2",
                    "path": "/docs",
                    "ref": "https://sub.acme.test/blog",
                    "sw": 1440,
                    "sh": 900
                },
                {
                    "kind": "event",
                    "sid": "ephemeral_page_2",
                    "path": "/docs",
                    "ev": "identify"
                }
            ]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_in.status(), StatusCode::ACCEPTED);
    tokio::time::sleep(std::time::Duration::from_millis(850)).await;

    let ov: oarchat_protocol::AnalyticsOverviewResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/overview?period=today"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov.clean_pv, 2);
    assert_eq!(
        ov.sessions, 1,
        "consent-free MPA navigation within 30m window must stay in 1 session"
    );
    assert_eq!(ov.bounce_single_page_ratio, 0.0);
    assert_eq!(
        ov.conversions, 0,
        "oarchatPulse.identify() event must NOT inflate conversion count"
    );

    // Session-scoped source filter: filtering by `source=newsletter` must keep BOTH pageviews of the session!
    let ov_src: oarchat_protocol::AnalyticsOverviewResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/overview?period=today&source=newsletter"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        ov_src.clean_pv, 2,
        "session-scoped source filter must retain page 2+ of acquired sessions"
    );

    // City filter must actually filter (`city=NonExistentCity` -> 0 PV).
    let ov_city: oarchat_protocol::AnalyticsOverviewResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/overview?period=today&city=Atlantis"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_city.clean_pv, 0, "city query param must filter results");

    // Funnel repeated step `["/", "/"]` must NOT self-join the single `/` pageview or `/` leave event!
    let f_eval: oarchat_protocol::AnalyticsFunnelEvaluateResponse = http
        .post(format!(
            "{base}/v1/analytics/sites/{site_id}/funnels/evaluate"
        ))
        .bearer_auth(&owner_tok)
        .json(&json!({
            "period": "today",
            "steps": [
                { "step_type": "page", "value": "/" },
                { "step_type": "page", "value": "/" }
            ]
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(f_eval.steps[0].visitors, 1);
    assert_eq!(
        f_eval.steps[1].visitors, 0,
        "repeated page step must require a distinct subsequent pageview (never self-join or match `leave`)"
    );

    // 5. English self-check & share-card localization (zero CJK in English mode).
    let sc_en: oarchat_protocol::AnalyticsSelfCheckResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/self-check?lang=en"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    for st in &sc_en.steps {
        assert!(
            !st.title
                .chars()
                .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))
                && !st
                    .detail
                    .chars()
                    .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
            "English self-check leaked CJK: {} / {}",
            st.title,
            st.detail
        );
    }

    let en_msg: MessageDto = http
        .post(format!("{base}/v1/analytics/sites/{site_id}/share-card"))
        .bearer_auth(&member_tok)
        .json(&ShareAnalyticsCardRequest {
            channel_id: general_ch_id,
            card_kind: "snapshot".into(),
            visitor_id: None,
            note: None,
            period: Some("today".into()),
            lang: Some("en".into()),
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let en_card = &en_msg.body["analytics_card"];
    assert!(
        !en_card["title"]
            .as_str()
            .unwrap()
            .chars()
            .any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
        "English share-card leaked CJK: {}",
        en_card["title"]
    );

    // 6. Workspace suspension blocks public ingest `/in` and public share `/p/{site_id}/{token}`.
    sqlx::query("UPDATE workspaces SET suspended_at = now() WHERE id = $1")
        .bind(ws_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    h.state.analytics.invalidate_workspace_sites(ws_id);

    let r_susp_share = http
        .get(format!("{base}{share_path}"))
        .header("Host", "share.oarchat.test")
        .send()
        .await
        .unwrap();
    assert_eq!(r_susp_share.status(), StatusCode::NOT_FOUND);

    let r_susp_in = http
        .post(format!("{base}/_pulse/{site_id}/in"))
        .header("Origin", "https://docs.acme.test")
        .header("User-Agent", ua)
        .json(&json!({ "events": [{ "kind": "pageview", "p": "/" }] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_susp_in.status(), StatusCode::NOT_FOUND);

    // Unsuspend workspace -> delete_site must purge `analytics_events` & `analytics_events_quarantine`.
    sqlx::query("UPDATE workspaces SET suspended_at = NULL WHERE id = $1")
        .bind(ws_id)
        .execute(&tdb.pool)
        .await
        .unwrap();
    h.state.analytics.invalidate_site_cache(&site_id);

    let r_del = http
        .delete(format!("{base}/v1/analytics/sites/{site_id}"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap();
    assert_eq!(r_del.status(), StatusCode::OK);

    let remaining_raw: i64 =
        sqlx::query_scalar("SELECT COUNT(*)::bigint FROM analytics_events WHERE site_id = $1")
            .bind(&site_id)
            .fetch_one(&tdb.pool)
            .await
            .unwrap();
    assert_eq!(
        remaining_raw, 0,
        "delete_site must completely erase analytics_events rows for the deleted site"
    );

    let _ = h.shutdown_tx.send(true);
    let _ = h.writer_handle.await;
    h.server_handle.abort();
    let _ = h.state;
}

#[tokio::test]
async fn pulse_round2_entry_acq_isolation_rollup_fast_path_bot_realtime_and_tails() {
    let tdb = TestDb::new().await;
    let h = spawn_pulse_server(tdb.pool.clone(), None).await;
    let http = reqwest::Client::new();
    let base = &h.base_url;

    let owner = register_user(&http, &tdb.pool, base, "owner-r2@acme.dev", "Owner R2").await;
    let owner_tok = owner["token"].as_str().unwrap().to_string();
    let ws_id = Uuid::parse_str(owner["workspaces"][0]["id"].as_str().unwrap()).unwrap();

    let member = register_user(&http, &tdb.pool, base, "member-r2@acme.dev", "Member R2").await;
    let member_tok = member["token"].as_str().unwrap().to_string();
    let member_uid = Uuid::parse_str(member["user"]["id"].as_str().unwrap()).unwrap();
    sqlx::query("INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')")
        .bind(ws_id)
        .bind(member_uid)
        .execute(&tdb.pool)
        .await
        .unwrap();

    // 1. Create English consent-free site (`?lang=en` -> initializes `ai_lang = 'en'`)
    let created: CreateAnalyticsSiteResponse = http
        .post(format!(
            "{base}/v1/workspaces/{ws_id}/analytics/sites?lang=en"
        ))
        .bearer_auth(&owner_tok)
        .json(&CreateAnalyticsSiteRequest {
            name: "Round2 Site".into(),
            allowed_domains: vec!["r2.acme.test".into()],
            timezone: "Asia/Shanghai".into(),
            consent_free: true,
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let site_id = created.site.id.clone();
    let proxy_secret = created.proxy_secret.clone();
    let proxy_prefix: String = proxy_secret.chars().take(10).collect();

    // 2. Consent-free bot & crawler requests MUST NOT inflate `online_now`!
    let human_ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15";
    let r_bot = http
        .post(format!("{base}/_pulse/{site_id}/in"))
        .header("Origin", "https://r2.acme.test")
        .header("User-Agent", human_ua)
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "54.80.10.22")
        .json(&json!({
            "events": [{
                "kind": "pageview",
                "path": "/bot-scan",
                "x": { "x1": 1, "x2": 1, "x3": 1, "x7": 1 }
            }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_bot.status(), StatusCode::ACCEPTED);

    let r_crawler = http
        .post(format!("{base}/_pulse/{site_id}/in"))
        .header("Origin", "https://r2.acme.test")
        .header(
            "User-Agent",
            "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
        )
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "66.249.66.1")
        .json(&json!({ "events": [{ "kind": "pageview", "path": "/robots" }] }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_crawler.status(), StatusCode::ACCEPTED);
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;

    let ov_after_bots: AnalyticsOverviewResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/overview?period=today"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        ov_after_bots.online_now, 0,
        "consent_free bots & crawlers must NEVER increment online_now"
    );

    // 3. Entry-pageview-only `acq_sessions`:
    //    - Session 1 (IP 198.51.100.10) enters `/` via `google.com` (`utm_c=spring_promo`), sends
    //      `leave` (`Direct`), then views `/pricing` (self-ref `r2.acme.test` -> `Direct`, no UTM).
    //    - Session 2 (IP 198.51.100.11) enters `/about` directly (`Direct`, no UTM).
    let r_google = http
        .post(format!("{base}/_pulse/{site_id}/in"))
        .header("Origin", "https://r2.acme.test")
        .header("User-Agent", human_ua)
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "198.51.100.10")
        .json(&json!({
            "events": [
                {
                    "kind": "pageview",
                    "path": "/",
                    "ref": "https://www.google.com/",
                    "utm_c": "spring_promo"
                },
                {
                    "kind": "leave",
                    "path": "/",
                    "eng": 20000,
                    "scr": 80
                },
                {
                    "kind": "pageview",
                    "path": "/pricing",
                    "ref": "https://r2.acme.test/"
                }
            ]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_google.status(), StatusCode::ACCEPTED);

    let r_direct = http
        .post(format!("{base}/_pulse/{site_id}/in"))
        .header("Origin", "https://r2.acme.test")
        .header("User-Agent", human_ua)
        .header("X-Oar-Proxy-Token", &proxy_secret)
        .header("X-Oar-Client-IP", "198.51.100.11")
        .json(&json!({
            "events": [{
                "kind": "pageview",
                "path": "/about",
                "ref": ""
            }]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_direct.status(), StatusCode::ACCEPTED);
    tokio::time::sleep(std::time::Duration::from_millis(850)).await;

    let ov_google: AnalyticsOverviewResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/overview?period=today&source=google.com"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_google.clean_pv, 2);
    assert_eq!(ov_google.sessions, 1);

    let ov_direct: AnalyticsOverviewResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/overview?period=today&source=Direct"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        ov_direct.clean_pv, 1,
        "`source=Direct` must ONLY include sessions whose entry pageview was Direct (never contaminated by google.com session's `leave` or page 2)"
    );
    assert_eq!(ov_direct.sessions, 1);

    let ov_no_utm: AnalyticsOverviewResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/overview?period=today&utm_campaign=(none)"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        ov_no_utm.clean_pv, 1,
        "`utm_campaign=(none)` must NOT pull in `spring_promo` session via its page 2 / leave rows"
    );

    let bd_direct_pages: oarchat_protocol::AnalyticsBreakdownResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/breakdown?dimension=page&period=today&source=Direct"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let clean_direct_pages: Vec<&str> = bd_direct_pages
        .rows
        .iter()
        .filter(|r| r.clean_pv > 0)
        .map(|r| r.key.as_str())
        .collect();
    assert_eq!(clean_direct_pages, vec!["/about"]);
    assert!(
        !bd_direct_pages
            .rows
            .iter()
            .any(|r| r.key == "/" || r.key == "/pricing"),
        "google.com-acquired session pages must NEVER appear under source=Direct"
    );

    // 4. Consistent timezone-aware `pv_today` across `GET /sites` and `PATCH /sites/{id}`
    //    + AI API key save & explicit clear + English AI report without CJK!
    let list_before: AnalyticsSiteListResponse = http
        .get(format!("{base}/v1/workspaces/{ws_id}/analytics/sites"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pv_today_before = list_before.sites[0].pv_today;
    assert_eq!(pv_today_before, 5); // 2 clean (google) + 1 clean (direct) + 1 bot + 1 crawler

    let patched_site: oarchat_protocol::AnalyticsSiteDto = http
        .patch(format!("{base}/v1/analytics/sites/{site_id}"))
        .bearer_auth(&owner_tok)
        .json(&UpdateAnalyticsSiteRequest {
            raw_retain_days: Some(7),
            ai_api_key: Some("sk-round2-temp-key".into()),
            ..Default::default()
        })
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        patched_site.pv_today, pv_today_before,
        "pv_today must be identical between list_workspace_sites and PATCH response"
    );

    let st_with_key: oarchat_protocol::AnalyticsSiteSettingsDto = http
        .get(format!("{base}/v1/analytics/sites/{site_id}/settings"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(st_with_key.ai_has_api_key);
    assert_eq!(st_with_key.ai_lang, "en");

    // Clear saved AI key via `ai_api_key: Some("")` -> falls back to English offline diagnostics
    let _ = http
        .patch(format!("{base}/v1/analytics/sites/{site_id}"))
        .bearer_auth(&owner_tok)
        .json(&UpdateAnalyticsSiteRequest {
            ai_api_key: Some(String::new()),
            ..Default::default()
        })
        .send()
        .await
        .unwrap();
    let st_cleared: oarchat_protocol::AnalyticsSiteSettingsDto = http
        .get(format!("{base}/v1/analytics/sites/{site_id}/settings"))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !st_cleared.ai_has_api_key,
        "sending empty string `ai_api_key` must clear saved encrypted key"
    );

    let ai_rep: oarchat_protocol::AnalyticsAiReportDto = http
        .post(format!("{base}/v1/analytics/sites/{site_id}/ai-reports"))
        .bearer_auth(&owner_tok)
        .json(&json!({ "period": "today" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(!ai_rep.bullets.is_empty());
    for b in &ai_rep.bullets {
        assert!(
            !b.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
            "English site AI report leaked CJK: {b}"
        );
    }

    // 5. Self-check secret redaction: Owner sees `proxy_prefix`, Member does NOT!
    let sc_owner: oarchat_protocol::AnalyticsSelfCheckResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/self-check?lang=en"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(sc_owner.steps[1].detail.contains(&proxy_prefix));

    let sc_member: oarchat_protocol::AnalyticsSelfCheckResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/self-check?lang=en"
        ))
        .bearer_auth(&member_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        !sc_member.steps[1].detail.contains(&proxy_prefix),
        "regular member must NOT see proxy_secret_prefix in self-check"
    );

    // 6. `30d` Rollup Fast Path (`use_rollup_fast_path` + `analytics_rollup_dim_daily` + `prev` fallback):
    //    `raw_retain_days` is 7, so `period=30d` exercises `use_rollup_fast_path`, `use_dim_rollup`,
    //    and `prev_outside_raw_retention`!
    //    - Seed 2 rolled-up hours 3 days ago on the SAME local day for `vis_multi_hour` (2 sessions
    //      or 1 cross-hour session) -> daily `series` UV must be 1 (NOT `SUM(h.uv) = 2`) and
    //      `sessions` must be 1 (NOT `SUM(h.sessions) = 2`)!
    //    - Seed `vis_upgraded_bot` with an older `'clean'` session 2 days ago AND a `'bot'` pageview
    //      in the current live `tail_evs` hour -> `uv_collapsed` must classify `vis_upgraded_bot`
    //      ONLY under `bot_uv` (not `uv`)!
    //    - Seed `analytics_rollup_daily` + `analytics_sessions` 45 days ago (with ZERO raw rows) ->
    //      `ov_30d.prev` must be populated!
    jobs::run_incremental_rollup(&tdb.pool).await.unwrap();
    let now = chrono::Utc::now();
    let three_days_ago_noon = (now - chrono::Duration::days(3))
        .date_naive()
        .and_hms_opt(4, 0, 0)
        .map(|n| chrono::DateTime::<chrono::Utc>::from_naive_utc_and_offset(n, chrono::Utc))
        .unwrap();
    let h1 = three_days_ago_noon;
    let h2 = three_days_ago_noon + chrono::Duration::hours(1);
    for bh in [h1, h2] {
        sqlx::query(
            "INSERT INTO analytics_rollup_hourly (
                site_id, bucket_hour, pv, clean_pv, uv, sessions, single_page_sessions,
                unengaged_sessions, engaged_sessions, engaged_ms_sum
             ) VALUES ($1, $2, 2, 2, 1, 1, 0, 0, 1, 25000)
             ON CONFLICT (site_id, bucket_hour) DO UPDATE SET pv = 2, clean_pv = 2, uv = 1, sessions = 1",
        )
        .bind(&site_id)
        .bind(bh)
        .execute(&tdb.pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO analytics_rollup_daily (site_id, bucket_date, pv, clean_pv, uv, sessions)
         VALUES ($1, $2, 4, 4, 1, 1)
         ON CONFLICT (site_id, bucket_date) DO UPDATE SET pv = 4, clean_pv = 4, uv = 1, sessions = 1",
    )
    .bind(&site_id)
    .bind(h1.date_naive())
    .execute(&tdb.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO analytics_sessions (
            site_id, session_id, visitor_id, started_at, ended_at,
            entry_path, exit_path, pageviews, engaged_ms, has_leave, verdict, bot_score
         ) VALUES
            ($1, 'sess_cross_hour', 'vis_multi_hour', $2, $3, '/rollup-only', '/pricing', 4, 25000, true, 'clean', 0),
            ($1, 'sess_old_clean', 'vis_upgraded_bot', $4, $4, '/', '/', 1, 5000, false, 'clean', 10)",
    )
    .bind(&site_id)
    .bind(h1 + chrono::Duration::minutes(50))
    .bind(h2 + chrono::Duration::minutes(10))
    .bind(now - chrono::Duration::days(2))
    .execute(&tdb.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO analytics_rollup_dim_daily (site_id, bucket_date, dimension, dim_key, pv, clean_pv, uv, sessions, bounces)
         VALUES ($1, $2, 'page', '/rollup-only', 4, 4, 1, 1, 0)
         ON CONFLICT (site_id, bucket_date, dimension, dim_key) DO UPDATE SET pv = 4, clean_pv = 4",
    )
    .bind(&site_id)
    .bind(h1.date_naive())
    .execute(&tdb.pool)
    .await
    .unwrap();

    // `vis_upgraded_bot` triggers honeypot (`bot`) in the current live `tail_evs` hour,
    // AND `sess_prev_hour_leave` had its `pageview` rolled up 70m ago (`analytics_sessions` +
    // `analytics_events`) and ONLY sends a `leave` event in the current live `tail_evs` hour:
    let prev_hour_pv_ts = now - chrono::Duration::minutes(70);
    sqlx::query(
        "INSERT INTO analytics_sessions (
            site_id, session_id, visitor_id, started_at, ended_at,
            entry_path, exit_path, pageviews, engaged_ms, has_leave, verdict, bot_score
         ) VALUES ($1, 'sess_prev_hour_leave', 'vis_prev_hour_leave', $2, $2, '/docs', '/docs', 1, 0, false, 'clean', 0)",
    )
    .bind(&site_id)
    .bind(prev_hour_pv_ts)
    .execute(&tdb.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO analytics_events (
            site_id, received_at, kind, visitor_id, session_id, path, engaged_ms, verdict, bot_score
         ) VALUES
            ($1, $2, 'pageview', 'vis_prev_hour_leave', 'sess_prev_hour_leave', '/docs', 0, 'clean', 0),
            ($1, now(), 'leave', 'vis_prev_hour_leave', 'sess_prev_hour_leave', '/docs', 22000, 'clean', 0),
            ($1, now(), 'pageview', 'vis_upgraded_bot', 'sess_now_bot', '/trap', 0, 'bot', 95)",
    )
    .bind(&site_id)
    .bind(prev_hour_pv_ts)
    .execute(&tdb.pool)
    .await
    .unwrap();

    // Seed `prev` window (45 days ago) in `analytics_rollup_daily` + `analytics_sessions` ONLY:
    let prev_ts = now - chrono::Duration::days(45);
    sqlx::query(
        "INSERT INTO analytics_rollup_daily (
            site_id, bucket_date, pv, clean_pv, uv, sessions, unengaged_sessions, engaged_sessions, engaged_ms_sum
         ) VALUES ($1, $2, 12, 10, 4, 5, 1, 4, 80000)",
    )
    .bind(&site_id)
    .bind(prev_ts.date_naive())
    .execute(&tdb.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO analytics_sessions (
            site_id, session_id, visitor_id, started_at, ended_at,
            entry_path, exit_path, pageviews, engaged_ms, has_leave, verdict, bot_score
         ) VALUES ($1, 'sess_prev_45d', 'vis_prev_45d', $2, $2, '/', '/', 2, 20000, true, 'clean', 0)",
    )
    .bind(&site_id)
    .bind(prev_ts)
    .execute(&tdb.pool)
    .await
    .unwrap();

    let ov_30d: AnalyticsOverviewResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/overview?period=30d"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let prev_dto = ov_30d
        .prev
        .as_ref()
        .expect("per-site raw_retain_days=7 must trigger rollup prev fallback on 30d");
    assert_eq!(prev_dto.pv, 12);
    assert_eq!(prev_dto.uv, 1);

    // `vis_upgraded_bot` must be collapsed to `bot_uv` ONLY!
    // Clean visitors in 30d: 2 live humans today + 1 `vis_multi_hour` 3d ago + 1 `vis_prev_hour_leave` = 4
    // (`vis_upgraded_bot` excluded from `uv`), while clean sessions = 5 (including 2d-ago `sess_old_clean`
    // and cross-hour `leave`-only `sess_prev_hour_leave`), matching `series` total sessions (5)!
    assert_eq!(
        ov_30d.uv, 4,
        "upgraded bot visitor must NOT stay in clean uv, while cross-hour leave-only visitor is retained"
    );
    assert_eq!(ov_30d.sessions, 5);
    let series_sessions_sum: i64 = ov_30d.series.iter().map(|p| p.sessions).sum();
    assert_eq!(
        series_sessions_sum, ov_30d.sessions,
        "daily rollup series must retain cross-hour sessions that only emit `leave` in the current hour"
    );
    assert!(ov_30d.bot_uv >= 2);

    // Daily trend series:
    // - 3 days ago point must have `uv == 1` and `sessions == 1` (not double-counted `2` across h1+h2!)
    // - Today's `partial` point must include live current-hour `tail_evs` (`pv >= 6`)!
    let three_days_point = ov_30d
        .series
        .iter()
        .find(|p| p.clean_pv == 4)
        .expect("3d-ago rollup series bucket");
    assert_eq!(
        three_days_point.uv, 1,
        "daily rollup series must NOT sum hourly UV for multi-hour visitors"
    );
    assert_eq!(
        three_days_point.sessions, 1,
        "daily rollup series must NOT sum hourly sessions for cross-hour sessions"
    );
    let today_point = ov_30d.series.last().expect("today partial series point");
    assert!(
        today_point.clean_pv >= 3 && today_point.pv >= 6,
        "today series point must include live current-hour tail_evs (got pv={}, clean_pv={})",
        today_point.pv,
        today_point.clean_pv
    );

    // `compute_breakdown` on 30d reads `/rollup-only` from `analytics_rollup_dim_daily` + today's live pages!
    let bd_30d: oarchat_protocol::AnalyticsBreakdownResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/breakdown?dimension=page&period=30d"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        bd_30d
            .rows
            .iter()
            .any(|r| r.key == "/rollup-only" && r.clean_pv == 4),
        "30d breakdown must read analytics_rollup_dim_daily"
    );
    assert!(
        bd_30d
            .rows
            .iter()
            .any(|r| r.key == "/about" && r.clean_pv == 1),
        "30d breakdown must merge live today events with analytics_rollup_dim_daily"
    );

    // 7. Visitor detail uncapped `events` count (>100) + `?period` support, and orphan partition sweep!
    for i in 0..105 {
        sqlx::query(
            "INSERT INTO analytics_events (
                site_id, received_at, kind, visitor_id, session_id, path, verdict, bot_score
             ) VALUES ($1, now(), 'pageview', 'vis_heavy_105', $2, '/item', 'clean', 5)",
        )
        .bind(&site_id)
        .bind(format!("sess_h_{}", i % 6))
        .execute(&tdb.pool)
        .await
        .unwrap();
    }
    let vis_detail: oarchat_protocol::AnalyticsVisitorDetailResponse = http
        .get(format!(
            "{base}/v1/analytics/sites/{site_id}/visitors/vis_heavy_105?period=today"
        ))
        .bearer_auth(&owner_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        vis_detail.visitor.events, 105,
        "visitor summary events count must not truncate at timeline LIMIT 100"
    );
    assert_eq!(vis_detail.visitor.sessions, 6);
    assert_eq!(vis_detail.timeline.len(), 100);

    // Simulate hard-deleted workspace (`ON DELETE CASCADE` removed `analytics_sites` row, leaving orphan partition rows)
    sqlx::query(
        "INSERT INTO analytics_events (
            site_id, received_at, kind, visitor_id, session_id, path, verdict, bot_score
         ) VALUES ('orphan-cascaded-site', now(), 'pageview', 'v_orph', 's_orph', '/', 'clean', 0)",
    )
    .execute(&tdb.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO analytics_events_quarantine (site_id, received_at, payload)
         VALUES ('orphan-cascaded-site', now(), '{}'::jsonb)",
    )
    .execute(&tdb.pool)
    .await
    .unwrap();

    jobs::run_retention_sweep(&tdb.pool, 90).await.unwrap();
    let orphan_ev_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM analytics_events WHERE site_id = 'orphan-cascaded-site'",
    )
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    let orphan_q_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM analytics_events_quarantine WHERE site_id = 'orphan-cascaded-site'",
    )
    .fetch_one(&tdb.pool)
    .await
    .unwrap();
    assert_eq!(
        orphan_ev_cnt + orphan_q_cnt,
        0,
        "run_retention_sweep NOT EXISTS must purge orphan partition & quarantine rows of hard-deleted workspaces"
    );

    let _ = h.shutdown_tx.send(true);
    let _ = h.writer_handle.await;
    h.server_handle.abort();
    let _ = h.state;
}
