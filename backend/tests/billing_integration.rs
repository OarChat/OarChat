//! End-to-end integration tests for Phase 1 Commercialization & Waffo Pancake billing:
//! - Admin Console Domain 11 (`billing`) encrypted secret storage & hot reload
//! - Mock Waffo Pancake server testing signed API requests (`X-Merchant-Id`, `X-Timestamp`, `X-Signature`),
//!   authenticated checkout URL (`?test=true#token=...`), Plan Change mode, Founding Lock coupon,
//!   Customer Portal SSO (`Cache-Control: no-store`, `Referrer-Policy: no-referrer`), and Admin Probe
//! - Signed Waffo webhooks (`X-Waffo-Signature: t=<ms>,v1=<sig>`): signature rejection, env/store isolation,
//!   idempotency, activation, +100GB storage add-on stacking, scheduled vs immediate plan changes,
//!   canceling grace period, and cancellation downgrade back to Free.

use arc_swap::ArcSwap;
use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State as AxumState;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::Utc;
use oarchat_server::config::MailTransport;
use oarchat_server::dynamic_config::{BootstrapSeed, ConfigCrypto, seed_and_load_runtime};
use oarchat_server::oauth::OAuthConfig;
use oarchat_server::state::AppState;
use oarchat_server::storage::LocalStorage;
use oarchat_server::test_db::TestDb;
use oarchat_server::{api, billing, email_tokens, ops_web};
use ring::rand::SystemRandom;
use ring::signature::{
    RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_SHA256, RsaKeyPair, UnparsedPublicKey,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, watch};
use uuid::Uuid;

const TEST_JWT_SECRET: &str = "billing-integration-jwt-secret-must-be-32-chars-min-9988";
const TEST_MASTER_KEY: [u8; 32] = [0x6b; 32];
const TEST_MERCHANT_ID: &str = "MER_TestMerchant001";
const TEST_STORE_ID: &str = "STO_TestStore001";

async fn register_verified_user(
    http: &reqwest::Client,
    pool: &sqlx::PgPool,
    public_base: &str,
    email: &str,
    password: &str,
    display_name: &str,
) -> Value {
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
    email_tokens::request_register_code(pool, &mailer, email)
        .await
        .expect("issue registration OTP for billing_integration test");
    let verification_code = mailer
        .0
        .lock()
        .unwrap()
        .clone()
        .expect("6-digit registration OTP captured");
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
    assert_eq!(
        resp.status(),
        StatusCode::CREATED,
        "register failed for {email}"
    );
    resp.json().await.unwrap()
}

fn generate_ephemeral_rsa_keypair() -> (String, String, Arc<RsaKeyPair>, Vec<u8>) {
    let tmp = tempfile::tempdir().unwrap();
    let priv_path = tmp.path().join("priv.pem");
    let pub_path = tmp.path().join("pub.pem");
    assert!(
        std::process::Command::new("openssl")
            .args([
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:2048",
                "-out",
                priv_path.to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        std::process::Command::new("openssl")
            .args([
                "pkey",
                "-in",
                priv_path.to_str().unwrap(),
                "-pubout",
                "-out",
                pub_path.to_str().unwrap(),
            ])
            .status()
            .unwrap()
            .success()
    );
    let priv_pem = std::fs::read_to_string(&priv_path).unwrap();
    let pub_pem = std::fs::read_to_string(&pub_path).unwrap();
    let kp = billing::parse_rsa_private_key(&priv_pem).unwrap();
    let pkcs1 = billing::parse_rsa_public_key_pkcs1(&pub_pem).unwrap();
    (priv_pem, pub_pem, kp, pkcs1)
}

#[derive(Clone)]
struct MockWaffoState {
    merchant_pub_pkcs1: Vec<u8>,
    recorded: Arc<Mutex<Vec<(String, Value)>>>,
    fail_session_token: Arc<AtomicBool>,
}

fn verify_incoming_waffo_api_sig(
    headers: &HeaderMap,
    path: &str,
    raw_body: &[u8],
    pub_pkcs1: &[u8],
) -> bool {
    let Some(mid) = headers.get("x-merchant-id").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    if mid != TEST_MERCHANT_ID {
        return false;
    }
    let Some(ts) = headers.get("x-timestamp").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(sig_b64) = headers.get("x-signature").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Ok(sig) = BASE64.decode(sig_b64.as_bytes()) else {
        return false;
    };
    let body_hash = BASE64.encode(Sha256::digest(raw_body));
    let canonical = format!("POST\n{path}\n{ts}\n{body_hash}");
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, pub_pkcs1)
        .verify(canonical.as_bytes(), &sig)
        .is_ok()
}

async fn spawn_mock_waffo(
    merchant_pub_pkcs1: Vec<u8>,
) -> (String, Arc<Mutex<Vec<(String, Value)>>>, Arc<AtomicBool>) {
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let fail_session_token = Arc::new(AtomicBool::new(false));
    let state = MockWaffoState {
        merchant_pub_pkcs1,
        recorded: recorded.clone(),
        fail_session_token: fail_session_token.clone(),
    };
    let router = Router::new()
        .route(
            "/v1/graphql",
            post(
                |AxumState(st): AxumState<MockWaffoState>, headers: HeaderMap, body: Bytes| async move {
                    if !verify_incoming_waffo_api_sig(&headers, "/v1/graphql", &body, &st.merchant_pub_pkcs1) {
                        return (StatusCode::UNAUTHORIZED, Json(json!({ "errors": [{ "message": "Invalid signature" }] })));
                    }
                    let val: Value = serde_json::from_slice(&body).unwrap_or_default();
                    st.recorded.lock().unwrap().push(("/v1/graphql".to_string(), val));
                    (
                        StatusCode::OK,
                        Json(json!({
                            "data": {
                                "store": {
                                    "id": TEST_STORE_ID,
                                    "name": "OarChat Test Store",
                                    "status": "active",
                                    "slug": "oarchat-test",
                                    "subscriptionProducts": [{ "id": "PROD_TEAM_M" }, { "id": "PROD_BIZ_M" }]
                                }
                            }
                        })),
                    )
                },
            ),
        )
        .route(
            "/v1/actions/checkout/create-session",
            post(
                |AxumState(st): AxumState<MockWaffoState>, headers: HeaderMap, body: Bytes| async move {
                    if !verify_incoming_waffo_api_sig(
                        &headers,
                        "/v1/actions/checkout/create-session",
                        &body,
                        &st.merchant_pub_pkcs1,
                    ) {
                        return (StatusCode::UNAUTHORIZED, Json(json!({ "errors": [{ "message": "Invalid signature" }] })));
                    }
                    let val: Value = serde_json::from_slice(&body).unwrap_or_default();
                    let is_change = val.get("originOrderId").is_some();
                    st.recorded
                        .lock()
                        .unwrap()
                        .push(("/v1/actions/checkout/create-session".to_string(), val));
                    let sid = format!("cs_{}", Uuid::new_v4());
                    let seg = if is_change { "change" } else { "checkout" };
                    (
                        StatusCode::OK,
                        Json(json!({
                            "data": {
                                "sessionId": sid,
                                "checkoutUrl": format!("https://pancake.waffo.ai/store/oarchat-test/{seg}/{sid}"),
                                "expiresAt": (Utc::now() + chrono::Duration::hours(24)).to_rfc3339(),
                            }
                        })),
                    )
                },
            ),
        )
        .route(
            "/v1/actions/auth/issue-session-token",
            post(
                |AxumState(st): AxumState<MockWaffoState>, headers: HeaderMap, body: Bytes| async move {
                    if !verify_incoming_waffo_api_sig(
                        &headers,
                        "/v1/actions/auth/issue-session-token",
                        &body,
                        &st.merchant_pub_pkcs1,
                    ) {
                        return (StatusCode::UNAUTHORIZED, Json(json!({ "errors": [{ "message": "Invalid signature" }] })));
                    }
                    let val: Value = serde_json::from_slice(&body).unwrap_or_default();
                    let is_portal = val.get("purpose").and_then(Value::as_str) == Some("portal");
                    st.recorded
                        .lock()
                        .unwrap()
                        .push(("/v1/actions/auth/issue-session-token".to_string(), val));
                    if st.fail_session_token.load(Ordering::SeqCst) {
                        return (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            Json(json!({ "error": { "message": "temporary token outage" } })),
                        );
                    }
                    let expires_at = (Utc::now() + chrono::Duration::minutes(15)).to_rfc3339();
                    if is_portal {
                        (
                            StatusCode::OK,
                            Json(json!({
                                "data": {
                                    "token": "portal_tok_test_123",
                                    "expiresAt": expires_at,
                                    "portalUrl": format!("https://pancake.waffo.ai/consumer/portal/store/{TEST_STORE_ID}"),
                                }
                            })),
                        )
                    } else {
                        (
                            StatusCode::OK,
                            Json(json!({
                                "data": {
                                    "token": "buyer_tok_test_456",
                                    "expiresAt": expires_at,
                                }
                            })),
                        )
                    }
                },
            ),
        )
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    (format!("http://{addr}"), recorded, fail_session_token)
}

fn sign_webhook_header(kp: &RsaKeyPair, raw_body: &[u8], ts_ms: i64) -> String {
    let mut input = Vec::with_capacity(32 + raw_body.len());
    input.extend_from_slice(ts_ms.to_string().as_bytes());
    input.push(b'.');
    input.extend_from_slice(raw_body);
    let mut sig = vec![0u8; kp.public().modulus_len()];
    kp.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), &input, &mut sig)
        .unwrap();
    format!("t={ts_ms},v1={}", BASE64.encode(&sig))
}

