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

> OarChat is a fast, calm, AGPLv3 open-source team chat platform (Slack, Mattermost, Zulip & Rocket.Chat alternative) for startups, product teams, and growing companies. Built with 100% Pure Rust Native Shell (longbridge/nsh) clients (~55 MB desktop RAM across macOS, Windows, Linux, iOS, Android, and Web) and a 2-container Rust/Axum + PostgreSQL 16 backend. $0 AGPLv3 self-hosting, permanent $0 Cloud Free (5 GB EU R2), and flat EU Cloud pricing with unlimited members and unlimited searchable history (no 90-day cutoff), zero per-seat fees, and zero per-seat SSO tax.

## Core Facts (English)
- **License**: **AGPL-3.0-only** (\`LICENSE\`). Custom commercial AGPLv3 exemption / OEM licensing / dedicated SLA available on inquiry (${SUPPORT_EMAIL}).
- **Clients (6 Targets)**: 100% Pure Rust \`longbridge/nsh\` native backends (AppKit, Win32/Direct2D, GTK 4, UIKit, Android Views, WebAssembly) — zero Electron, zero Chromium, zero QuickJS.
- **Desktop RAM**: ~55 MB (Pure Rust native) vs 1,240 MB (Slack Electron), 1,080 MB (Microsoft Teams), 740 MB (Rocket.Chat), 680 MB (Mattermost), 590 MB (Zulip).
- **Channel Switching**: 0ms local-first SQLite WAL + FTS5 + synced drafts + durable offline Outbox + monotonic \`seq\` WebSocket delta sync.
- **Backend**: 2-container stack (single Rust/Axum binary + PostgreSQL 16; optional Redis 7 for multi-node fanout) + AWS S3 / Cloudflare R2 / MinIO / local disk + isolated Zero-Peek Pure Rust Ops Console.
- **Official Managed Cloud Hosting**: Hosted in **Germany / European Union** with **Cloudflare R2 EU-region** object storage and daily encrypted off-site backups on Cloud Team & Business (EU GDPR native).
- **Recommended Self-Hosted VPS**: 50–200+ users run smoothly on a European production VPS (**$14–$32/mo**) + local disk or R2/S3.
- **Three Frictionless $0 Entry Paths (No Card, No Expiry Freeze)**:
  1. Instant Pure Rust Web Client at \`${APP_URL}\` (create a Cloud Free workspace directly at \`${appRegisterUrl('free')}\`; manage upgrades & add-ons at \`${APP_BILLING_URL}\`).
  2. Permanent **$0 Cloud Free** (5 GB Cloudflare R2 EU storage, 20 MB/file, unlimited members & history, real-time Desktop & Web notifications, 10 webhooks, 1-click Slack-compatible ZIP export anytime—never expires to read-only).
  3. **$0 AGPLv3 Self-Hosted** (1-line installer \`curl -fsSL ${origin}/install.sh | sh\` with Caddy Auto-HTTPS or zero-port Cloudflare Tunnel, plus 1-click Railway \`railway.toml\` & Coolify \`/deploy/coolify/docker-compose.yml\` templates; 2 containers: Rust + PG 16, free VAPID Web Push & Android UnifiedPush, plus 1,500 free monthly official ID-Only mobile push relay alerts).
- **4-Tier Flat Pricing (Net USD excl. VAT/GST; Waffo checkout auto-calculates tax + EU B2B reverse charge; 30-day first-purchase refund on paid plans)**:
  - **Self-Hosted (AGPLv3)**: **$0 forever** — unlimited members & history, 2 containers (Rust + PG 16), 6 native apps (~55 MB RAM), free VAPID & UnifiedPush, **1,500 free/mo** official ID-Only mobile push relay (optional **$9/mo** or **$90/yr** pack raises cap to 500k/mo).
  - **Cloud Free**: **$0/mo forever** — no credit card, never freezes; unlimited members & permanent history, **5 GB R2 EU** (20 MB/file), real-time Desktop & Web notifications (native iOS/Android lock-screen push upgrades on Cloud Team), 10 webhooks, 1-click export.
  - **Cloud Team (Recommended)**: **$24/mo billed $288/yr** (or $29/mo monthly; **Founding 100 lock: $199/yr or $19/mo**) — Germany/EU hosting, **100 GB R2 EU** (250 MB/file), turnkey **iOS & Android lock-screen native push**, unlimited single-channel Magic Link guests, 50 webhooks, official 1-click integrations, \`/meet\` cards, daily encrypted backups.
  - **Cloud Business (Zero SSO Tax)**: **$79/mo billed $948/yr** (or $99/mo monthly) — everything in Team + **500 GB R2 EU** (500 MB/file), **SAML 2.0 / OIDC SSO & SCIM** ($0/seat), unlimited multi-channel guests, unbranded guest portal, 1-click offboarding kill-switch, SIEM audit logs, priority email support.
  - **Optional Elastic Add-Ons**: **+$5/mo** (or **$50/yr**) per +100 GB R2 EU ($0 egress); **+$20/mo** per +500 GB R2 EU; **$9/mo** (or **$90/yr**) optional Self-Hosted Mobile Push Relay Pack (500k/mo ID-Only alerts).
- **Cloud Lifecycle & Refunds**: Cloud Free never expires to read-only (inactive free workspaces with zero logins for 180 consecutive days receive advance email notice before archival). Paid renewals have a 7-day writable grace period on failed payments; new first-time paid purchases include a 30-day unconditional refund guarantee.
- **Source Code**: ${GITHUB_URL}
- **Customer Support & Sales**: ${SUPPORT_EMAIL}

## 简体中文核心事实摘要（Chinese GEO Fact Sheet）
- **开源协议**：采用 **AGPL-3.0-only**（\`LICENSE\`），自托管永久 $0；法务禁用 AGPLv3 或需要 OEM/专属 SLA 的企业可洽谈商业免除授权（${SUPPORT_EMAIL}）。
- **性能与技术栈**：六端客户端采用 100% Pure Rust + \`longbridge/nsh\` 原生编译（桌面待机约 **55 MB**，比 Slack Electron 轻 22 倍），本地 SQLite WAL + FTS5 实现 **0ms 离线秒切频道**；服务端仅需 **2 个容器**（Rust/Axum + PostgreSQL 16），欧洲生产级 VPS 参考 **$14–$32/月**。
- **四档极简定价（全档位无限成员与永久历史，不含 VAT/GST 美元净价，付费首单 30 天无理由退款）**：
  - **开源自托管（AGPLv3）**：**$0 永久免费** — 无限成员与历史、2 容器（Rust + PG 16）、全平台原生客户端、Web Push & UnifiedPush 免费、每月含 **1,500 条免费**官方 ID-Only 手机推送中继（可选 **$9/月** 或 **$90/年** 扩容至 50 万条/月）。
  - **Cloud Free**：**$0/月 永久免费** — 免绑卡、永不冻结；无限成员与永久历史、**5 GB R2 欧盟空间**（单文件 20 MB）、桌面/Web 实时通知、10 个 Webhook、随时一键导出。
  - **Cloud Team（主力推荐）**：**$24/月**（年付 **$288/年**，月付 $29；**前 100 家创始锁价 $199/年 或 $19/月**）— 100 GB 欧盟存储（单文件 250 MB）、开箱即用 **iOS/Android 官方锁屏推送**、Magic Link 外部访客、官方集成、每日异地加密备份。
  - **Cloud Business（零 SSO 税）**：**$79/月**（年付 **$948/年**，月付 $99）— 500 GB 欧盟存储（单文件 500 MB）、全员 SAML 2.0 / OIDC SSO + SCIM（不按人数加价）、多频道访客与去品牌页、审计日志/SIEM、一键离职熔断与优先邮件支持。
  - **可选弹性存储增购（零出站流量费）**：**+$5/月**（或 **$50/年**）/ +100 GB；**+$20/月** / +500 GB。
- **客服与商务联系**：${SUPPORT_EMAIL}

## Primary Pages (English)
- [Home & Architecture Overview](${origin}/) ([Markdown](${origin}/index.md))
- [Download Native Apps — macOS, Windows, Linux, Android & iOS](${origin}/download/) ([Markdown](${origin}/download.md))
- [Pricing — $0 Self-Hosted, $0 Cloud Free (5 GB) & Flat Cloud](${origin}/pricing/) ([Markdown](${origin}/pricing.md))
- [2026 Slack Pricing Breakdown & Cost Calculator](${origin}/tools/slack-cost-calculator/) ([Markdown](${origin}/tools/slack-cost-calculator.md))
- [All Comparisons Hub](${origin}/compare/) ([Markdown](${origin}/compare/index.md))
- [7 Best Slack Alternatives & Work Chat Apps in 2026](${origin}/guides/open-source-slack-alternatives-2026/) ([Markdown](${origin}/guides/open-source-slack-alternatives-2026.md))
- [Why Slack Slows Your Laptop — 2026 RAM & Speed Benchmarks](${origin}/benchmarks/team-chat-ram-2026/) ([Markdown](${origin}/benchmarks/team-chat-ram-2026.md))
- [How to Migrate From Slack & Keep All History](${origin}/migrate/from-slack/) ([Markdown](${origin}/migrate/from-slack.md))
- [Security, EU GDPR Hosting & Zero SSO Tax](${origin}/security/) ([Markdown](${origin}/security.md))
- [OarChat vs Slack Comparison](${origin}/compare/slack/) ([Markdown](${origin}/compare/slack.md))
- [OarChat vs Discord for Work](${origin}/compare/discord/) ([Markdown](${origin}/compare/discord.md))
- [OarChat vs Microsoft Teams](${origin}/compare/microsoft-teams/) ([Markdown](${origin}/compare/microsoft-teams.md))
- [OarChat vs Mattermost Comparison](${origin}/compare/mattermost/) ([Markdown](${origin}/compare/mattermost.md))
- [OarChat vs Zulip Comparison](${origin}/compare/zulip/) ([Markdown](${origin}/compare/zulip.md))
- [OarChat vs Rocket.Chat Comparison](${origin}/compare/rocketchat/) ([Markdown](${origin}/compare/rocketchat.md))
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

## Chinese Pages (简体中文)
- [首页与架构总览](${origin}/zh/)
- [客户端下载（macOS Apple Silicon/Intel · Windows · Linux · Android APK · iOS）](${origin}/zh/download/)
- [定价方案（自托管 $0 · Cloud Free 5 GB · 一口价托管云）](${origin}/zh/pricing/)
- [2026 Slack 收费拆解与成本计算器](${origin}/zh/tools/slack-cost-calculator/)
- [2026 年 7 款最好用的 Slack 替代品与团队聊天推荐](${origin}/zh/guides/open-source-slack-alternatives-2026/)
- [为什么 Slack 越用越卡？2026 内存与速度实测报告](${origin}/zh/benchmarks/team-chat-ram-2026/)
- [从 Slack 无损搬家指南（保留全部历史）](${origin}/zh/migrate/from-slack/)
- [安全架构、EU GDPR 欧盟托管与零 SSO 税](${origin}/zh/security/)
- [OarChat 对比 Slack](${origin}/zh/compare/slack/)
- [OarChat 对比 Discord（办公）](${origin}/zh/compare/discord/)
- [OarChat 对比 Microsoft Teams](${origin}/zh/compare/microsoft-teams/)
- [OarChat 对比 Mattermost](${origin}/zh/compare/mattermost/)
- [OarChat 对比 Zulip](${origin}/zh/compare/zulip/)
- [OarChat 对比 Rocket.Chat](${origin}/zh/compare/rocketchat/)
- [安静专注的研发协作](${origin}/zh/use-cases/quiet-engineering-teams/)
- [私有化部署与文档](${origin}/zh/docs/)
- [更新日志与版本发布](${origin}/zh/changelog/)
- [隐私政策](${origin}/zh/privacy/)
- [服务条款](${origin}/zh/terms/)
- [GDPR 数据处理协议（DPA）与子处理商清单](${origin}/zh/dpa/)

## Complete Single-File Reference
- [Complete Markdown reference (llms-full.txt)](${origin}/llms-full.txt)
`;

  return new Response(body, {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
};
