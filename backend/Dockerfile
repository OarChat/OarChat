# Multi-stage Pure Rust OarChat Server build with embedded Ops Console integrity verification.
# To rebuild the embedded Pure Rust NSH ops_console bundle from scratch before `docker build`:
#   make ops-build
# which compiles `apps/ops_console` (`nsh package --target web`), populates
# `backend/assets/ops_console_dist/`, and updates `manifest.json` SHA-256 digests.

FROM rust:1-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS builder
WORKDIR /usr/src/oarchat

COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY apps/Cargo.lock ./apps/Cargo.lock
COPY apps/crates/oarchat-theme ./apps/crates/oarchat-theme
COPY apps/crates/oarchat-i18n ./apps/crates/oarchat-i18n
COPY apps/crates/oarchat-ui ./apps/crates/oarchat-ui
COPY apps/ops_console ./apps/ops_console
COPY backend ./backend

# Fail fast if ops_console_dist is missing, stale relative to ops_console sources, or tampered with
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,target=/usr/src/oarchat/target,sharing=locked \
    cargo run --locked -p xtask -- ops-verify backend/assets/ops_console_dist \
    && cargo build --release --locked -p oarchat-server --bin oarchat-server --features require-ops-dist \
    && cp /usr/src/oarchat/target/release/oarchat-server /usr/local/bin/oarchat-server

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home oarchat \
    && mkdir -p /data/files \
    && chown -R oarchat:oarchat /data

WORKDIR /app
COPY --from=builder /usr/local/bin/oarchat-server /usr/local/bin/oarchat-server

USER oarchat
ENV PORT=8091 \
    OARCHAT_ADMIN_BIND=127.0.0.1:9091 \
    FILES_DIR=/data/files

EXPOSE 8091
HEALTHCHECK --interval=10s --timeout=3s --start-period=10s --retries=6 \
    CMD curl -fsS "http://127.0.0.1:${PORT:-8091}/readyz" || exit 1

ENTRYPOINT ["/usr/local/bin/oarchat-server"]
