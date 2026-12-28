# OarChat Engineering Judgment

> **Architecture**: Pure Rust `longbridge/nsh` apps (`apps/oarchat` 6-platform client + `apps/ops_console` isolated web admin console), Rust/Axum server (`backend/`, incl. Pulse analytics, Beacon monitor, E2EE Notebook & Live Support), pure Rust outbound monitor agent (`crates/oarchat-agent`), zero-framework Astro site (`apps/site`), and zero-dependency Node ESM Pulse MCP server (`tools/mcp`).
>
> **Scope**: Automated checks live in `make lint`, `crates/oarchat-design-guard`, `crates/xtask`, `backend/build.rs`, `backend/src/ops_web.rs`, `contracts/`, and `apps/site/scripts/verify-seo.mjs`. This file records judgment calls, cross-cutting constraints, and frequent pitfalls.

## Workspace, Toolchain & Mechanical Guards

- **Two Cargo Workspaces**:
  - Root `Cargo.toml`: `oarchat-server`, `oarchat-protocol`, `oarchat-agent`, `oarchat-license`, `oarchat-push-relay`, `oarchat-design-guard`, `xtask`.
  - `apps/Cargo.toml`: `oarchat`, `oarchat-nshm`, **`oarchat-ops-console`** (dir `apps/ops_console`), and `apps/crates/*` (`oarchat-theme`, `oarchat-i18n`, `oarchat-markdown`, `oarchat-core`, `oarchat-ui`, `oarchat-views`). Always pass `--manifest-path apps/Cargo.toml` for app crates.
- **Pinned Toolchain (Single Source of Truth)**: Follow `rust-toolchain.toml` (incl. `wasm32-unknown-unknown`) and `Makefile` `NSH_CLI_VERSION`; never bump silently.
- **Local Isolated Worktree Dev**: Use `scripts/dev_worktree.sh [start|stop|status]` for per-worktree isolated backend + macOS client (auto-picked API/Admin ports, isolated PG database & Redis DB).
- **Guard Redlines (`oarchat-design-guard`)**:
  - **Pure Rust & Zero GPUI**: `apps/oarchat`, `apps/ops_console`, and `apps/crates/*` contain zero JS/TS/TSX and zero GPUI (only NSH-generated `nsh.js` / `nsh-bindgen.*.js` Web loader glue).
  - **Strict Isolation**: `oarchat-ops-console` must have zero transitive Cargo dependency edges to/from client crates (`oarchat`, `oarchat-core`, `oarchat-views`, `oarchat-nshm`).
  - **Theme & Scroll Hygiene**: Never hardcode hex/`rgb()`/`rgba()` colors outside `oarchat-theme`. Every `scroll()` and `list()` must call `.bounces(false)` unless using pull-to-refresh (`on_refresh`).
  - **i18n & Host-Path Hygiene**: Zero inline locale branches or raw CJK literals in UI code. Never embed real host paths (`/Users/<user>`, `/home/<user>`, `C:\Users\<user>`) in tracked files or `.wasm` outputs (synthetic usernames like `alice`/`bob`/`demo`/`runner` only).

## NSH UI, Performance & Platform Parity

