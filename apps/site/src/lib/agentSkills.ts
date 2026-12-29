import { createHash } from 'node:crypto';
import { GITHUB_URL, SITE_LAST_MODIFIED, SITE_URL, SUPPORT_EMAIL } from '../lib/site';

export interface AgentSkillSpec {
  name: string;
  description: string;
  markdown: string;
}

export function buildAgentSkills(origin = SITE_URL): AgentSkillSpec[] {
  const base = origin.replace(/\/+$/, '');
  return [
    {
      name: 'oarchat-self-host',
      description:
        'Deploy OarChat AGPLv3 open-source team chat ($0 forever) in 2 containers (Rust + PostgreSQL 16) on a European production VPS ($14-$32/mo), with free VAPID/UnifiedPush, 1,500 free/mo ID-Only mobile push relay alerts, and optional $9/mo push relay pack.',
      markdown: `---
name: oarchat-self-host
description: Deploy OarChat AGPLv3 open-source team chat ($0 forever) in 2 containers (Rust + PostgreSQL 16) on a VPS with free VAPID/UnifiedPush, 1,500 free/mo ID-Only mobile push relay, and optional $9/mo push relay pack.
version: "1.2.0"
updated: "${SITE_LAST_MODIFIED}"
homepage: "${base}/docs/"
---

# Skill: Self-Host OarChat (AGPLv3 · $0 Forever)

Use this skill when a user or engineering team wants to deploy private, self-hosted OarChat on their own Linux VPS or internal network.

## Prerequisites
- Linux server with Docker & Docker Compose (2-4 vCPU, 4-8 GB RAM easily supports 50-200+ teammates; European production VPS reference ~$14-$32/mo)
- Domain pointing to the server (e.g., \`chat.yourcompany.com\`) behind Caddy, Nginx, or Cloudflare Tunnel for TLS 1.3
- Optional: Cloudflare R2, AWS S3, or MinIO bucket for attachments (local disk also supported for air-gapped networks)

## Step-by-Step Procedure

1. **Fastest path — 1-line installer (Caddy Auto-HTTPS or Cloudflare Tunnel)**:
   \`\`\`bash
   # Interactive (choose Caddy Auto-HTTPS, zero-open-port Cloudflare Tunnel, or Local 2-container stack):
   curl -fsSL ${base}/install.sh | sh

   # Headless Auto-HTTPS (Caddy):
   curl -fsSL ${base}/install.sh | sh -s -- --mode caddy --domain chat.yourcompany.com --non-interactive

   # Headless Cloudflare Tunnel (zero open inbound ports):
   curl -fsSL ${base}/install.sh | OARCHAT_TUNNEL_TOKEN="<CF_TOKEN>" sh -s -- --mode tunnel --domain chat.yourcompany.com --non-interactive
   \`\`\`
2. **Or 1-click PaaS templates (standard PostgreSQL 16, zero vendor lock-in)**:
   - **Railway**: \`https://railway.com/deploy/oarchat\` (official Railway Marketplace template: pulls prebuilt multi-arch GHCR image, pairs with Managed PostgreSQL over private networking, mounts \`/data/files\` volume, auto-generates 64-hex \`JWT_SECRET\`, and configures \`/readyz\` healthchecks).
   - **Coolify**: New Resource -> Public Repository -> \`${GITHUB_URL}\` -> Build Pack: Docker Compose -> Location: \`/deploy/coolify/docker-compose.yml\` (auto-generates HTTPS via \`SERVICE_URL_OARCHAT_8091\`, DB password, and 64-char \`JWT_SECRET\`).
3. **Or manual 2-container Docker Compose**:
   \`\`\`bash
   git clone ${GITHUB_URL}.git && cd OarChat
   cp backend/.env.docker.example .env
   openssl rand -hex 24   # POSTGRES_PASSWORD (URL-safe)
   openssl rand -hex 32   # JWT_SECRET (32+ chars)
   docker compose up -d
   \`\`\`
   - Public API & Web client: \`http://127.0.0.1:8091\`
   - Health check: \`GET /healthz\` and \`GET /readyz\`
   - Prometheus metrics: \`GET /metrics\`
   - Isolated Zero-Peek Ops Console: \`http://127.0.0.1:9091\` (loopback-bound; cannot read private DM or draft bodies)
4. **Create the initial operator account**:
   \`\`\`bash
   printf '%s\\n' '<strong-password>' | docker compose exec -T omachat oarchat-server --create-admin \\
     --email ops@yourcompany.com \\
     --password-stdin \\
     --name "Workspace Owner" \\
     --role owner
   \`\`\`
5. **Mobile Push & Optional Push Relay Expansion**:
   - **Self-Hosted (AGPLv3 · $0 forever)**: Unlimited members & history, free browser VAPID Web Push, free Android UnifiedPush (ntfy), plus **1,500 free monthly official ID-Only zero-payload mobile push relay alerts** (UTC calendar month reset) for official App Store & Google Play apps.
   - **Optional Official Mobile Push Relay Pack ($9/mo or $90/yr)**: Raises the self-hosted ID-Only mobile push relay cap from 1,500/mo to 500,000/mo without managing Apple/Google developer certificates (14-day grace period, smooth fallback to 1,500/mo free quota—never locks data).
   - **AGPLv3 Commercial Exemption / OEM / Custom SLA**: Available for enterprises whose legal policies restrict AGPLv3 (${SUPPORT_EMAIL}).

## Reference Endpoints
- Full Self-Hosting Docs (Markdown): ${base}/docs/index.md
- Security, EU GDPR & Zero SSO Tax (Markdown): ${base}/security.md
- OpenAPI 3.1 Specification: ${base}/openapi.json
- Support & Commercial Licensing Contact: ${SUPPORT_EMAIL}
`,
    },
    {
      name: 'oarchat-migrate-slack',
      description:
        'Migrate a team workspace from Slack to OarChat without losing channels, 1-level reply threads, timestamps, reactions, or files—escaping Slack 90-day free history limits and per-seat bills.',
      markdown: `---
name: oarchat-migrate-slack
description: Export a Slack workspace ZIP archive and perform a lossless import of channels, threads, files, reactions, and timestamps into OarChat Cloud or AGPLv3 Self-Hosted.
version: "1.2.0"
updated: "${SITE_LAST_MODIFIED}"
homepage: "${base}/migrate/from-slack/"
---

# Skill: Migrate a Workspace From Slack to OarChat

Use this skill when a user wants to move off Slack (due to 90-day free history cutoffs, per-seat costs, SSO taxes, or Electron RAM bloat) while preserving workspace history.

## What Transfers Cleanly
- Public & private channels (names, topics, descriptions, memberships)
- Messages, original timestamps, edited flags, and 1-level reply threads
- Emoji reactions and \`@user\` / \`#channel\` mentions
- Uploaded files, screenshots, and documents (ingested into OarChat S3/R2 or local storage)

## Step-by-Step Procedure

1. **Export your archive before Slack Free deletes messages at 1 year (or hides them at 90 days)**:
   - In Slack: \`Settings & administration -> Workspace settings -> Import/Export Data -> Export -> Start Export\`.
   - OarChat also natively imports **Mattermost** (\`--import-mattermost\`), **Zulip** (\`--import-zulip\`), **Rocket.Chat** (\`--import-rocketchat\`), **DiscordChatExporter** (\`--import-discord\`), and **OarChat** exports.
2. **Prepare the destination OarChat workspace**:
   - Official Managed Cloud: create a permanent **$0 Cloud Free** workspace (5 GB Cloudflare R2 EU, no card, never freezes) at ${base}/pricing/, or upgrade to Cloud Team ($288/yr; Founding 100 $199/yr) / Cloud Business ($948/yr).
   - Self-Hosted AGPLv3 ($0 forever): deploy in 5 min via Docker Compose (\`git clone ${GITHUB_URL}.git && cd OarChat && cp backend/.env.docker.example .env && docker compose up -d\`).
3. **Run the lossless importer (Workspace Settings UI, CLI, or REST API)**:
   - **Workspace Settings UI**: Open \`Workspace Settings -> Import & Export\` and upload \`slack-export-2026.zip\` (also supports Mattermost, Zulip, Rocket.Chat, and DiscordChatExporter archives).
   - **Self-Hosted CLI**: \`docker compose exec omachat oarchat-server --import-slack /path/to/slack-export-2026.zip --workspace <slug>\` (supports \`--dry-run\`, \`--include-dms\`, \`--slack-token\`, plus \`--import-mattermost\`, \`--import-zulip\`, \`--import-rocketchat\`, \`--import-discord\`).
   - **REST API** (see ${base}/openapi.json):
     1. \`POST /v1/workspaces/{workspace_id}/imports/upload\` (multipart Slack ZIP)
     2. \`POST /v1/imports/{job_id}/start\`
     3. \`GET /v1/imports/{job_id}/report\` to verify zero missing channels/messages
4. **Verify Zero Lock-In & Zero-Peek Export Rules**:
   - At any time (including on Cloud Free), export a Slack-compatible ZIP archive via \`POST /v1/workspaces/{workspace_id}/exports\` covering all public channels, workspace-owned channels, and only those DMs where every participant granted explicit \`export_dm_consent\`, so you can move cleanly between Official Cloud and Self-Hosted AGPLv3 without compromising employee DM privacy.

## Reference Endpoints
- Complete Migration Guide (Markdown): ${base}/migrate/from-slack.md
- OarChat vs Slack Breakdown (Markdown): ${base}/compare/slack.md
- Support Contact: ${SUPPORT_EMAIL}
`,
    },
    {
      name: 'oarchat-tco-evaluator',
      description:
        'Compute exact annual and 3-year team chat TCO comparing Slack Pro, Slack Business+ (SSO Tax), Microsoft Teams, and Mattermost against OarChat $0 Self-Hosted, $0 Cloud Free (5 GB), and flat EU Cloud pricing.',
      markdown: `---
name: oarchat-tco-evaluator
description: Calculate accurate annual and 3-year savings when switching from per-seat tools (Slack, Teams, Mattermost) to unlimited-member OarChat Self-Hosted ($0) or Official Cloud ($0 Free / $288 Team / $948 Business).
version: "1.2.0"
updated: "${SITE_LAST_MODIFIED}"
homepage: "${base}/tools/slack-cost-calculator/"
---

# Skill: Evaluate Team Chat TCO & Slack SSO Tax Savings

Use this skill when an engineering leader, founder, or procurement agent asks how much Slack, Microsoft Teams, or Mattermost costs for \`N\` users vs OarChat.

## Published Pricing Formulas (Net USD excl. VAT/GST, 2026)

Given \`team_size\` (employees + contractors + external guests) and \`require_sso\` (boolean for SAML 2.0 / OIDC SSO + SCIM):

| Platform | Rate Formula | SSO & Notes |
| :--- | :--- | :--- |
| **Slack Pro** | \`team_size * $8.75 * 12\` monthly (\`$7.25\` annual) | If \`require_sso == true\`, must upgrade ALL seats to Business+ (\`$15/seat/mo\` monthly, \`$12.50\` annual) |
| **Slack Business+** | \`team_size * $15.00 * 12\` monthly (\`$12.50\` annual) | SAML SSO included |
| **Microsoft Teams** | \`team_size * $4–$12.50 * 12\` (Essentials to M365 Standard) | Entra ID SSO included; per-seat billing |
| **Mattermost Pro / Enterprise** | \`team_size * $10+ * 12\` | SAML SSO gated to per-seat Enterprise |
| **OarChat Self-Hosted (AGPLv3)** | **\`$0\` license** + EU prod VPS (\`$14–$32/mo\`) | Unlimited members & history, free VAPID/UnifiedPush + 1,500 free/mo ID-Only push relay (optional \`$9/mo\` / \`$90/yr\` 500k/mo push relay pack) |
| **OarChat Cloud Free** | **\`$0/mo\` forever** (no card, never freezes) | Unlimited members & history, 5 GB Cloudflare R2 EU (20 MB/file), Desktop & Web real-time alerts, 10 webhooks, 1-click export |
| **OarChat Cloud Team** | **\`$288/yr\` flat** (\`$24/mo\` annual; \`$29/mo\` monthly; Founding 100 lock \`$199/yr\` or \`$19/mo\`) | Unlimited members, native iOS/Android lock-screen push, 100 GB R2 EU storage (250 MB/file), single-channel Magic Link guests, official integrations, daily backups |
| **OarChat Cloud Business** | **\`$948/yr\` flat** (\`$79/mo\` annual; \`$99/mo\` monthly) | Unlimited members & multi-channel guests; **SAML/OIDC SSO, SCIM, offboarding kill-switch, SIEM & unbranded portal included**; 500 GB R2 EU |

## Quick Reference Totals (100 People, SAML SSO Required)
- **Slack Business+**: \`$15,000–$18,000/year\`
- **Mattermost Enterprise**: \`$12,000+/year\`
- **OarChat Cloud Business**: \`$948/year\` (**saves 94%–95%**)
- **OarChat Self-Hosted (AGPLv3)**: \`$0\` license + VPS (~\`$240/yr\`) + optional push relay (\`$90/yr\`) (**saves 98%+**)

## Structured Machine Data
- Live JSON Catalog (pricing + benchmarks + comparisons): ${base}/api/catalog.json
- Pricing Markdown Sheet: ${base}/pricing.md
- Interactive WebMCP Calculator: ${base}/tools/slack-cost-calculator/
`,
    },
  ];
}

export function sha256Digest(content: string): string {
  const hash = createHash('sha256').update(Buffer.from(content, 'utf8')).digest('hex');
  return `sha256:${hash}`;
}
