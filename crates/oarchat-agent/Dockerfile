# Multi-stage Pure Rust OarChat Beacon Agent container image (`ghcr.io/oarchat/agent`).
# Runs as unprivileged `oarchat-agent` (UID 10001) with read-only host mounts and zero inbound ports
# (auto-detects `/host` when mounted):
#   docker run -d --name oarchat-agent --restart unless-stopped \
#     --cap-drop=ALL --security-opt=no-new-privileges:true \
#     --net=host --pid=host \
#     -v /:/host:ro -v /var/run/docker.sock:/var/run/docker.sock:ro \
#     -e OARCHAT_SERVER='https://chat.example.com' \
#     -e OARCHAT_AGENT_TOKEN='ocm_live_...' \
#     ghcr.io/oarchat/agent:latest

FROM rust:1-bookworm@sha256:ee8a3230f0354f37138a93947f3e75893448215e160623e125340aa2da114b1d AS builder
WORKDIR /usr/src/oarchat

COPY Cargo.toml Cargo.lock THIRD_PARTY_NOTICES ./
COPY crates ./crates
COPY backend/Cargo.toml ./backend/Cargo.toml
RUN mkdir -p backend/src && printf 'fn main() {}\n' > backend/src/main.rs && touch backend/src/lib.rs

RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,target=/usr/src/oarchat/target,sharing=locked \
    RUSTFLAGS="-C strip=symbols --remap-path-prefix=/usr/src/oarchat=/workspace --remap-path-prefix=/usr/local/cargo=/cargo" \
    cargo build --release --locked -p oarchat-agent --bin oarchat-agent \
    && cp /usr/src/oarchat/target/release/oarchat-agent /usr/local/bin/oarchat-agent

FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS runtime
LABEL org.opencontainers.image.title="OarChat Beacon Agent" \
      org.opencontainers.image.description="Ultra-lightweight pure Rust outbound server monitoring agent for OarChat Beacon (zero inbound ports)" \
      org.opencontainers.image.url="https://oarchat.com" \
      org.opencontainers.image.documentation="https://oarchat.com/docs/" \
      org.opencontainers.image.source="https://github.com/OarChat/OarChat" \
      org.opencontainers.image.licenses="AGPL-3.0-only" \
      org.opencontainers.image.vendor="OarChat"

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates procps coreutils \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --no-create-home --shell /usr/sbin/nologin oarchat-agent

WORKDIR /app
COPY --from=builder /usr/local/bin/oarchat-agent /usr/local/bin/oarchat-agent
COPY --from=builder /usr/src/oarchat/THIRD_PARTY_NOTICES /app/THIRD_PARTY_NOTICES

USER oarchat-agent
ENTRYPOINT ["/usr/local/bin/oarchat-agent"]
