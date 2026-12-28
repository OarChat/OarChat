<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/oarchat-lockup-dark.svg" />
  <source media="(prefers-color-scheme: light)" srcset="docs/brand/oarchat-lockup-light.svg" />
  <img src="docs/brand/oarchat-lockup-light.svg" alt="OarChat — Open-Source Slack Alternative" width="220" />
</picture>

<p align="center">
  <strong>Open-source Slack alternative. Flat pricing. Unlimited seats.</strong><br />
  AGPLv3 self-host (<code>$0</code> forever, 2 containers) or EU GDPR Cloud · Unlimited history · 6-platform import · ~55 MB native Rust apps.
</p>

<p align="center">
  <a href="https://oarchat.com"><strong>Website</strong></a> ·
  <a href="https://oarchat.com/pricing/"><strong>Pricing</strong></a> ·
  <a href="https://oarchat.com/download/"><strong>Download</strong></a> ·
  <a href="https://app.oarchat.com"><strong>Web App</strong></a> ·
  <a href="https://oarchat.com/docs/"><strong>Self-Host Docs</strong></a> ·
  <a href="https://oarchat.com/tools/slack-cost-calculator/"><strong>Slack Calculator</strong></a>
</p>

<p align="center">
  <a href="https://github.com/OarChat/OarChat/actions/workflows/ci.yml"><img src="https://github.com/OarChat/OarChat/actions/workflows/ci.yml/badge.svg" alt="CI Status" /></a>
  <a href="https://github.com/OarChat/OarChat/releases/latest"><img src="https://img.shields.io/github/v/release/OarChat/OarChat?style=flat-square&color=2B5B84&label=Release" alt="Latest Release" /></a>
  <a href="https://play.google.com/store/apps/details?id=com.omachat.omachat_app"><img src="https://img.shields.io/badge/Google%20Play-Live-16794C?style=flat-square&logo=googleplay&logoColor=white" alt="OarChat on Google Play" /></a>
  <a href="https://github.com/OarChat/OarChat/pkgs/container/oarchat"><img src="https://img.shields.io/badge/GHCR-amd64%20%2B%20arm64-1C1C1B?style=flat-square&logo=docker&logoColor=white" alt="Multi-arch Docker Image on GHCR" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPLv3-2B5B84?style=flat-square" alt="AGPL-3.0-only License" /></a>
  <img src="https://img.shields.io/badge/Pricing-%240%2Fseat%20%C2%B7%20Unlimited-16794C?style=flat-square" alt="$0/seat Unlimited Members & History" />
</p>

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en/desktop-dark.webp" />
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/en/desktop-light.webp" />
  <img src="docs/screenshots/en/desktop-light.webp" alt="OarChat Desktop Showcase — Open-Source Slack Alternative with Flat Pricing and Unlimited Seats (Adapts to Light & Dark Mode)" width="960" />
</picture>

<p><sub><strong>OarChat Desktop (100% Pure Rust via <code>longbridge/nsh</code>)</strong> · Automatically adapts between Alabaster Light and Obsidian Dark.</sub></p>

<table>
  <tr>
    <td align="center" width="25%">
      <img src="docs/screenshots/en/mobile-01-hub-light.webp" alt="OarChat Mobile — Open-Source Calm Team Chat (Alabaster Light)" width="220" />
      <br />
      <sub><strong>Workspace Hub</strong><br />Alabaster Light</sub>
    </td>
    <td align="center" width="25%">
      <img src="docs/screenshots/en/mobile-02-chat-dark.webp" alt="OarChat Mobile — Crisp Channels Built for Code (Obsidian Dark)" width="220" />
      <br />
      <sub><strong>Channels &amp; Code</strong><br />Obsidian Dark</sub>
    </td>
    <td align="center" width="25%">
      <img src="docs/screenshots/en/mobile-03-focus-light.webp" alt="OarChat Mobile — Guard Focus and Own Your Data (Alabaster Light)" width="220" />
      <br />
      <sub><strong>Focus &amp; Zero-Peek</strong><br />Cloud or Self-Host</sub>
    </td>
    <td align="center" width="25%">
      <img src="docs/screenshots/en/mobile-04-search-dark.webp" alt="OarChat Mobile — Instant Search That Works Offline (Obsidian Dark)" width="220" />
      <br />
      <sub><strong>0ms Offline Search</strong><br />Local SQLite FTS5</sub>
    </td>
  </tr>
