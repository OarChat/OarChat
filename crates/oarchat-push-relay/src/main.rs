use oarchat_license::{DEFAULT_OFFICIAL_PUBLIC_KEY_B64, parse_public_key_bytes};
use oarchat_push_relay::{HttpWakeupForwarder, RelayConfig, RelayState, SystemRelayClock, router};
use std::net::SocketAddr;
use std::sync::Arc;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("oarchat_push_relay=info,tower_http=info")),
        )
        .init();

    let bind_addr: SocketAddr = std::env::var("PUSH_RELAY_BIND_ADDR")
        .unwrap_or_else(|_| "0.0.0.0:8095".to_string())
        .parse()
        .expect("invalid PUSH_RELAY_BIND_ADDR");

    let pub_b64 = std::env::var("OARCHAT_LICENSE_PUBLIC_KEY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_OFFICIAL_PUBLIC_KEY_B64.to_string());
    let license_public_key =
        parse_public_key_bytes(&pub_b64).expect("invalid OARCHAT_LICENSE_PUBLIC_KEY");

    let internal_admin_secret = std::env::var("PUSH_RELAY_INTERNAL_SECRET").unwrap_or_default();
    let shared_instance_secret = std::env::var("PUSH_RELAY_SHARED_SECRET")
        .ok()
        .filter(|s| !s.trim().is_empty());

    let mut cfg = RelayConfig::with_defaults(license_public_key, internal_admin_secret);
    // P0-4: Require TOFU or pre-provisioned instance auth by default; opt out only explicitly.
    cfg.require_instance_auth = std::env::var("PUSH_RELAY_REQUIRE_INSTANCE_AUTH")
        .map_or(true, |v| {
            !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no")
        });
    cfg.shared_instance_secret = shared_instance_secret;
    cfg.trusted_forwarded_header = std::env::var("PUSH_RELAY_TRUST_FORWARDED_HEADER")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    cfg.state_file = std::env::var("PUSH_RELAY_STATE_FILE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);

    let allow_dry_run = std::env::var("PUSH_RELAY_ALLOW_DRY_RUN")
        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
    let forwarder = Arc::new(HttpWakeupForwarder::new_with_dry_run(
        std::env::var("PUSH_RELAY_UPSTREAM_APNS_URL").ok(),
        std::env::var("PUSH_RELAY_UPSTREAM_FCM_URL").ok(),
        std::env::var("PUSH_RELAY_UPSTREAM_BEARER").ok(),
        allow_dry_run,
    ));

    let state = RelayState::new(cfg, forwarder, Arc::new(SystemRelayClock));
    let app = router(state);

    tracing::info!(%bind_addr, "starting OarChat ID-Only push relay service");
    let listener = tokio::net::TcpListener::bind(bind_addr)
        .await
        .expect("bind push relay listener");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await
    .expect("push relay server failed");
}