#[tokio::test]
async fn waffo_billing_full_test_mode_lifecycle() {
    let db = TestDb::new().await;
    let files_dir = tempfile::tempdir().unwrap();
    let storage = Arc::new(LocalStorage::new(files_dir.path().to_path_buf()));
    let (hub, _) = broadcast::channel(256);
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);

    let public_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let public_base = format!("http://{}", public_listener.local_addr().unwrap());
    let admin_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let admin_base = format!("http://{}", admin_listener.local_addr().unwrap());

    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let seed = BootstrapSeed {
        app_env: "development".to_string(),
        fallback_jwt_secret: TEST_JWT_SECRET.to_string(),
        app_base_url: public_base.clone(),
        public_api_base_url: public_base.clone(),
        mail_transport: MailTransport::Log,
        mail_from: "OarChat <noreply@oarchat.local>".to_string(),
        oauth: OAuthConfig::default(),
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
        hub,
        storage,
        public_base.clone(),
        false,
        OAuthConfig::default(),
        shutdown_rx,
    )
    .with_files_dir(files_dir.path().to_path_buf())
    .with_public_api_base_url(public_base.clone())
    .with_runtime(runtime, crypto, "development".to_string());

    let pub_app = api::router(state.clone());
    let adm_app = ops_web::router(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(
            public_listener,
            pub_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    tokio::spawn(async move {
        let _ = axum::serve(
            admin_listener,
            adm_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    // Ephemeral RSA keys: merchant keypair (outgoing API) + platform keypair (incoming webhook)
    let (merchant_priv_pem, _merchant_pub_pem, _merchant_kp, merchant_pub_pkcs1) =
        generate_ephemeral_rsa_keypair();
    let (_wh_priv_pem, wh_pub_pem, wh_kp, _wh_pub_pkcs1) = generate_ephemeral_rsa_keypair();
    let (mock_waffo_url, mock_calls, _fail_tok) = spawn_mock_waffo(merchant_pub_pkcs1).await;

    // 1. Bootstrap Official Admin Operator & sign in to Admin Console
    ops_web::upsert_admin_operator(
        &db.pool,
        "ops@oarchat.local",
        "Ops Owner",
        "SuperSecret123!",
        "owner",
    )
    .await
    .unwrap();
    let ops_http = reqwest::Client::new();
    let login_res = ops_http
        .post(format!("{admin_base}/ops/v1/auth/login"))
        .json(&json!({ "email": "ops@oarchat.local", "password": "SuperSecret123!" }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_res.status(), StatusCode::OK);
    let session_cookie = login_res
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|v| v.to_str().ok()?.split(';').next().map(str::to_owned))
        .expect("admin login Set-Cookie");
    let csrf = login_res.json::<Value>().await.unwrap()["csrf_token"]
        .as_str()
        .unwrap()
        .to_string();

    // 2. Configure Domain 11 (`billing`) via Official Web Admin Console with AES-256-GCM encrypted private key!
    let billing_cfg_pub = json!({
        "enabled": true,
        "provider": "waffo",
        "environment": "test",
        "api_base_url": mock_waffo_url,
        "merchant_id": TEST_MERCHANT_ID,
        "store_id": TEST_STORE_ID,
        "currency": "USD",
        "team_monthly_product_id": "PROD_TEAM_M",
        "team_yearly_product_id": "PROD_TEAM_Y",
        "business_monthly_product_id": "PROD_BIZ_M",
        "business_yearly_product_id": "PROD_BIZ_Y",
        "storage_pack_100gb_product_id": "PROD_STORAGE_100",
        "founding_coupon_id": "CPN_FOUNDING100",
        "founding_lock_cap": 100,
        "extra_storage_pack_gb": 100,
        "webhook_public_key": wh_pub_pem,
        "local_webhook_public_key": "",
        "checkout_success_url": "https://app.oarchat.com/#/settings/billing?checkout=success",
    });

    // Probe Waffo connectivity BEFORE saving (candidate config + candidate secret)!
    let probe_res = ops_http
        .post(format!("{admin_base}/ops/v1/config/billing/probe"))
        .header("Cookie", &session_cookie)
        .header("X-CSRF-Token", &csrf)
        .json(&json!({
            "config_public": billing_cfg_pub,
            "secrets": { "waffo_private_key": merchant_priv_pem },
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(probe_res.status(), StatusCode::OK);
    let probe_json: Value = probe_res.json().await.unwrap();
    assert_eq!(probe_json["store_id"], TEST_STORE_ID);
    assert_eq!(probe_json["environment"], "test");

    // Save Domain 11 (`billing`) and verify plaintext private key is NEVER returned in GET /ops/v1/config.
    let save_res = ops_http
        .put(format!("{admin_base}/ops/v1/config/billing"))
        .header("Cookie", &session_cookie)
        .header("X-CSRF-Token", &csrf)
        .json(&json!({
            "expected_version": 1,
            "config_public": billing_cfg_pub,
            "secrets": { "waffo_private_key": merchant_priv_pem },
            "reason": "Configure Waffo Test mode",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(save_res.status(), StatusCode::OK);

    let all_cfgs: Value = ops_http
        .get(format!("{admin_base}/ops/v1/config"))
        .header("Cookie", &session_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let serialized = serde_json::to_string(&all_cfgs).unwrap();
    assert!(!serialized.contains("BEGIN PRIVATE KEY"));
    assert!(
        all_cfgs["domains"]["billing"]["secrets_masked"]["waffo_private_key"]
            .as_str()
            .unwrap()
            .contains("••••")
    );

    // 3. Register workspace owner Alice via public API
    let http = reqwest::Client::new();
    let reg = register_verified_user(
        &http,
        &db.pool,
        &public_base,
        "alice@acme.dev",
        "Password123!",
        "Alice",
    )
    .await;
    let token = reg["token"].as_str().unwrap().to_string();
    let ws_id = reg["workspaces"][0]["id"].as_str().unwrap().to_string();

    // Verify Free overview: unlimited seats (seat_limit == null), 5GB storage, 20MB single file, 100/100 founding left.
    let ov0: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_id}/billing"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov0["plan_tier"], "free");
    assert_eq!(ov0["billing_enabled"], true);
    assert_eq!(ov0["environment"], "test");
    assert!(ov0["usage"]["seat_limit"].is_null());
    assert_eq!(
        ov0["usage"]["storage_quota_bytes"],
        5_i64 * 1024 * 1024 * 1024
    );
    assert_eq!(ov0["usage"]["max_upload_bytes"], 20_i64 * 1024 * 1024);
    assert_eq!(ov0["founding_lock_remaining"], 100);

    // 4. Create Founding Lock ($19/mo) checkout session -> verifies signed Waffo call + couponId + ?test=true#token=
    let ck_res = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_id}/billing/checkout"
        ))
        .bearer_auth(&token)
        .json(&json!({ "plan_code": "team_founding", "language": "zh-CN", "dark_mode": false }))
        .send()
        .await
        .unwrap();
    assert_eq!(ck_res.status(), StatusCode::OK);
    assert_eq!(
        ck_res
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    let ck_body: Value = ck_res.json().await.unwrap();
    let ck_url = ck_body["checkout_url"].as_str().unwrap();
    assert!(ck_url.contains("?test=true#token=buyer_tok_test_456"));
    assert_eq!(ck_body["plan_change"], false);

    // Inspect recorded mock Waffo checkout request to verify Founding coupon & metadata.
    let merchant_ext_id = {
        let calls = mock_calls.lock().unwrap();
        let (_, req_body) = calls
            .iter()
            .find(|(path, _)| path == "/v1/actions/checkout/create-session")
            .unwrap();
        assert_eq!(req_body["productId"], "PROD_TEAM_M");
        assert_eq!(req_body["couponId"], "CPN_FOUNDING100");
        assert_eq!(req_body["language"], "zh-Hans");
        assert_eq!(req_body["metadata"]["founding_lock"], "true");
        req_body["orderMerchantExternalId"]
            .as_str()
            .unwrap()
            .to_string()
    };

    // 5. Webhook security checks: invalid signature (401), wrong mode (403), foreign store (403)
    let now_ms = Utc::now().timestamp_millis();
    let bad_sig_res = http
        .post(format!("{public_base}/v1/billing/webhooks/waffo"))
        .header("X-Waffo-Signature", format!("t={now_ms},v1=AAAA"))
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(bad_sig_res.status(), StatusCode::UNAUTHORIZED);

    let prod_evt = serde_json::to_vec(&json!({
        "id": "ORD_WRONG_ENV",
        "eventType": "subscription.activated",
        "eventId": "ORD_WRONG_ENV",
        "storeId": TEST_STORE_ID,
        "mode": "prod",
        "data": {}
    }))
    .unwrap();
    let prod_sig = sign_webhook_header(&wh_kp, &prod_evt, now_ms);
    let wrong_env_res = http
        .post(format!("{public_base}/v1/billing/webhooks/waffo"))
        .header("X-Waffo-Signature", prod_sig)
        .body(prod_evt)
        .send()
        .await
        .unwrap();
    assert_eq!(wrong_env_res.status(), StatusCode::FORBIDDEN);

    // 6. Deliver signed `subscription.activated` for Cloud Team Founding Lock!
    let activated_evt = serde_json::to_vec(&json!({
        "id": "ORD_TEAM_001",
        "timestamp": "2026-12-09T07:00:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_TEAM_001",
        "storeId": TEST_STORE_ID,
        "storeName": "OarChat",
        "mode": "test",
        "data": {
            "orderId": "ORD_TEAM_001",
            "orderStatus": "active",
            "buyerEmail": "alice@acme.dev",
            "currency": "USD",
            "orderMetadata": {
                "workspace_id": ws_id,
                "kind": "plan",
                "plan_tier": "team",
                "billing_period": "monthly",
                "founding_lock": "true"
            },
            "productMetadata": { "plan_tier": "team", "billing_period": "monthly" },
            "orderMerchantExternalId": merchant_ext_id,
            "productName": "Cloud Team (Monthly)",
            "planPrice": { "total": "29.00" },
            "billingPeriod": "monthly",
            "currentPeriodStart": "2026-12-09",
            "currentPeriodEnd": "2027-01-09"
        }
    }))
    .unwrap();
    let sig1 = sign_webhook_header(&wh_kp, &activated_evt, now_ms);
    let wh_res1 = http
        .post(format!("{public_base}/v1/billing/webhooks/waffo"))
        .header("X-Waffo-Signature", &sig1)
        .body(activated_evt.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(wh_res1.status(), StatusCode::OK);
    // Replaying identical event is idempotent 200 OK.
    let wh_res1_dup = http
        .post(format!("{public_base}/v1/billing/webhooks/waffo"))
        .header("X-Waffo-Signature", &sig1)
        .body(activated_evt)
        .send()
        .await
        .unwrap();
    assert_eq!(wh_res1_dup.status(), StatusCode::OK);

    // Workspace is now Cloud Team + Founding Lock (99 remaining), 100GB storage, 250MB single-file upload!
    let ov1: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_id}/billing"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov1["plan_tier"], "team");
    assert_eq!(ov1["founding_lock"], true);
    assert_eq!(ov1["founding_lock_remaining"], 99);
    assert_eq!(
        ov1["usage"]["storage_quota_bytes"],
        100_i64 * 1024 * 1024 * 1024
    );
    assert_eq!(ov1["usage"]["max_upload_bytes"], 250_i64 * 1024 * 1024);
    assert_eq!(ov1["entitlements"]["large_file_uploads"], true);
    assert_eq!(ov1["entitlements"]["sso_oidc_saml"], false);

    // Presigning a 240MB file now SUCCEEDS under Cloud Team (would have been 413 on Free)!
    let presign_240 = http
        .post(format!("{public_base}/v1/files/presign"))
        .bearer_auth(&token)
        .json(&json!({
            "workspace_id": ws_id,
            "name": "figma-export.zip",
            "mime": "application/zip",
            "size": 240_i64 * 1024 * 1024,
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(presign_240.status(), StatusCode::OK);

    // 7. Activate +100GB Storage Add-on pack -> effective storage rises to 200GB!
    let addon_evt = serde_json::to_vec(&json!({
        "id": "ORD_ADDON_001",
        "eventType": "subscription.activated",
        "eventId": "ORD_ADDON_001",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_ADDON_001",
            "orderStatus": "active",
            "buyerEmail": "alice@acme.dev",
            "currency": "USD",
            "orderMetadata": { "workspace_id": ws_id, "kind": "storage_addon", "storage_packs": "1" },
            "productMetadata": { "addon_kind": "storage_100gb", "storage_gb": 100 },
            "productName": "Extra Storage +100GB (Monthly)",
            "planPrice": { "total": "5.00" },
            "billingPeriod": "monthly",
            "currentPeriodStart": "2026-12-09",
            "currentPeriodEnd": "2027-01-09"
        }
    }))
    .unwrap();
    let addon_sig = sign_webhook_header(&wh_kp, &addon_evt, now_ms);
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header("X-Waffo-Signature", addon_sig)
            .body(addon_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let ov2: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_id}/billing"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov2["usage"]["extra_storage_packs"], 1);
    assert_eq!(
        ov2["usage"]["storage_quota_bytes"],
        200_i64 * 1024 * 1024 * 1024
    );

    // 8. Upgrade to Business via Plan Change Checkout -> passes `originOrderId: "ORD_TEAM_001"`
    let upg_res = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_id}/billing/checkout"
        ))
        .bearer_auth(&token)
        .json(&json!({ "plan_code": "business_yearly" }))
        .send()
        .await
        .unwrap();
    assert_eq!(upg_res.status(), StatusCode::OK);
    let upg_body: Value = upg_res.json().await.unwrap();
    assert_eq!(upg_body["plan_change"], true);
    assert!(
        upg_body["checkout_url"]
            .as_str()
            .unwrap()
            .contains("/change/")
    );

    // Customer Portal SSO returns `#token=portal_tok_test_123` with no-store & no-referrer headers.
    let portal_res = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_id}/billing/portal"
        ))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(portal_res.status(), StatusCode::OK);
    assert_eq!(
        portal_res
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );
    assert_eq!(
        portal_res
            .headers()
            .get("referrer-policy")
            .and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    let portal_body: Value = portal_res.json().await.unwrap();
    assert!(
        portal_body["portal_url"]
            .as_str()
            .unwrap()
            .ends_with("#token=portal_tok_test_123")
    );

    // 9. Deliver `subscription.plan_changed` -> workspace becomes Cloud Business (500GB + 100GB addon = 600GB, 500MB upload)!
    let changed_evt = serde_json::to_vec(&json!({
        "id": "ORD_BIZ_002",
        "eventType": "subscription.plan_changed",
        "eventId": "ORD_BIZ_002",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_BIZ_002",
            "orderStatus": "active",
            "buyerEmail": "alice@acme.dev",
            "currency": "USD",
            "orderMetadata": { "workspace_id": ws_id, "kind": "plan", "plan_tier": "business", "billing_period": "yearly" },
            "productMetadata": { "plan_tier": "business", "billing_period": "yearly" },
            "productName": "Cloud Business (Yearly)",
            "planPrice": { "total": "948.00" },
            "billingPeriod": "yearly",
            "currentPeriodStart": "2026-12-09",
            "currentPeriodEnd": "2027-12-09",
            "planChange": {
                "direction": "upgrade",
                "oldPlanName": "Cloud Team (Monthly)",
                "newPlanName": "Cloud Business (Yearly)",
                "chargedAmount": "929.00"
            }
        }
    }))
    .unwrap();
    let changed_sig = sign_webhook_header(&wh_kp, &changed_evt, now_ms);
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header("X-Waffo-Signature", changed_sig)
            .body(changed_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let ov3: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_id}/billing"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov3["plan_tier"], "business");
    assert_eq!(
        ov3["usage"]["storage_quota_bytes"],
        600_i64 * 1024 * 1024 * 1024
    );
    assert_eq!(ov3["usage"]["max_upload_bytes"], 500_i64 * 1024 * 1024);
    assert_eq!(ov3["entitlements"]["sso_oidc_saml"], true);
    assert_eq!(ov3["entitlements"]["multi_channel_guests"], true);

    // 10. Deliver `subscription.canceling` (access stays business!) then `subscription.canceled` (downgrades to free!)
    let canceling_evt = serde_json::to_vec(&json!({
        "id": "ORD_BIZ_002",
        "eventType": "subscription.canceling",
        "eventId": "ORD_BIZ_002-2026-12-10T00:00:00.000Z",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_BIZ_002",
            "orderStatus": "canceling",
            "buyerEmail": "alice@acme.dev",
            "currency": "USD",
            "productName": "Cloud Business (Yearly)",
            "billingPeriod": "yearly",
            "currentPeriodEnd": "2027-12-09",
            "canceledAt": "2026-12-10T00:00:00.000Z"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &canceling_evt, now_ms)
            )
            .body(canceling_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let ov4: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_id}/billing"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov4["plan_tier"], "business");
    assert_eq!(ov4["subscription"]["status"], "canceling");

    let canceled_evt = serde_json::to_vec(&json!({
        "id": "ORD_BIZ_002",
        "eventType": "subscription.canceled",
        "eventId": "ORD_BIZ_002",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_BIZ_002",
            "orderStatus": "canceled",
            "buyerEmail": "alice@acme.dev",
            "currency": "USD",
            "productName": "Cloud Business (Yearly)",
            "billingPeriod": "yearly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &canceled_evt, now_ms)
            )
            .body(canceled_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let ov5: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_id}/billing"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov5["plan_tier"], "free");
    assert_eq!(ov5["usage"]["max_upload_bytes"], 20_i64 * 1024 * 1024);
    assert_eq!(ov5["entitlements"]["sso_oidc_saml"], false);
}

#[tokio::test]
async fn waffo_billing_hardening_regression_suite() {
    let db = TestDb::new().await;
    let files_dir = tempfile::tempdir().unwrap();
    let storage = Arc::new(LocalStorage::new(files_dir.path().to_path_buf()));
    let (hub, _) = broadcast::channel(256);
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);

    let public_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let public_base = format!("http://{}", public_listener.local_addr().unwrap());
    let admin_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let admin_base = format!("http://{}", admin_listener.local_addr().unwrap());

    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let seed = BootstrapSeed {
        app_env: "development".to_string(),
        fallback_jwt_secret: TEST_JWT_SECRET.to_string(),
        app_base_url: public_base.clone(),
        public_api_base_url: public_base.clone(),
        mail_transport: MailTransport::Log,
        mail_from: "OarChat <noreply@oarchat.local>".to_string(),
        oauth: OAuthConfig::default(),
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
        hub,
        storage,
        public_base.clone(),
        false,
        OAuthConfig::default(),
        shutdown_rx,
    )
    .with_files_dir(files_dir.path().to_path_buf())
    .with_public_api_base_url(public_base.clone())
    .with_runtime(runtime, crypto, "development".to_string());

    let pub_app = api::router(state.clone());
    let adm_app = ops_web::router(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(
            public_listener,
            pub_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    tokio::spawn(async move {
        let _ = axum::serve(
            admin_listener,
            adm_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let (merchant_priv_pem, _merchant_pub_pem, _merchant_kp, merchant_pub_pkcs1) =
        generate_ephemeral_rsa_keypair();
    let (_wh_priv_pem, wh_pub_pem, wh_kp, _wh_pub_pkcs1) = generate_ephemeral_rsa_keypair();
    let (mock_waffo_url, mock_calls, fail_session_token) =
        spawn_mock_waffo(merchant_pub_pkcs1).await;

    ops_web::upsert_admin_operator(
        &db.pool,
        "ops2@oarchat.local",
        "Ops Owner",
        "SuperSecret123!",
        "owner",
    )
    .await
    .unwrap();
    let ops_http = reqwest::Client::new();
    let login_res = ops_http
        .post(format!("{admin_base}/ops/v1/auth/login"))
        .json(&json!({ "email": "ops2@oarchat.local", "password": "SuperSecret123!" }))
        .send()
        .await
        .unwrap();
    let session_cookie = login_res
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|v| v.to_str().ok()?.split(';').next().map(str::to_owned))
        .unwrap();
    let csrf = login_res.json::<Value>().await.unwrap()["csrf_token"]
        .as_str()
        .unwrap()
        .to_string();

    // [Bug 1] Prod billing MUST reject missing webhook_public_key before checkout can open.
    let bad_prod_res = ops_http
        .put(format!("{admin_base}/ops/v1/config/billing"))
        .header("Cookie", &session_cookie)
        .header("X-CSRF-Token", &csrf)
        .json(&json!({
            "expected_version": 1,
            "config_public": {
                "enabled": true,
                "provider": "waffo",
                "environment": "prod",
                "api_base_url": mock_waffo_url,
                "merchant_id": TEST_MERCHANT_ID,
                "store_id": TEST_STORE_ID,
                "currency": "USD",
                "team_monthly_product_id": "PROD_TEAM_M",
                "webhook_public_key": "",
            },
            "secrets": { "waffo_private_key": merchant_priv_pem },
            "reason": "Try prod without webhook key",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_prod_res.status(), StatusCode::BAD_REQUEST);
    let bad_prod_body: Value = bad_prod_res.json().await.unwrap();
    assert_eq!(bad_prod_body["code"], "billing_webhook_key_missing");

    // Save valid Test mode config with founding_lock_cap = 1 to test slot reservation & non-leakage.
    let mut cfg_v2 = json!({
        "enabled": true,
        "provider": "waffo",
        "environment": "test",
        "api_base_url": mock_waffo_url,
        "merchant_id": TEST_MERCHANT_ID,
        "store_id": TEST_STORE_ID,
        "currency": "USD",
        "team_monthly_product_id": "PROD_TEAM_M",
        "team_yearly_product_id": "PROD_TEAM_Y",
        "business_monthly_product_id": "PROD_BIZ_M",
        "business_yearly_product_id": "PROD_BIZ_Y",
        "storage_pack_100gb_product_id": "PROD_STORAGE_100",
        "founding_coupon_id": "CPN_FOUNDING100",
        "founding_lock_cap": 1,
        "extra_storage_pack_gb": 100,
        "webhook_public_key": wh_pub_pem,
        "local_webhook_public_key": "",
        "checkout_success_url": "https://app.oarchat.com/#/settings/billing?checkout=success",
    });
    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/config/billing"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "expected_version": 1,
                "config_public": cfg_v2,
                "secrets": { "waffo_private_key": merchant_priv_pem },
                "reason": "Configure test mode with founding cap 1",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Register two workspace owners: Alice (ws_a) and Bob (ws_b).
    let http = reqwest::Client::new();
    let reg_a = register_verified_user(
        &http,
        &db.pool,
        &public_base,
        "alice2@acme.dev",
        "Password123!",
        "Alice2",
    )
    .await;
    let tok_a = reg_a["token"].as_str().unwrap().to_string();
    let ws_a = reg_a["workspaces"][0]["id"].as_str().unwrap().to_string();

    let reg_b = register_verified_user(
        &http,
        &db.pool,
        &public_base,
        "bob2@acme.dev",
        "Password123!",
        "Bob2",
    )
    .await;
    let tok_b = reg_b["token"].as_str().unwrap().to_string();
    let ws_b = reg_b["workspaces"][0]["id"].as_str().unwrap().to_string();

    // [Medium 9] Buyer session token failure MUST fail closed (no anonymous checkout URL)
    // and MUST release the Founding Lock reservation so Alice can retry cleanly.
    fail_session_token.store(true, Ordering::SeqCst);
    let tok_fail_res = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "team_founding" }))
        .send()
        .await
        .unwrap();
    assert_ne!(tok_fail_res.status(), StatusCode::OK);
    fail_session_token.store(false, Ordering::SeqCst);

    // [Bug 2 & Medium 10] Alice retries team_founding -> reserves the sole Founding slot (1/1).
    let ck1_res = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "team_founding" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ck1_res.status(), StatusCode::OK);
    let ck1: Value = ck1_res.json().await.unwrap();
    let sid1 = ck1["session_id"].as_str().unwrap().to_string();

    // Same plan_code before webhook arrives REUSES the exact same Waffo sessionId (no second order!).
    let create_count_before = mock_calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, _)| p == "/v1/actions/checkout/create-session")
        .count();
    let ck1_dup: Value = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "team_founding" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ck1_dup["session_id"], sid1);
    let create_count_after = mock_calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(p, _)| p == "/v1/actions/checkout/create-session")
        .count();
    assert_eq!(create_count_before, create_count_after);

    // Different base plan while open checkout exists -> 409 checkout_already_in_progress!
    let ck_diff = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "business_monthly" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ck_diff.status(), StatusCode::CONFLICT);
    assert_eq!(
        ck_diff.json::<Value>().await.unwrap()["code"],
        "checkout_already_in_progress"
    );

    // Bob tries team_founding while Alice holds the sole reserved slot -> 409 founding_lock_sold_out!
    let bob_founding = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_b}/billing/checkout"
        ))
        .bearer_auth(&tok_b)
        .json(&json!({ "plan_code": "team_founding" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_founding.status(), StatusCode::CONFLICT);
    assert_eq!(
        bob_founding.json::<Value>().await.unwrap()["code"],
        "founding_lock_sold_out"
    );

    // [Security 6] Unrecognized product in same store with ws_b buyerIdentity MUST NOT grant Team!
    let now_ms = Utc::now().timestamp_millis();
    let rogue_evt_1 = serde_json::to_vec(&json!({
        "id": "ORD_ROGUE_1",
        "timestamp": "2026-12-09T08:00:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_ROGUE_1",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_ROGUE_1",
            "productId": "PROD_UNCONFIGURED_CHEAP",
            "orderStatus": "active",
            "buyerEmail": "bob2@acme.dev",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_b}"),
            "currency": "USD",
            "productName": "Cheap $1 Sticker",
            "productMetadata": {},
            "orderMetadata": {}
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &rogue_evt_1, now_ms)
            )
            .body(rogue_evt_1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let rogue_evt_2 = serde_json::to_vec(&json!({
        "id": "ORD_ROGUE_2",
        "timestamp": "2026-12-09T08:01:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_ROGUE_2",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_ROGUE_2",
            "orderStatus": "active",
            "buyerEmail": "bob2@acme.dev",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_b}"),
            "currency": "USD",
            "productName": "Mystery Bundle",
            "productMetadata": {},
            "orderMetadata": {}
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &rogue_evt_2, now_ms)
            )
            .body(rogue_evt_2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let bob_ov_after_rogue: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_b}/billing"))
        .bearer_auth(&tok_b)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_ov_after_rogue["plan_tier"], "free");
    assert!(bob_ov_after_rogue["subscription"].is_null());

    // [Bug 5] Manually provision ws_b as `enterprise` in Ops Admin, then activate a +100GB
    // storage add-on via Waffo -> ws_b MUST remain `enterprise` (600 GB) and NEVER drop to Free!
    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/workspaces/{ws_b}/quota"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "plan_tier": "enterprise",
                "reason": "Manual enterprise contract",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let bob_addon_evt = serde_json::to_vec(&json!({
        "id": "ORD_BOB_ADDON",
        "timestamp": "2026-12-09T08:02:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_BOB_ADDON",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_BOB_ADDON",
            "productId": "PROD_STORAGE_100",
            "orderStatus": "active",
            "buyerEmail": "bob2@acme.dev",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_b}"),
            "currency": "USD",
            "productName": "Extra Storage +100GB",
            "productMetadata": { "addon_kind": "storage_100gb" }
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &bob_addon_evt, now_ms)
            )
            .body(bob_addon_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let bob_ov_manual: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_b}/billing"))
        .bearer_auth(&tok_b)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_ov_manual["raw_plan_tier"], "enterprise");
    assert_eq!(bob_ov_manual["plan_tier"], "business");
    assert_eq!(bob_ov_manual["usage"]["extra_storage_packs"], 1);
    assert_eq!(
        bob_ov_manual["usage"]["storage_quota_bytes"],
        600_i64 * 1024 * 1024 * 1024
    );

    // Activate Alice's Founding Team order -> claims slot permanently.
    let ext_id_a = mock_calls
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find_map(|(p, v)| {
            if p == "/v1/actions/checkout/create-session" {
                v.get("orderMerchantExternalId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            } else {
                None
            }
        })
        .unwrap();
    let act_a = serde_json::to_vec(&json!({
        "id": "ORD_ALICE_TEAM",
        "timestamp": "2026-12-09T08:05:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_ALICE_TEAM",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_ALICE_TEAM",
            "productId": "PROD_TEAM_M",
            "orderStatus": "active",
            "buyerEmail": "alice2@acme.dev",
            "orderMerchantExternalId": ext_id_a,
            "currency": "USD",
            "productName": "Cloud Team (Monthly)",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &act_a, now_ms)
            )
            .body(act_a)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // [Bug 3] Out-of-order delayed webhook: `uncanceled` at 08:15 arrives BEFORE delayed retry
    // of `canceling` from 08:10 -> older `canceling` MUST NOT overwrite newer `active` state!
    let uncancel_evt = serde_json::to_vec(&json!({
        "id": "ORD_ALICE_TEAM",
        "timestamp": "2026-12-09T08:15:00.000Z",
        "eventType": "subscription.uncanceled",
        "eventId": "ORD_ALICE_TEAM-2026-12-09T08:15:00.000Z",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_ALICE_TEAM",
            "orderStatus": "active",
            "buyerEmail": "alice2@acme.dev",
            "currency": "USD",
            "productName": "Cloud Team (Monthly)"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &uncancel_evt, now_ms)
            )
            .body(uncancel_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let delayed_canceling = serde_json::to_vec(&json!({
        "id": "ORD_ALICE_TEAM",
        "timestamp": "2026-12-09T08:10:00.000Z",
        "eventType": "subscription.canceling",
        "eventId": "ORD_ALICE_TEAM-2026-12-09T08:10:00.000Z",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_ALICE_TEAM",
            "orderStatus": "canceling",
            "buyerEmail": "alice2@acme.dev",
            "currency": "USD",
            "productName": "Cloud Team (Monthly)",
            "canceledAt": "2026-12-09T08:10:00.000Z"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &delayed_canceling, now_ms)
            )
            .body(delayed_canceling)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let alice_after_stale: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_a}/billing"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alice_after_stale["subscription"]["status"], "active");

    // [Bug 2] When subscription is `past_due`, checkout MUST refuse creating a second base plan!
    let past_due_evt = serde_json::to_vec(&json!({
        "id": "ORD_ALICE_TEAM",
        "timestamp": "2026-12-09T08:20:00.000Z",
        "eventType": "subscription.past_due",
        "eventId": "ORD_ALICE_TEAM-2026-12-09T08:20:00.000Z",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_ALICE_TEAM",
            "orderStatus": "past_due",
            "buyerEmail": "alice2@acme.dev",
            "currency": "USD",
            "productName": "Cloud Team (Monthly)"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &past_due_evt, now_ms)
            )
            .body(past_due_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let past_due_ck = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "business_monthly" }))
        .send()
        .await
        .unwrap();
    assert_eq!(past_due_ck.status(), StatusCode::CONFLICT);
    assert_eq!(
        past_due_ck.json::<Value>().await.unwrap()["code"],
        "subscription_past_due"
    );

    // Plan change ORD_ALICE_TEAM -> ORD_ALICE_BIZ marks ORD_ALICE_TEAM terminal `replaced`;
    // a subsequent delayed event for ORD_ALICE_TEAM MUST NOT resurrect it!
    let plan_changed_evt = serde_json::to_vec(&json!({
        "id": "ORD_ALICE_BIZ",
        "timestamp": "2026-12-09T08:25:00.000Z",
        "eventType": "subscription.plan_changed",
        "eventId": "ORD_ALICE_BIZ",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_ALICE_BIZ",
            "productId": "PROD_BIZ_M",
            "orderStatus": "active",
            "buyerEmail": "alice2@acme.dev",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_a}"),
            "currency": "USD",
            "productName": "Cloud Business (Monthly)",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &plan_changed_evt, now_ms)
            )
            .body(plan_changed_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let zombie_old_order_evt = serde_json::to_vec(&json!({
        "id": "ORD_ALICE_TEAM",
        "timestamp": "2026-12-09T08:30:00.000Z",
        "eventType": "subscription.recovered",
        "eventId": "ORD_ALICE_TEAM-2026-12-09T08:30:00.000Z",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_ALICE_TEAM",
            "orderStatus": "active",
            "buyerEmail": "alice2@acme.dev",
            "currency": "USD",
            "productName": "Cloud Team (Monthly)"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &zombie_old_order_evt, now_ms)
            )
            .body(zombie_old_order_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let old_status: String = sqlx::query_scalar(
        "SELECT status FROM workspace_subscriptions WHERE waffo_order_id = 'ORD_ALICE_TEAM'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(old_status, "replaced");

    // [Medium 10] Even after Alice upgraded away from Founding Team (or cancels), the claimed
    // Founding Lock slot MUST remain consumed (0 remaining)!
    let ov_founding_still_claimed: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_b}/billing"))
        .bearer_auth(&tok_b)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_founding_still_claimed["founding_lock_remaining"], 0);

    // [Bug 4] Switching Domain 11 from `test` -> `prod` MUST isolate test subscriptions and
    // immediately recompute Alice's workspace quota down to Free while keeping Bob's manual Enterprise!
    cfg_v2["environment"] = json!("prod");
    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/config/billing"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "expected_version": 2,
                "config_public": cfg_v2,
                "secrets": {},
                "reason": "Switch billing to prod",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let alice_in_prod: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_a}/billing"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(alice_in_prod["environment"], "prod");
    assert_eq!(alice_in_prod["plan_tier"], "free");
    assert!(alice_in_prod["subscription"].is_null());
    assert_eq!(
        alice_in_prod["usage"]["max_upload_bytes"],
        20_i64 * 1024 * 1024
    );

    // Bob's manual Enterprise survives the env switch, while his test add-on pack drops to 0 in prod!
    let bob_in_prod: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_b}/billing"))
        .bearer_auth(&tok_b)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bob_in_prod["raw_plan_tier"], "enterprise");
    assert_eq!(bob_in_prod["usage"]["extra_storage_packs"], 0);
}

#[tokio::test]
async fn waffo_billing_round2_concurrency_and_webhook_hardening() {
    let db = TestDb::new().await;
    let files_dir = tempfile::tempdir().unwrap();
    let storage = Arc::new(LocalStorage::new(files_dir.path().to_path_buf()));
    let (hub, _) = broadcast::channel(256);
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);

    let public_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let public_base = format!("http://{}", public_listener.local_addr().unwrap());
    let admin_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let admin_base = format!("http://{}", admin_listener.local_addr().unwrap());

    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let seed = BootstrapSeed {
        app_env: "development".to_string(),
        fallback_jwt_secret: TEST_JWT_SECRET.to_string(),
        app_base_url: public_base.clone(),
        public_api_base_url: public_base.clone(),
        mail_transport: MailTransport::Log,
        mail_from: "OarChat <noreply@oarchat.local>".to_string(),
        oauth: OAuthConfig::default(),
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
        hub,
        storage,
        public_base.clone(),
        false,
        OAuthConfig::default(),
        shutdown_rx,
    )
    .with_files_dir(files_dir.path().to_path_buf())
    .with_public_api_base_url(public_base.clone())
    .with_runtime(runtime, crypto, "development".to_string());

    let pub_app = api::router(state.clone());
    let adm_app = ops_web::router(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(
            public_listener,
            pub_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    tokio::spawn(async move {
        let _ = axum::serve(
            admin_listener,
            adm_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let (merchant_priv_pem, _merchant_pub_pem, _merchant_kp, merchant_pub_pkcs1) =
        generate_ephemeral_rsa_keypair();
    let (_wh_priv_pem, wh_pub_pem, wh_kp, _wh_pub_pkcs1) = generate_ephemeral_rsa_keypair();
    let (mock_waffo_url, mock_calls, _fail_session_token) =
        spawn_mock_waffo(merchant_pub_pkcs1).await;

    ops_web::upsert_admin_operator(
        &db.pool,
        "ops3@oarchat.local",
        "Ops Owner",
        "SuperSecret123!",
        "owner",
    )
    .await
    .unwrap();
    let ops_http = reqwest::Client::new();
    let login_res = ops_http
        .post(format!("{admin_base}/ops/v1/auth/login"))
        .json(&json!({ "email": "ops3@oarchat.local", "password": "SuperSecret123!" }))
        .send()
        .await
        .unwrap();
    let session_cookie = login_res
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|v| v.to_str().ok()?.split(';').next().map(str::to_owned))
        .unwrap();
    let csrf = login_res.json::<Value>().await.unwrap()["csrf_token"]
        .as_str()
        .unwrap()
        .to_string();

    let mut cfg = json!({
        "enabled": true,
        "provider": "waffo",
        "environment": "test",
        "api_base_url": mock_waffo_url,
        "merchant_id": TEST_MERCHANT_ID,
        "store_id": TEST_STORE_ID,
        "currency": "USD",
        "team_monthly_product_id": "PROD_TEAM_M",
        "team_yearly_product_id": "PROD_TEAM_Y",
        "business_monthly_product_id": "PROD_BIZ_M",
        "business_yearly_product_id": "PROD_BIZ_Y",
        "storage_pack_100gb_product_id": "PROD_STORAGE_100",
        "founding_coupon_id": "CPN_FOUNDING100",
        "founding_lock_cap": 1,
        "extra_storage_pack_gb": 100,
        "webhook_public_key": wh_pub_pem,
        "local_webhook_public_key": "",
        "checkout_success_url": "https://app.oarchat.com/#/settings/billing?checkout=success",
    });
    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/config/billing"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "expected_version": 1,
                "config_public": cfg,
                "secrets": { "waffo_private_key": merchant_priv_pem },
                "reason": "Configure test mode with founding cap 1",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let http = reqwest::Client::new();
    let reg_a = register_verified_user(
        &http,
        &db.pool,
        &public_base,
        "alice3@acme.dev",
        "Password123!",
        "Alice3",
    )
    .await;
    let tok_a = reg_a["token"].as_str().unwrap().to_string();
    let ws_a = reg_a["workspaces"][0]["id"].as_str().unwrap().to_string();
    let ws_a_uuid = Uuid::parse_str(&ws_a).unwrap();

    let reg_b = register_verified_user(
        &http,
        &db.pool,
        &public_base,
        "bob3@acme.dev",
        "Password123!",
        "Bob3",
    )
    .await;
    let tok_b = reg_b["token"].as_str().unwrap().to_string();
    let ws_b = reg_b["workspaces"][0]["id"].as_str().unwrap().to_string();
    let ws_b_uuid = Uuid::parse_str(&ws_b).unwrap();

    // [High 1] `checkout.completed` arrives BEFORE `subscription.activated`:
    //   (a) Must block a second base subscription checkout with 409 checkout_already_in_progress
    //   (b) Must solidify Founding Lock claim immediately so expiring reserved_until cannot oversell.
    let ck_a1: Value = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "team_founding" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cs_a1 = ck_a1["session_id"].as_str().unwrap().to_string();
    let ext_a1: String = sqlx::query_scalar(
        "SELECT merchant_external_id FROM billing_checkout_sessions WHERE waffo_session_id = $1",
    )
    .bind(&cs_a1)
    .fetch_one(&db.pool)
    .await
    .unwrap();

    let now_ms = Utc::now().timestamp_millis();
    let ck_completed_evt = serde_json::to_vec(&json!({
        "id": cs_a1,
        "timestamp": "2026-12-09T09:00:00.000Z",
        "eventType": "checkout.completed",
        "eventId": cs_a1,
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "sessionId": cs_a1,
            "orderId": "ORD_A1_SETTLING",
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &ck_completed_evt, now_ms)
            )
            .body(ck_completed_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Before `subscription.activated` lands, Alice requesting another checkout MUST be blocked.
    for plan_code in ["team_monthly", "business_monthly"] {
        let dup_res = http
            .post(format!(
                "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
            ))
            .bearer_auth(&tok_a)
            .json(&json!({ "plan_code": plan_code }))
            .send()
            .await
            .unwrap();
        assert_eq!(dup_res.status(), StatusCode::CONFLICT);
        assert_eq!(
            dup_res.json::<Value>().await.unwrap()["code"],
            "checkout_already_in_progress"
        );
    }

    // Founding claim must already be solidified (`status = 'claimed'`, `reserved_until IS NULL`).
    let (claim_status, claim_order): (String, Option<String>) = sqlx::query_as(
        "SELECT status, waffo_order_id FROM billing_founding_claims
         WHERE workspace_id = $1 AND environment = 'test'",
    )
    .bind(ws_a_uuid)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(claim_status, "claimed");
    assert_eq!(claim_order.as_deref(), Some("ORD_A1_SETTLING"));

    // Bob attempting to steal the last Founding Lock seat MUST get 409 founding_lock_sold_out.
    let bob_steal = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_b}/billing/checkout"
        ))
        .bearer_auth(&tok_b)
        .json(&json!({ "plan_code": "team_founding" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_steal.status(), StatusCode::CONFLICT);
    assert_eq!(
        bob_steal.json::<Value>().await.unwrap()["code"],
        "founding_lock_sold_out"
    );

    // Deliver `subscription.activated` for ORD_A1_SETTLING -> Alice activates Team cleanly.
    let act_a1 = serde_json::to_vec(&json!({
        "id": "ORD_A1_SETTLING",
        "timestamp": "2026-12-09T09:00:05.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_A1_SETTLING",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A1_SETTLING",
            "orderStatus": "active",
            "orderMerchantExternalId": ext_a1,
            "merchantProvidedBuyerIdentity": format!("ws_{ws_a}"),
            "buyerEmail": "alice3@acme.dev",
            "currency": "USD",
            "billingPeriod": "monthly",
            "productName": "云端团队版（月付）"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &act_a1, now_ms)
            )
            .body(act_a1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // [Medium 4] Concurrent plan-change sessions for an existing subscriber:
    //   - Same target plan reuses existing open `plan_change` session with `plan_change: true`
    //   - Different target plan while one is open returns 409 `checkout_already_in_progress`.
    let before_pc_calls = mock_calls.lock().unwrap().len();
    let pc1: Value = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "business_monthly" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pc1["plan_change"], true);
    let pc1_sid = pc1["session_id"].as_str().unwrap().to_string();

    let pc1_calls = mock_calls
        .lock()
        .unwrap()
        .iter()
        .skip(before_pc_calls)
        .filter(|(p, _)| p == "/v1/actions/checkout/create-session")
        .count();
    assert_eq!(pc1_calls, 1);

    // Second identical click reuses `pc1_sid` without calling Waffo create-session again!
    let pc1_retry: Value = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "business_monthly" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pc1_retry["session_id"], pc1_sid);
    assert_eq!(pc1_retry["plan_change"], true);
    let pc_calls_after_retry = mock_calls
        .lock()
        .unwrap()
        .iter()
        .skip(before_pc_calls)
        .filter(|(p, _)| p == "/v1/actions/checkout/create-session")
        .count();
    assert_eq!(pc_calls_after_retry, 1);

    // Different plan target while `pc1` is open -> 409 checkout_already_in_progress.
    let pc_conflict = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "team_yearly" }))
        .send()
        .await
        .unwrap();
    assert_eq!(pc_conflict.status(), StatusCode::CONFLICT);
    assert_eq!(
        pc_conflict.json::<Value>().await.unwrap()["code"],
        "checkout_already_in_progress"
    );

    // [High 3] Real Waffo `subscription.plan_change_scheduled` without `productId`,
    // without `orderMerchantExternalId`, without `productMetadata`, and with Chinese `productName`!
    // (a) Resolved via `orderMetadata.checkout_session_id` written by OarChat checkout.
    let pc_ck_id: Uuid =
        sqlx::query_scalar("SELECT id FROM billing_checkout_sessions WHERE waffo_session_id = $1")
            .bind(&pc1_sid)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    let sched_evt_1 = serde_json::to_vec(&json!({
        "id": "ORD_A_SCHED_BIZ",
        "timestamp": "2026-12-09T09:05:00.000Z",
        "eventType": "subscription.plan_change_scheduled",
        "eventId": "ORD_A_SCHED_BIZ",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A_SCHED_BIZ",
            "orderStatus": "pending",
            "buyerEmail": "alice3@acme.dev",
            "currency": "USD",
            "orderMetadata": {
                "workspace_id": ws_a,
                "checkout_session_id": pc_ck_id.to_string(),
                "kind": "plan",
                "plan_tier": "business",
                "billing_period": "monthly"
            },
            "productMetadata": {},
            "productName": "云端商务版（月付）",
            "periodNumber": 0,
            "billingPeriod": "monthly",
            "planChange": {
                "direction": "upgrade",
                "oldPlanName": "云端团队版（月付）",
                "newPlanName": "云端商务版（月付）",
                "chargedAmount": null,
                "effectiveDate": "2027-01-09T00:00:01.000Z"
            }
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &sched_evt_1, now_ms)
            )
            .body(sched_evt_1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let ov_sched_1: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_a}/billing"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_sched_1["plan_tier"], "team");
    assert_eq!(ov_sched_1["subscription"]["pending_plan_tier"], "business");
    assert!(ov_sched_1["subscription"]["pending_plan_effective_at"].is_string());

    // (b) Even without `checkout_session_id`, `orderMetadata` (`workspace_id` + `plan_tier`)
    // resolves a Chinese-named scheduled change cleanly!
    let sched_evt_2 = serde_json::to_vec(&json!({
        "id": "ORD_A_SCHED_TEAM_Y",
        "timestamp": "2026-12-09T09:06:00.000Z",
        "eventType": "subscription.plan_change_scheduled",
        "eventId": "ORD_A_SCHED_TEAM_Y",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A_SCHED_TEAM_Y",
            "orderStatus": "pending",
            "buyerEmail": "alice3@acme.dev",
            "currency": "USD",
            "orderMetadata": {
                "workspace_id": ws_a,
                "kind": "plan",
                "plan_tier": "team",
                "billing_period": "yearly"
            },
            "productMetadata": {},
            "productName": "云端团队版（年付）",
            "periodNumber": 0,
            "billingPeriod": "yearly",
            "planChange": {
                "direction": "downgrade",
                "oldPlanName": "云端商务版（月付）",
                "newPlanName": "云端团队版（年付）",
                "chargedAmount": null,
                "effectiveDate": "2027-02-09T00:00:01.000Z"
            }
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &sched_evt_2, now_ms)
            )
            .body(sched_evt_2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let ov_sched_2: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_a}/billing"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_sched_2["subscription"]["pending_plan_tier"], "team");

    // [Medium 5] Ops Admin manually overrides Alice's plan (while Waffo Team sub is still active):
    //   (a) Manual upgrade to `enterprise` MUST survive subsequent `subscription.renewed` AND storage add-on!
    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/workspaces/{ws_a}/quota"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "plan_tier": "enterprise",
                "reason": "VIP manual upgrade despite existing Waffo Team sub",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let renew_evt_1 = serde_json::to_vec(&json!({
        "id": "ORD_A1_SETTLING",
        "timestamp": "2026-12-09T09:10:00.000Z",
        "eventType": "subscription.renewed",
        "eventId": "ORD_A1_SETTLING-renewed-2027-01-09",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A1_SETTLING",
            "orderStatus": "active",
            "buyerEmail": "alice3@acme.dev",
            "currency": "USD",
            "billingPeriod": "monthly",
            "currentPeriodStart": "2026-12-09",
            "currentPeriodEnd": "2027-01-09"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &renew_evt_1, now_ms)
            )
            .body(renew_evt_1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let addon_evt = serde_json::to_vec(&json!({
        "id": "ORD_A_ADDON_1",
        "timestamp": "2026-12-09T09:11:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_A_ADDON_1",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A_ADDON_1",
            "orderStatus": "active",
            "productId": "PROD_STORAGE_100",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_a}"),
            "buyerEmail": "alice3@acme.dev",
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &addon_evt, now_ms)
            )
            .body(addon_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let ov_manual_ent: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_a}/billing"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_manual_ent["raw_plan_tier"], "enterprise");
    assert_eq!(ov_manual_ent["usage"]["extra_storage_packs"], 1);

    //   (b) Manual downgrade to `free` while Waffo sub is still active MUST also survive renewal!
    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/workspaces/{ws_a}/quota"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "plan_tier": "free",
                "reason": "Manual downgrade override",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let renew_evt_2 = serde_json::to_vec(&json!({
        "id": "ORD_A1_SETTLING",
        "timestamp": "2026-12-09T09:15:00.000Z",
        "eventType": "subscription.renewed",
        "eventId": "ORD_A1_SETTLING-renewed-2027-02-09",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A1_SETTLING",
            "orderStatus": "active",
            "buyerEmail": "alice3@acme.dev",
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &renew_evt_2, now_ms)
            )
            .body(renew_evt_2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let ov_manual_free: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_a}/billing"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_manual_free["raw_plan_tier"], "free");

    // [High 2] Capture stale `test` runtime snapshot BEFORE switching Domain 11 `test -> prod`.
    // After the switch commits, an in-flight `mode = "test"` webhook holding the stale snapshot
    // MUST be rejected inside the DB transaction (`FOR SHARE` on `platform_settings`) and MUST
    // NOT pollute `workspace_quotas` in production!
    let stale_test_billing = state.runtime.load().billing.clone();
    assert_eq!(stale_test_billing.environment, "test");

    cfg["environment"] = json!("prod");
    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/config/billing"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "expected_version": 2,
                "config_public": cfg,
                "secrets": {},
                "reason": "Switch billing to prod",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let inflight_test_evt = serde_json::to_vec(&json!({
        "id": "ORD_BOB_STALE_TEST_BIZ",
        "timestamp": "2026-12-09T09:20:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_BOB_STALE_TEST_BIZ",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_BOB_STALE_TEST_BIZ",
            "orderStatus": "active",
            "productId": "PROD_BIZ_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_b}"),
            "buyerEmail": "bob3@acme.dev",
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    let stale_sig = sign_webhook_header(&wh_kp, &inflight_test_evt, now_ms);
    let inflight_res = billing::process_waffo_webhook(
        &db.pool,
        &inflight_test_evt,
        Some(&stale_sig),
        &stale_test_billing,
        false,
        now_ms,
    )
    .await;
    assert!(
        matches!(
            inflight_res,
            Err(oarchat_server::error::ApiError::Forbidden)
        ),
        "expected Forbidden for stale-snapshot test webhook after prod switch, got: {inflight_res:?}"
    );

    // Bob's workspace MUST remain Free (zero test quota pollution) and no inbox row inserted!
    let bob_plan: Option<String> =
        sqlx::query_scalar("SELECT plan_tier FROM workspace_quotas WHERE workspace_id = $1")
            .bind(ws_b_uuid)
            .fetch_optional(&db.pool)
            .await
            .unwrap();
    assert_ne!(bob_plan.as_deref(), Some("business"));
    let leaked_events: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM billing_webhook_events
         WHERE event_id = 'ORD_BOB_STALE_TEST_BIZ'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(leaked_events, 0);
}

#[tokio::test]
async fn waffo_billing_round3_state_machine_and_security_hardening() {
    let db = TestDb::new().await;
    let files_dir = tempfile::tempdir().unwrap();
    let storage = Arc::new(LocalStorage::new(files_dir.path().to_path_buf()));
    let (hub, _) = broadcast::channel(256);
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);

    let public_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let public_base = format!("http://{}", public_listener.local_addr().unwrap());
    let admin_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let admin_base = format!("http://{}", admin_listener.local_addr().unwrap());

    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let seed = BootstrapSeed {
        app_env: "development".to_string(),
        fallback_jwt_secret: TEST_JWT_SECRET.to_string(),
        app_base_url: public_base.clone(),
        public_api_base_url: public_base.clone(),
        mail_transport: MailTransport::Log,
        mail_from: "OarChat <noreply@oarchat.local>".to_string(),
        oauth: OAuthConfig::default(),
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
        hub,
        storage,
        public_base.clone(),
        false,
        OAuthConfig::default(),
        shutdown_rx,
    )
    .with_files_dir(files_dir.path().to_path_buf())
    .with_public_api_base_url(public_base.clone())
    .with_runtime(runtime, crypto, "development".to_string());

    let pub_app = api::router(state.clone());
    let adm_app = ops_web::router(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(
            public_listener,
            pub_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    tokio::spawn(async move {
        let _ = axum::serve(
            admin_listener,
            adm_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let (merchant_priv_pem, _merchant_pub_pem, _merchant_kp, merchant_pub_pkcs1) =
        generate_ephemeral_rsa_keypair();
    let (_wh_priv_pem, wh_pub_pem, wh_kp, _wh_pub_pkcs1) = generate_ephemeral_rsa_keypair();
    let (_local_priv_pem, local_pub_pem, local_kp, _local_pub_pkcs1) =
        generate_ephemeral_rsa_keypair();
    let (mock_waffo_url, mock_calls, _fail_session_token) =
        spawn_mock_waffo(merchant_pub_pkcs1).await;

    ops_web::upsert_admin_operator(
        &db.pool,
        "ops4@oarchat.local",
        "Ops Owner",
        "SuperSecret123!",
        "owner",
    )
    .await
    .unwrap();
    let ops_http = reqwest::Client::new();
    let login_res = ops_http
        .post(format!("{admin_base}/ops/v1/auth/login"))
        .json(&json!({ "email": "ops4@oarchat.local", "password": "SuperSecret123!" }))
        .send()
        .await
        .unwrap();
    let session_cookie = login_res
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|v| v.to_str().ok()?.split(';').next().map(str::to_owned))
        .unwrap();
    let csrf = login_res.json::<Value>().await.unwrap()["csrf_token"]
        .as_str()
        .unwrap()
        .to_string();

    // [High 6] Attempting to configure `local_webhook_public_key` in `prod` MUST fail with 400!
    let bad_local_prod = ops_http
        .put(format!("{admin_base}/ops/v1/config/billing"))
        .header("Cookie", &session_cookie)
        .header("X-CSRF-Token", &csrf)
        .json(&json!({
            "expected_version": 1,
            "config_public": {
                "enabled": true,
                "provider": "waffo",
                "environment": "prod",
                "api_base_url": mock_waffo_url,
                "merchant_id": TEST_MERCHANT_ID,
                "store_id": TEST_STORE_ID,
                "currency": "USD",
                "team_monthly_product_id": "PROD_TEAM_M",
                "webhook_public_key": wh_pub_pem,
                "local_webhook_public_key": local_pub_pem,
            },
            "secrets": { "waffo_private_key": merchant_priv_pem },
            "reason": "Try enabling local webhook key in prod",
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_local_prod.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        bad_local_prod.json::<Value>().await.unwrap()["code"],
        "local_webhook_disallowed_in_prod"
    );

    // Save Test mode config with `founding_lock_cap = 1` (also verifies Low 1 dynamic cap copy).
    let mut cfg = json!({
        "enabled": true,
        "provider": "waffo",
        "environment": "test",
        "api_base_url": mock_waffo_url,
        "merchant_id": TEST_MERCHANT_ID,
        "store_id": TEST_STORE_ID,
        "currency": "USD",
        "team_monthly_product_id": "PROD_TEAM_M",
        "team_yearly_product_id": "PROD_TEAM_Y",
        "business_monthly_product_id": "PROD_BIZ_M",
        "business_yearly_product_id": "PROD_BIZ_Y",
        "storage_pack_100gb_product_id": "PROD_STORAGE_100",
        "founding_coupon_id": "CPN_FOUNDING100",
        "founding_lock_cap": 1,
        "extra_storage_pack_gb": 100,
        "webhook_public_key": wh_pub_pem,
        "local_webhook_public_key": local_pub_pem,
        "checkout_success_url": "https://app.oarchat.com/#/settings/billing?checkout=success",
    });
    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/config/billing"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "expected_version": 1,
                "config_public": cfg,
                "secrets": { "waffo_private_key": merchant_priv_pem },
                "reason": "Configure test mode with founding cap 1",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let http = reqwest::Client::new();
    let reg_a = register_verified_user(
        &http,
        &db.pool,
        &public_base,
        "alice4@acme.dev",
        "Password123!",
        "Alice4",
    )
    .await;
    let tok_a = reg_a["token"].as_str().unwrap().to_string();
    let ws_a = reg_a["workspaces"][0]["id"].as_str().unwrap().to_string();
    let ws_a_uuid = Uuid::parse_str(&ws_a).unwrap();

    let reg_b = register_verified_user(
        &http,
        &db.pool,
        &public_base,
        "bob4@acme.dev",
        "Password123!",
        "Bob4",
    )
    .await;
    let tok_b = reg_b["token"].as_str().unwrap().to_string();
    let ws_b = reg_b["workspaces"][0]["id"].as_str().unwrap().to_string();
    let ws_b_uuid = Uuid::parse_str(&ws_b).unwrap();

    let now_ms = Utc::now().timestamp_millis();

    // [High 2 & Low 1] Bob completes Founding checkout, then delayed `checkout.expired` arrives:
    //   - `checkout.expired` MUST NOT overwrite `completed` or delete Founding Lock claim
    //   - Bob re-requesting checkout MUST still be blocked with 409 checkout_already_in_progress
    //   - Alice requesting `team_founding` MUST get 409 founding_lock_sold_out citing dynamic cap `1` (not 100)!
    let ck_b1: Value = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_b}/billing/checkout"
        ))
        .bearer_auth(&tok_b)
        .json(&json!({ "plan_code": "team_founding" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let cs_b1 = ck_b1["session_id"].as_str().unwrap().to_string();

    let ck_b1_done = serde_json::to_vec(&json!({
        "id": cs_b1,
        "timestamp": "2026-12-09T10:00:00.000Z",
        "eventType": "checkout.completed",
        "eventId": cs_b1,
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": { "sessionId": cs_b1, "orderId": "ORD_B4_FOUNDING" }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &ck_b1_done, now_ms)
            )
            .body(ck_b1_done)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Delayed `checkout.expired` arrives AFTER `checkout.completed`!
    let ck_b1_late_exp = serde_json::to_vec(&json!({
        "id": cs_b1,
        "timestamp": "2026-12-09T09:59:59.000Z",
        "eventType": "checkout.expired",
        "eventId": format!("{cs_b1}-expired"),
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": { "sessionId": cs_b1 }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &ck_b1_late_exp, now_ms)
            )
            .body(ck_b1_late_exp)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let b1_status: String = sqlx::query_scalar(
        "SELECT status FROM billing_checkout_sessions WHERE waffo_session_id = $1",
    )
    .bind(&cs_b1)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(b1_status, "completed");

    let bob_dup = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_b}/billing/checkout"
        ))
        .bearer_auth(&tok_b)
        .json(&json!({ "plan_code": "team_monthly" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bob_dup.status(), StatusCode::CONFLICT);
    assert_eq!(
        bob_dup.json::<Value>().await.unwrap()["code"],
        "checkout_already_in_progress"
    );

    // Alice tries Founding Lock -> dynamic cap 1 in error message (never hardcoded "100").
    let alice_sold_out = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "team_founding" }))
        .send()
        .await
        .unwrap();
    assert_eq!(alice_sold_out.status(), StatusCode::CONFLICT);
    let sold_out_body: Value = alice_sold_out.json().await.unwrap();
    assert_eq!(sold_out_body["code"], "founding_lock_sold_out");
    let sold_out_msg = sold_out_body["message"].as_str().unwrap();
    assert!(
        sold_out_msg.contains("前 1 名") && !sold_out_msg.contains("100"),
        "expected dynamic cap 1 in sold_out message, got: {sold_out_msg}"
    );

    // [High 1] Stale `subscription.canceled` with older timestamp MUST NOT downgrade a newer
    // `uncanceled`/`renewed` subscription!
    let act_a = serde_json::to_vec(&json!({
        "id": "ORD_A4_TEAM",
        "timestamp": "2026-12-09T10:00:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_A4_TEAM",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A4_TEAM",
            "orderStatus": "active",
            "productId": "PROD_TEAM_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_a}"),
            "buyerEmail": "alice4@acme.dev",
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &act_a, now_ms)
            )
            .body(act_a)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let uncanceled_a = serde_json::to_vec(&json!({
        "id": "ORD_A4_TEAM",
        "timestamp": "2026-12-09T10:10:00.000Z",
        "eventType": "subscription.uncanceled",
        "eventId": "ORD_A4_TEAM-2026-12-09T10:10:00.000Z",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A4_TEAM",
            "orderStatus": "active",
            "productId": "PROD_TEAM_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_a}"),
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &uncanceled_a, now_ms)
            )
            .body(uncanceled_a)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Delayed older `subscription.canceled` (10:05 < 10:10) arrives!
    let stale_canceled_a = serde_json::to_vec(&json!({
        "id": "ORD_A4_TEAM",
        "timestamp": "2026-12-09T10:05:00.000Z",
        "eventType": "subscription.canceled",
        "eventId": "ORD_A4_TEAM-stale-cancel",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A4_TEAM",
            "orderStatus": "canceled",
            "productId": "PROD_TEAM_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_a}"),
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &stale_canceled_a, now_ms)
            )
            .body(stale_canceled_a)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let ov_after_stale_cancel: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_a}/billing"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_after_stale_cancel["plan_tier"], "team");
    assert_eq!(ov_after_stale_cancel["subscription"]["status"], "active");

    // [Medium 1] Storage add-on duplicate open-session guard + MAX_EXTRA_STORAGE_PACKS cap:
    let before_addon_calls = mock_calls.lock().unwrap().len();
    let addon_ck1: Value = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "storage_100gb_monthly" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let addon_ck2: Value = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "storage_100gb_monthly" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(addon_ck1["session_id"], addon_ck2["session_id"]);
    let addon_create_calls = mock_calls
        .lock()
        .unwrap()
        .iter()
        .skip(before_addon_calls)
        .filter(|(p, _)| p == "/v1/actions/checkout/create-session")
        .count();
    assert_eq!(addon_create_calls, 1);

    // Expire that open session, then verify MAX_EXTRA_STORAGE_PACKS cap rejects over-stacking!
    sqlx::query(
        "UPDATE billing_checkout_sessions SET status = 'expired' WHERE waffo_session_id = $1",
    )
    .bind(addon_ck1["session_id"].as_str().unwrap())
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO workspace_subscriptions (
             id, workspace_id, provider, environment, kind, plan_tier, billing_period,
             status, waffo_order_id, currency, founding_lock, storage_packs
         )
         VALUES ($1, $2, 'waffo', 'test', 'storage_addon', 'team', 'monthly', 'active', 'ORD_PACK_CAP', 'USD', false, $3)",
    )
    .bind(Uuid::new_v4())
    .bind(ws_a_uuid)
    .bind(billing::MAX_EXTRA_STORAGE_PACKS)
    .execute(&db.pool)
    .await
    .unwrap();
    let cap_hit = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "storage_100gb_monthly" }))
        .send()
        .await
        .unwrap();
    assert_eq!(cap_hit.status(), StatusCode::CONFLICT);
    assert_eq!(
        cap_hit.json::<Value>().await.unwrap()["code"],
        "storage_pack_limit_reached"
    );
    // Clean up synthetic cap row before continuing.
    sqlx::query("DELETE FROM workspace_subscriptions WHERE waffo_order_id = 'ORD_PACK_CAP'")
        .execute(&db.pool)
        .await
        .unwrap();

    // [High 3] `plan_change_scheduled` -> `plan_change_failed` MUST reset checkout session to
    // `failed` so canceling the original subscription never wedges subsequent base checkouts!
    let pc_ck: Value = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "business_monthly" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pc_sid = pc_ck["session_id"].as_str().unwrap().to_string();
    let pc_row_id: Uuid =
        sqlx::query_scalar("SELECT id FROM billing_checkout_sessions WHERE waffo_session_id = $1")
            .bind(&pc_sid)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    let pc_sched = serde_json::to_vec(&json!({
        "id": "ORD_PC_WILL_FAIL",
        "timestamp": "2026-12-09T10:12:00.000Z",
        "eventType": "subscription.plan_change_scheduled",
        "eventId": "ORD_PC_WILL_FAIL-sched",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_PC_WILL_FAIL",
            "orderStatus": "pending",
            "orderMetadata": {
                "workspace_id": ws_a,
                "checkout_session_id": pc_row_id.to_string(),
                "kind": "plan",
                "plan_tier": "business",
                "billing_period": "monthly"
            },
            "productMetadata": {},
            "currency": "USD",
            "billingPeriod": "monthly",
            "planChange": { "effectiveDate": "2027-01-09T00:00:00.000Z" }
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &pc_sched, now_ms)
            )
            .body(pc_sched)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let pc_failed = serde_json::to_vec(&json!({
        "id": "ORD_PC_WILL_FAIL",
        "timestamp": "2026-12-09T10:13:00.000Z",
        "eventType": "subscription.plan_change_failed",
        "eventId": "ORD_PC_WILL_FAIL-failed",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_PC_WILL_FAIL",
            "orderStatus": "canceled",
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &pc_failed, now_ms)
            )
            .body(pc_failed)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let pc_status_after_fail: String =
        sqlx::query_scalar("SELECT status FROM billing_checkout_sessions WHERE id = $1")
            .bind(pc_row_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(pc_status_after_fail, "failed");

    // Cancel Alice's original subscription at newer timestamp (10:20 > 10:10), then verify
    // she can cleanly start a brand-new base plan checkout (NOT blocked by failed plan change)!
    let real_cancel_a = serde_json::to_vec(&json!({
        "id": "ORD_A4_TEAM",
        "timestamp": "2026-12-09T10:20:00.000Z",
        "eventType": "subscription.canceled",
        "eventId": "ORD_A4_TEAM-real-cancel",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A4_TEAM",
            "orderStatus": "canceled",
            "productId": "PROD_TEAM_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_a}"),
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &real_cancel_a, now_ms)
            )
            .body(real_cancel_a)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let fresh_ck = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_a}/billing/checkout"
        ))
        .bearer_auth(&tok_a)
        .json(&json!({ "plan_code": "business_monthly" }))
        .send()
        .await
        .unwrap();
    assert_eq!(fresh_ck.status(), StatusCode::OK);
    let fresh_ck_json: Value = fresh_ck.json().await.unwrap();
    assert_eq!(fresh_ck_json["plan_change"], false);

    // [High 4] Delayed `subscription.plan_changed` for an OLDER order (10:25) MUST NOT replace
    // a newer active base plan (10:30)!
    let act_biz = serde_json::to_vec(&json!({
        "id": "ORD_A4_NEW_BIZ",
        "timestamp": "2026-12-09T10:30:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_A4_NEW_BIZ",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A4_NEW_BIZ",
            "orderStatus": "active",
            "productId": "PROD_BIZ_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_a}"),
            "buyerEmail": "alice4@acme.dev",
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &act_biz, now_ms)
            )
            .body(act_biz)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let stale_plan_changed = serde_json::to_vec(&json!({
        "id": "ORD_A4_STALE_TEAM_CHANGE",
        "timestamp": "2026-12-09T10:25:00.000Z",
        "eventType": "subscription.plan_changed",
        "eventId": "ORD_A4_STALE_TEAM_CHANGE",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A4_STALE_TEAM_CHANGE",
            "orderStatus": "active",
            "productId": "PROD_TEAM_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_a}"),
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &stale_plan_changed, now_ms)
            )
            .body(stale_plan_changed)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let ov_still_biz: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_a}/billing"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_still_biz["plan_tier"], "business");
    assert_eq!(
        ov_still_biz["subscription"]["waffo_order_id"],
        "ORD_A4_NEW_BIZ"
    );
    assert_eq!(ov_still_biz["subscription"]["status"], "active");

    let stale_order_status: String = sqlx::query_scalar(
        "SELECT status FROM workspace_subscriptions WHERE waffo_order_id = 'ORD_A4_STALE_TEAM_CHANGE'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(stale_order_status, "replaced");

    // [High 5] `refund.succeeded`:
    //   (a) Partial goodwill refund preserves active Business subscription
    //   (b) Full refund on storage add-on removes the +100GB pack
    //   (c) Full refund on base Business subscription revokes access & downgrades quota to Free!
    let act_addon = serde_json::to_vec(&json!({
        "id": "ORD_A4_ADDON_REF",
        "timestamp": "2026-12-09T10:31:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_A4_ADDON_REF",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A4_ADDON_REF",
            "orderStatus": "active",
            "productId": "PROD_STORAGE_100",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_a}"),
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &act_addon, now_ms)
            )
            .body(act_addon)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let partial_refund = serde_json::to_vec(&json!({
        "id": "REF_PARTIAL_1",
        "timestamp": "2026-12-09T10:32:00.000Z",
        "eventType": "refund.succeeded",
        "eventId": "REF_PARTIAL_1",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A4_NEW_BIZ",
            "orderStatus": "active",
            "currency": "USD",
            "refundedAmount": "10.00",
            "originalChargedAmount": "99.00"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &partial_refund, now_ms)
            )
            .body(partial_refund)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let ov_after_partial: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_a}/billing"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_after_partial["plan_tier"], "business");
    assert_eq!(ov_after_partial["usage"]["extra_storage_packs"], 1);

    let full_addon_refund = serde_json::to_vec(&json!({
        "id": "REF_ADDON_FULL",
        "timestamp": "2026-12-09T10:33:00.000Z",
        "eventType": "refund.succeeded",
        "eventId": "REF_ADDON_FULL",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A4_ADDON_REF",
            "orderStatus": "completed",
            "currency": "USD",
            "refundedAmount": "5.00",
            "originalChargedAmount": "5.00"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &full_addon_refund, now_ms)
            )
            .body(full_addon_refund)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let full_biz_refund = serde_json::to_vec(&json!({
        "id": "REF_BIZ_FULL",
        "timestamp": "2026-12-09T10:34:00.000Z",
        "eventType": "refund.succeeded",
        "eventId": "REF_BIZ_FULL",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_A4_NEW_BIZ",
            "orderStatus": "completed",
            "currency": "USD",
            "refundedAmount": "99.00",
            "originalChargedAmount": "99.00"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &full_biz_refund, now_ms)
            )
            .body(full_biz_refund)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let ov_after_full_refund: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws_a}/billing"))
        .bearer_auth(&tok_a)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_after_full_refund["plan_tier"], "free");
    assert_eq!(ov_after_full_refund["usage"]["extra_storage_packs"], 0);
    assert_eq!(
        ov_after_full_refund["usage"]["max_upload_bytes"],
        20_i64 * 1024 * 1024
    );

    // [High 6 continued] Switch Domain 11 to `prod` (clearing local key) ->
    //   - `/v1/billing/webhooks/waffo-local` returns 404 Not Found
    //   - `process_waffo_webhook(..., use_local_key=true)` returns Forbidden
    //   - `api::router` built with `app_env = "production"` does NOT even register `waffo-local`!
    cfg["environment"] = json!("prod");
    cfg["local_webhook_public_key"] = json!("");
    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/config/billing"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "expected_version": 2,
                "config_public": cfg,
                "secrets": {},
                "reason": "Switch to prod without local webhook key",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let forged_local_evt = serde_json::to_vec(&json!({
        "id": "ORD_FORGED_LOCAL",
        "timestamp": "2026-12-09T10:40:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_FORGED_LOCAL",
        "storeId": TEST_STORE_ID,
        "mode": "prod",
        "data": {
            "orderId": "ORD_FORGED_LOCAL",
            "orderStatus": "active",
            "productId": "PROD_BIZ_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_b}"),
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    let local_sig = sign_webhook_header(&local_kp, &forged_local_evt, now_ms);
    let local_http_res = http
        .post(format!("{public_base}/v1/billing/webhooks/waffo-local"))
        .header("X-Waffo-Signature", &local_sig)
        .body(forged_local_evt.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(local_http_res.status(), StatusCode::NOT_FOUND);

    let mut prod_cfg_with_leaked_local = state.runtime.load().billing.clone();
    prod_cfg_with_leaked_local.local_webhook_public_key = local_pub_pem.clone();
    let direct_local_res = billing::process_waffo_webhook(
        &db.pool,
        &forged_local_evt,
        Some(&local_sig),
        &prod_cfg_with_leaked_local,
        true,
        now_ms,
    )
    .await;
    assert!(matches!(
        direct_local_res,
        Err(oarchat_server::error::ApiError::Forbidden)
    ));

    // Also verify `app_env = "production"` does NOT mount `/v1/billing/webhooks/waffo-local` at all.
    let mut prod_env_state = state.clone();
    prod_env_state.app_env = "production".to_string();
    let prod_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let prod_base = format!("http://{}", prod_listener.local_addr().unwrap());
    let prod_router = api::router(prod_env_state);
    tokio::spawn(async move {
        let _ = axum::serve(
            prod_listener,
            prod_router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    let prod_route_res = http
        .post(format!("{prod_base}/v1/billing/webhooks/waffo-local"))
        .header("X-Waffo-Signature", &local_sig)
        .body(forged_local_evt)
        .send()
        .await
        .unwrap();
    assert_eq!(prod_route_res.status(), StatusCode::NOT_FOUND);

    // Ensure Bob's workspace was NOT touched by any forged local webhook.
    let bob_plan_after: Option<String> =
        sqlx::query_scalar("SELECT plan_tier FROM workspace_quotas WHERE workspace_id = $1")
            .bind(ws_b_uuid)
            .fetch_optional(&db.pool)
            .await
            .unwrap();
    assert_ne!(bob_plan_after.as_deref(), Some("business"));
}

#[tokio::test]
async fn waffo_billing_round4_plan_change_terminal_failed_and_refund_concurrency() {
    let db = TestDb::new().await;
    let files_dir = tempfile::tempdir().unwrap();
    let storage = Arc::new(LocalStorage::new(files_dir.path().to_path_buf()));
    let (hub, _) = broadcast::channel(256);
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);

    let public_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let public_base = format!("http://{}", public_listener.local_addr().unwrap());
    let admin_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let admin_base = format!("http://{}", admin_listener.local_addr().unwrap());

    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let seed = BootstrapSeed {
        app_env: "development".to_string(),
        fallback_jwt_secret: TEST_JWT_SECRET.to_string(),
        app_base_url: public_base.clone(),
        public_api_base_url: public_base.clone(),
        mail_transport: MailTransport::Log,
        mail_from: "OarChat <noreply@oarchat.local>".to_string(),
        oauth: OAuthConfig::default(),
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
        hub,
        storage,
        public_base.clone(),
        false,
        OAuthConfig::default(),
        shutdown_rx,
    )
    .with_files_dir(files_dir.path().to_path_buf())
    .with_public_api_base_url(public_base.clone())
    .with_runtime(runtime, crypto, "development".to_string());

    let pub_app = api::router(state.clone());
    let adm_app = ops_web::router(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(
            public_listener,
            pub_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    tokio::spawn(async move {
        let _ = axum::serve(
            admin_listener,
            adm_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let (merchant_priv_pem, _merchant_pub_pem, _merchant_kp, merchant_pub_pkcs1) =
        generate_ephemeral_rsa_keypair();
    let (_wh_priv_pem, wh_pub_pem, wh_kp, _wh_pub_pkcs1) = generate_ephemeral_rsa_keypair();
    let (mock_waffo_url, _mock_calls, _fail_session_token) =
        spawn_mock_waffo(merchant_pub_pkcs1).await;

    ops_web::upsert_admin_operator(
        &db.pool,
        "ops5@oarchat.local",
        "Ops Owner",
        "SuperSecret123!",
        "owner",
    )
    .await
    .unwrap();
    let ops_http = reqwest::Client::new();
    let login_res = ops_http
        .post(format!("{admin_base}/ops/v1/auth/login"))
        .json(&json!({ "email": "ops5@oarchat.local", "password": "SuperSecret123!" }))
        .send()
        .await
        .unwrap();
    let session_cookie = login_res
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|v| v.to_str().ok()?.split(';').next().map(str::to_owned))
        .unwrap();
    let csrf = login_res.json::<Value>().await.unwrap()["csrf_token"]
        .as_str()
        .unwrap()
        .to_string();

    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/config/billing"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "expected_version": 1,
                "config_public": {
                    "enabled": true,
                    "provider": "waffo",
                    "environment": "test",
                    "api_base_url": mock_waffo_url,
                    "merchant_id": TEST_MERCHANT_ID,
                    "store_id": TEST_STORE_ID,
                    "currency": "USD",
                    "team_monthly_product_id": "PROD_TEAM_M",
                    "team_yearly_product_id": "PROD_TEAM_Y",
                    "business_monthly_product_id": "PROD_BIZ_M",
                    "business_yearly_product_id": "PROD_BIZ_Y",
                    "storage_pack_100gb_product_id": "PROD_STORAGE_100",
                    "founding_coupon_id": "CPN_FOUNDING100",
                    "founding_lock_cap": 100,
                    "extra_storage_pack_gb": 100,
                    "webhook_public_key": wh_pub_pem,
                    "local_webhook_public_key": "",
                    "checkout_success_url": "https://app.oarchat.com/#/settings/billing?checkout=success",
                },
                "secrets": { "waffo_private_key": merchant_priv_pem },
                "reason": "Configure test billing for round4",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let http = reqwest::Client::new();
    let reg = register_verified_user(
        &http,
        &db.pool,
        &public_base,
        "alice5@acme.dev",
        "Password123!",
        "Alice5",
    )
    .await;
    let tok = reg["token"].as_str().unwrap().to_string();
    let ws = reg["workspaces"][0]["id"].as_str().unwrap().to_string();
    let now_ms = Utc::now().timestamp_millis();

    // Activate initial Cloud Team monthly subscription `ORD_R4_1`.
    let act1 = serde_json::to_vec(&json!({
        "id": "ORD_R4_1",
        "timestamp": "2026-12-09T11:00:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_R4_1",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_R4_1",
            "orderStatus": "active",
            "productId": "PROD_TEAM_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws}"),
            "buyerEmail": "alice5@acme.dev",
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &act1, now_ms)
            )
            .body(act1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // [High 1] Plan-change checkout completes (`checkout.completed`), BEFORE `subscription.plan_changed`
    // inserts the new subscription row -> subsequent plan-change checkout MUST return 409!
    let pc_res: Value = http
        .post(format!("{public_base}/v1/workspaces/{ws}/billing/checkout"))
        .bearer_auth(&tok)
        .json(&json!({ "plan_code": "business_monthly" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pc_res["plan_change"], true);
    let pc_sid = pc_res["session_id"].as_str().unwrap().to_string();

    let pc_completed_evt = serde_json::to_vec(&json!({
        "id": pc_sid,
        "timestamp": "2026-12-09T11:01:00.000Z",
        "eventType": "checkout.completed",
        "eventId": pc_sid,
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": { "sessionId": pc_sid, "orderId": "ORD_R4_2" }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &pc_completed_evt, now_ms)
            )
            .body(pc_completed_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Both same target AND different target MUST be blocked with 409 checkout_already_in_progress!
    for code in ["business_monthly", "team_yearly"] {
        let blocked = http
            .post(format!("{public_base}/v1/workspaces/{ws}/billing/checkout"))
            .bearer_auth(&tok)
            .json(&json!({ "plan_code": code }))
            .send()
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::CONFLICT);
        assert_eq!(
            blocked.json::<Value>().await.unwrap()["code"],
            "checkout_already_in_progress"
        );
    }

    // Once `subscription.plan_changed` lands for ORD_R4_2, a LATER plan change (ORD_R4_2 -> team_yearly)
    // MUST succeed (not falsely blocked by ORD_R4_2's own settled checkout row)!
    let pc_settled_evt = serde_json::to_vec(&json!({
        "id": "ORD_R4_2",
        "timestamp": "2026-12-09T11:02:00.000Z",
        "eventType": "subscription.plan_changed",
        "eventId": "ORD_R4_2",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_R4_2",
            "orderStatus": "active",
            "productId": "PROD_BIZ_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws}"),
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &pc_settled_evt, now_ms)
            )
            .body(pc_settled_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // [Medium 1] `failed` is strictly terminal for checkout sessions:
    //   Start plan change `pc_fail`, deliver `subscription.plan_change_failed` FIRST,
    //   then deliver delayed `checkout.completed` AND delayed `subscription.plan_change_scheduled` ->
    //   session MUST stay `failed`, and `pending_plan_tier` MUST stay NULL!
    let pc_fail_res: Value = http
        .post(format!("{public_base}/v1/workspaces/{ws}/billing/checkout"))
        .bearer_auth(&tok)
        .json(&json!({ "plan_code": "team_yearly" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pc_fail_res["plan_change"], true);
    let pc_fail_sid = pc_fail_res["session_id"].as_str().unwrap().to_string();
    let pc_fail_row_id: Uuid =
        sqlx::query_scalar("SELECT id FROM billing_checkout_sessions WHERE waffo_session_id = $1")
            .bind(&pc_fail_sid)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    let pc_fail_first = serde_json::to_vec(&json!({
        "id": "ORD_R4_FAILED_PC",
        "timestamp": "2026-12-09T11:05:00.000Z",
        "eventType": "subscription.plan_change_failed",
        "eventId": "ORD_R4_FAILED_PC-failed",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_R4_FAILED_PC",
            "orderStatus": "canceled",
            "orderMetadata": {
                "workspace_id": ws,
                "checkout_session_id": pc_fail_row_id.to_string(),
                "kind": "plan",
                "plan_tier": "team",
                "billing_period": "yearly"
            },
            "currency": "USD",
            "billingPeriod": "yearly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &pc_fail_first, now_ms)
            )
            .body(pc_fail_first)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Delayed `checkout.completed` for the already-failed session MUST be ignored!
    let late_ck_completed = serde_json::to_vec(&json!({
        "id": pc_fail_sid,
        "timestamp": "2026-12-09T11:04:00.000Z",
        "eventType": "checkout.completed",
        "eventId": format!("{pc_fail_sid}-late-completed"),
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": { "sessionId": pc_fail_sid, "orderId": "ORD_R4_FAILED_PC" }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &late_ck_completed, now_ms)
            )
            .body(late_ck_completed)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Delayed `subscription.plan_change_scheduled` for the already-failed session MUST be ignored!
    let late_sched = serde_json::to_vec(&json!({
        "id": "ORD_R4_FAILED_PC",
        "timestamp": "2026-12-09T11:04:30.000Z",
        "eventType": "subscription.plan_change_scheduled",
        "eventId": "ORD_R4_FAILED_PC-late-sched",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_R4_FAILED_PC",
            "orderStatus": "pending",
            "orderMetadata": {
                "workspace_id": ws,
                "checkout_session_id": pc_fail_row_id.to_string(),
                "kind": "plan",
                "plan_tier": "team",
                "billing_period": "yearly"
            },
            "productMetadata": {},
            "currency": "USD",
            "billingPeriod": "yearly",
            "planChange": { "effectiveDate": "2027-01-09T00:00:00.000Z" }
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &late_sched, now_ms)
            )
            .body(late_sched)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let fail_session_status: String =
        sqlx::query_scalar("SELECT status FROM billing_checkout_sessions WHERE id = $1")
            .bind(pc_fail_row_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(fail_session_status, "failed");

    let ov_after_late_sched: Value = http
        .get(format!("{public_base}/v1/workspaces/{ws}/billing"))
        .bearer_auth(&tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        ov_after_late_sched["subscription"]["pending_plan_tier"].is_null(),
        "delayed plan_change_scheduled must not resurrect pending_plan_tier after failure"
    );

    // [Medium 2] Concurrent `refund.succeeded` vs `subscription.canceled` / `subscription.plan_changed`
    // stress test: both acquire locks in strict `workspaces -> workspace_subscriptions` order, so
    // ZERO PostgreSQL deadlocks (500) may ever occur across repeated concurrent races!
    for round in 0..12_u32 {
        let ord_id = format!("ORD_R4_CONC_{round}");
        let ts_base = format!("2026-12-09T12:{:02}:00.000Z", round);
        let ts_race = format!("2026-12-09T12:{:02}:30.000Z", round);

        let act_evt = serde_json::to_vec(&json!({
            "id": ord_id,
            "timestamp": ts_base,
            "eventType": "subscription.activated",
            "eventId": ord_id,
            "storeId": TEST_STORE_ID,
            "mode": "test",
            "data": {
                "orderId": ord_id,
                "orderStatus": "active",
                "productId": "PROD_BIZ_M",
                "merchantProvidedBuyerIdentity": format!("ws_{ws}"),
                "currency": "USD",
                "billingPeriod": "monthly"
            }
        }))
        .unwrap();
        assert_eq!(
            http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
                .header(
                    "X-Waffo-Signature",
                    sign_webhook_header(&wh_kp, &act_evt, now_ms)
                )
                .body(act_evt)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );

        let refund_evt = serde_json::to_vec(&json!({
            "id": format!("REF_CONC_{round}"),
            "timestamp": ts_race,
            "eventType": "refund.succeeded",
            "eventId": format!("REF_CONC_{round}"),
            "storeId": TEST_STORE_ID,
            "mode": "test",
            "data": {
                "orderId": ord_id,
                "orderStatus": "refunded",
                "currency": "USD",
                "refundedAmount": "99.00",
                "originalChargedAmount": "99.00"
            }
        }))
        .unwrap();
        let peer_evt = if round % 2 == 0 {
            serde_json::to_vec(&json!({
                "id": ord_id,
                "timestamp": ts_race,
                "eventType": "subscription.canceled",
                "eventId": format!("{ord_id}-cancel"),
                "storeId": TEST_STORE_ID,
                "mode": "test",
                "data": {
                    "orderId": ord_id,
                    "orderStatus": "canceled",
                    "productId": "PROD_BIZ_M",
                    "merchantProvidedBuyerIdentity": format!("ws_{ws}"),
                    "currency": "USD",
                    "billingPeriod": "monthly"
                }
            }))
            .unwrap()
        } else {
            serde_json::to_vec(&json!({
                "id": format!("ORD_R4_CONC_UP_{round}"),
                "timestamp": ts_race,
                "eventType": "subscription.plan_changed",
                "eventId": format!("ORD_R4_CONC_UP_{round}"),
                "storeId": TEST_STORE_ID,
                "mode": "test",
                "data": {
                    "orderId": format!("ORD_R4_CONC_UP_{round}"),
                    "orderStatus": "active",
                    "productId": "PROD_TEAM_Y",
                    "merchantProvidedBuyerIdentity": format!("ws_{ws}"),
                    "currency": "USD",
                    "billingPeriod": "yearly"
                }
            }))
            .unwrap()
        };

        let sig_ref = sign_webhook_header(&wh_kp, &refund_evt, now_ms);
        let sig_peer = sign_webhook_header(&wh_kp, &peer_evt, now_ms);
        let url = format!("{public_base}/v1/billing/webhooks/waffo");
        let (r1, r2) = tokio::join!(
            http.post(&url)
                .header("X-Waffo-Signature", sig_ref)
                .body(refund_evt)
                .send(),
            http.post(&url)
                .header("X-Waffo-Signature", sig_peer)
                .body(peer_evt)
                .send(),
        );
        assert_eq!(
            r1.unwrap().status(),
            StatusCode::OK,
            "concurrent refund.succeeded deadlocked/failed in round {round}"
        );
        assert_eq!(
            r2.unwrap().status(),
            StatusCode::OK,
            "concurrent subscription webhook deadlocked/failed in round {round}"
        );
    }

    // [Round 5 High] Full refund of origin plan while a `plan_change` checkout is scheduled/completed
    // MUST mark that unsettled `plan_change` session `failed` (and clear reserved Founding claims),
    // AND a delayed `plan_change_scheduled` arriving AFTER the refund MUST NOT resurrect it!
    let reg_c = register_verified_user(
        &http,
        &db.pool,
        &public_base,
        "carol5@acme.dev",
        "Password123!",
        "Carol5",
    )
    .await;
    let tok_c = reg_c["token"].as_str().unwrap().to_string();
    let ws_c = reg_c["workspaces"][0]["id"].as_str().unwrap().to_string();
    let ws_c_uuid = Uuid::parse_str(&ws_c).unwrap();

    // Ordering 1: active plan B -> plan_change C (founding_lock or standard) scheduled/completed
    // -> full refund of origin plan B -> C closed `failed` -> user can immediately buy fresh plan!
    let act_b = serde_json::to_vec(&json!({
        "id": "ORD_C_ORIG_B",
        "timestamp": "2026-12-09T13:00:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_C_ORIG_B",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_C_ORIG_B",
            "orderStatus": "active",
            "productId": "PROD_BIZ_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_c}"),
            "buyerEmail": "carol5@acme.dev",
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &act_b, now_ms)
            )
            .body(act_b)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let pc_c_res: Value = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_c}/billing/checkout"
        ))
        .bearer_auth(&tok_c)
        .json(&json!({ "plan_code": "team_founding" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(pc_c_res["plan_change"], true);
    let pc_c_sid = pc_c_res["session_id"].as_str().unwrap().to_string();
    let pc_c_row_id: Uuid =
        sqlx::query_scalar("SELECT id FROM billing_checkout_sessions WHERE waffo_session_id = $1")
            .bind(&pc_c_sid)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    // `plan_change_scheduled` marks session C `completed` with `ORD_C_SCHED_NEW` (no subscription row yet).
    let pc_c_sched = serde_json::to_vec(&json!({
        "id": "ORD_C_SCHED_NEW",
        "timestamp": "2026-12-09T13:01:00.000Z",
        "eventType": "subscription.plan_change_scheduled",
        "eventId": "ORD_C_SCHED_NEW-sched",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_C_SCHED_NEW",
            "orderStatus": "pending",
            "orderMetadata": {
                "workspace_id": ws_c,
                "checkout_session_id": pc_c_row_id.to_string(),
                "kind": "plan",
                "plan_tier": "team",
                "billing_period": "monthly"
            },
            "productMetadata": {},
            "currency": "USD",
            "billingPeriod": "monthly",
            "planChange": { "effectiveDate": "2027-01-09T00:00:00.000Z" }
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &pc_c_sched, now_ms)
            )
            .body(pc_c_sched)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Full refund on origin plan B (`ORD_C_ORIG_B`)!
    let refund_b = serde_json::to_vec(&json!({
        "id": "REF_C_ORIG_B",
        "timestamp": "2026-12-09T13:02:00.000Z",
        "eventType": "refund.succeeded",
        "eventId": "REF_C_ORIG_B",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_C_ORIG_B",
            "orderStatus": "refunded",
            "currency": "USD",
            "refundedAmount": "99.00",
            "originalChargedAmount": "99.00"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &refund_b, now_ms)
            )
            .body(refund_b)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Session C MUST now be `failed` and its `reserved` Founding Lock claim cleared!
    let pc_c_status: String =
        sqlx::query_scalar("SELECT status FROM billing_checkout_sessions WHERE id = $1")
            .bind(pc_c_row_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(pc_c_status, "failed");
    let reserved_claims_c: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM billing_founding_claims
         WHERE workspace_id = $1 AND status = 'reserved'",
    )
    .bind(ws_c_uuid)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(reserved_claims_c, 0);

    // Carol can now immediately place a fresh base checkout (NOT wedged by Guard 1)!
    let fresh_after_refund = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_c}/billing/checkout"
        ))
        .bearer_auth(&tok_c)
        .json(&json!({ "plan_code": "team_monthly" }))
        .send()
        .await
        .unwrap();
    assert_eq!(fresh_after_refund.status(), StatusCode::OK);
    let fresh_after_refund_json: Value = fresh_after_refund.json().await.unwrap();
    assert_eq!(fresh_after_refund_json["plan_change"], false);
    // Expire that fresh session cleanly before testing Ordering 2.
    sqlx::query(
        "UPDATE billing_checkout_sessions SET status = 'expired' WHERE waffo_session_id = $1",
    )
    .bind(fresh_after_refund_json["session_id"].as_str().unwrap())
    .execute(&db.pool)
    .await
    .unwrap();

    // Ordering 2: active plan B2 -> open plan_change C2 -> full refund of B2 arrives FIRST
    // -> delayed `plan_change_scheduled` for C2 arrives AFTER -> C2 MUST stay `failed` and
    // Carol MUST still be able to place a new base checkout immediately!
    let act_b2 = serde_json::to_vec(&json!({
        "id": "ORD_C_ORIG_B2",
        "timestamp": "2026-12-09T13:10:00.000Z",
        "eventType": "subscription.activated",
        "eventId": "ORD_C_ORIG_B2",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_C_ORIG_B2",
            "orderStatus": "active",
            "productId": "PROD_BIZ_M",
            "merchantProvidedBuyerIdentity": format!("ws_{ws_c}"),
            "buyerEmail": "carol5@acme.dev",
            "currency": "USD",
            "billingPeriod": "monthly"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &act_b2, now_ms)
            )
            .body(act_b2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let pc_c2_res: Value = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_c}/billing/checkout"
        ))
        .bearer_auth(&tok_c)
        .json(&json!({ "plan_code": "team_yearly" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let pc_c2_sid = pc_c2_res["session_id"].as_str().unwrap().to_string();
    let pc_c2_row_id: Uuid =
        sqlx::query_scalar("SELECT id FROM billing_checkout_sessions WHERE waffo_session_id = $1")
            .bind(&pc_c2_sid)
            .fetch_one(&db.pool)
            .await
            .unwrap();

    let refund_b2 = serde_json::to_vec(&json!({
        "id": "REF_C_ORIG_B2",
        "timestamp": "2026-12-09T13:11:00.000Z",
        "eventType": "refund.succeeded",
        "eventId": "REF_C_ORIG_B2",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_C_ORIG_B2",
            "orderStatus": "refunded",
            "currency": "USD",
            "refundedAmount": "99.00",
            "originalChargedAmount": "99.00"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &refund_b2, now_ms)
            )
            .body(refund_b2)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Delayed `plan_change_scheduled` arrives AFTER origin B2 was refunded!
    let late_pc_c2_sched = serde_json::to_vec(&json!({
        "id": "ORD_C_SCHED_NEW_2",
        "timestamp": "2026-12-09T13:10:30.000Z",
        "eventType": "subscription.plan_change_scheduled",
        "eventId": "ORD_C_SCHED_NEW_2-late-sched",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_C_SCHED_NEW_2",
            "orderStatus": "pending",
            "orderMetadata": {
                "workspace_id": ws_c,
                "checkout_session_id": pc_c2_row_id.to_string(),
                "kind": "plan",
                "plan_tier": "team",
                "billing_period": "yearly"
            },
            "productMetadata": {},
            "currency": "USD",
            "billingPeriod": "yearly",
            "planChange": { "effectiveDate": "2027-01-09T00:00:00.000Z" }
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &late_pc_c2_sched, now_ms)
            )
            .body(late_pc_c2_sched)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let pc_c2_status: String =
        sqlx::query_scalar("SELECT status FROM billing_checkout_sessions WHERE id = $1")
            .bind(pc_c2_row_id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(pc_c2_status, "failed");

    let fresh_after_late_sched = http
        .post(format!(
            "{public_base}/v1/workspaces/{ws_c}/billing/checkout"
        ))
        .bearer_auth(&tok_c)
        .json(&json!({ "plan_code": "team_monthly" }))
        .send()
        .await
        .unwrap();
    assert_eq!(fresh_after_late_sched.status(), StatusCode::OK);
}

#[tokio::test]
async fn wave1_dual_track_lifecycle_skus_grace_cleanup_and_sponsored() {
    let db = TestDb::new().await;
    let files_dir = tempfile::tempdir().unwrap();
    let storage = Arc::new(LocalStorage::new(files_dir.path().to_path_buf()));
    let (hub, _) = broadcast::channel(256);
    let (_shutdown_tx, shutdown_rx) = watch::channel(false);

    let public_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let public_base = format!("http://{}", public_listener.local_addr().unwrap());
    let admin_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let admin_base = format!("http://{}", admin_listener.local_addr().unwrap());

    let crypto = ConfigCrypto::new(TEST_MASTER_KEY);
    let seed = BootstrapSeed {
        app_env: "development".to_string(),
        fallback_jwt_secret: TEST_JWT_SECRET.to_string(),
        app_base_url: public_base.clone(),
        public_api_base_url: public_base.clone(),
        mail_transport: MailTransport::Log,
        mail_from: "OarChat <noreply@oarchat.local>".to_string(),
        oauth: OAuthConfig::default(),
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
        hub,
        storage.clone(),
        public_base.clone(),
        false,
        OAuthConfig::default(),
        shutdown_rx,
    )
    .with_files_dir(files_dir.path().to_path_buf())
    .with_public_api_base_url(public_base.clone())
    .with_runtime(runtime, crypto, "development".to_string());

    let pub_app = api::router(state.clone());
    let adm_app = ops_web::router(state.clone());
    tokio::spawn(async move {
        let _ = axum::serve(
            public_listener,
            pub_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });
    tokio::spawn(async move {
        let _ = axum::serve(
            admin_listener,
            adm_app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await;
    });

    let (merchant_priv_pem, _merchant_pub_pem, _merchant_kp, merchant_pub_pkcs1) =
        generate_ephemeral_rsa_keypair();
    let (_wh_priv_pem, wh_pub_pem, wh_kp, _wh_pub_pkcs1) = generate_ephemeral_rsa_keypair();
    let (mock_waffo_url, _mock_calls, _fail_tok) = spawn_mock_waffo(merchant_pub_pkcs1).await;

    ops_web::upsert_admin_operator(
        &db.pool,
        "ops-wave1@oarchat.local",
        "Wave1 Ops",
        "SuperSecret123!",
        "owner",
    )
    .await
    .unwrap();
    let ops_http = reqwest::Client::new();
    let login_res = ops_http
        .post(format!("{admin_base}/ops/v1/auth/login"))
        .json(&json!({ "email": "ops-wave1@oarchat.local", "password": "SuperSecret123!" }))
        .send()
        .await
        .unwrap();
    assert_eq!(login_res.status(), StatusCode::OK);
    let session_cookie = login_res
        .headers()
        .get_all("set-cookie")
        .iter()
        .find_map(|v| v.to_str().ok()?.split(';').next().map(str::to_owned))
        .unwrap();
    let csrf = login_res.json::<Value>().await.unwrap()["csrf_token"]
        .as_str()
        .unwrap()
        .to_string();

    // 1. Configure ALL 12 Waffo SKUs + small founding cap (= 2) + enable 14-day cloud trial enforcement
    let billing_cfg_pub = json!({
        "enabled": true,
        "provider": "waffo",
        "environment": "test",
        "api_base_url": mock_waffo_url,
        "merchant_id": TEST_MERCHANT_ID,
        "store_id": TEST_STORE_ID,
        "currency": "USD",
        "team_monthly_product_id": "PROD_TEAM_M",
        "team_yearly_product_id": "PROD_TEAM_Y",
        "team_founding_yearly_product_id": "PROD_FOUNDING_Y",
        "founding_coupon_id": "CPN_FOUNDING_M",
        "founding_yearly_coupon_id": "CPN_FOUNDING_Y",
        "business_monthly_product_id": "PROD_BIZ_M",
        "business_yearly_product_id": "PROD_BIZ_Y",
        "storage_pack_100gb_product_id": "PROD_ST_100M",
        "storage_pack_100gb_yearly_product_id": "PROD_ST_100Y",
        "storage_pack_500gb_monthly_product_id": "PROD_ST_500M",
        "self_hosted_pro_monthly_product_id": "PROD_SH_PRO_M",
        "self_hosted_pro_yearly_product_id": "PROD_SH_PRO_Y",
        "self_hosted_business_yearly_product_id": "PROD_SH_BIZ_Y",
        "founding_lock_cap": 2,
        "extra_storage_pack_gb": 100,
        "webhook_public_key": wh_pub_pem,
        "local_webhook_public_key": "",
        "checkout_success_url": "https://app.oarchat.com/#/settings/billing?checkout=success",
    });
    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/config/billing"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "expected_version": 1,
                "config_public": billing_cfg_pub,
                "secrets": { "waffo_private_key": merchant_priv_pem },
                "reason": "Configure Wave 1 full Waffo SKU catalog",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    assert_eq!(
        ops_http
            .put(format!("{admin_base}/ops/v1/config/plans"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({
                "expected_version": 1,
                "config_public": {
                    "cloud_trial_enforced": true,
                    "trial_days": 14,
                    "trial_storage_gb": 10,
                    "trial_max_file_mb": 250,
                    "trial_invite_daily_limit": 20,
                    "grace_period_days": 7,
                    "frozen_cleanup_warn_days": 83,
                    "frozen_cleanup_purge_days": 90,
                    "free": { "seats": null, "storage_gb": 5, "max_file_mb": 20, "webhooks": 5 },
                    "team": { "seats": null, "storage_gb": 100, "max_file_mb": 250, "webhooks": 50 },
                    "business": { "seats": null, "storage_gb": 500, "max_file_mb": 500, "webhooks": 200 }
                },
                "secrets": {},
                "reason": "Enable 14-day cloud trial and read-only freeze",
            }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // 2. Register Bob: new workspace automatically enters 14d `trialing` with Team features + 10GB storage + 250MB upload
    let http = reqwest::Client::new();
    let bob = register_verified_user(
        &http,
        &db.pool,
        &public_base,
        "bob@trial.dev",
        "Password123!",
        "Bob",
    )
    .await;
    let bob_tok = bob["token"].as_str().unwrap().to_string();
    let bob_ws = bob["workspaces"][0]["id"].as_str().unwrap().to_string();
    let bob_ws_uuid = Uuid::parse_str(&bob_ws).unwrap();

    let ov_trial: Value = http
        .get(format!("{public_base}/v1/workspaces/{bob_ws}/billing"))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_trial["lifecycle_status"], "trialing");
    assert_eq!(ov_trial["plan_tier"], "team");
    assert!(ov_trial["trial_ends_at"].as_str().is_some());
    assert_eq!(ov_trial["trial_invite_daily_limit"], 20);
    assert_eq!(
        ov_trial["usage"]["storage_quota_bytes"],
        10 * 1024 * 1024 * 1024_i64
    );
    assert_eq!(ov_trial["usage"]["max_upload_bytes"], 250 * 1024 * 1024_i64);
    assert_eq!(ov_trial["usage"]["webhook_limit"], 50);

    // Verify all cloud SKUs appear in `offers` with accurate prices & storage packs
    let offers = ov_trial["offers"].as_array().unwrap();
    let find_offer = |code: &str| offers.iter().find(|o| o["code"] == code).expect(code);
    assert_eq!(find_offer("team_founding")["price_display"], "19.00");
    assert_eq!(
        find_offer("team_founding_yearly")["price_display"],
        "199.00"
    );
    assert_eq!(find_offer("team_founding_yearly")["available"], true);
    assert_eq!(find_offer("team_monthly")["price_display"], "29.00");
    assert_eq!(find_offer("team_yearly")["price_display"], "288.00");
    assert_eq!(find_offer("business_monthly")["price_display"], "99.00");
    assert_eq!(find_offer("business_yearly")["price_display"], "948.00");
    assert_eq!(find_offer("storage_100gb_monthly")["price_display"], "5.00");
    assert_eq!(find_offer("storage_100gb_yearly")["price_display"], "50.00");
    assert_eq!(
        find_offer("storage_500gb_monthly")["price_display"],
        "20.00"
    );
    assert_eq!(find_offer("storage_500gb_monthly")["storage_packs"], 5);
    assert_eq!(
        find_offer("self_hosted_pro_monthly")["price_display"],
        "19.00"
    );
    assert_eq!(
        find_offer("self_hosted_pro_yearly")["price_display"],
        "199.00"
    );
    assert_eq!(
        find_offer("self_hosted_business_yearly")["price_display"],
        "790.00"
    );

    // 3. Trial 20/day external email invite limit (20 pass, 21st returns 403 `trial_invite_daily_limit_exceeded`)
    let batch20: Vec<String> = (1..=20).map(|i| format!("guest{i}@example.org")).collect();
    let inv20_res = http
        .post(format!(
            "{public_base}/v1/workspaces/{bob_ws}/invites/email"
        ))
        .bearer_auth(&bob_tok)
        .json(&json!({ "emails": batch20, "role": "member" }))
        .send()
        .await
        .unwrap();
    assert_eq!(inv20_res.status(), StatusCode::OK);
    assert_eq!(
        inv20_res.json::<Value>().await.unwrap()["sent"]
            .as_array()
            .unwrap()
            .len(),
        20
    );

    let inv21_res = http
        .post(format!(
            "{public_base}/v1/workspaces/{bob_ws}/invites/email"
        ))
        .bearer_auth(&bob_tok)
        .json(&json!({ "emails": ["guest21@example.org"], "role": "member" }))
        .send()
        .await
        .unwrap();
    assert_eq!(inv21_res.status(), StatusCode::FORBIDDEN);
    let inv21_body: Value = inv21_res.json().await.unwrap();
    assert_eq!(inv21_body["code"], "trial_invite_daily_limit_exceeded");

    // Create a message & uploaded file during trial (for read/export & 90-day cleanup checks)
    let channels: Value = http
        .get(format!("{public_base}/v1/workspaces/{bob_ws}/channels"))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let bob_ch = channels[0]["id"].as_str().unwrap().to_string();
    let msg_res = http
        .post(format!("{public_base}/v1/channels/{bob_ch}/messages"))
        .bearer_auth(&bob_tok)
        .json(&json!({ "client_msg_id": Uuid::new_v4(), "text": "hello trial history" }))
        .send()
        .await
        .unwrap();
    assert!(
        msg_res.status().is_success(),
        "send message failed: {}",
        msg_res.status()
    );
    let bob_msg_id = msg_res.json::<Value>().await.unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let presign_res = http
        .post(format!("{public_base}/v1/files/presign"))
        .bearer_auth(&bob_tok)
        .json(&json!({
            "workspace_id": bob_ws,
            "name": "trial-doc.txt",
            "mime": "text/plain",
            "size": 11,
            "checksum": format!("{:x}", Sha256::digest(b"hello world")),
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(presign_res.status(), StatusCode::OK);
    let presign_json: Value = presign_res.json().await.unwrap();
    let bob_file_id = presign_json["file_id"].as_str().unwrap().to_string();
    let put_file_res = http
        .put(format!("{public_base}/v1/files/{bob_file_id}/content"))
        .bearer_auth(&bob_tok)
        .header("content-type", "text/plain")
        .body(b"hello world".to_vec())
        .send()
        .await
        .unwrap();
    assert!(put_file_res.status().is_success());

    // 4. Expire Bob's 14-day trial -> sweep freezes to `read_only_frozen` + queues `billing_trial_expired` mail
    sqlx::query("UPDATE workspace_quotas SET trial_ends_at = now() - interval '2 hours' WHERE workspace_id = $1")
        .bind(bob_ws_uuid)
        .execute(&db.pool)
        .await
        .unwrap();
    let sweep1 = billing::run_billing_lifecycle_sweep_for_state(&state)
        .await
        .unwrap();
    assert_eq!(sweep1.trials_frozen, 1);

    let trial_mail_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM mail_outbox WHERE kind = 'billing_trial_expired' AND email = 'bob@trial.dev'",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(trial_mail_cnt, 1);

    // Verify ALL core writes are intercepted with 403 `workspace_read_only_frozen`
    let assert_frozen = |st: StatusCode, body: &Value, label: &str| {
        assert_eq!(
            st,
            StatusCode::FORBIDDEN,
            "{label} should be 403 frozen, got {body}"
        );
        assert_eq!(
            body["code"], "workspace_read_only_frozen",
            "{label} error code mismatch: {body}"
        );
    };
    let r = http
        .post(format!("{public_base}/v1/channels/{bob_ch}/messages"))
        .bearer_auth(&bob_tok)
        .json(&json!({ "client_msg_id": Uuid::new_v4(), "text": "blocked" }))
        .send()
        .await
        .unwrap();
    assert_frozen(
        r.status(),
        &r.json::<Value>().await.unwrap(),
        "send message",
    );

    let r = http
        .patch(format!("{public_base}/v1/messages/{bob_msg_id}"))
        .bearer_auth(&bob_tok)
        .json(&json!({ "text": "edited" }))
        .send()
        .await
        .unwrap();
    assert_frozen(
        r.status(),
        &r.json::<Value>().await.unwrap(),
        "edit message",
    );

    let r = http
        .delete(format!("{public_base}/v1/messages/{bob_msg_id}"))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap();
    assert_frozen(
        r.status(),
        &r.json::<Value>().await.unwrap(),
        "delete message",
    );

    let r = http
        .post(format!("{public_base}/v1/messages/{bob_msg_id}/reactions"))
        .bearer_auth(&bob_tok)
        .json(&json!({ "emoji": "👍" }))
        .send()
        .await
        .unwrap();
    assert_frozen(
        r.status(),
        &r.json::<Value>().await.unwrap(),
        "toggle reaction",
    );

    let r = http
        .post(format!("{public_base}/v1/workspaces/{bob_ws}/channels"))
        .bearer_auth(&bob_tok)
        .json(&json!({ "name": "blocked-ch", "kind": "public" }))
        .send()
        .await
        .unwrap();
    assert_frozen(
        r.status(),
        &r.json::<Value>().await.unwrap(),
        "create channel",
    );

    let r = http
        .post(format!("{public_base}/v1/channel_categories"))
        .bearer_auth(&bob_tok)
        .json(&json!({ "workspace_id": bob_ws, "name": "blocked-cat" }))
        .send()
        .await
        .unwrap();
    assert_frozen(
        r.status(),
        &r.json::<Value>().await.unwrap(),
        "create category",
    );

    let r = http.post(format!("{public_base}/v1/files/presign")).bearer_auth(&bob_tok)
        .json(&json!({ "workspace_id": bob_ws, "name": "blocked.txt", "mime": "text/plain", "size": 5, "checksum": "" })).send().await.unwrap();
    assert_frozen(r.status(), &r.json::<Value>().await.unwrap(), "upload file");

    let r = http
        .post(format!("{public_base}/v1/workspaces/{bob_ws}/invites"))
        .bearer_auth(&bob_tok)
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_frozen(
        r.status(),
        &r.json::<Value>().await.unwrap(),
        "create invite",
    );

    let r = http
        .post(format!("{public_base}/v1/channels/{bob_ch}/webhooks"))
        .bearer_auth(&bob_tok)
        .json(&json!({ "name": "blocked-hook" }))
        .send()
        .await
        .unwrap();
    assert_frozen(
        r.status(),
        &r.json::<Value>().await.unwrap(),
        "create webhook",
    );

    // Verify READS, SEARCH, FULL DATA EXPORT, and BILLING CHECKOUT remain open in `read_only_frozen`!
    assert_eq!(
        http.get(format!("{public_base}/v1/channels/{bob_ch}/messages"))
            .bearer_auth(&bob_tok)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        http.get(format!(
            "{public_base}/v1/search?workspace_id={bob_ws}&q=trial"
        ))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .status(),
        StatusCode::OK
    );
    let exp_res = http
        .post(format!("{public_base}/v1/workspaces/{bob_ws}/exports"))
        .bearer_auth(&bob_tok)
        .json(&json!({ "scope": "workspace_public" }))
        .send()
        .await
        .unwrap();
    assert!(
        exp_res.status() == StatusCode::CREATED || exp_res.status() == StatusCode::OK,
        "workspace export MUST be allowed when read_only_frozen, got {}",
        exp_res.status()
    );

    // 5. Reactivate Bob with `team_founding_yearly` ($199/yr) + verify shared founding_lock_cap & +500GB/+100GB yearly addons
    let ck_fy = http
        .post(format!(
            "{public_base}/v1/workspaces/{bob_ws}/billing/checkout"
        ))
        .bearer_auth(&bob_tok)
        .json(&json!({ "plan_code": "team_founding_yearly" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ck_fy.status(), StatusCode::OK);
    let now_ms = Utc::now().timestamp_millis();
    let act_fy = serde_json::to_vec(&json!({
        "id": "ORD_BOB_FOUNDING_Y",
        "timestamp": Utc::now().to_rfc3339(),
        "eventType": "subscription.activated",
        "eventId": "evt_bob_fy_1",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": {
            "orderId": "ORD_BOB_FOUNDING_Y",
            "orderStatus": "active",
            "productId": "PROD_FOUNDING_Y",
            "orderMetadata": { "workspace_id": bob_ws },
            "currency": "USD",
            "billingPeriod": "yearly",
            "amount": "199.00"
        }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &act_fy, now_ms)
            )
            .body(act_fy)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    // Activate +500GB monthly (5 packs) & +100GB yearly (1 pack) -> total +600GB!
    for (oid, pid, evt, period) in [
        ("ORD_BOB_ST500", "PROD_ST_500M", "evt_bob_st500", "monthly"),
        ("ORD_BOB_ST100Y", "PROD_ST_100Y", "evt_bob_st100y", "yearly"),
    ] {
        let b = serde_json::to_vec(&json!({
            "id": oid,
            "timestamp": Utc::now().to_rfc3339(),
            "eventType": "subscription.activated",
            "eventId": evt,
            "storeId": TEST_STORE_ID,
            "mode": "test",
            "data": {
                "orderId": oid,
                "orderStatus": "active",
                "productId": pid,
                "orderMetadata": { "workspace_id": bob_ws },
                "currency": "USD",
                "billingPeriod": period
            }
        }))
        .unwrap();
        assert_eq!(
            http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
                .header("X-Waffo-Signature", sign_webhook_header(&wh_kp, &b, now_ms))
                .body(b)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
    }

    let ov_active: Value = http
        .get(format!("{public_base}/v1/workspaces/{bob_ws}/billing"))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_active["lifecycle_status"], "active");
    assert_eq!(ov_active["founding_lock"], true);
    assert_eq!(ov_active["founding_lock_claimed"], 1);
    assert_eq!(ov_active["founding_lock_remaining"], 1);
    assert_eq!(ov_active["usage"]["extra_storage_packs"], 6);
    assert_eq!(
        ov_active["usage"]["storage_quota_bytes"],
        700 * 1024 * 1024 * 1024_i64
    );

    // 6. Renewal failure -> 7-day writable `grace_period` + `billing_grace_period` email -> recovery -> expiry -> chargeback freeze
    let past_due_1 = serde_json::to_vec(&json!({
        "id": "ORD_BOB_FOUNDING_Y",
        "timestamp": (Utc::now() + chrono::Duration::seconds(5)).to_rfc3339(),
        "eventType": "subscription.past_due",
        "eventId": "evt_bob_pd_1",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": { "orderId": "ORD_BOB_FOUNDING_Y", "orderStatus": "past_due", "productId": "PROD_FOUNDING_Y", "orderMetadata": { "workspace_id": bob_ws } }
    })).unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &past_due_1, now_ms)
            )
            .body(past_due_1)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let ov_grace: Value = http
        .get(format!("{public_base}/v1/workspaces/{bob_ws}/billing"))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_grace["lifecycle_status"], "grace_period");
    assert!(ov_grace["grace_ends_at"].as_str().is_some());
    let grace_mail_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM mail_outbox WHERE kind = 'billing_grace_period' AND email = 'bob@trial.dev'",
    ).fetch_one(&db.pool).await.unwrap();
    assert_eq!(grace_mail_cnt, 1);

    // Grace period MUST stay writable!
    assert!(
        http.post(format!("{public_base}/v1/channels/{bob_ch}/messages"))
            .bearer_auth(&bob_tok)
            .json(&json!({ "client_msg_id": Uuid::new_v4(), "text": "writable during grace" }))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );

    // Recover restores `active` and clears `grace_ends_at`
    let recovered = serde_json::to_vec(&json!({
        "id": "ORD_BOB_FOUNDING_Y",
        "timestamp": (Utc::now() + chrono::Duration::seconds(10)).to_rfc3339(),
        "eventType": "subscription.recovered",
        "eventId": "evt_bob_rec_1",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": { "orderId": "ORD_BOB_FOUNDING_Y", "orderStatus": "active", "productId": "PROD_FOUNDING_Y", "orderMetadata": { "workspace_id": bob_ws } }
    })).unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &recovered, now_ms)
            )
            .body(recovered)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let ov_rec: Value = http
        .get(format!("{public_base}/v1/workspaces/{bob_ws}/billing"))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_rec["lifecycle_status"], "active");
    assert!(ov_rec["grace_ends_at"].is_null());

    // Chargeback immediately freezes to `read_only_frozen` (not permanent free!)
    let cb_evt = serde_json::to_vec(&json!({
        "id": "ORD_BOB_FOUNDING_Y",
        "timestamp": (Utc::now() + chrono::Duration::seconds(15)).to_rfc3339(),
        "eventType": "chargeback.created",
        "eventId": "evt_bob_cb_1",
        "storeId": TEST_STORE_ID,
        "mode": "test",
        "data": { "orderId": "ORD_BOB_FOUNDING_Y", "orderMetadata": { "workspace_id": bob_ws } }
    }))
    .unwrap();
    assert_eq!(
        http.post(format!("{public_base}/v1/billing/webhooks/waffo"))
            .header(
                "X-Waffo-Signature",
                sign_webhook_header(&wh_kp, &cb_evt, now_ms)
            )
            .body(cb_evt)
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let ov_cb: Value = http
        .get(format!("{public_base}/v1/workspaces/{bob_ws}/billing"))
        .bearer_auth(&bob_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_cb["lifecycle_status"], "read_only_frozen");

    // 7. Sponsored Cloud Tier (#5) + 83d Warning + 90d Storage Cleanup Immunity
    let carol = register_verified_user(
        &http,
        &db.pool,
        &public_base,
        "carol@oss.org",
        "Password123!",
        "Carol",
    )
    .await;
    let carol_tok = carol["token"].as_str().unwrap().to_string();
    let carol_ws = carol["workspaces"][0]["id"].as_str().unwrap().to_string();
    let carol_ws_uuid = Uuid::parse_str(&carol_ws).unwrap();

    // Upload a file to Carol's workspace to verify 90d cleanup NEVER touches sponsored files
    let c_pre: Value = http.post(format!("{public_base}/v1/files/presign")).bearer_auth(&carol_tok)
        .json(&json!({ "workspace_id": carol_ws, "name": "oss.txt", "mime": "text/plain", "size": 9, "checksum": format!("{:x}", Sha256::digest(b"oss-alive")) }))
        .send().await.unwrap().json().await.unwrap();
    let carol_file_id = c_pre["file_id"].as_str().unwrap().to_string();
    assert!(
        http.put(format!("{public_base}/v1/files/{carol_file_id}/content"))
            .bearer_auth(&carol_tok)
            .header("content-type", "text/plain")
            .body(b"oss-alive".to_vec())
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );

    // Empty reason rejected
    assert_eq!(
        ops_http
            .post(format!("{admin_base}/ops/v1/workspaces/{carol_ws}/sponsor"))
            .header("Cookie", &session_cookie)
            .header("X-CSRF-Token", &csrf)
            .json(&json!({ "sponsored": true, "reason": " " }))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    // Valid reason grants `sponsored` tier with Team quotas + audit log
    let sp_res = ops_http.post(format!("{admin_base}/ops/v1/workspaces/{carol_ws}/sponsor"))
        .header("Cookie", &session_cookie).header("X-CSRF-Token", &csrf)
        .json(&json!({ "sponsored": true, "ticket_id": "OPS-OSS-1", "reason": "核心开源项目核验通过" }))
        .send().await.unwrap();
    assert_eq!(sp_res.status(), StatusCode::OK);
    assert_eq!(
        sp_res.json::<Value>().await.unwrap()["lifecycle_status"],
        "sponsored"
    );

    let ov_sp: Value = http
        .get(format!("{public_base}/v1/workspaces/{carol_ws}/billing"))
        .bearer_auth(&carol_tok)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(ov_sp["lifecycle_status"], "sponsored");
    assert_eq!(ov_sp["plan_tier"], "team");
    assert_eq!(
        ov_sp["usage"]["storage_quota_bytes"],
        100 * 1024 * 1024 * 1024_i64
    );

    // Ops Console list_workspaces exposes `lifecycle_status`
    let ops_ws: Value = ops_http
        .get(format!("{admin_base}/ops/v1/workspaces"))
        .header("Cookie", &session_cookie)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let ws_items = ops_ws["items"].as_array().unwrap();
    assert_eq!(
        ws_items.iter().find(|w| w["id"] == carol_ws).unwrap()["lifecycle_status"],
        "sponsored"
    );
    assert_eq!(
        ws_items.iter().find(|w| w["id"] == bob_ws).unwrap()["lifecycle_status"],
        "read_only_frozen"
    );

    // Regression guard: even if sweeper outage delayed detection until day 95 (`cleanup_warned_at IS NULL`),
    // first sweep MUST ONLY send the 7-day warning email and MUST NOT purge files in the same pass!
    sqlx::query(
        "UPDATE workspace_quotas SET frozen_at = now() - interval '95 days', cleanup_warned_at = NULL WHERE workspace_id = $1",
    )
    .bind(bob_ws_uuid)
    .execute(&db.pool)
    .await
    .unwrap();
    let sweep_warn = billing::run_billing_lifecycle_sweep_for_state(&state)
        .await
        .unwrap();
    assert_eq!(sweep_warn.cleanup_warned, 1);
    assert_eq!(
        sweep_warn.storages_cleaned, 0,
        "must never purge storage before the 7-day warning window elapses"
    );
    let warn_mail_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM mail_outbox WHERE kind = 'billing_cleanup_warning' AND email = 'bob@trial.dev'",
    ).fetch_one(&db.pool).await.unwrap();
    assert_eq!(warn_mail_cnt, 1);
    let bob_files_before: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM files WHERE workspace_id = $1")
            .bind(bob_ws_uuid)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(bob_files_before, 1);

    // Immediate follow-up sweep (0 days after warning) must still refuse to purge.
    let sweep_too_early = billing::run_billing_lifecycle_sweep_for_state(&state)
        .await
        .unwrap();
    assert_eq!(sweep_too_early.cleanup_warned, 0);
    assert_eq!(sweep_too_early.storages_cleaned, 0);

    // Once `cleanup_warned_at` has elapsed >= 7 days, 90-day frozen storage cleanup purges Bob's
    // frozen files while Carol's `sponsored` workspace stays 100% untouched!
    sqlx::query(
        "UPDATE workspace_quotas SET cleanup_warned_at = now() - interval '7 days' - interval '1 minute' WHERE workspace_id = $1",
    )
    .bind(bob_ws_uuid)
    .execute(&db.pool)
    .await
    .unwrap();
    let sweep_purge = billing::run_billing_lifecycle_sweep_for_state(&state)
        .await
        .unwrap();
    assert_eq!(sweep_purge.storages_cleaned, 1);
    assert_eq!(sweep_purge.files_queued_for_deletion, 1);

    let bob_files_after: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM files WHERE workspace_id = $1")
            .bind(bob_ws_uuid)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(bob_files_after, 0);
    let carol_files_after: i64 =
        sqlx::query_scalar("SELECT count(*)::bigint FROM files WHERE workspace_id = $1")
            .bind(carol_ws_uuid)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(
        carol_files_after, 1,
        "sponsored workspace files must NEVER be cleaned"
    );

    // Revoke Carol's sponsored status & verify audit logs recorded both grant and revoke
    assert_eq!(
        ops_http.post(format!("{admin_base}/ops/v1/workspaces/{carol_ws}/sponsor"))
            .header("Cookie", &session_cookie).header("X-CSRF-Token", &csrf)
            .json(&json!({ "sponsored": false, "ticket_id": "OPS-OSS-2", "reason": "项目已转为商业公司" }))
            .send().await.unwrap().status(),
        StatusCode::OK
    );
    let audit_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*)::bigint FROM operator_audit_logs WHERE action IN ('workspace.sponsored.granted', 'workspace.sponsored.revoked')",
    ).fetch_one(&db.pool).await.unwrap();
    assert_eq!(audit_cnt, 2);
}
