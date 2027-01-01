import type { FaqItem } from '../lib/seo';
import type { Locale } from '../lib/site';

export interface ChangelogEntry {
  id: string;
  version: string;
  date: string; // YYYY-MM-DD
  rfc822Date: string;
  category: string;
  title: string;
  summary: string;
  highlights: string[];
}

export interface ChangelogPageData {
  title: string;
  description: string;
  eyebrow: string;
  h1: string;
  verdict: string;
  entries: ChangelogEntry[];
  faqs: FaqItem[];
}

export const CHANGELOG_DATA: Record<Locale, ChangelogPageData> = {
  en: {
    title: 'Changelog & Releases — OarChat (Pure Rust Team Chat)',
    description:
      'Track OarChat product releases across 6-platform Pure Rust clients (~55 MB RAM), Rust/Axum server, Germany/EU GDPR compliance & AgentReady APIs.',
    eyebrow: 'Releases · RSS & Product Updates',
    h1: 'OarChat Changelog',
    verdict:
      'Follow every milestone across OarChat’s 100% Pure Rust clients (longbridge/nsh), single-binary Rust/Axum + PostgreSQL 16 backend, Slack importer, EU GDPR infrastructure, and AgentReady discovery endpoints. Subscribe via RSS 2.0 (/rss.xml) or read in plain Markdown (/changelog.md).',
    entries: [
      {
        id: 'v1-0-10',
        version: 'v1.0.10',
        date: '2027-01-01',
        rfc822Date: 'Fri, 01 Jan 2027 12:35:00 GMT',
        category: 'Issues, File Preview & Pulse GeoIP',
        title: 'OarChat Issues Tracker, Unified Apps Shell, Zero-Cloud Local File Preview & Auto-Cached Pulse GeoIP',
        summary:
          'Shipped all-platform v1.0.10 introducing OarChat Issues (Triage, Active Cycles, Projects/Roadmap, reusable Labels, Subtasks, Git branch naming rules & auto-state webhooks) inside a unified Desktop & Mobile Apps shell, zero-cloud native multi-format local file preview (Office/PDF/archives/SVG/code/Diff) with hardened parser bounds, auto-cached monthly DB-IP Lite Pulse GeoIP with verified edge headers, unified Quiet Precision share cards, full-color desktop tray bitmaps, and 40k messaging.',
        highlights: [
          'Launched OarChat Issues inside a unified Desktop & Mobile Apps shell: Triage, Active Cycles, Projects & Roadmap timeline, reusable Labels, Subtasks, Activity/Comments, Git branch naming rules, Git webhooks, and strict 4-role Guest RBAC with redacted deleted/declined cards.',
          'Added zero-cloud local file preview for XLSX/XLSB/XLS/ODS/CSV/TSV, DOCX/ODT/RTF, PPTX/ODP, PDF, ZIP/TAR/GZ, SVG, JSON/YAML/TOML, and Diff with strict anti-ZIP-bomb, sparse spreadsheet, SVG/WebP header, and PDF /FlateDecode pre-flight bounds.',
          'Added auto-cached monthly DB-IP Lite .mmdb Pulse GeoIP resolution with verified edge geo headers, unified Quiet Precision channel share cards across Beacon/Pulse/Notebook/Meetings, 96x96 full-color RGBA8 Windows/Linux tray bitmaps, and 40k messaging.',
        ],
      },
      {
        id: 'v1-0-9',
        version: 'v1.0.9',
        date: '2026-12-30',
        rfc822Date: 'Wed, 30 Dec 2026 04:55:00 GMT',
        category: 'Security Audit, Beacon Redesign & Networking',
        title: 'Full-Project Security & Zero-Peek Audit, Beacon Monitor Redesign, Proxy/Sleep-Wake Recovery & NSH 0.11.1',
        summary:
          'Shipped all-platform v1.0.9 with a full-project security, Zero-Peek privacy, 4-role RBAC & scope-bound E2EE Notebook hardening pass, a redesigned Desktop & Mobile Beacon server monitor with interactive dual-series charts and private alert-channel redaction, resilient WebSocket HTTP CONNECT / SOCKS5h proxy and sleep/wake recovery, Pulse long-range rollup metrics, automated multi-platform oarchat-agent release binaries with SHA-256 checksums, and longbridge/nsh 0.11.1 + Rust 1.101.0.',
        highlights: [
          'Completed full-project security & Zero-Peek audit hardening: remediated Web blob XSS, bound E2EE Notebook envelopes to workspace/user scope, tightened 4-role RBAC, local/media cache isolation, SSRF net_guard validation, and PostgreSQL cascade/lookup indexes (0089).',
          'Redesigned OarChat Beacon across Desktop and Mobile with a calm 4-core KPI grid, equal-height host cards, interactive dual-series charts with proportional outage-gap axis, Docker/Processes/Probes tabs, atomic ack-all incidents, and consistent private alert-channel redaction.',
          'Added 3-state connection grace window, sleep/wake & network-handoff WebSocket recovery, native HTTP CONNECT / SOCKS5h proxy + platform TLS verifier, Pulse long-range rollups (0087), automated Linux/macOS oarchat-agent release binaries, and upgraded to nsh 0.11.1 + Rust 1.101.0.',
        ],
      },
      {
        id: 'v1-0-8',
        version: 'v1.0.8',
        date: '2026-12-27',
        rfc822Date: 'Sun, 27 Dec 2026 19:48:00 GMT',
        category: 'Analytics, Monitoring & Apps Hub',
        title: 'OarChat Pulse Web Analytics, Beacon Server Monitor, Workspace Apps Hub & Bot Signing Secrets',
        summary:
          'Shipped all-platform v1.0.8 introducing OarChat Pulse native web analytics & IVT anti-fraud (with standalone read-only MCP server), OarChat Beacon server & endpoint monitoring (outbound-only oarchat-agent + SSRF-hardened HTTPS/TCP/TLS probes + channel status cards), a unified Workspace Apps Hub with rail pinning, encrypted per-bot HMAC signing secrets & custom avatars, and built-in Developer Docs with AI Spec (llms.txt).',
        highlights: [
          'Launched OarChat Pulse native website analytics & invalid-traffic (IVT) anti-fraud with isolated ingest/query PostgreSQL pools, daily-partitioned events, Core Web Vitals, Funnels, Public Share, AI Insights, AdGuard anti-replay verification, and a standalone read-only MCP server.',
          'Launched OarChat Beacon server & uptime monitoring featuring an outbound-only Rust telemetry agent (CPU/RAM/disk/network/processes/Docker), SSRF-hardened HTTPS/TCP/TLS certificate expiry probes, sustained-threshold & container restart/OOM alerts, and Guest-redacted channel cards.',
          'Added unified Workspace Apps Hub (Pulse, Beacon) with pin-to-rail shortcuts, Home sidebar triage views, per-bot encrypted HMAC-SHA256 signing secrets (oar_whsec_*), custom uploaded bot avatars, and in-app Developer Docs with AI Spec (llms.txt).',
        ],
      },
      {
        id: 'v1-0-7',
        version: 'v1.0.7',
        date: '2026-12-27',
        rfc822Date: 'Sun, 27 Dec 2026 05:30:00 GMT',
        category: 'Live Support, Integrations & Mobile',
        title: 'Live Support Website Widget, Workspace Bots, Slash Commands, Email-to-Channel, Schedules & Native Mobile Media Picker',
        summary:
          'Shipped all-platform v1.0.7 featuring a one-line embeddable Live Support website widget with in-app agent workbench and offline email replies, Workspace Bots, Custom Slash Commands with Structured Stream Cards and /note internal isolation, two-way Email-to-Channel routing, timezone-aware Scheduled Messages & /remind, native iOS/Android camera & gallery media picker, and non-sandboxed macOS Developer ID auto-updates.',
        highlights: [
          'Launched one-line embeddable Live Support website widget (Shadow DOM launcher, sandboxed iframe, HMAC visitor identity, domain CORS/CSP allowlists), in-app agent workbench with single/round-robin/pool routing, instant push deep-links, and coalesced bilingual offline email replies.',
          'Added Developer Console, Workspace Bots with channel allowlists & multipart uploads, Custom Slash Commands with signed callbacks & interactive Structured Stream Cards, /note internal guest isolation, two-way Email-to-Channel ingestion, and timezone-aware Scheduled Messages & /remind.',
          'Shipped native iOS (PHPicker / camera / AVAssetExportSession) and Android (PICK_IMAGES / camera) media capture & staging, removed macOS App Sandbox on Developer ID builds (with automatic one-time data migration) for reliable /Applications self-updates, and optimized README & site assets.',
        ],
      },
      {
        id: 'v1-0-6',
        version: 'v1.0.6',
        date: '2026-12-26',
        rfc822Date: 'Sat, 26 Dec 2026 08:00:00 GMT',
        category: 'Enterprise, Push & Security',
        title: 'Enterprise SSO/SCIM & White-Label Console, Native APNs/FCM Push, Video Posters, File Dedup & Security Hardening',
        summary:
          'Shipped all-platform v1.0.6 featuring full in-app Workspace Enterprise management (OIDC / SAML 2.0 SSO, DNS domain verification, SCIM 2.0 provisioning, white-label login branding), native iOS APNs & Android Google FCM HTTP v1 push notifications with deep-linking, cross-platform video posters, SHA-256 instant file deduplication, comprehensive security audit hardening, multi-arch GHCR Docker images, and official Google Play availability.',
        highlights: [
          'Added in-app Workspace Enterprise console for OIDC / SAML 2.0 SSO, DNS domain verification, SCIM 2.0 tokens, and white-label login customization across clients and Ops Console.',
          'Shipped native iOS APNs and Android Firebase Cloud Messaging (FCM HTTP v1) push bridges with notification deep-linking, FCM-bundled official Android builds, and live Ops Console FCM credential probing.',
          'Added cross-platform video poster extraction, workspace-scoped SHA-256 instant file deduplication, comprehensive security audit hardening, and multi-arch GHCR Docker releases with 1-click deploy templates.',
        ],
      },
      {
        id: 'v1-0-5',
        version: 'v1.0.5',
        date: '2026-12-25',
        rfc822Date: 'Fri, 25 Dec 2026 05:00:00 GMT',
        category: 'Native Engine & Rich Media',
        title: 'NSH 0.11.0 Upgrade, Native LaTeX Math, Code Editor, Data Tables & Privacy Window Protection',
        summary:
          'Shipped all-platform v1.0.5 powered by longbridge/nsh 0.11.0 across macOS, Windows, Linux, iOS, Android, Web, and the isolated Ops Console, adding native LaTeX math rendering (ratex), an enhanced Notebook code editor, virtualized Data Tables in Audit Logs & Ops Console, OS-level screenshot privacy protection, a native shortcut recorder, OS mediaSession controls, and ABI-aware Android self-update manifests.',
        highlights: [
          'Upgraded all 6 native platforms and the isolated Ops Console to longbridge/nsh 0.11.0 with faster native rendering and updated Web runtime bindings.',
          'Added native LaTeX math rendering (ratex) in messages and Notebook blocks, an enhanced syntax-highlighted Notebook code editor, and high-density virtualized Data Tables in Audit Logs & Ops Console.',
          'Added OS-level privacy window protection when viewing encrypted Notebook secrets, a native global shortcut recorder, OS mediaSession controls, and ABI-aware Android Ed25519-signed self-update manifests.',
        ],
      },
      {
        id: 'v1-0-4',
        version: 'v1.0.4',
        date: '2026-12-25',
        rfc822Date: 'Fri, 25 Dec 2026 03:30:00 GMT',
        category: 'E2EE Notebook & Auth',
        title: 'End-to-End Encrypted Notebook, 6-Digit Email OTP Flows & Cross-Platform In-App Updater',
        summary:
          'Shipped all-platform v1.0.4 featuring a Zero-Knowledge End-to-End Encrypted Notebook (Argon2id + XChaCha20-Poly1305 + X25519 channel envelopes, encrypted folders & images, Face ID quick unlock, local FTS5 search), unified 6-digit email OTP verification/reset flows, Android self-update manifests, live upload progress, and cooperative Web KDF/media slicing.',
        highlights: [
          'Launched Zero-Knowledge Encrypted Notebook for private and channel-shared notes with client-side Argon2id + XChaCha20-Poly1305 encryption, X25519 member envelopes, encrypted nested folders, encrypted image attachments, and conflict-safe offline sync.',
          'Unified email verification and password reset onto instant 6-digit single-use email OTP codes across desktop, mobile, and Web clients.',
          'Added Ed25519-signed Android in-app update manifests, live composer/thread upload progress indicators, and cooperative time-sliced Web KDF & media decoding.',
        ],
      },
      {
        id: 'v1-0-3',
        version: 'v1.0.3',
        date: '2026-12-24',
        rfc822Date: 'Thu, 24 Dec 2026 02:30:00 GMT',
        category: 'Clients & Security',
        title: 'Pinyin @ Mentions, Native Mobile OAuth/SSO & Media Picker, Windows .exe Installers & Offline Demo',
        summary:
          'Shipped all-platform v1.0.3 Pure Rust native clients (macOS Retina DMG, Windows x64/ARM64 Inno Setup .exe, Linux x64/ARM64, Android signed APK, iOS 120Hz TestFlight, and Web Client) with Pinyin @ mention search, native mobile OAuth/SSO & photo/video pickers, instant pure-memory offline demo mode, and SQLite/Ops Console hardening.',
        highlights: [
          'Added full Pinyin & initials search inside the @ mention picker alongside Markdown rendering, rich composer, and link preview refinements.',
          'Shipped native mobile OAuth/SSO sessions, native photo/video media pickers, 120Hz ProMotion frame-rate support on iOS, and actionable inline auth validation.',
          'Shipped Quiet Precision Windows native .exe installers (x64 & ARM64, zero-UAC per-user, oarchat:// protocol, 8 MB zstd delta auto-update support) and instant local offline demo mode.',
        ],
      },
      {
        id: 'v1-0-2',
        version: 'v1.0.2',
        date: '2026-12-21',
        rfc822Date: 'Mon, 21 Dec 2026 09:00:00 GMT',
        category: 'Compliance & Licensing',
        title: 'AGPLv3 $0 Self-Hosting, Permanent Cloud Free (5 GB), 30-Day Refund & EU GDPR Center',
        summary:
          'Simplified to 4 transparent flat tiers ($0 AGPLv3 Self-Hosted, permanent $0 Cloud Free with 5 GB EU R2, $288/yr Cloud Team, $948/yr Cloud Business), unified Official Cloud hosting to Germany/EU + Cloudflare R2 EU, upgraded to a 30-day first-purchase refund policy, and published full Privacy Policy, Terms of Service, Article 28 GDPR DPA, and RFC 9116 security.txt.',
        highlights: [
          'Launched 4-Tier Flat Pricing: Self-Hosted AGPLv3 ($0 forever with 1,500 free/mo push relay & optional $9/mo pack), Cloud Free ($0 forever, 5 GB EU R2, Desktop & Web alerts, never freezes), Cloud Team ($24/mo billed $288/yr; Founding 100 $199/yr, adding native iOS/Android push), and Cloud Business ($79/mo billed $948/yr).',
          'Published /privacy/, /terms/, and /dpa/ with 30-day first-purchase refund terms, permanent Cloud Free 180-day inactivity notice policy, and 7-day past-due grace period.',
          'Added /.well-known/security.txt (RFC 9116), HSTS/CSP headers, and English-default bilingual auth handoff pages without losing tokens.',
        ],
      },
      {
        id: 'v1-0-1',
        version: 'v1.0.1',
        date: '2026-12-19',
        rfc822Date: 'Sat, 19 Dec 2026 09:00:00 GMT',
        category: 'AgentReady & API',
        title: 'Full AgentReady Discovery: OpenAPI 3.1, WebMCP, Agent Skills & Markdown Negotiation',
        summary:
          'Made oarchat.com natively machine-discoverable for AI coding assistants and procurement agents via RFC 9727 API Catalog, OpenAPI 3.1.0, Agent Skills Discovery v0.2.0 (SHA-256 verified), A2A v1.0 Agent Card, MCP Server Card, browser-native WebMCP tools, and Edge Accept: text/markdown negotiation.',
        highlights: [
          'Shipped 3 verifiable Agent Skills (oarchat-self-host, oarchat-migrate-slack, oarchat-tco-evaluator) with build-time SHA-256 digests.',
          'Added Cloudflare Pages Edge Middleware serving clean text/markdown with x-markdown-tokens, Vary: Accept, and Content-Signal headers.',
          'Registered 4 safe browser-native WebMCP tools (TCO savings calculator, 2026 RAM benchmarks, flat pricing lookup, and pre-fill signup dialog).',
        ],
      },
      {
        id: 'v1-0-0',
        version: 'v1.0.0',
        date: '2026-12-10',
        rfc822Date: 'Thu, 10 Dec 2026 09:00:00 GMT',
        category: 'Core Release',
        title: '100% Pure Rust 6-Platform Native Clients (~55 MB RAM) & Single-Binary Rust Server',
        summary:
          'General architecture milestone: 6 native targets compiled via longbridge/nsh (macOS AppKit, Windows Win32/Direct2D, Linux GTK 4, iOS UIKit, Android Views, WebAssembly) paired with a single-binary Rust/Axum + PostgreSQL 16 backend and Zero-Peek isolated Ops Console.',
        highlights: [
          'Measured ~55 MB desktop idle RAM, ~180 ms cold start, and 0 ms offline channel switching via embedded SQLite WAL + FTS5.',
          'Shipped 1-level docked threads, synced cross-device drafts, durable offline Outbox, Focus Mode, and Save for Later queue.',
          'Shipped 2-container AGPLv3 self-hosting (Rust + PostgreSQL 16) with unlimited members, unlimited history, and free VAPID / UnifiedPush + 1,500 free monthly official ID-Only mobile push relay alerts.',
        ],
      },
      {
        id: 'v0-9-0',
        version: 'v0.9.0',
        date: '2026-11-24',
        rfc822Date: 'Tue, 24 Nov 2026 09:00:00 GMT',
        category: 'Migration & Cloud',
        title: '1-Click Lossless Slack ZIP Importer, Germany/EU Cloud & ID-Only Mobile Push Relay',
        summary:
          'Solved the two biggest blockers to leaving Slack: lossless migration past the 90-day cutoff and reliable iOS/Android lock-screen notifications for self-hosted servers.',
        highlights: [
          'Slack ZIP importer preserves public/private channels, 1-level reply threads, timestamps, reactions, and file attachments in minutes.',
          'Launched EU-sovereign Managed Cloud in Germany/EU with Cloudflare R2 EU-region storage and daily encrypted off-site backups.',
          'Introduced ID-Only zero-payload mobile push relay (1,500 free/mo on AGPLv3 Self-Hosted; 500k/mo via optional $9/mo Push Relay Pack) so self-hosted teams use official App Store & Google Play apps without compiling custom binaries.',
        ],
      },
    ],
    faqs: [
      {
        question: 'How can I subscribe to OarChat release updates?',
        answer:
          'Add https://oarchat.com/rss.xml to any RSS reader, Slack/OarChat webhook feeder, or AI monitoring agent, or check our GitHub releases page.',
      },
      {
        question: 'Do Managed Cloud workspaces upgrade automatically without downtime?',
        answer:
          'Yes. Cloud Team and Cloud Business workspaces receive zero-downtime rolling upgrades and automated SQLx migrations. Self-hosted AGPLv3 operators control their own upgrade cadence via Docker Compose.',
      },
    ],
  },
  zh: {
    title: '更新日志与版本发布 — OarChat（Pure Rust 团队聊天）',
    description:
      '追踪 OarChat 六端 Pure Rust 原生客户端（~55 MB 内存）、单二进制服务端、欧盟 GDPR 合规与 AgentReady 能力迭代。',
    eyebrow: '版本动态 · RSS 订阅与产品更新日志',
    h1: 'OarChat 更新日志',
    verdict:
      '记录 OarChat 100% Pure Rust 六端客户端（longbridge/nsh）、单二进制 Rust/Axum + PostgreSQL 16 服务端、Slack 无损搬家工具、欧盟 GDPR 合规架构与 AgentReady 开放接口的每一次核心演进。支持 RSS 2.0（/rss.xml）与纯 Markdown（/changelog.md）订阅。',
    entries: [
      {
        id: 'v1-0-10',
        version: 'v1.0.10',
        date: '2027-01-01',
        rfc822Date: 'Fri, 01 Jan 2027 12:35:00 GMT',
        category: 'Issues 工单、本地文件预览与 Pulse GeoIP',
        title: 'OarChat Issues 原生工单系统、统一应用壳层、零云端多格式文件预览与自动缓存 Pulse GeoIP',
        summary:
          '正式发布全平台 v1.0.10，推出内建 OarChat Issues 原生工单追踪系统（Triage 待分诊、Active Cycle 迭代周期、Projects 项目路线图、可复用标签、子任务、Git 分支规则与自动状态 Webhook）及统一桌面/移动端 Apps 壳层，新增零云端多格式本地文件安全预览（Office/PDF/压缩包/SVG/代码/Diff），上线按月自动缓存 DB-IP Lite Pulse GeoIP 与可信边缘地理头、统一频道共享卡片、Windows/Linux 高清托盘图标及 40k 长消息支持。',
        highlights: [
          '上线 OarChat Issues 原生工单系统与统一桌面/移动端 Apps 壳层：支持待分诊 Triage、Active Cycle、Projects 路线图、可复用标签、子任务、评论动态、Git 分支命名规则与自动状态 Webhook，严格遵循四角色访客隔离与卡片脱敏。',
          '新增零云端多格式本地安全预览（XLSX/XLSB/XLS/ODS/CSV/TSV、DOCX/ODT/RTF、PPTX/ODP、PDF、ZIP/TAR/GZ、SVG、JSON/YAML/TOML、Diff），内置防压缩炸弹、稀疏表格、SVG/WebP 头部与 PDF /FlateDecode 预检边界。',
          '新增按月自动更新的 DB-IP Lite .mmdb Pulse GeoIP 与可信边缘地理头透传、统一 Beacon/Pulse/Notebook/会议共享卡片、Windows/Linux 96×96 全彩托盘图标位图及 40k 长消息支持。',
        ],
      },
      {
        id: 'v1-0-9',
        version: 'v1.0.9',
        date: '2026-12-30',
        rfc822Date: 'Wed, 30 Dec 2026 04:55:00 GMT',
        category: '安全审计、Beacon 重构与网络可靠性',
        title: '全项目安全与零窥探审计加固、Beacon 监控界面重构、原生代理与休眠恢复、NSH 0.11.1 升级',
        summary:
          '正式发布全平台 v1.0.9，完成全项目安全、零窥探隐私、四角色 RBAC 与作用域绑定 E2EE 笔记本深度加固；跨桌面与移动端全面重构 Beacon 服务器监控（双曲线交互图表、私有告警频道统一脱敏与一键批量确认）；新增原生 WebSocket 代理与休眠切网恢复、Pulse 超长区间精确聚合、全平台 oarchat-agent 自动化发行（附 SHA-256 校验）以及 longbridge/nsh 0.11.1 + Rust 1.101.0 引擎升级。',
        highlights: [
          '全项目安全与零窥探隐私审计加固：修复 Web Blob XSS、为 E2EE 笔记本信封绑定工作区/用户作用域、收紧四角色 RBAC 与本地/媒体缓存零窥探隔离、强化 SSRF net_guard 防护并补齐 PostgreSQL 索引（0089）。',
          '跨桌面与移动端重构 OarChat Beacon：4 核心指标网格、等高主机卡片与 Apps Hub 布局、按中断时长比例绘制的双曲线交互图、Docker/进程/探针子标签、一键批量确认告警与私有告警频道统一脱敏。',
          '新增三态连接宽限窗口、休眠/切网 WebSocket 恢复、原生 HTTP CONNECT / SOCKS5h 代理与系统平台 TLS 校验、Pulse 精确聚合（0087）、Linux/macOS oarchat-agent 自动化发行，并升级至 nsh 0.11.1 与 Rust 1.101.0。',
        ],
      },
      {
        id: 'v1-0-8',
        version: 'v1.0.8',
        date: '2026-12-27',
        rfc822Date: 'Sun, 27 Dec 2026 19:48:00 GMT',
        category: '网站分析、运维监控与应用中心',
        title: 'OarChat Pulse 原生网站分析、Beacon 服务器与站点监控、工作区应用中心与 Bot 签名密钥',
        summary:
          '正式发布全平台 v1.0.8，推出 OarChat Pulse 原生网站流量分析与无效流量（IVT）反作弊引擎（附独立只读 MCP Server）、OarChat Beacon 服务器与站点监控（零入站端口纯出站采集端 oarchat-agent + SSRF 加固探针 + 频道监控卡片）、统一 Workspace Apps Hub 应用中心与侧栏固定入口、每个 Bot 独立的加密 HMAC 签名密钥与自定义头像，以及客户端内建开发者文档与 AI Spec（llms.txt）。',
        highlights: [
          '上线 OarChat Pulse 原生网站分析与 IVT 反作弊引擎：独立写入/查询 PostgreSQL 连接池、按天分区事件表、Core Web Vitals、转化漏斗、只读公开分享、AI 洞察、AdGuard 防重放校验与只读 MCP Server。',
          '上线 OarChat Beacon 服务器与站点监控：零入站端口纯出站 HTTPS 轻量化采集端（CPU/内存/磁盘/网络/进程/Docker）、SSRF 加固 HTTPS/TCP/TLS 证书到期探针、持续阈值与容器重启/OOM 告警及访客脱敏频道状态卡片。',
          '上线工作区应用中心（Pulse、Beacon）与侧栏固定快捷入口、首页待办聚合导航、Bot 独立加密 HMAC-SHA256 签名密钥（oar_whsec_*）、自定义上传 Bot 头像与客户端内建开发者文档（含 AI Spec llms.txt）。',
        ],
      },
      {
        id: 'v1-0-7',
        version: 'v1.0.7',
        date: '2026-12-27',
        rfc822Date: 'Sun, 27 Dec 2026 05:30:00 GMT',
        category: '在线客服、开发者生态与移动端',
        title: '网站在线客服挂件与工作台、工作区机器人、斜杠命令、邮件转频道、定时提醒与原生移动端媒体选择器',
        summary:
          '正式发布全平台 v1.0.7，新增一行代码可嵌入的网站在线客服（Live Support）挂件、应用内客服工作台与离线邮件聚合回复，推出工作区机器人（Bots）、自定义斜杠命令与结构化交互卡片、/note 内部备注访客隔离、双向邮件直达频道、支持时区的定时消息与 /remind 提醒，以及原生 iOS/Android 拍摄选图与去沙箱 macOS 自动更新修复。',
        highlights: [
          '上线一行代码可嵌入的网站 Live Support 客服挂件（Shadow DOM 浮标、沙箱 iframe、HMAC 访客签名、域名 CORS/CSP 白名单）、应用内客服工作台（单人/轮询/抢单池与内部 @ 协同）、推送直达会话及离线双语邮件自动聚合回复。',
          '新增开发者控制台与工作区 Bot（频道级白名单与文件上传）、自定义 Slash Commands（SSRF 防护签名回调与结构化交互卡片）、/note 访客严格隔离、双向 Email-to-Channel 邮件转频道，以及支持时区与周期的定时发送与 /remind。',
          '新增 iOS（PHPicker / 相机 / 视频压缩）与 Android（PICK_IMAGES / 相机）原生媒体选择与发送前暂存，移除 macOS Developer ID 发行包 App Sandbox 限制（首次启动自动无损迁移旧数据）确保原地自动更新畅通，并全面压缩优化官网与 README 图像体积。',
        ],
      },
      {
        id: 'v1-0-6',
        version: 'v1.0.6',
        date: '2026-12-26',
        rfc822Date: 'Sat, 26 Dec 2026 08:00:00 GMT',
        category: '企业级能力、推送与安全加固',
        title: '企业级 SSO/SCIM 与白标控制台、原生 APNs/FCM 推送、视频封面、文件去重与安全审计加固',
        summary:
          '正式发布全平台 v1.0.6，新增应用内企业工作区管理控制台（OIDC / SAML 2.0 单点登录、DNS 域名校验、SCIM 2.0 目录同步、白标登录定制），原生 iOS APNs 与 Android Google FCM HTTP v1 推送及通知深链直达，跨平台视频封面提取、工作区级 SHA-256 文件秒传去重、全面安全审计加固、多架构 GHCR 容器镜像与 Google Play 正式上架。',
        highlights: [
          '客户端与 Ops 运维后台上线完整的企业工作区管理界面，覆盖 OIDC / SAML 2.0 SSO、DNS 域名验证、SCIM 2.0 令牌与白标登录配置。',
          '上线原生 iOS APNs 与 Android Google FCM（HTTP v1）推送桥接与通知点击直达频道深链，官方 Android 包默认内置 FCM，Ops 后台新增实时 FCM 凭据探测。',
          '新增跨平台视频首帧封面提取、工作区级 SHA-256 文件秒传去重、全面安全审计加固与多架构 GHCR Docker 镜像及一键部署模板。',
        ],
      },
      {
        id: 'v1-0-5',
        version: 'v1.0.5',
        date: '2026-12-25',
        rfc822Date: 'Fri, 25 Dec 2026 05:00:00 GMT',
        category: '原生引擎与富文本能力',
        title: 'NSH 0.11.0 引擎升级、原生 LaTeX 公式、代码编辑器、数据表格与防截屏隐私保护',
        summary:
          '正式发布全平台 v1.0.5，六端客户端与独立 Ops 运维后台全面升级至 longbridge/nsh 0.11.0，新增原生 LaTeX 数学公式渲染（ratex）、笔记本代码块编辑器、审计日志与 Ops 后台高性能数据表格、端到端加密笔记本系统级防截屏隐私窗口保护、原生快捷键录制器、系统媒体会话控制与 Android 分架构验签自更新清单。',
        highlights: [
          '六端客户端（macOS、Windows、Linux、iOS、Android、Web）与独立 Ops 运维后台统一升级至 longbridge/nsh 0.11.0。',
          '消息流与加密笔记本新增原生 LaTeX 数学公式渲染（ratex），升级笔记本代码块编辑器，并在审计日志与 Ops 后台接入高性能原生数据表格。',
          '新增加密笔记本系统级防截屏/录屏隐私窗口保护、原生快捷键录制器、系统级音视频媒体会话控制（mediaSession）及 Android 分架构 Ed25519 自更新清单。',
        ],
      },
      {
        id: 'v1-0-4',
        version: 'v1.0.4',
        date: '2026-12-25',
        rfc822Date: 'Fri, 25 Dec 2026 03:30:00 GMT',
        category: '加密笔记与安全更新',
        title: '端到端加密笔记本、统一 6 位邮箱验证码与跨端应用内自动更新',
        summary:
          '正式发布全平台 v1.0.4，推出零知识端到端加密笔记本（Argon2id + XChaCha20-Poly1305 + X25519 成员信封、加密多级文件夹与加密图片、Face ID 快捷解锁、本地 FTS5 检索与离线同步），统一 6 位邮箱验证码验证与重置密码流程，并新增 Android Ed25519 验签自更新清单、实时上传进度与 Web 协作时间片优化。',
        highlights: [
          '上线零知识端到端加密笔记本，支持个人与频道共享加密笔记、加密文件夹与加密图片附件，客户端完成加解密且支持离线冲突安全同步。',
          '邮箱验证与密码重置全面升级为 6 位单次邮箱验证码，桌面端、移动端与 Web 端均可应用内一步完成。',
          '新增经 Ed25519 签名的 Android 应用内自更新清单、主输入框/话题串实时上传进度条，以及 Web 端时间片协作式 KDF 与媒体解码。',
        ],
      },
      {
        id: 'v1-0-3',
        version: 'v1.0.3',
        date: '2026-12-24',
        rfc822Date: 'Thu, 24 Dec 2026 02:30:00 GMT',
        category: '六端客户端与安全',
        title: '拼音 @ 提及检索、移动端原生 OAuth/SSO 与相册选择器、Windows .exe 安装程序与离线演示模式',
        summary:
          '正式发布全平台 v1.0.3 Pure Rust 原生客户端（macOS Retina .dmg、Windows x64/ARM64 原生 .exe 安装程序、Linux x64/ARM64、Android 官方签名 APK、iOS 120Hz TestFlight 及 Web 端），新增中文拼音 @ 补全、移动端原生 OAuth/SSO 与媒体选择、纯本地离线演示工作区，以及本地缓存与 Ops 后台安全加固。',
        highlights: [
          '@ 提及选择器新增中文全拼与首字母拼音检索，同步精修 Markdown 渲染、富文本编辑器与链接预览。',
          'iOS 与 Android 新增原生应用内 OAuth/SSO 登录会话与图片/视频选择器，iOS 开启 120Hz ProMotion 高刷新率，并强化登录注册内联校验体验。',
          '提供 Windows x64 & ARM64 原生 .exe 安装向导（免管理员权限、自动注册 oarchat:// 协议、兼容 8 MB zstd 增量自动更新）与零写入本地离线演示工作区。',
        ],
      },
      {
        id: 'v1-0-2',
        version: 'v1.0.2',
        date: '2026-12-21',
        rfc822Date: 'Mon, 21 Dec 2026 09:00:00 GMT',
        category: '合规与开源授权',
        title: 'AGPLv3 $0 永久免费自建、Cloud Free 5 GB 永久免费、30 天退款与 EU GDPR 合规中心',
        summary:
          '全面精简为四档一口价体系（开源自托管 AGPLv3 $0、永久免费 Cloud Free 5 GB、Cloud Team $288/年、Cloud Business $948/年），官方托管云统一为德国/欧盟机房 + R2 欧盟存储，付费首单升级 30 天无理由退款，并上线隐私政策、服务条款、GDPR 第 28 条 DPA 与 RFC 9116 security.txt。',
        highlights: [
          '发布极简四档一口价：开源自托管（AGPLv3 永久 $0 含 1,500 条/月推送中继，可选 $9/月扩容包）、Cloud Free（永久 $0 不冻结，5 GB 欧盟 R2，桌面/Web 实时通知）、Cloud Team（$24/月年付 $288，创始 $199/年，解锁官方 iOS/Android 锁屏推送）与 Cloud Business（$79/月年付 $948）。',
          '上线 /privacy/、/terms/、/dpa/ 中英双语页面及 .md 镜像，写明 30 天首单无理由退款、Cloud Free 180 天不活跃提醒与 7 天续费宽限期。',
          '新增 /.well-known/security.txt（RFC 9116）、HSTS/CSP 响应头与英文默认双语认证回跳页，切换语言零丢 Token。',
        ],
      },
      {
        id: 'v1-0-1',
        version: 'v1.0.1',
        date: '2026-12-19',
        rfc822Date: 'Sat, 19 Dec 2026 09:00:00 GMT',
        category: 'AgentReady 与接口',
        title: '全面达标 AgentReady 标准：OpenAPI 3.1、WebMCP、Agent Skills 与 Markdown 内容协商',
        summary:
          '让 AI 编程助手与自动化采购评估工具无需抓取 HTML 即可直读结构化事实与技能文档：覆盖 RFC 9727 API Catalog、OpenAPI 3.1、带 SHA-256 校验的 Agent Skills v0.2.0、A2A Agent Card、MCP Server Card 与边缘 Markdown 协商。',
        highlights: [
          '发布 3 份可执行 Agent Skills（私有部署、Slack 无损迁移、TCO 与 SSO 税测算），构建期自动重算 SHA-256 摘要。',
          '上线 Cloudflare Pages Edge 中间件，对 Accept: text/markdown 请求直接返回纯 Markdown、x-markdown-tokens 与 Content-Signal。',
          '全站注册 4 个浏览器原生 WebMCP 工具，云端预约表单仅预填待人工确认、绝不自动提交。',
        ],
      },
      {
        id: 'v1-0-0',
        version: 'v1.0.0',
        date: '2026-12-10',
        rfc822Date: 'Thu, 10 Dec 2026 09:00:00 GMT',
        category: '核心架构发布',
        title: '100% Pure Rust 六端原生客户端（~55 MB 内存）与单二进制 Rust 服务端',
        summary:
          '核心架构里程碑：基于 longbridge/nsh 编译 macOS AppKit / Windows Win32 / Linux GTK 4 / iOS UIKit / Android Views / WebAssembly 六端真原生客户端，搭配单二进制 Rust/Axum + PostgreSQL 16 后端与零窥探隔离运维后台。',
        highlights: [
          '实测桌面待机内存仅约 55 MB（比 Slack 轻 22 倍）、冷启动约 180 ms、本地 SQLite WAL + FTS5 实现 0 ms 离线秒切频道。',
          '内置右侧一级话题串、跨设备未发草稿同步、断网离线 Outbox 自动补发、专注模式与「稍后处理」待办流。',
          '提供 2 容器 AGPLv3 开源自建（Rust + PostgreSQL 16），永久不限成员与历史，免费含 VAPID / UnifiedPush 与每月 1,500 次官方 ID-Only 推送中继。',
        ],
      },
      {
        id: 'v0-9-0',
        version: 'v0.9.0',
        date: '2026-11-24',
        rfc822Date: 'Tue, 24 Nov 2026 09:00:00 GMT',
        category: '迁移与云托管',
        title: '一键无损 Slack ZIP 导入、德国/欧盟托管云与 ID-Only 手机推送中继',
        summary:
          '彻底攻克团队离开 Slack 时的两大痛点：告别 90 天历史丢失，以及私有部署也能免编译直连官方商店 App 秒收锁屏推送。',
        highlights: [
          'Slack ZIP 无损导入器完整保留公开/私有频道、一级话题串回复、时间戳、Emoji 回应与附件文件。',
          '官方托管云上线德国/欧盟机房与 Cloudflare R2 欧盟区对象存储，每日跨云异地加密备份。',
          '推出 ID-Only 零正文移动推送中继（自建版每月赠 1,500 条免费额度，可选 $9/月扩容至 50 万条/月），自建团队直接安装官方应用商店 App 即可收到实时推送。',
        ],
      },
    ],
    faqs: [
      {
        question: '如何第一时间订阅 OarChat 的版本更新？',
        answer:
          '可在任意 RSS 阅读器、团队 Webhook 机器人或监控 Agent 中订阅 https://oarchat.com/rss.xml，或关注 GitHub Releases 页面。',
      },
      {
        question: '托管云工作区升级会导致团队聊天中断吗？',
        answer:
          '不会。Cloud Team 与 Cloud Business 均采用不停机滚动升级与自动数据库迁移；AGPLv3 开源自建团队可随时通过 Docker Compose 按自己的节奏升级。',
      },
    ],
  },
};

export function renderChangelogMarkdown(origin: string): string {
  const data = CHANGELOG_DATA.en;
  const lines: string[] = [
    `# ${data.h1}`,
    `Canonical URL: ${origin}/changelog/`,
    `RSS 2.0 Feed: ${origin}/rss.xml`,
    '',
    '## Overview',
    data.verdict,
    '',
  ];

  for (const entry of data.entries) {
    lines.push(`## ${entry.version} (${entry.date}) — ${entry.title}`);
    lines.push(`Category: ${entry.category}`);
    lines.push('');
    lines.push(entry.summary);
    lines.push('');
    for (const h of entry.highlights) {
      lines.push(`- ${h}`);
    }
    lines.push('');
  }

  return `${lines.join('\n').trim()}\n`;
}
