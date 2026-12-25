import type { FaqItem } from '../lib/seo';
import type { Locale } from '../lib/site';

export interface BenchmarkMetric {
  id: 'ram' | 'cold' | 'switch';
  tabLabel: string;
  unit: string;
  caption: string;
  rows: {
    name: string;
    stack: string;
    value: number;
    display: string;
    pct: number;
    isOarChat?: boolean;
  }[];
}

export interface HomeData {
  title: string;
  description: string;
  eyebrow: string;
  heroTitle: string;
  heroSubtitle: string;
  verdict: string;
  primaryCta: string;
  secondaryCta: string;
  tertiaryCta: string;
  trustPoints: string[];
  benchKicker: string;
  benchTitle: string;
  benchSubtitle: string;
  benchProofTitle: string;
  benchProofBody: string;
  benchTargets: { id: 'macos' | 'windows' | 'linux' | 'ios' | 'android' | 'web'; platform: string; backend: string; metric: string }[];
  benchHighlights: { label: string; detail: string }[];
  benchMetrics: BenchmarkMetric[];
  migrationKicker: string;
  migrationTitle: string;
  migrationSubtitle: string;
  migrationSteps: { step: string; title: string; body: string }[];
  quickstartKicker: string;
  quickstartTitle: string;
  quickstartSubtitle: string;
  quickstartCode: string;
  metrics: { value: string; label: string; detail: string }[];
  pillarsTitle: string;
  pillarsSubtitle: string;
  comparePreviewTitle: string;
  comparePreviewSubtitle: string;
  faqTitle: string;
  faqs: FaqItem[];
  ctaBandTitle: string;
  ctaBandSubtitle: string;
}

