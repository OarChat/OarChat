use oarchat_push_relay::{
    HttpWakeupForwarder, RelayState, SystemRelayClock, build_config_from_env, internal_router,
    public_router, router,
};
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

    let internal_bind_addr: Option<SocketAddr> = std::env::var("PUSH_RELAY_INTERNAL_BIND_ADDR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|raw| raw.parse().expect("invalid PUSH_RELAY_INTERNAL_BIND_ADDR"));

    let cfg = match build_config_from_env() {
        Ok(cfg) => cfg,
        Err(err) => {
            tracing::error!(error = %err, "push relay startup configuration rejected");
            eprintln!("push relay startup configuration rejected: {err}");
            std::process::exit(1);
        }
    };

    let allow_dry_run = std::env::var("PUSH_RELAY_ALLOW_DRY_RUN")
        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
    let forwarder = Arc::new(HttpWakeupForwarder::new_with_dry_run(
        std::env::var("PUSH_RELAY_UPSTREAM_APNS_URL").ok(),
        std::env::var("PUSH_RELAY_UPSTREAM_FCM_URL").ok(),
        std::env::var("PUSH_RELAY_UPSTREAM_BEARER").ok(),
        allow_dry_run,
    ));

    let state = match RelayState::try_new(cfg, forwarder, Arc::new(SystemRelayClock)) {
        Ok(state) => state,
        Err(err) => {
            tracing::error!(error = %err, "push relay durable state initialization failed");
            eprintln!("push relay durable state initialization failed: {err}");
            std::process::exit(1);
        }
    };

    if let Some(internal_addr) = internal_bind_addr {
        let pub_app = public_router(state.clone());
        let int_app = internal_router(state);
        tracing::info!(
            %bind_addr,
            %internal_addr,
            "starting OarChat ID-Only push relay service with isolated internal listener"
        );
        let pub_listener = tokio::net::TcpListener::bind(bind_addr)
            .await
            .expect("bind push relay public listener");
        let int_listener = tokio::net::TcpListener::bind(internal_addr)
            .await
            .expect("bind push relay internal listener");
        tokio::try_join!(
            axum::serve(
                pub_listener,
                pub_app.into_make_service_with_connect_info::<SocketAddr>(),
            ),
            axum::serve(
                int_listener,
                int_app.into_make_service_with_connect_info::<SocketAddr>(),
            ),
        )
        .expect("push relay server failed");
    } else {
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
}