- **Native Targets & Platform Glue**: Target official NSH backends (`macos`, `windows`, `linux`, `ios`, `android`, `web`). Keep native glue pure Rust in `apps/oarchat/ext/oarchat-nshm` (`objc2`, `security-framework`, `windows-sys`, `dlopen` `libsecret-1`, Android `jni`).
- **Threading & Virtualized Lists**: Keep NSH Signals (`!Send`) on the Engine thread. Offload disk/SQLite I/O, large JSON decoding, `pulldown-cmark`, and image/ThumbHash decoding to `background(...)` on native and `<= 4ms` cooperative slices on `--target web`. Never use `inverted: true` on lists needing sticky date headers; use forward virtualized `list` + `.follow_end(...)` + floating date pill.
- **Responsive Shell (`>= 92%` Shared Code)**: Drive layout from `ViewportProfile`, `ShellSizeClass::{Compact, Medium, Expanded}`, and `FoldGeometry` (`apps/crates/oarchat-ui/src/viewport_profile.rs` is the breakpoint source of truth). Native desktop windows (`controls_side != None`) **never** drop into `mobile_hub_shell` (`min 520pt`), frameless Web desktop drops to `Compact` only `< 500pt`, and short touch phone landscape (`height <= 500pt`) stays `Compact`. Prefer `store.viewport_flags_memo` over raw `vp.is_compact_shell()` in view logic. Never fork business views per OS — only `apps/oarchat/src/shells/desktop_island.rs` vs `mobile_hub.rs` differ. Preserve `<= 0.5pt` parity and `tests/visual_baselines/`.
- **Quiet Precision v5.0 (`docs/brand/DESIGN_SYSTEM.md`)**: Reserve `TideAdaptivePalette::brand_surface()` (`oarchat_button(..., OarChatButtonVariant::Primary, ...)`) for **at most one** primary CTA per viewport or modal; keep secondary actions neutral (`Secondary` / `Soft` / `Ghost`). Selected emojis, avatars, and media tiles use ceramic `surface()` + `1.5px` `selection_border()`, not solid fills.
- **Typography & Spacing Restraint (`docs/brand/TYPOGRAPHY_STANDARD.md`)**: Before introducing or refining text hierarchy, Markdown/Notebook reading layouts, or web typography, follow `docs/brand/TYPOGRAPHY_STANDARD.md`. Establish hierarchy with proximity first (`4px` intra-group, `20–24px` inter-group, asymmetric heading margins `top >= 2× bottom`) and **never** spam decorative dividers (`ui_divider()` / `<hr>`) where whitespace suffices (reserve `1px` `P::line()` hairlines for intentional structural boundaries). Always set explicit pixel `line_height(px(...))` (guarding descenders on `overflow_hidden` nodes), scale inline monospace code to `~88%` of body size, use `.tabular_nums()` / `tabular-nums` for aligned/ticking numerals, bind value+unit pairs with `\u{00A0}` / `&nbsp;`, keep long-form prose to `640–680px` (`65ch` / `40ic`), and on web surfaces pair `text-wrap: balance` (headings) / `text-wrap: pretty` (prose) / `text-autospace: normal` with CLS-safe `@font-face` fallbacks.
- **Dialogs, Sheets & Destructive Actions**: Use centered `oarchat_dialog` / `oarchat_rich_dialog` for forms, edits, and inspectors (direct fade without keyboard slide jump; `>= 44pt` touch targets on mobile). Reserve `oarchat_modal_sheet` for bottom menus, pickers, and custom status. Gate irreversible/bulk actions behind centered `oarchat_confirm_dialog` with `destr: true` (keeps Cancel autofocus; never silent deletion). Add `divider_before: true` to destructive `ContextMenuAction { danger: true, .. }`.
- **Toast Restraint**: Never toast auto-saving toggles, sort switches, or radio changes. Reserve `tide_toast_view`, `tide_toast_reactive`, and `tide_toast_reactive_for_viewport` (client & Ops Console share `oarchat_theme::OpsToastTone::{Success, Info, Warning, Error}`) for explicit user actions (copy, save, clear, download) and errors.
- **Window Chrome**: macOS keeps `TitleBarStyle::Hidden` + `TitleBarControls::System` (`controls_offset` + `title_bar().left`, native traffic lights at `9..69 × 9..23`; never `TitleBarControls::App`). Windows/Linux use `TitleBarStyle::Hidden` + `TitleBarControls::App` (`138×32` caption buttons, inverting light over dark media overlays).
- **Desktop Hover-Bars**: Keep desktop hover bars mounted while popup menus are open via `store.hover_menu_open`, and invoke callbacks through durable parent handles.
- **Mobile Touch-Native**: Use full-width tappable `settings_row` with `TideIcon::ChevronRight` (no box-in-box secondary buttons), explicit pixel `line_height(px(...))` with `TideTypography`, `>= 44pt` touch targets, 4pt grid (`4/8/12/16/20/24`), and verify `320px` width at `130%` text scale and `reduce_motion`.
- **i18n & CJK IME**: Put all UI strings in `apps/crates/oarchat-i18n` (symmetrical `zh-CN`/`en` keys + `t_plural`); map new backend `ApiError` codes in `apps/crates/oarchat-i18n/src/api_error_text.rs`; format dates/sizes via `oarchat-i18n::formatters`. Always call `commit_composition()` before sending from `RichEditor` / source inputs so CJK IME preedit `Enter` never sends early.

## Website & Brand Artwork

