# Contributing to OarChat

Thank you for your interest in contributing to **OarChat**! Whether you are fixing a bug, improving documentation, adding translations, or proposing a new feature, we appreciate your help.

## Prerequisites

- **Rust**: `1.101.0` (pinned in [`rust-toolchain.toml`](rust-toolchain.toml), with `wasm32-unknown-unknown`, `rustfmt`, and `clippy`).
- **NSH CLI**: `v0.11.1` (`cargo install --locked --version 0.11.1 nsh-cli` or `curl -fsSL https://nsh.dev/install.sh | sh`).
- **Docker**: For running local PostgreSQL 16 & Redis via `make db-up`.
- **Node.js `20+`**: Only needed when building or editing the static marketing/docs site under `apps/site/`.
- **Platform SDKs (optional, for native client builds)**:
  - macOS / iOS: Xcode (macOS 14+ / iOS 15+)
  - Linux: `libgtk-4-dev`, `libsecret-1-dev`, `libmpv-dev`, `pkg-config`
  - Windows: MSVC toolchain (Windows 10 1809+)
  - Android: Android NDK (API 26+)

## Repository Layout

- `backend/` — Single-binary Rust/Axum REST & WebSocket server, SQLx migrations, and embedded Ops Console host.
- `apps/oarchat/` — 100% Pure Rust 6-platform client (`longbridge/nsh`) + `ext/oarchat-nshm` platform glue.
- `apps/crates/` — Shared frontend crates (`oarchat-core`, `oarchat-i18n`, `oarchat-markdown`, `oarchat-theme`, `oarchat-ui`, `oarchat-views`).
- `apps/ops_console/` — Isolated Pure Rust Web Admin Console (`--target web`, zero Cargo dependency edges to/from client crates).
- `apps/site/` — Zero-framework static Astro docs & marketing site (English-only; legacy `/zh/*` paths 301-redirect in `functions/_middleware.js`).
- `crates/` — Shared workspace crates (`oarchat-protocol`, `oarchat-agent`, `oarchat-license`, `oarchat-push-relay`, `oarchat-design-guard`, `xtask`).
- `tools/mcp/` — Zero-dependency Node ESM MCP server for OarChat Pulse analytics.
- `contracts/` — Snapshot-tested HTTP and WebSocket wire contracts.

## Local Development

```bash
# 1. Start local PostgreSQL 16 & Redis (ports 5433 / 6380)
export POSTGRES_PASSWORD=$(openssl rand -hex 24)
make db-up
cp backend/.env.example backend/.env

# 2. Run the backend (:8091, Ops Console on 127.0.0.1:9091)
make backend

# 3. Run the Pure Rust client on your platform
nsh run apps/oarchat --target macos   # or windows / linux / ios / android / web
```

## Engineering Guidelines

- Follow Quiet Precision v5.0 UI/UX standards, single-thread NSH Signal discipline, symmetrical `oarchat-i18n` localization (`zh-CN`/`en`), wire-protocol backward compatibility, and Zero-Peek Ops Console isolation.
- Keep `apps/oarchat` and `apps/ops_console` 100% Pure Rust (`oarchat-design-guard` enforces zero JS/TS/TSX, zero GPUI, symmetrical i18n keys, theme token discipline, and strict crate isolation).
- If you modify `apps/ops_console` or its shared UI crates, rebuild the embedded dist via `make ops-build` (which remaps host paths and updates `manifest.json`).
- If you modify HTTP DTOs or `WsServerEvent`, update snapshots via `make update-contracts` and preserve backward compatibility with existing clients.
- Every GitHub Release (`vX.Y.Z`) requires bilingual release notes with **English first (default)** and **Simplified Chinese**: add both `docs/releases/vX.Y.Z.md` and `docs/releases/vX.Y.Z.zh-CN.md` before tagging.
- Never commit secrets, `.env` files, personal host paths, or production credentials.

## Verification Before Opening a Pull Request

Run the pre-push verification gates locally:

```bash
make fmt-check
make lint
make test-nsh
cargo test -p oarchat-agent -p oarchat-license -p oarchat-push-relay
cargo test -p oarchat-server --features require-ops-dist --lib -- --skip integration_tests
make test-contract
make site-build
make visual-check
```

If you have PostgreSQL running and modified backend database/API behavior, run the full integration suite as well (`make test-backend` or `make ci-local`).

## License

By contributing to OarChat, you agree that your contributions will be licensed under the repository's [`LICENSE`](LICENSE) (**GNU AGPL-3.0-only**).