</table>

<p><sub><strong>OarChat Mobile (iOS &amp; Android · <code>92%+</code> shared Pure Rust codebase)</strong> · Native Alabaster Light &amp; Obsidian Dark surfaces with <code>>= 14.1:1</code> AAA contrast.</sub></p>

</div>

<details>
<summary><strong>Preview both Desktop themes side by side (Alabaster Light &amp; Obsidian Dark)</strong></summary>
<br />
<div align="center">
  <table>
    <tr>
      <td align="center" width="50%">
        <img src="docs/screenshots/en/desktop-light.webp" alt="OarChat Desktop Showcase in Alabaster Light" width="460" />
        <br /><sub><strong>Alabaster Light</strong> · Warm ceramic canvas</sub>
      </td>
      <td align="center" width="50%">
        <img src="docs/screenshots/en/desktop-dark.webp" alt="OarChat Desktop Showcase in Obsidian Dark" width="460" />
        <br /><sub><strong>Obsidian Dark</strong> · 14.1:1 AAA text contrast</sub>
      </td>
    </tr>
  </table>
</div>
</details>

---

**OarChat** is an **AGPLv3 open-source team chat platform** built to replace **Slack, Microsoft Teams, Discord for work, Mattermost, Zulip, and Rocket.Chat**. Instead of charging `$8.75–$15/person/month`, hiding history after 90 days, or locking SAML SSO behind enterprise contracts, OarChat pairs **flat workspace pricing (`$0/seat`)** with **uncapped 2-container self-hosting** (`oarchat-server` + PostgreSQL 16), **6-platform lossless imports**, and fast native Rust apps (`~55 MB` idle RAM, `0ms` offline SQLite switching).

<table>
  <tr>
    <td width="50%" valign="top">
      <strong>Flat Pricing &amp; Unlimited Seats ($0/seat)</strong><br />
      Self-host free forever under AGPLv3, start on permanent <code>$0</code> Cloud Free (5 GB EU R2, no card), or pick flat EU Cloud (<code>$24/mo</code> Team or <code>$79/mo</code> Business with SAML/OIDC SSO &amp; SCIM included).
    </td>
    <td width="50%" valign="top">
      <strong>Uncapped AGPLv3 Self-Hosting (2 Containers)</strong><br />
      Pull our multi-arch GHCR image (<code>linux/amd64</code> + <code>linux/arm64</code>) alongside standard PostgreSQL 16. Zero seat caps, zero 10k-message limits, and <strong>1,500 free monthly</strong> ID-Only mobile push alerts included.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <strong>6-Platform Lossless Import &amp; Zero Lock-In</strong><br />
      Import channels, 1-level threads, reactions, and files from Slack, Mattermost, Zulip, Rocket.Chat, Discord, and OarChat archives. Export a Slack-compatible ZIP anytime, including on Cloud Free.
    </td>
    <td width="50%" valign="top">
      <strong>Fast Native Rust Apps (~55 MB) &amp; Zero-Peek Privacy</strong><br />
      Compiled natively across macOS, Windows, Linux, iOS, Android, and Web with <code>0ms</code> offline SQLite switching. Isolated Ops Console cannot read private DMs; Official Cloud runs in Germany/EU ISO 27001 data centers.
    </td>
  </tr>
</table>

---

## 30-Second Self-Hosting & 1-Click Cloud Deploy (AGPLv3 · `$0` Forever)

Run the full **2-container stack (`ghcr.io/oarchat/oarchat:latest` + PostgreSQL 16)** on any Linux VPS, ARM64 server, homelab, or PaaS with zero proprietary database lock-in:

```bash
# Interactive 1-line installer: pulls prebuilt multi-arch GHCR image + Caddy Auto-HTTPS or Cloudflare Tunnel
curl -fsSL https://oarchat.com/install.sh | sh
```