- **Astro Static Site (`apps/site`)**: Zero-framework SSG (`astro` as sole dependency, zero React/Vue/WASM bloat) and **English-only** (legacy `/zh/*` paths 301-redirect in `functions/_middleware.js`; never add `/zh/` pages). Preserve SEO/GEO/AgentReady outputs (`sitemap.xml`, `robots.txt`, `llms.txt`, `llms-full.txt`, `*.md` twins, JSON-LD `@graph`), Cloudflare Pages Functions (`functions/_middleware.js` for Markdown negotiation + fail-closed regional GA4 consent, `functions/_pulse/` first-party analytics proxy), and `public/_routes.json`. Keep all 6 `noindex` auth handoff routes (`/invite`, `/verify`, `/magic-link`, `/reset`, `/oauth`, `/sso`) strictly free of GA4, consent banner, and Pulse scripts. Keep dense spec tables inside native SSR `<details>` disclosures rather than removing indexable content.
- **Illustrations, Store Galleries & DMG Art**: Before creating or editing illustrations, site editorial visuals, App Store / Google Play screenshots, or macOS DMG installer art, **read `docs/brand/ILLUSTRATION_STANDARD.md` and `docs/brand/DESIGN_SYSTEM.md`** (Notion × Anthropic monoline ink style, dual-theme flat palettes, flood-fill transparency, zero embedded text/clutter, zero competitor names or off-app pricing claims).

## Backend, Protocol, Security & Ops Console

- **Protocol, Migrations & Contracts**: Keep `crates/oarchat-protocol` free of Axum/Tokio and `wasm32`-clean (`uuid/js`, `chrono/wasmbind`). Use `snake_case` error codes (`ApiError::bad_request` / `conflict`, mirrored in `oarchat-i18n/src/api_error_text.rs`) and `Utf16Offset` for draft mentions (`backend/src/drafts.rs`). After changing HTTP DTOs or `WsServerEvent`, run `make update-contracts` and preserve byte-level v1 compatibility. Never edit committed `backend/migrations/*.sql` files (`sqlx::migrate!` checksums) — always append a new sequential migration.
- **Outbound SSRF Guard**: Every user- or config-driven outbound HTTP/TCP request (link previews, webhooks, slash commands, imports, SSO, storage probes, Beacon probes, Pulse fetchers) **must** validate destinations via `backend/src/net_guard.rs` (block loopback, private, CGNAT, link-local, and IPv4-mapped IPv6 bypasses).
- **Zero-Peek Privacy Boundary**: Never let `ops_web.rs` read private message or draft bodies; keep data export/import DM consent (`export_dm_consent`) opt-in (`false` by default); keep E2EE Notebook (`backend/src/notebook.rs`) zero-plaintext on the server.
- **Beacon Monitoring (`backend/src/monitor/` + `crates/oarchat-agent`)**: Outbound-only telemetry (`ocm_live_*` SHA-256 hashed tokens, zero inbound ports/SSH), strict 4-role RBAC (Guests get `403` on all monitor routes and redacted `monitor_card` across HTTP/WS/exports), and auto-alert channels must block channels containing external Guests.
- **Live Support Widget (`backend/src/support_widget.rs`)**: Preserve Shadow DOM CSS isolation, `postMessage` origin/`e.source` locking, fail-closed sandboxed iframe CSP (zero inline JS), and `Sec-WebSocket-Protocol` token delivery (never put visitor tokens in WS/download URLs).
- **Ops Console Hosting (`backend/src/ops_web.rs`)**: Serves `ops_console` via compile-time manifest (`backend/build.rs`) + strict CSP (`script-src 'self' 'wasm-unsafe-eval'; style-src 'self'`), enforces `require_operator` (auth + CSRF + RBAC) on every `/ops/v1/*` route, renders text via NSH nodes only (zero raw HTML), and requires explicit `OpsToastTone`.

## Verification Policy

### Scope → Incremental Check & Artifact Sync Map

