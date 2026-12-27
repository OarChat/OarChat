# Multi-stage Pure Rust OarChat Server build with embedded Ops Console & Web Client integrity verification.
# To rebuild the Pure Rust NSH bundles before `docker build`:
#   make ops-build
#   make web-build
# which compile `apps/ops_console` / `apps/oarchat` (`nsh package --target web`), populate
# `backend/assets/{ops_console_dist,web_client_dist}/`, and write `manifest.json` SHA-256 digests + source fingerprints.

FROM rust:1-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS builder
WORKDIR /usr/src/oarchat

COPY Cargo.toml Cargo.lock THIRD_PARTY_NOTICES ./
COPY crates ./crates
COPY apps/Cargo.toml ./apps/Cargo.toml
COPY apps/Cargo.lock ./apps/Cargo.lock
COPY apps/crates/oarchat-theme ./apps/crates/oarchat-theme
COPY apps/crates/oarchat-i18n ./apps/crates/oarchat-i18n
COPY apps/crates/oarchat-markdown ./apps/crates/oarchat-markdown
COPY apps/crates/oarchat-core ./apps/crates/oarchat-core
COPY apps/crates/oarchat-ui ./apps/crates/oarchat-ui
COPY apps/crates/oarchat-views ./apps/crates/oarchat-views
COPY apps/ops_console ./apps/ops_console
COPY apps/oarchat ./apps/oarchat
COPY backend ./backend

# Fail fast if ops_console_dist (or web_client_dist when present) is stale or tampered with
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,target=/usr/src/oarchat/target,sharing=locked \
    cargo run --locked -p xtask -- ops-verify backend/assets/ops_console_dist \
    && cargo run --locked -p xtask -- analytics-sdk-verify backend/assets/analytics_sdk \
    && ( [ ! -d backend/assets/web_client_dist ] || cargo run --locked -p xtask -- web-verify backend/assets/web_client_dist ) \
    && cargo build --release --locked -p oarchat-server --bin oarchat-server --features require-ops-dist \
    && cp /usr/src/oarchat/target/release/oarchat-server /usr/local/bin/oarchat-server \
    && mkdir -p /usr/local/share/oarchat/web_client_dist \
    && ( [ ! -d backend/assets/web_client_dist ] || cp -R backend/assets/web_client_dist/. /usr/local/share/oarchat/web_client_dist/ )

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS runtime
LABEL org.opencontainers.image.title="OarChat Server" \
      org.opencontainers.image.description="Open-source Rust/Axum team chat server (AGPLv3, flat pricing / $0 self-hosted)" \
      org.opencontainers.image.url="https://oarchat.com" \
      org.opencontainers.image.documentation="https://oarchat.com/docs/" \
      org.opencontainers.image.source="https://github.com/OarChat/OarChat" \
      org.opencontainers.image.licenses="AGPL-3.0-only" \
      org.opencontainers.image.vendor="OarChat"

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home oarchat \
    && mkdir -p /data/files \
    && chown -R oarchat:oarchat /data

WORKDIR /app
COPY --from=builder /usr/local/bin/oarchat-server /usr/local/bin/oarchat-server
COPY --from=builder /usr/local/share/oarchat/web_client_dist /app/web_client_dist
COPY --from=builder /usr/src/oarchat/THIRD_PARTY_NOTICES /app/THIRD_PARTY_NOTICES

USER oarchat
ENV PORT=8091 \
    OARCHAT_ADMIN_BIND=127.0.0.1:9091 \
    FILES_DIR=/data/files \
    WEB_CLIENT_DIR=/app/web_client_dist

EXPOSE 8091
HEALTHCHECK --interval=10s --timeout=3s --start-period=10s --retries=6 \
    CMD curl -fsS "http://127.0.0.1:${PORT:-8091}/readyz" || exit 1

ENTRYPOINT ["/usr/local/bin/oarchat-server"]