| Deployment Path | How to Launch | Highlights | Guide |
| :--- | :--- | :--- | :--- |
| **1-Line Linux Installer** | `curl -fsSL https://oarchat.com/install.sh \| sh` | Pulls `ghcr.io/oarchat/oarchat:latest` (30s startup, auto source fallback), auto secrets (`chmod 600`), **Caddy TLS 1.3** or zero-port **Cloudflare Tunnel** (`--mode tunnel`) | [`scripts/install.sh`](scripts/install.sh) |
| **Docker Compose** | `docker compose pull && docker compose up -d --no-build` | Official `linux/amd64` + `linux/arm64` image with SLSA provenance + standard PostgreSQL 16 | [`docker-compose.yml`](docker-compose.yml) |
| **Render (1-Click)** | [![Deploy to Render](https://render.com/images/deploy-to-render-button.svg)](https://render.com/deploy?repo=https://github.com/OarChat/OarChat) | EU Frankfurt Blueprint (`render.yaml`), prebuilt GHCR pull, Managed PostgreSQL 16, auto `JWT_SECRET`, `/readyz` health checks | [`deploy/render/README.md`](deploy/render/README.md) |
| **Railway (1-Click)** | [![Deploy on Railway](https://railway.com/button.svg)](https://railway.com/deploy/oarchat) | Official [Railway Marketplace template](https://railway.com/deploy/oarchat): prebuilt multi-arch GHCR pull, Managed PostgreSQL (private network), `/data/files` Volume, `/readyz` health checks, auto `JWT_SECRET` & Auto-HTTPS | [`deploy/railway/README.md`](deploy/railway/README.md) |
| **Coolify (1-Click)** | Public Repo → `/deploy/coolify/docker-compose.yml` | Prebuilt multi-arch pull (`amd64` + `arm64`) + zero manual secrets via Coolify magic vars (`SERVICE_URL_OARCHAT_8091`, `SERVICE_PASSWORD_64_JWT`) | [`deploy/coolify/README.md`](deploy/coolify/README.md) |
| **Dokploy** | Compose Path → `deploy/dokploy/docker-compose.yml` | Prebuilt multi-arch pull + Traefik HTTPS + blueprint [`template.toml`](deploy/dokploy/template.toml) & [`meta.json`](deploy/dokploy/meta.json) | [`deploy/dokploy/README.md`](deploy/dokploy/README.md) |

Full deployment index and SLSA image verification commands: **[`deploy/README.md`](deploy/README.md)**.

<details>
<summary><strong>Manual 2-Container Docker Compose &amp; 1-Command Slack / Mattermost / Zulip / Discord Import</strong></summary>

```bash
# Fast start with official multi-arch prebuilt image (linux/amd64 + linux/arm64)
git clone https://github.com/OarChat/OarChat.git && cd OarChat
cp backend/.env.docker.example .env
# Set POSTGRES_PASSWORD, JWT_SECRET (`openssl rand -hex 32`), APP_BASE_URL & mail config
docker compose pull && docker compose up -d --no-build
# API: http://127.0.0.1:8091 (/readyz) · Zero-Peek Ops Console: http://127.0.0.1:9091 · Metrics: /metrics

# 1-command lossless import (also supports --import-mattermost, --import-zulip, --import-rocketchat, --import-discord)
docker compose exec omachat oarchat-server --import-slack ./slack-export-2026.zip --workspace acme --include-dms
```

Full 4-step migration walkthrough: [oarchat.com/migrate/from-slack/](https://oarchat.com/migrate/from-slack/).

</details>

---

## Simple 4-Tier Flat Pricing (`$0/seat` Everywhere)

Unlimited members, unlimited channels, and permanent searchable history on every tier, with no 90-day cutoff and no expiry lockout on Cloud Free. All USD prices are net excluding VAT/GST, backed by a 30-day unconditional first-purchase refund on paid plans ([Full Pricing & Calculator →](https://oarchat.com/pricing/)).

| Tier | Flat Price (Net USD) | Storage & Push | Core Capabilities |
| :--- | :--- | :--- | :--- |
| **Self-Hosted (AGPLv3)** | **`$0` forever** | Own disk / S3 / R2 · **1,500/mo** free ID-Only mobile push relay | Full AGPLv3 core (`OARCHAT_SELF_HOSTED=true`), 6 native clients, free VAPID & UnifiedPush, Zero-Peek Ops Console, optional **`$9/mo`** (`$90/yr`) 500k/mo push relay pack. |
| **Cloud Free** | **`$0/mo` forever** *(no card · no freeze)* | **5 GB** R2 EU (`20 MB/file`) · Desktop & Web alerts | Germany/EU hosting, 10 webhooks, 1-click Slack import & 1-click full ZIP export anytime. |
| **Cloud Team** *(Popular)* | **`$24/mo`** (`$288/yr`) · *Founding 100: **`$199/yr`*** | **100 GB** R2 EU (`250 MB/file`) · **Turnkey iOS/Android lock-screen push** | Single-channel Magic Link guests, 50 webhooks, official 1-click integrations, `/meet` cards, daily encrypted backups. |
| **Cloud Business** *(Zero SSO Tax)* | **`$79/mo`** (`$948/yr`) | **500 GB** R2 EU (`500 MB/file`) · **Turnkey iOS/Android lock-screen push** | Everything in Team + **SAML 2.0 / OIDC SSO & SCIM (`$0/seat`)**, multi-channel unbranded guests, 1-click offboarding kill-switch, SIEM audit logs. |

<sub>Optional add-ons: Cloud Storage <code>+$5/mo</code> (<code>$50/yr</code>) per <code>+100 GB</code> or <code>+$20/mo</code> per <code>+500 GB</code> R2 EU (<code>$0</code> egress); Self-Hosted Push Relay Pack <code>$9/mo</code> (<code>$90/yr</code>). Commercial AGPLv3 exemptions &amp; OEM licensing: <a href="mailto:admin@oarchat.com"><code>admin@oarchat.com</code></a>.</sub>

---

## Head-to-Head Comparison

| Dimension | **OarChat** | [Slack](https://oarchat.com/compare/slack/) | [Teams](https://oarchat.com/compare/microsoft-teams/) | [Discord (Work)](https://oarchat.com/compare/discord/) | [Mattermost](https://oarchat.com/compare/mattermost/) | [Zulip](https://oarchat.com/compare/zulip/) | [Rocket.Chat](https://oarchat.com/compare/rocketchat/) |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **100-Seat Cost (SSO)** | **`$0`** (OSS) / **`$948/yr`** (Biz) | `$15k–$18k/yr` | `$4.8k–$15k/yr` | No SAML SSO | `$12,000+/yr` | `$8k–$9.6k/yr` | `$8,400+/yr` |
| **Data Sovereignty** | **AGPLv3 Self-Host / EU Cloud** | US SaaS only | US SaaS only | US consumer cloud | Self-host (paid gates) | Self-host (6 services) | Self-host (Mongo RS) |
| **Admin DM Privacy** | **Zero-Peek Ops Console** | Corporate export | Purview audit | Personal accounts | Shared admin | Standard admin | Shared admin |
| **Desktop RAM** | **~55 MB** (Pure Rust) | ~1,240 MB | ~1,080 MB | ~620 MB | ~680 MB | ~590 MB | ~740 MB |
| **Switch & Offline** | **0ms SQLite** · Offline | ~380ms | ~420ms | Online-only | ~240ms | ~190ms | ~290ms |

- **Honest Trade-Offs**: Choose **OarChat** for flat workspace pricing, uncapped AGPLv3 self-hosting or EU Cloud sovereignty, 6-platform portability, and a fast `~55 MB` native client. Stick with **Slack / Mattermost** if you depend daily on cross-company Slack Connect, closed-source Slack Marketplace apps, or built-in 1,000-person video webinars.
- **1v1 Guides & Machine-Readable Markdown (`.md`)**: [vs Slack](https://oarchat.com/compare/slack/) ([`.md`](https://oarchat.com/compare/slack.md)) · [vs Teams](https://oarchat.com/compare/microsoft-teams/) ([`.md`](https://oarchat.com/compare/microsoft-teams.md)) · [vs Discord](https://oarchat.com/compare/discord/) ([`.md`](https://oarchat.com/compare/discord.md)) · [vs Mattermost](https://oarchat.com/compare/mattermost/) ([`.md`](https://oarchat.com/compare/mattermost.md)) · [vs Zulip](https://oarchat.com/compare/zulip/) ([`.md`](https://oarchat.com/compare/zulip.md)) · [vs Rocket.Chat](https://oarchat.com/compare/rocketchat/) ([`.md`](https://oarchat.com/compare/rocketchat.md)) · [vs Pumble](https://oarchat.com/compare/pumble/) ([`.md`](https://oarchat.com/compare/pumble.md)) · [vs Campfire](https://oarchat.com/compare/campfire/) ([`.md`](https://oarchat.com/compare/campfire.md)) · [2026 Buyer's Guide](https://oarchat.com/guides/open-source-slack-alternatives-2026/) · [Todoist Comms & Twist Guide](https://oarchat.com/guides/twist-alternatives-2027/) · [Agency Guest Pricing](https://oarchat.com/guides/slack-guest-pricing-for-agencies/) · [Nonprofit Guide](https://oarchat.com/guides/slack-alternatives-for-nonprofits/) · [Security & EU GDPR](https://oarchat.com/security/) · [`llms.txt`](https://oarchat.com/llms.txt) · [`llms-full.txt`](https://oarchat.com/llms-full.txt)

---

## Measured Desktop Benchmarks

*Measured on macOS Apple Silicon (1 active workspace, 24 channels, 10,000 locally cached messages · [Full 2026 Methodology →](https://oarchat.com/benchmarks/team-chat-ram-2026/)):*

| Desktop Client | Rendering Architecture | Idle RAM | Cold Start | Channel Switch |
| :--- | :--- | ---: | ---: | ---: |
| **OarChat** | **100% Pure Rust (`longbridge/nsh`) + SQLite WAL** | **55 MB** *(22× lighter)* | **180 ms** *(17× faster)* | **0 ms** *(instant)* |
| Zulip Desktop | Electron browser wrapper | 590 MB | 1,900 ms | 190 ms |
| Mattermost Desktop | Electron browser wrapper | 680 MB | 2,400 ms | 240 ms |
| Rocket.Chat Desktop | Electron browser wrapper | 740 MB | 2,700 ms | 290 ms |
| Microsoft Teams | WebView2 / Chromium web shell | 1,080 MB | 3,600 ms | 420 ms |
| Slack Desktop | Electron browser wrapper | 1,240 MB | 3,200 ms | 380 ms |

---

## Architecture & Developer Reference

<details>
<summary><strong>Architecture (6 Native OS Targets, Mermaid Diagram &amp; Repository Map)</strong></summary>

<br />

One Pure Rust codebase (`92%+` desktop/mobile code sharing) compiles directly to native OS UI toolkits via [`longbridge/nsh`](https://github.com/longbridge/nsh):

| Target | Native UI Backend | Footprint & Platform Integration |
| :--- | :--- | :--- |
| **macOS** | Native AppKit + CoreAnimation + CoreText (macOS 14+) | `~52 MB` RAM · Native traffic lights · Keychain |
| **Windows** | Native Win32 + Direct2D + DirectWrite (Windows 10 1903+) | `~55 MB` RAM · Adaptive caption buttons · Credential Manager |
| **Linux** | Native GTK 4.14+ + Pango | `~54 MB` RAM · `libsecret-1` keyring · Bundled CJK fallback |
| **iOS** | Native UIKit + CoreText (iOS 15+) | Floating Liquid Glass dock · Keychain · APNs push |
| **Android** | Native Android Views + StaticLayout (API 26+) | Touch-native shell · Half-sheet threads · FCM push |
| **Web** | HTML + CSS + WebAssembly (`--target web`) | Same-origin `HttpOnly` cookie auth · Instant browser access |

```mermaid
flowchart LR
  subgraph Clients["100% Pure Rust Clients (longbridge/nsh · 92%+ Shared)"]
    D["Desktop\nmacOS · Windows · Linux\n(~55 MB RAM)"]
    M["Mobile\niOS · Android\n(Liquid Glass Dock)"]
    W["Web Client\n(HTML + WASM)"]
  end
  subgraph Local["Local-First Engine"]
    SQL["SQLite WAL + FTS5\n0ms Switch · Offline Outbox"]
  end
  subgraph Server["Single-Binary Backend (Rust / Axum)"]
    API["REST /v1 & WebSocket /ws\n(oarchat-server)"]
    OPS["Isolated Ops Console\n(Zero-Peek · 127.0.0.1:9091)"]
  end
  subgraph Storage["Minimal Data Plane"]
    PG["PostgreSQL 16\n(Source of Truth)"]
    OBJ["Local Disk or S3 / R2 / MinIO\n(Files & Media)"]
  end
  Clients --> Local
  Local <--> API
  API --> PG
  API --> OBJ
  OPS -. "Metadata & Health Only\n(Zero Private Message Reads)" .-> PG
```

| Path | Purpose |
| :--- | :--- |
| [`apps/oarchat/`](apps/oarchat/) | 100% Pure Rust 6-platform NSH client + `ext/oarchat-nshm` native glue. |
| [`apps/crates/`](apps/crates/) | Shared frontend crates (`oarchat-core`, `oarchat-i18n`, `oarchat-markdown`, `oarchat-theme`, `oarchat-ui`, `oarchat-views`). |
| [`apps/ops_console/`](apps/ops_console/) | Isolated Pure Rust NSH (`--target web`) Zero-Peek Admin Console (zero Cargo edges to client crates). |
| [`apps/site/`](apps/site/) | Zero-framework Astro static English-only SEO/GEO/AgentReady website (`install.sh`, `llms.txt`, `.well-known/agent-skills/`, `openapi.json`, `.md` twins, `/zh/*` edge 301). |
| [`backend/`](backend/) | Single-binary Rust/Axum REST & WebSocket server, SQLx migrations, and embedded Ops Console host (`src/ops_web.rs`). |
| [`crates/oarchat-protocol/`](crates/oarchat-protocol/) | `wasm32`-clean shared HTTP DTOs, WebSocket events, and `Utf16Offset` helpers. |
| [`crates/oarchat-agent/`](crates/oarchat-agent/) | Ultra-lightweight pure Rust outbound server monitoring agent for OarChat Beacon (`ocm_live_*`). |
| [`crates/oarchat-push-relay/`](crates/oarchat-push-relay/) | Official ID-Only zero-payload mobile push relay service (APNs/FCM wake-up pings). |
| [`crates/oarchat-license/`](crates/oarchat-license/) | Local Ed25519 offline `.oar-license` verification for optional push relay pack & commercial exemptions. |
| [`crates/oarchat-design-guard/`](crates/oarchat-design-guard/) | Static guard enforcing Quiet Precision tokens, symmetrical i18n, and client/ops isolation. |
| [`crates/xtask/`](crates/xtask/) | Build & verification tasks (`site-build`, `verify-seo`, `ops-manifest`/`ops-verify`, `web-manifest`/`web-verify`, `analytics-sdk-manifest`/`analytics-sdk-verify`, `visual-check`). |
| [`tools/mcp/`](tools/mcp/) | Zero-dependency Node ESM Model Context Protocol (`stdio`) server for OarChat Pulse analytics. |
| [`scripts/install.sh`](scripts/install.sh) & [`deploy/`](deploy/) | 1-line VPS installer (prebuilt GHCR + Caddy / Cloudflare Tunnel), [`render.yaml`](render.yaml), [`railway.toml`](railway.toml), Coolify, and Dokploy templates. |
| [`.github/workflows/release-docker.yml`](.github/workflows/release-docker.yml) | Native `linux/amd64` + `linux/arm64` GHCR multi-arch release pipeline with SBOM and SLSA provenance attestations. |
| [`contracts/`](contracts/) & [`tests/visual_baselines/`](tests/visual_baselines/) | Snapshot-tested wire contracts & 2× Retina NSH visual baselines. |

</details>

<details>
<summary><strong>Local Development, Building From Source &amp; Verification Gates</strong></summary>

<br />

- **Toolchain**: Rust `1.97+` (edition 2024; [`rust-toolchain.toml`](rust-toolchain.toml) pins **`1.101.0`** + `wasm32-unknown-unknown`), `longbridge/nsh` CLI `v0.11.1` (`curl -fsSL https://nsh.dev/install.sh | sh`), Node.js `20+` (for `apps/site/` only).
- **Platform SDKs**: Xcode (macOS 14+ / iOS 15+), Android NDK (API 26+), Windows 10 1903+ MSVC, Linux GTK 4.14+ & `libsecret-1`.

```bash
# 1. Start local PostgreSQL & Redis (ports 5433 / 6380)
export POSTGRES_PASSWORD=$(openssl rand -hex 24)
make db-up && cp backend/.env.example backend/.env

# 2. Run the Rust/Axum server (:8091, Zero-Peek Ops Console on 127.0.0.1:9091)
cd backend && cargo run
# Demo login: demo@oarchat.com / oarchat-demo

# 3. Launch any native Pure Rust NSH target
nsh run apps/oarchat --target macos     # or windows / linux / ios / android / web

# 4. Run pre-push verification gates
make fmt-check && make lint && make test-nsh && make test-contract && make site-build && make visual-check
# Full suite including Postgres integration tests: make ci-local
```

</details>

---

## Frequently Asked Questions

<details>
<summary><strong>What is the difference between Self-Hosted (AGPLv3), Cloud Free, Cloud Team &amp; Cloud Business?</strong></summary>

**Self-Hosted (AGPLv3)** is `$0` forever with full capabilities (`OARCHAT_SELF_HOSTED=true`), unlimited members & history, free VAPID/UnifiedPush, and 1,500 free monthly ID-Only mobile push relay alerts (optional `$9/mo` pack raises cap to 500k/mo). **Cloud Free (`$0/mo` forever)** includes 5 GB EU R2 storage, unlimited members & history, and real-time Desktop & Web notifications with no credit card and no expiry freeze. **Cloud Team (`$24/mo`, `$288/yr`; Founding 100 `$199/yr`)** unlocks turnkey native iOS/Android lock-screen push, 100 GB storage, single-channel Magic Link guests, and daily encrypted backups. **Cloud Business (`$79/mo`, `$948/yr`)** adds 500 GB storage, SAML 2.0 / OIDC SSO, SCIM, multi-channel unbranded guests, offboarding kill-switch, and SIEM export.
</details>

<details>
<summary><strong>How do self-hosted teams get reliable iOS &amp; Android lock-screen push without building custom apps?</strong></summary>

Teammates install the official OarChat Pure Rust native mobile clients ([Google Play](https://play.google.com/store/apps/details?id=com.omachat.omachat_app) &amp; signed Android APK live today; iOS App Store currently in store review). Self-hosted servers receive **1,500 free monthly** ID-Only zero-payload push-relay pings (UTC reset), plus free VAPID Web Push and Android UnifiedPush (ntfy). Higher-volume teams can optionally subscribe to the **`$9/mo` (`$90/yr`) Official Push Relay Pack** for 500,000 alerts/month. Message text and attachments never leave your server.
</details>

<details>
<summary><strong>Can I deploy behind Cloudflare Tunnel with zero open ports without locking data into Cloudflare?</strong></summary>

Yes. Run `curl -fsSL https://oarchat.com/install.sh | sh` and choose **Cloudflare Tunnel** (`--mode tunnel`). Your server exposes zero inbound ports while keeping standard **PostgreSQL 16** and your files 100% on your own hardware, never locked into proprietary serverless databases.
</details>

<details>
<summary><strong>Can we import our Slack history and stay EU GDPR compliant with zero lock-in?</strong></summary>

Yes. Import archives natively from **6 platforms** (Slack, Mattermost, Zulip, Rocket.Chat, DiscordChatExporter, and OarChat, preserving channels, 1-level threads, reactions, files, and timestamps) to escape Slack's 90-day hide and 1-year free deletion. Official Managed Cloud runs in **Germany/EU ISO 27001** data centers with **Cloudflare R2 EU** storage and a standard GDPR DPA, and every workspace (including Cloud Free) can export a Slack-compatible ZIP archive anytime (public and workspace channels plus DMs with unanimous `export_dm_consent`).
</details>

<details>
<summary><strong>Can workspace admins or employers read employees' private DMs?</strong></summary>

No. OarChat isolates its Pure Rust Ops Console (`apps/ops_console`) at both the Cargo crate boundary and API layer, so administrators manage SSO, quotas, and audit logs without any API capability to read private DM or unsent draft bodies.
</details>

---

<p align="center">
  <strong>Support, Migration &amp; Commercial Licensing:</strong> <a href="mailto:admin@oarchat.com"><code>admin@oarchat.com</code></a> ·
  <a href="https://oarchat.com/docs/">Docs</a> ·
  <a href="https://oarchat.com/security/">EU GDPR</a> ·
  <a href="https://oarchat.com/llms.txt"><code>llms.txt</code></a><br />
  <sub>Licensed under <a href="LICENSE">GNU AGPL-3.0-only</a> · <a href="CONTRIBUTING.md">Contributing</a> · <a href="SECURITY.md">Security</a> · <a href="CODE_OF_CONDUCT.md">Code of Conduct</a> · Optional Push Relay &amp; Commercial AGPLv3 Exemptions: <a href="LICENSE-EE"><code>LICENSE-EE</code></a></sub>
</p>