export const HOME_DATA: Record<Locale, HomeData> = {
  en: {
    title: 'OarChat — Open-Source Slack Alternative ($0/Seat Flat Chat)',
    description:
      'Open-source Slack alternative with flat pricing, unlimited members & permanent history. $0 AGPLv3 self-host, $0 Cloud Free (5 GB) or flat EU Cloud (~55 MB app).',
    eyebrow: 'AGPLv3 Open-Source Team Chat · Flat Workspace Pricing · EU GDPR',
    heroTitle: 'Open-source Slack alternative.\nFlat pricing. Unlimited seats.',
    heroSubtitle:
      'Unlimited members, external guests, and permanent searchable history with no 90-day cutoff or per-seat SSO tax. Self-host free under AGPLv3, start on permanent Cloud Free (5 GB EU), or pick flat EU Cloud, backed by fast ~55 MB native apps.',
    verdict:
      'OarChat is an AGPLv3 open-source Slack and Mattermost alternative built around flat workspace pricing ($0/seat), unlimited members and external guests, and permanent searchable history (no 90-day hide or 1-year deletion). Choose $0 AGPLv3 2-container self-hosting (Rust/Axum + PostgreSQL 16, 1,500 free/mo ID-Only mobile push alerts, optional $9/mo pack), permanent $0 Cloud Free (5 GB Cloudflare R2 EU, no card, never freezes), or flat Germany/EU Managed Cloud ($288/yr Team; $948/yr Business with unlimited SAML/OIDC SSO & SCIM and zero SSO tax). Includes native 6-platform archive import (Slack, Mattermost, Zulip, Rocket.Chat, Discord, OarChat), Zero-Peek privacy, and ~55 MB Pure Rust native apps across 6 platforms.',
    primaryCta: 'Start Cloud Free ($0)',
    secondaryCta: 'Self-Host Free (AGPLv3)',
    tertiaryCta: 'Calculate Slack Savings',
    trustPoints: [
      'Unlimited members, external guests & permanent history ($0/seat)',
      'AGPLv3 2-container self-hosting ($0) or flat Germany/EU Cloud ($288–$948/yr)',
      '6-platform lossless import (Slack, Mattermost, Zulip, Rocket.Chat, Discord)',
      'Zero SSO tax, Zero-Peek privacy & fast ~55 MB Pure Rust native apps',
    ],
    benchKicker: 'Engineering Bonus · 100% Pure Rust + longbridge/nsh',
    benchTitle: 'And on top of saving 90%, it runs in 55 MB instead of 1.2 GB',
    benchSubtitle:
      'Most team chat apps wrap a full Chromium web browser (Electron) that eats 1+ GB of RAM and spins up laptop fans. OarChat compiles natively for every OS in 100% Pure Rust with local SQLite caching, so switching channels stays instant even offline.',
    benchProofTitle: 'One Pure Rust Core. Six Native OS Targets.',
    benchProofBody:
      'Built for CTOs and technical evaluators: one Pure Rust codebase compiles directly to native OS widgets via longbridge/nsh, sharing 92%+ code across desktop and mobile with zero Electron, zero QuickJS, and flat ~55 MB memory.',
    benchTargets: [
      { id: 'macos', platform: 'macOS', backend: 'Native AppKit', metric: '~52 MB' },
      { id: 'windows', platform: 'Windows', backend: 'Win32 / Direct2D', metric: '~55 MB' },
      { id: 'linux', platform: 'Linux', backend: 'GTK 4.14+', metric: '~54 MB' },
      { id: 'ios', platform: 'iOS', backend: 'Native UIKit', metric: 'APNs Push' },
      { id: 'android', platform: 'Android', backend: 'Native Views', metric: 'FCM Push' },
      { id: 'web', platform: 'Web', backend: 'HTML + WASM', metric: 'Instant' },
    ],
    benchHighlights: [
      {
        label: '92%+ Shared Pure Rust Core',
        detail: 'Desktop floating island & mobile Liquid Glass share one unified state engine.',
      },
      {
        label: '0ms Local-First SQLite WAL + FTS5',
        detail: 'Instant channel switches, offline full-text search, and zero-loss reply outbox.',
      },
      {
        label: '2-Container Rust Server + PostgreSQL 16',
        detail: 'Runs cleanly on one European production VPS ($14–$32/mo) with an isolated Zero-Peek Admin Console.',
      },
    ],
    benchMetrics: [
      {
        id: 'ram',
        tabLabel: 'RAM (MB)',
        unit: 'MB',
        caption: 'Measured on macOS Apple Silicon with 1 workspace, 24 channels, and 10,000 cached messages.',
        rows: [
          { name: 'OarChat', stack: 'Native Pure Rust (longbridge/nsh)', value: 55, display: '55 MB', pct: 5.5, isOarChat: true },
          { name: 'Zulip Desktop', stack: 'Browser Wrapper (Electron)', value: 590, display: '590 MB', pct: 48 },
          { name: 'Mattermost Desktop', stack: 'Browser Wrapper (Electron)', value: 680, display: '680 MB', pct: 55 },
          { name: 'Rocket.Chat Desktop', stack: 'Browser Wrapper (Electron)', value: 740, display: '740 MB', pct: 60 },
          { name: 'Slack Desktop', stack: 'Browser Wrapper (Electron)', value: 1240, display: '1,240 MB', pct: 100 },
        ],
      },
      {
        id: 'cold',
        tabLabel: 'Startup (ms)',
        unit: 'ms',
        caption: 'Time from clicking the app icon until your channels and messages are ready to read.',
        rows: [
          { name: 'OarChat', stack: 'Native App + Local Cache', value: 180, display: '180 ms', pct: 6, isOarChat: true },
          { name: 'Zulip Desktop', stack: 'Browser Cold Boot', value: 1900, display: '1,900 ms', pct: 59 },
          { name: 'Mattermost Desktop', stack: 'Browser Cold Boot', value: 2400, display: '2,400 ms', pct: 75 },
          { name: 'Rocket.Chat Desktop', stack: 'Browser Cold Boot', value: 2700, display: '2,700 ms', pct: 84 },
          { name: 'Slack Desktop', stack: 'Browser + JS Loading', value: 3200, display: '3,200 ms', pct: 100 },
        ],
      },
      {
        id: 'switch',
        tabLabel: 'Switch (ms)',
        unit: 'ms',
        caption: 'Wait time when jumping between active channels, even on flights or weak Wi-Fi.',
        rows: [
          { name: 'OarChat', stack: 'Instant Local Cache (SQLite)', value: 0, display: '0 ms', pct: 3.5, isOarChat: true },
          { name: 'Zulip Desktop', stack: 'Waits for Server', value: 190, display: '190 ms', pct: 50 },
          { name: 'Mattermost Desktop', stack: 'Waits for Server', value: 240, display: '240 ms', pct: 63 },
          { name: 'Rocket.Chat Desktop', stack: 'Waits for Server', value: 290, display: '290 ms', pct: 76 },
          { name: 'Slack Desktop', stack: 'Waits for Server', value: 380, display: '380 ms', pct: 100 },
        ],
      },
    ],
    migrationKicker: 'Switch Without Disruption',
    migrationTitle: 'Move from Slack in one afternoon without losing history',
    migrationSubtitle:
      'Bring over every channel, reply thread, timestamp, emoji reaction, and shared file. Pilot with one department first or move your entire company in one afternoon.',
    migrationSteps: [
      {
        step: 'STEP 01',
        title: 'Export from Slack, Mattermost, Zulip, Rocket.Chat, or Discord',
        body: 'Download your standard workspace ZIP archive (Slack, Mattermost, Zulip, Rocket.Chat, or DiscordChatExporter). No pricey enterprise export plan or custom migration scripts needed.',
      },
      {
        step: 'STEP 02',
        title: '1-click lossless import',
        body: 'Upload your ZIP in Cloud Settings (or run our 1-command importer if self-hosting). Channels, threads, files, and search indexes rebuild in seconds.',
      },
      {
        step: 'STEP 03',
        title: 'Invite your whole team and clients at $0/seat',
        body: 'Share one invite link with engineering, product, ops, and external partners. Add 20 or 500 people without watching your monthly bill grow.',
      },
    ],
    quickstartKicker: 'For IT & DevOps · 1-Command Self-Hosting (AGPLv3)',
    quickstartTitle: 'Prefer your own server? Up and running in 1 command.',
    quickstartSubtitle:
      'Run our 1-line installer with automatic Caddy HTTPS or zero-open-port Cloudflare Tunnel, or deploy in 1 click on Railway & Coolify. Standard 2-container Rust + PostgreSQL 16 with zero cloud vendor lock-in.',
    quickstartCode: `# 1-line installer (auto-generates secrets · Auto-HTTPS via Caddy or Cloudflare Tunnel):
curl -fsSL https://oarchat.com/install.sh | sh

# Headless Auto-HTTPS (Caddy) or zero-port Cloudflare Tunnel:
#   curl -fsSL https://oarchat.com/install.sh | sh -s -- --mode caddy --domain chat.example.com --non-interactive
#   curl -fsSL https://oarchat.com/install.sh | OARCHAT_TUNNEL_TOKEN="<TOKEN>" sh -s -- --mode tunnel --domain chat.example.com --non-interactive`,
    metrics: [
      {
        value: '0 ms',
        label: 'Instant channel switching',
        detail: 'Local SQLite caching displays messages immediately, even on flights or weak Wi-Fi.',
      },
      {
        value: '~55 MB',
        label: 'Memory footprint',
        detail: '100% Pure Rust native apps (longbridge/nsh), 22× lighter than browser-wrapped Electron apps.',
      },
      {
        value: '$0 / seat',
        label: 'Unlimited members & history',
        detail: '$0 AGPLv3 Self-Hosted & $0 Cloud Free (5 GB), or flat EU Cloud ($288/yr Team · $948/yr Business).',
      },
      {
        value: '2 containers',
        label: 'Simple self-hosting',
        detail: 'Single Rust/Axum server + PostgreSQL 16 + S3/R2/MinIO + privacy-isolated Admin Console.',
      },
    ],
    pillarsTitle: 'Team chat that respects your budget, battery, and focus.',
    pillarsSubtitle:
      'Built so founders, product managers, designers, and engineers feel at home on day one, without notification overload or climbing per-seat fees.',
    comparePreviewTitle: 'Head-to-head comparisons & deployment guides',
    comparePreviewSubtitle:
      'See how OarChat stacks up against Slack, Mattermost, Zulip, and Rocket.Chat, or inspect our 5-minute self-hosting documentation.',
    faqTitle: 'Frequently Asked Questions',
    faqs: [
      {
        question: 'Why does OarChat never charge per person or limit message history?',
        answer:
          'Per-seat chat pricing taxes your company every time you hire or invite a client, contractor, or intern, and 90-day history cutoffs erase team memory. Because our single-binary Rust server runs efficiently on Germany/EU hosting + Cloudflare R2 EU storage, we offer $0 AGPLv3 self-hosting, permanent $0 Cloud Free (5 GB), and flat per-workspace Cloud plans while keeping members and searchable history unlimited on every tier.',
      },
      {
        question: 'Will non-technical teammates (marketing, ops, design, sales) be comfortable switching from Slack?',
        answer:
          'Yes. OarChat keeps the familiar channels, 1-level reply threads, DMs, emoji reactions, file center, and instant search everyone already knows from Slack. It is simply cleaner, calmer, and noticeably faster on every Mac, Windows PC, iPhone, and Android phone.',
      },
      {
        question: 'How does OarChat stay ~55 MB of RAM while Slack uses over 1 GB?',
        answer:
          'Slack and most competitors wrap a full Chromium web browser (Electron) inside a desktop app. OarChat compiles natively for macOS, Windows, Linux, iOS, Android, and Web in 100% Pure Rust (using longbridge/nsh) with local SQLite caching, so it opens quickly, switches channels in 0ms, and keeps laptop fans quiet.',
      },
      {
        question: 'What is included in Cloud Free ($0) vs Cloud Team ($24/mo) & Cloud Business ($79/mo)?',
        answer:
          'Cloud Free is $0/mo forever with no credit card and no expiry freeze: unlimited members, permanent searchable history, 5 GB Cloudflare R2 EU storage (20 MB/file), 10 webhooks, and real-time Desktop & Web notifications. Cloud Team ($288/yr, $24/mo; monthly $29/mo; Founding 100 lock $199/yr or $19/mo) adds native iOS & Android lock-screen push, 100 GB R2 EU storage (250 MB/file), single-channel Magic Link guests, official integrations, and daily encrypted backups. Cloud Business ($948/yr, $79/mo; monthly $99/mo) adds 500 GB storage (500 MB/file), SAML/OIDC SSO, SCIM provisioning, multi-channel unbranded guests, offboarding kill-switch, and SIEM audit export. All USD prices are net excluding VAT/GST.',
      },
      {
        question: 'Is Self-Hosted really $0 forever, and how does mobile push work on self-hosted servers?',
        answer:
          'Yes. OarChat Self-Hosted (AGPL-3.0-only) is $0 forever with unlimited members, unlimited history, 2-container Docker deployment, free browser VAPID Web Push, free Android UnifiedPush (ntfy), plus 1,500 free monthly official ID-Only mobile push relay alerts (reset every UTC month) for our official App Store & Google Play apps. Teams that need high-volume mobile lock-screen push without managing Apple/Google certificates can optionally add the Official Push Relay Pack for $9/mo ($90/yr, 500,000 alerts/mo). The relay only forwards opaque wake-up IDs and never sees message bodies.',
      },
      {
        question: 'Can we import our Slack history and leave Managed Cloud later without lock-in?',
        answer:
          'Yes to both. OarChat natively imports archives from 6 platforms (Slack, Mattermost, Zulip, Rocket.Chat, DiscordChatExporter, and OarChat) while preserving channels, threads, files, and timestamps. Managed Cloud and AGPLv3 Self-Hosted run the exact same Pure Rust core and PostgreSQL 16 schema, and 1-click Slack-compatible ZIP export stays permanently available, including on Cloud Free (exporting public & workspace channels plus DMs with unanimous participant consent). New first-time paid purchases also include a 30-day unconditional refund guarantee.',
      },
      {
        question: 'Where is OarChat Managed Cloud hosted, and is it EU GDPR compliant?',
        answer:
          'Official Managed Cloud runs in Germany/EU data centers with Cloudflare R2 EU-region object storage, encrypted daily off-site backups (Cloud Team/Business), and our standard EU GDPR Data Processing Agreement (DPA). Organizations with strict on-premise or air-gapped requirements can self-host our AGPLv3 2-container stack for $0 on their own European VPS or internal network.',
      },
    ],
    ctaBandTitle: 'Keep your team history. Cut your chat bill by 90%.',
    ctaBandSubtitle:
      'Start on permanent $0 Cloud Free (5 GB EU storage, no card), pick flat EU Cloud ($288/yr Team · $948/yr Business SSO), or self-host free under AGPLv3 in 1 command.',
  },
  zh: {
    title: 'OarChat — 55 MB 开源 Slack 替代 · 不按人数收费',
    description:
      '全员一秒上手的极速开源团队聊天：55 MB 不卡电脑、永久历史、全档位无限成员。AGPLv3 自托管 $0 免费，Cloud Free 5 GB 永久免费，德国/欧盟一口价托管云。',
    eyebrow: '团队沟通与协作软件 · 六端原生极速 · 永不按人数收费',
    heroTitle: '轻 22 倍的开源 Slack 替代品。\n55 MB 秒开，全档位无限成员。',
    heroSubtitle:
      '像 Slack 一样一秒上手的频道、话题串与私信，聊天记录永久保留不限 90 天。免费开启永久 5 GB 云端工作区（免绑卡不冻结），或 5 分钟免费部署 AGPLv3 开源自建版。',
    verdict:
      'OarChat 是一款面向创业公司、产品研发团队与成长型企业的开源（AGPLv3）Slack / Mattermost 极速替代方案。不同于动辄占 1.2 GB 内存的网页套壳（Electron）软件，OarChat 采用 100% Pure Rust + longbridge/nsh 编译六端原生客户端（桌面仅占约 55 MB），配合本地 SQLite WAL + FTS5 实现 0ms 离线切频道，后端仅需 2 个容器（Rust/Axum + PostgreSQL 16）。开源自托管（AGPLv3）$0 永久免费（含 1,500 条/月免费手机推送中继，可选 $9/月扩容），官方德国/欧盟托管云提供永久免费 Cloud Free（5 GB 空间，桌面/Web 通知，永不冻结）、Team $288/年（$24/月）与 Business $948/年（$79/月），全档位不限成员。',
    primaryCta: '免费创建云端工作区',
    secondaryCta: 'AGPLv3 免费自建',
    tertiaryCta: '算一算能省多少钱',
    trustPoints: [
      '仅占 ~55 MB 内存（不卡电脑不发烫）',
      '切频道零等待，断网照常查记录',
      '全档位无限成员与外部客户，历史永久留存',
      '一键无损搬家 Slack 历史与文件',
    ],
    benchKicker: '为什么这么快 · 100% Pure Rust + longbridge/nsh 原生技术证明',
    benchTitle: '为什么同时开满 20 个网页，OarChat 依然冷静流畅？',
    benchSubtitle:
      '市面上绝大多数聊天软件本质上是「套壳网页浏览器（Electron）」，开着就会在后台吃掉上千兆内存。OarChat 基于 100% Pure Rust 与 longbridge/nsh 为每个系统编译真原生程序，搭配本地 SQLite 极速缓存，速度与省电双双拉满。',
    benchProofTitle: '一套 Pure Rust 代码，六端真原生直出',
    benchProofBody:
      '写给 CTO 与技术负责人：OarChat 用一套 Pure Rust 代码库通过 longbridge/nsh 直接编译为六大平台原生控件，零 Electron、零 QuickJS，桌面与移动端共享 92%+ 核心代码，待机内存稳稳控制在 55 MB 左右。',
    benchTargets: [
      { id: 'macos', platform: 'macOS', backend: '原生 AppKit', metric: '~52 MB' },
      { id: 'windows', platform: 'Windows', backend: 'Win32 / Direct2D', metric: '~55 MB' },
      { id: 'linux', platform: 'Linux', backend: '原生 GTK 4.14+', metric: '~54 MB' },
      { id: 'ios', platform: 'iOS', backend: '原生 UIKit', metric: '锁屏直推' },
      { id: 'android', platform: 'Android', backend: '原生 Views', metric: '锁屏直推' },
      { id: 'web', platform: 'Web', backend: '轻量 WASM', metric: '免装即用' },
    ],
    benchHighlights: [
      {
        label: '92%+ 桌面与移动共享代码',
        detail: '桌面悬浮岛与手机液态玻璃共用同一套 Pure Rust 引擎，体验 1:1 统一。',
      },
      {
        label: '0ms 本地优先 SQLite WAL + FTS5',
        detail: '历史消息本地秒查，高铁航班断网照常阅读与发送，联网自动送达。',
      },
      {
        label: '单二进制 Rust 后端 + PostgreSQL 16',
        detail: '一台入门云主机即可稳跑全员协作，运维后台架构级零窥探私聊正文。',
      },
    ],
    benchMetrics: [
      {
        id: 'ram',
        tabLabel: '内存 (MB)',
        unit: 'MB',
        caption: '实测环境：MacBook 接入 1 个工作区、24 个活跃频道与 10,000 条本地缓存消息。',
        rows: [
          { name: 'OarChat', stack: 'Pure Rust 原生程序 (longbridge/nsh)', value: 55, display: '55 MB', pct: 5.5, isOarChat: true },
          { name: 'Zulip 桌面版', stack: '网页套壳 (Electron)', value: 590, display: '590 MB', pct: 48 },
          { name: 'Mattermost 桌面版', stack: '网页套壳 (Electron)', value: 680, display: '680 MB', pct: 55 },
          { name: 'Rocket.Chat 桌面版', stack: '网页套壳 (Electron)', value: 740, display: '740 MB', pct: 60 },
          { name: 'Slack 桌面版', stack: '网页套壳 (Electron)', value: 1240, display: '1,240 MB', pct: 100 },
        ],
      },
      {
        id: 'cold',
        tabLabel: '启动 (ms)',
        unit: 'ms',
        caption: '从双击桌面图标到主频道消息完整显示、可以立即打字的总耗时。',
        rows: [
          { name: 'OarChat', stack: '原生客户端 + 本地缓存', value: 180, display: '180 ms', pct: 6, isOarChat: true },
          { name: 'Zulip 桌面版', stack: '套壳浏览器冷启动', value: 1900, display: '1,900 ms', pct: 59 },
          { name: 'Mattermost 桌面版', stack: '套壳浏览器冷启动', value: 2400, display: '2,400 ms', pct: 75 },
          { name: 'Rocket.Chat 桌面版', stack: '套壳浏览器冷启动', value: 2700, display: '2,700 ms', pct: 84 },
          { name: 'Slack 桌面版', stack: '套壳浏览器 + 网页加载', value: 3200, display: '3,200 ms', pct: 100 },
        ],
      },
      {
        id: 'switch',
        tabLabel: '切频道 (ms)',
        unit: 'ms',
        caption: '在多个工作群之间来回切换时的等待延迟（含高铁、航班弱网场景）。',
        rows: [
          { name: 'OarChat', stack: '本地缓存首帧直出 (SQLite)', value: 0, display: '0 ms', pct: 3.5, isOarChat: true },
          { name: 'Zulip 桌面版', stack: '需等待联网拉取', value: 190, display: '190 ms', pct: 50 },
          { name: 'Mattermost 桌面版', stack: '需等待联网拉取', value: 240, display: '240 ms', pct: 63 },
          { name: 'Rocket.Chat 桌面版', stack: '需等待联网拉取', value: 290, display: '290 ms', pct: 76 },
          { name: 'Slack 桌面版', stack: '需等待联网拉取', value: 380, display: '380 ms', pct: 100 },
        ],
      },
    ],
    migrationKicker: '无痛搬家 · 零学习成本',
    migrationTitle: '一个下午即可从 Slack 完整搬家，不丢一条记录和文件',
    migrationSubtitle:
      '频道结构、话题讨论、历史文件、时间和表情回应原样保留。可以先挑一个部门试跑两周，也可以全公司一次性无损迁入。',
    migrationSteps: [
      {
        step: 'STEP 01',
        title: '导出旧 Slack 聊天记录包',
        body: '在 Slack 后台直接下载标准历史导出压缩包，不需要升级昂贵的企业版授权，也不用折腾第三方插件。',
      },
      {
        step: 'STEP 02',
        title: '一键上传，自动还原全部历史',
        body: '在云端工作区直接拖入导入（自建团队可用一条命令极速导入），几十万条历史消息、话题串与文件几分钟内即可全文搜索。',
      },
      {
        step: 'STEP 03',
        title: '邀请全公司和外部客户，费用不涨一分钱',
        body: '发一条邀请链接，产品、设计、运营、研发以及外部合作伙伴全部入驻——全档位不按人数收费，彻底告别席位账单焦虑。',
      },
    ],
    quickstartKicker: '写给 IT 与运维 · 一行命令开源自建（AGPLv3）',
    quickstartTitle: '想把全部聊天记录留在自己的服务器？一行命令 60 秒跑起来',
    quickstartSubtitle:
      '执行一行安装脚本即可自动生成强密钥并开启 Caddy 自动 HTTPS 或零端口 Cloudflare Tunnel；也可通过 Railway / Coolify 一键部署。标准 2 容器 Rust + PostgreSQL 16，无云厂商锁定。',
    quickstartCode: `# 一行命令自动安装（自动生成强密钥 · 可选 Caddy 自动 HTTPS 或 Cloudflare Tunnel 零端口暴露）：
curl -fsSL https://oarchat.com/install.sh | sh

# 无交互自动 HTTPS（Caddy）或零端口 Cloudflare Tunnel：
#   curl -fsSL https://oarchat.com/install.sh | sh -s -- --mode caddy --domain chat.example.com --non-interactive
#   curl -fsSL https://oarchat.com/install.sh | OARCHAT_TUNNEL_TOKEN="<TOKEN>" sh -s -- --mode tunnel --domain chat.example.com --non-interactive`,
    metrics: [
      {
        value: '0 ms',
        label: '切频道零等待',
        detail: '本地极速缓存首帧直出历史消息，高铁、飞机断网也能正常查阅和写回复。',
      },
      {
        value: '~55 MB',
        label: '超低内存占用',
        detail: '100% Pure Rust 原生程序（longbridge/nsh），内存占用比网页套壳聊天软件轻 22 倍。',
      },
      {
        value: '$0 / 人',
        label: '全档位无限成员',
        detail: 'AGPLv3 自托管 $0 与 Cloud Free 5 GB 永久免费，托管云 Team $288/年 · Business $948/年。',
      },
      {
        value: '2 个容器',
        label: '5 分钟极简自建',
        detail: '单 Rust/Axum 服务端 + PostgreSQL 16 + S3/R2/MinIO，配备不偷看私聊的独立运维台。',
      },
    ],
    pillarsTitle: '既让全员用得顺手，又为公司省下 90% 沟通预算。',
    pillarsSubtitle:
      '无论创始人、产品、设计、运营还是工程师，打开就能一秒上手——安静少打扰、搜索飞快、账单透明可控。',
    comparePreviewTitle: '主流工具深度对比与自建文档',
    comparePreviewSubtitle:
      '查看 OarChat 与 Slack、Mattermost、Zulip、Rocket.Chat 的详细对比，或阅读 5 分钟私有部署指南。',
    faqTitle: '常见问题（FAQ）',
    faqs: [
      {
        question: '为什么 OarChat 坚持不按人数收费，也不设 90 天历史消息限制？',
        answer:
          '按人数收费本质上是在惩罚团队成长，甚至让公司不敢邀请外部客户、外包伙伴或实习生进群；而 90 天历史过期会让团队丢掉宝贵的过往决策。得益于单二进制 Pure Rust 服务端与高能效德国/欧盟基础设施 + R2 欧盟存储，我们提供 $0 永久免费自托管、永久免费 Cloud Free（5 GB）与工作区一口价托管云，全档位永远不限成员数和历史检索。',
      },
      {
        question: '产品、设计、运营、销售等非技术同事切换过来会不习惯吗？',
        answer:
          '完全不会。OarChat 保留了大家最熟悉的频道、右侧一级话题串、私信、表情回应、文件中心和全局搜索，打开就是干净克制的现代界面，一秒上手，同时彻底告别了电脑卡顿和红点刷屏焦虑。',
      },
      {
        question: 'OarChat 凭什么只占 ~55 MB 内存，而 Slack 要吃掉 1 GB 以上？',
        answer:
          'Slack 等传统软件是在桌面程序里偷偷塞进了一整个浏览器（Electron）。OarChat 采用 100% Pure Rust + longbridge/nsh 直接编译为 macOS、Windows、Linux、iOS、Android 和 Web 六端原生应用，并自带本地 SQLite 极速缓存，所以打开飞快、切频道 0 等待，也不让电脑风扇狂转。',
      },
      {
        question: 'Cloud Free（$0 永久免费）与 Cloud Team / Cloud Business 有什么区别？',
        answer:
          'Cloud Free $0/月永久免费、无需绑卡且永不到期冻结：不限成员与永久历史检索、5 GB R2 欧盟存储（单文件 20 MB）、10 个 Webhook、桌面端与浏览器端实时通知，以及随时一键导出。Cloud Team $288/年（折 $24/月，月付 $29，前 100 家创始锁价 $199/年 或 $19/月）解锁开箱即用 iOS/Android 官方锁屏推送、100 GB 存储（单文件 250 MB）、单频道 Magic Link 外部访客、官方集成与每日加密备份。Cloud Business $948/年（折 $79/月，月付 $99）增加 500 GB 存储（单文件 500 MB）、全员 SAML/OIDC SSO + SCIM（不按人数加价）、多频道访客、离职一键熔断与 SIEM 审计导出。以上均为不含 VAT/GST 的美元净价。',
      },
      {
        question: '开源自托管真的 $0 永久免费吗？自建后手机怎么收推送？',
        answer:
          '是的，OarChat 开源自托管（AGPL-3.0-only）永久 $0，2 容器极简部署，不限成员与历史记录。免费支持浏览器 VAPID Web Push 与 Android UnifiedPush（ntfy），并附赠每月 1,500 条免费官方 ID-Only 手机推送中继（UTC 自然月重置），员工下载官方商店 App 即可直连。重度移动办公团队如需更高额度且不想维护苹果/谷歌证书，可按需选购 $9/月（$90/年）官方推送中继扩容包（50 万条/月，14 天宽限期平滑回退免费额度）。中继只转发不含正文的消息 ID，绝不触碰聊天内容。',
      },
      {
        question: '支持把旧 Slack 聊天记录导入吗？以后想从云托管搬回自己服务器方便吗？',
        answer:
          '全部支持。导入 Slack 导出压缩包即可无损还原频道、话题串、文件和时间线。官方托管云与 AGPLv3 开源自托管运行完全一致的 Pure Rust 核心与 PostgreSQL 结构，无论免费版还是付费版，随时可一键导出完整 Slack 兼容 ZIP 归档迁回自有服务器；付费方案新购首单还享 30 天无理由退款保障。',
      },
      {
        question: 'OarChat 托管云部署在哪些机房？符合欧盟 GDPR 数据主权要求吗？',
        answer:
          '官方托管云运行于德国/欧盟机房，附件采用欧盟区 Cloudflare R2 存储，标配欧盟标准 GDPR 数据处理协议（DPA）；Cloud Team 与 Business 额外包含每日异地加密备份。对需要纯内网或主权数据部署的团队，可直接将 AGPLv3 2 容器版本 $0 免费部署在自有欧洲 VPS 或公司内网中。',
      },
    ],
    ctaBandTitle: '让每位同事告别卡顿，为公司省下 90% 聊天预算',
    ctaBandSubtitle:
      '免绑卡直达 app.oarchat.com 开启永久 5 GB 云端免费版，或 5 分钟免费部署 AGPLv3 开源自建版。',
  },
};