| Touched Path | Default Targeted Check | Contracts / Embedded Artifacts Triggered |
| :--- | :--- | :--- |
| `backend/` | `cargo check/test -p oarchat-server --features require-ops-dist` (omit feature during regular tasks if `ops_console` inputs were also edited without running `make ops-build`) | DTO/WS changes: `make update-contracts` + `make test-contract` |
| `crates/oarchat-protocol/` | `cargo test -p oarchat-protocol` + `wasm32` check | `make update-contracts`; full gate: `make web-build` (+ `make ops-build` if `Cargo.toml`/`lib.rs`/`ops.rs` changed) |
| `crates/{oarchat-agent,oarchat-license,oarchat-push-relay}/` | `cargo test -p <crate>` | None |
| `apps/oarchat/`, `apps/crates/*` | `cargo check/test --manifest-path apps/Cargo.toml -p <crate>` | Full gate: `make web-build`; **`oarchat-theme`, `oarchat-ui`, or `apps/Cargo.lock` also invalidate `ops_console_dist`** (requires `make ops-build` for `--features require-ops-dist` / push) |
| `apps/ops_console/` | `cargo check/test --manifest-path apps/Cargo.toml -p oarchat-ops-console` | Invalidates `ops_console_dist` (`make ops-build` before `--features require-ops-dist` / push) |
| `backend/assets/analytics_sdk/` | `make analytics-sdk-verify` | Refresh via `cargo run -p xtask -- analytics-sdk-manifest`; preserve `pvuv.ai` MIT notice in `THIRD_PARTY_NOTICES` |
| `apps/site/` | `make site-build` (Astro build + `verify-seo.mjs`) | None |

### Default (Regular Tasks)

- **Targeted checks only**: Run only the scoped checks from the table above. Format only touched files/crates; do not run `make fmt` or `cargo fmt --all` by default.
- **Skip by default**: Full workspace `cargo clippy --workspace --all-targets -- -D warnings`, 6-platform cross-checks, `make ops-build` / `make web-build` / `nsh package`, and unrelated suites.
- **Reporting**: State the exact commands run; never claim full verification after scoped checks.

### Full Pre-Push / PR / Release Gate (Only When Explicitly Requested)

Run only when the user explicitly requests push, PR readiness, packaging, release, or full verification:

- **Sync Embedded Bundles via Makefile Only**: Rebuild affected dists per the table above via `make ops-build` / `make web-build` (never raw `nsh package --target web`, so `--remap-path-prefix`, `OARCHAT_API_*` stripping, `.gz` cleanup, and `manifest.json` fingerprints stay clean) or `cargo run -p xtask -- analytics-sdk-manifest`.
- **Gate Commands**: `make ci-local` (with Postgres) or `make ci-nsh` (without Postgres) plus `cargo test -p oarchat-agent -p oarchat-license -p oarchat-push-relay`. If dependencies changed, also run `cargo-deny --config deny.toml check` (root and `--manifest-path apps/Cargo.toml`); full CI (incl. `gitleaks`) runs in `.github/workflows/ci.yml`.

## Release, Packaging & Privacy Hygiene

- **Release Gate & Packaging Invariants**:
  - Every `vX.Y.Z` GitHub Release **MUST** ship bilingual release notes — `docs/releases/vX.Y.Z.md` (English, default — first on GitHub Releases & default in `latest.json`) and `docs/releases/vX.Y.Z.zh-CN.md` (Simplified Chinese — below English & `zh-CN` in `latest.json`), enforced by `.github/workflows/release-desktop.yml`.
  - Keep `apps/oarchat/nsh.json` `version` aligned with the tag and preserve its 32-byte Ed25519 `updater.publicKey`; preserve per-platform app IDs (macOS `com.omachat.omachatApp`, iOS `com.oarchat.app`, Android `com.omachat.omachat_app`).
  - macOS Developer ID releases must **never** enable `com.apple.security.app-sandbox` (blocks `nsh-updater` in-place self-updates); Google Play `.aab` builds must use `make package-android-play` / `scripts/android/package_android.sh --format aab` so `REQUEST_INSTALL_PACKAGES` is stripped.
- **Maintainer Production Deployments**: Before any production server deploy or live release operation, read the local git-ignored runbook instructions in `oarchat-private-deploy/AGENTS.md` if present. If `oarchat-private-deploy/` is absent (e.g., in a fresh worktree), **stop and ask the user for the main repo path or explicit config — never guess endpoints or credentials**.
- **Git-Ignore & Privacy Hygiene**: **NEVER** `git add -f` git-ignored private ops/secret files (such as `oarchat-private-deploy/` or `.env*`), and **NEVER** copy private IPs, domains, account IDs, secrets, or real host paths into tracked files, workflows, commits, PRs, or issues.
