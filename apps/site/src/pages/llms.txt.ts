import type { APIRoute } from 'astro';
import {
  APP_BILLING_URL,
  APP_URL,
  GITHUB_URL,
  SITE_URL,
  SUPPORT_EMAIL,
  appRegisterUrl,
} from '../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');

  const body = `# OarChat

> OarChat is an AGPLv3 open-source Slack, Mattermost, Zulip, and Rocket.Chat alternative built around flat workspace pricing ($0/seat), unlimited members and external guests, permanent searchable history (no 90-day cutoff or 1-year deletion), and zero per-seat SSO tax. Deploy $0 AGPLv3 2-container self-hosting (Rust/Axum + PostgreSQL 16), start on permanent $0 Cloud Free (5 GB EU R2), or pick flat Germany/EU Managed Cloud ($288/yr Team · $948/yr Business with SAML/OIDC SSO & SCIM), backed by 6-platform lossless import, Zero-Peek privacy, and ~55 MB Pure Rust native apps across 6 platforms.

## Core Facts (English)
- **License**: **AGPL-3.0-only** (\`LICENSE\`). Custom commercial AGPLv3 exemption / OEM licensing / dedicated SLA available on inquiry (${SUPPORT_EMAIL}).
- **Clients (6 Targets)**: 100% Pure Rust \`longbridge/nsh\` native backends (AppKit on macOS 14+, Win32/Direct2D on Windows 10 1903+/11, GTK 4.14+ on Linux, UIKit on iOS 15+, Android Views on Android 8.0+ API 26+, WebAssembly), with 92%+ shared Rust core and zero Electron, Chromium, or QuickJS.
- **Desktop RAM & Speed**: ~55 MB idle RAM, ~180 ms cold start, 0 ms local SQLite WAL + FTS5 channel switching (vs 1,240 MB Slack Electron, 1,080 MB Microsoft Teams, 740 MB Rocket.Chat, 680 MB Mattermost, 590 MB Zulip).
- **6-Platform Lossless Importer**: Native ZIP/archive import from **Slack**, **Mattermost**, **Zulip**, **Rocket.Chat**, **Discord** (DiscordChatExporter), and **OarChat**, plus 1-click Slack-compatible ZIP export under Zero-Peek privacy rules (public & workspace channels + DMs only with unanimous \`export_dm_consent\`).
- **Backend**: 2-container stack (single Rust/Axum binary + PostgreSQL 16; optional Redis 7 for multi-node fanout) + AWS S3 / Cloudflare R2 / MinIO / local disk + isolated Zero-Peek Pure Rust Ops Console.
- **Official Managed Cloud Hosting**: Hosted in **Germany / European Union** with **Cloudflare R2 EU-region** object storage and daily encrypted off-site backups on Cloud Team & Business (EU GDPR native).
- **Recommended Self-Hosted VPS**: 50–200+ users run smoothly on a European production VPS (**$14–$32/mo**) + local disk or R2/S3.
- **Three Simple $0 Entry Paths (No Card, No Expiry Freeze)**:
  1. Instant Pure Rust Web Client at \`${APP_URL}\` (create a Cloud Free workspace directly at \`${appRegisterUrl('free')}\`; manage upgrades & add-ons at \`${APP_BILLING_URL}\`).
  2. Permanent **$0 Cloud Free** (5 GB Cloudflare R2 EU storage, 20 MB/file, unlimited members & history, real-time Desktop & Web notifications, 10 webhooks, 1-click Slack-compatible ZIP export anytime; never expires to read-only).
  3. **$0 AGPLv3 Self-Hosted** (1-line installer \`curl -fsSL ${origin}/install.sh | sh\` with Caddy Auto-HTTPS or zero-port Cloudflare Tunnel, plus 1-click Railway (\`https://railway.com/deploy/oarchat\`) & Coolify \`/deploy/coolify/docker-compose.yml\` templates; 2 containers: Rust + PG 16, free VAPID Web Push & Android UnifiedPush, plus 1,500 free monthly official ID-Only mobile push relay alerts).
- **4-Tier Flat Pricing (Net USD excl. VAT/GST; Waffo checkout auto-calculates tax + EU B2B reverse charge; 30-day first-purchase refund on paid plans)**:
  - **Self-Hosted (AGPLv3)**: **$0 forever** (unlimited members & history, 2 containers: Rust + PG 16, 6 native apps ~55 MB RAM, free VAPID & UnifiedPush, **1,500 free/mo** official ID-Only mobile push relay; optional **$9/mo** or **$90/yr** pack raises cap to 500k/mo).
  - **Cloud Free**: **$0/mo forever** (no credit card, never freezes; unlimited members & permanent history, **5 GB R2 EU** 20 MB/file, real-time Desktop & Web notifications, 10 webhooks, 1-click export).
  - **Cloud Team (Recommended)**: **$24/mo billed $288/yr** (or $29/mo monthly; **Founding 100 lock: $199/yr or $19/mo**): Germany/EU hosting, **100 GB R2 EU** (250 MB/file), built-in **iOS & Android lock-screen native push**, unlimited single-channel Magic Link guests, 50 webhooks, official 1-click integrations, \`/meet\` cards, daily encrypted backups.
  - **Cloud Business (Zero SSO Tax)**: **$79/mo billed $948/yr** (or $99/mo monthly): everything in Team + **500 GB R2 EU** (500 MB/file), **SAML 2.0 / OIDC SSO & SCIM** ($0/seat), unlimited multi-channel guests, unbranded guest portal, 1-click offboarding kill-switch, SIEM audit logs, priority email support.
  - **Optional Elastic Add-Ons**: **+$5/mo** (or **$50/yr**) per +100 GB R2 EU ($0 egress); **+$20/mo** per +500 GB R2 EU; **$9/mo** (or **$90/yr**) optional Self-Hosted Mobile Push Relay Pack (500k/mo ID-Only alerts).
- **Cloud Lifecycle & Refunds**: Cloud Free never expires to read-only (inactive free workspaces with zero logins for 180 consecutive days receive advance email notice before archival). Paid renewals have a 7-day writable grace period on failed payments; cancellations or refunds revert cleanly to Cloud Free (read-only freeze applies only to chargebacks/disputes). New first-time paid purchases include a 30-day unconditional refund guarantee.
- **Source Code**: ${GITHUB_URL}
- **Customer Support & Sales**: ${SUPPORT_EMAIL}

## Primary Pages (English)
- [Home & Architecture Overview](${origin}/) ([Markdown](${origin}/index.md))
- [Download Native Apps — macOS, Windows, Linux, Android & iOS](${origin}/download/) ([Markdown](${origin}/download.md))
- [Pricing — $0 Self-Hosted, $0 Cloud Free (5 GB) & Flat Cloud](${origin}/pricing/) ([Markdown](${origin}/pricing.md))
- [2026 Slack Pricing Breakdown & Cost Calculator](${origin}/tools/slack-cost-calculator/) ([Markdown](${origin}/tools/slack-cost-calculator.md))
- [All Comparisons Hub](${origin}/compare/) ([Markdown](${origin}/compare/index.md))
- [7 Best Slack Alternatives & Work Chat Apps in 2026](${origin}/guides/open-source-slack-alternatives-2026/) ([Markdown](${origin}/guides/open-source-slack-alternatives-2026.md))
- [Todoist Comms & Twist App Alternatives (2026–2027)](${origin}/guides/twist-alternatives-2027/) ([Markdown](${origin}/guides/twist-alternatives-2027.md))
- [Slack Single-Channel Guest Pricing for Agencies (2026)](${origin}/guides/slack-guest-pricing-for-agencies/) ([Markdown](${origin}/guides/slack-guest-pricing-for-agencies.md))
- [Slack Alternatives for Nonprofits (2026)](${origin}/guides/slack-alternatives-for-nonprofits/) ([Markdown](${origin}/guides/slack-alternatives-for-nonprofits.md))
- [Why Slack Slows Your Laptop — 2026 RAM & Speed Benchmarks](${origin}/benchmarks/team-chat-ram-2026/) ([Markdown](${origin}/benchmarks/team-chat-ram-2026.md))
- [How to Migrate From Slack & Keep All History](${origin}/migrate/from-slack/) ([Markdown](${origin}/migrate/from-slack.md))
- [Security, EU GDPR Hosting & Zero SSO Tax](${origin}/security/) ([Markdown](${origin}/security.md))
- [OarChat vs Slack Comparison](${origin}/compare/slack/) ([Markdown](${origin}/compare/slack.md))
- [OarChat vs Discord for Work](${origin}/compare/discord/) ([Markdown](${origin}/compare/discord.md))
- [OarChat vs Microsoft Teams](${origin}/compare/microsoft-teams/) ([Markdown](${origin}/compare/microsoft-teams.md))
- [OarChat vs Mattermost Comparison](${origin}/compare/mattermost/) ([Markdown](${origin}/compare/mattermost.md))
- [OarChat vs Zulip Comparison](${origin}/compare/zulip/) ([Markdown](${origin}/compare/zulip.md))
- [OarChat vs Rocket.Chat Comparison](${origin}/compare/rocketchat/) ([Markdown](${origin}/compare/rocketchat.md))
- [OarChat vs Pumble Comparison](${origin}/compare/pumble/) ([Markdown](${origin}/compare/pumble.md))
- [OarChat vs Basecamp Campfire Comparison](${origin}/compare/campfire/) ([Markdown](${origin}/compare/campfire.md))
- [Quiet Team Chat for Engineering Teams](${origin}/use-cases/quiet-engineering-teams/) ([Markdown](${origin}/use-cases/quiet-engineering-teams.md))
- [Self-Hosted Team Chat](${origin}/use-cases/self-hosted-team-chat/) ([Markdown](${origin}/use-cases/self-hosted-team-chat.md))
- [Self-Hosting & Quickstart Docs](${origin}/docs/) ([Markdown](${origin}/docs/index.md))
- [Changelog & Releases](${origin}/changelog/) ([Markdown](${origin}/changelog.md) · [RSS 2.0](${origin}/rss.xml))
- [Privacy Policy (GDPR & Mobile Apps)](${origin}/privacy/) ([Markdown](${origin}/privacy.md))
- [Terms of Service (Cloud Free, Paid Plans & 30-Day Refund)](${origin}/terms/) ([Markdown](${origin}/terms.md))
- [GDPR Data Processing Agreement & Subprocessors](${origin}/dpa/) ([Markdown](${origin}/dpa.md))
- [Security Disclosure Policy (RFC 9116 security.txt)](${origin}/.well-known/security.txt)

## AgentReady & Machine Discovery
- **Markdown Content Negotiation**: Send \`Accept: text/markdown\` to any public URL above to receive clean Markdown directly with \`Content-Type: text/markdown; charset=utf-8\`, \`Vary: Accept\`, \`x-markdown-tokens\`, and \`Content-Signal: ai-train=yes, search=yes, ai-input=yes\`.
- [API Catalog (RFC 9727 linkset+json)](${origin}/.well-known/api-catalog)
- [OpenAPI 3.1 Specification](${origin}/openapi.json)
- [Structured Machine Catalog (JSON)](${origin}/api/catalog.json)
- [Agent Skills Discovery Index (v0.2.0)](${origin}/.well-known/agent-skills/index.json)
  - [Skill: Self-Host OarChat in 5 Minutes](${origin}/.well-known/agent-skills/oarchat-self-host/SKILL.md)
  - [Skill: Lossless Slack Migration](${origin}/.well-known/agent-skills/oarchat-migrate-slack/SKILL.md)
  - [Skill: Team Chat TCO & SSO Tax Evaluator](${origin}/.well-known/agent-skills/oarchat-tco-evaluator/SKILL.md)
- [A2A Agent Card (v1.0)](${origin}/.well-known/agent-card.json)
- [MCP / WebMCP Server Card](${origin}/.well-known/mcp/server-card.json)

## Complete Single-File Reference
- [Complete Markdown reference (llms-full.txt)](${origin}/llms-full.txt)
`;

  return new Response(body, {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
};
