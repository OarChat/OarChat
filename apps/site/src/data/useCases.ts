import type { FaqItem } from '../lib/seo';
import type { Locale } from '../lib/site';

export interface UseCaseTable {
  kicker: string;
  heading: string;
  intro: string;
  headers: string[];
  rows: { cells: string[]; highlight?: boolean }[];
}

export interface UseCaseDeepSection {
  kicker: string;
  heading: string;
  body: string;
  bullets?: string[];
}

export interface UseCaseData {
  slug: 'quiet-engineering-teams' | 'self-hosted-team-chat';
  title: string;
  description: string;
  eyebrow: string;
  h1: string;
  verdict: string;
  highlights: { title: string; body: string }[];
  comparisonTables?: UseCaseTable[];
  deepSections?: UseCaseDeepSection[];
  codeTitle: string;
  codeSnippet: string;
  faqs: FaqItem[];
}

export const USE_CASES: Record<
  'quiet-engineering-teams' | 'self-hosted-team-chat',
  Record<Locale, UseCaseData>
> = {
  'quiet-engineering-teams': {
    en: {
      slug: 'quiet-engineering-teams',
      title: 'Quiet Local-First Chat for Engineering Teams — OarChat',
      description:
        'Protect deep engineering focus with ~55 MB Pure Rust speed, 0ms SQLite switching, 1-level threads, Later queue, Focus Mode, Quiet Hours & CI webhooks.',
      eyebrow: 'Use Case · Calm Async & Engineering Collaboration',
      h1: 'A calm, zero-lag workspace built for deep engineering work',
      verdict:
        'OarChat reduces chat fatigue without forcing awkward topic-naming rules. Main timelines stay calm via docked 1-level thread drawers, mention-only notification defaults, timed Focus Mode, scheduled Quiet Hours, a built-in Later queue, Files Center, and 0ms local-first SQLite WAL + FTS5 performance (~55 MB Pure Rust RAM) across macOS 14+, Windows 10 1903+/11, Linux GTK 4, iOS 15+, Android 8.0+, and Web. It is a straightforward home for engineering teams leaving noisy Slack or Twist (shutting down March 1, 2027).',
      highlights: [
        {
          title: '1-level threads, quote replies & Later queue',
          body: 'Keep channel feeds scannable instead of noisy walls of replies. Deep design discussions live inside docked 1-level thread drawers, and action items park cleanly in your Later queue so important decisions never scroll away.',
        },
        {
          title: 'Focus Mode, Quiet Hours & mention-only defaults',
          body: 'By default, OarChat alerts you only on direct @mentions and threads you follow. Activate Focus Mode during a 2-hour coding block or configure recurring Quiet Hours so non-urgent badges stay silent until you finish deep work.',
        },
        {
          title: '0ms offline SQLite WAL + FTS5 & durable outbox',
          body: 'Every native client caches recent channels, threads, and synced cross-device drafts inside local SQLite WAL + FTS5. Jump between 24 channels in 0ms on flights or weak VPNs; outgoing replies queue safely and deliver cleanly on reconnect.',
        },
        {
          title: 'Files Center, rich link previews & CI Incoming Webhooks',
          body: 'Paste screenshots via Cmd/Ctrl+V, browse artifacts in Files Center with server-side WebP thumbnails, search full history forever in milliseconds, and route GitHub/Linear/Sentry release alerts via rate-limited webhooks.',
        },
      ],
      comparisonTables: [
        {
          kicker: 'DEEP-WORK ERGONOMICS MATRIX',
          heading: 'How OarChat protects uninterrupted engineering focus',
          intro: 'Every interaction is designed around calm, asynchronous clarity rather than constant red-dot interruption or 1.2 GB Electron overhead.',
          headers: ['Workflow Need', 'OarChat Native Capability', 'Traditional Chat Friction'],
          rows: [
            {
              cells: ['Long architecture debates', 'Docked 1-level thread drawer + quote replies', 'Main channel floods into unreadable walls of chatter'],
              highlight: true,
            },
            {
              cells: ['Deferring non-urgent reviews', '1-click Save to Later queue synced across desktop & mobile', 'Marking unread manually or losing messages in scrollback'],
              highlight: true,
            },
            {
              cells: ['Coding blocks & time zones', 'Focus Mode timer + scheduled Quiet Hours + mention-only defaults', 'Constant unread badges unless muted channel-by-channel'],
              highlight: true,
            },
            {
              cells: ['Flights, trains & flaky VPNs', 'Embedded SQLite WAL + FTS5 (0ms switch) + durable Outbox', 'Blank loading spinners and dropped drafts on reconnect'],
              highlight: true,
            },
            {
              cells: ['Laptop thermals alongside IDE', '~55 MB idle RAM, ~180 ms cold start (100% Pure Rust)', '1.08–1.24 GB Chromium/WebView2 memory & fan spin'],
              highlight: true,
            },
          ],
        },
      ],
      deepSections: [
        {
          kicker: 'POST-TWIST 2027 CALM ASYNC',
          heading: 'Leaving Twist (shutting down March 1, 2027) or noisy Slack?',
          body: 'Remote engineering and product teams searching for calm async chat ahead of Doist’s Twist shutdown on March 1, 2027 (data deleted May 1, 2027) often worry they must choose between Slack’s chaotic noise and Zulip’s strict mandatory topic headers. OarChat delivers calm structure with zero onboarding friction:',
          bullets: [
            'Familiar on day one for non-engineers: Design, product, and ops recognize channels, threads, DMs, and ⌘K search immediately, with no mandatory topic naming on every quick reply.',
            'Native desktop builds: 92%+ shared Pure Rust core compiles directly to AppKit (macOS 14+), Win32/Direct2D (Windows 10 1903+/11), GTK 4.14+ (Linux), UIKit (iOS 15+), and Android Views.',
            'Zero seat tax for contractors & open-source contributors: Invite external reviewers, agencies, or QA testers via Magic Link at $0/seat on Cloud Team ($288/yr), Cloud Business ($948/yr), permanent Cloud Free ($0), or AGPLv3 Self-Hosted ($0).',
          ],
        },
      ],
      codeTitle: 'Example: Posting a release notification via Incoming Webhook',
      codeSnippet: `curl -X POST https://chat.yourcompany.com/v1/hooks/<token> \\
  -H "Content-Type: application/json" \\
  -d '{
    "text": "v1.0.3 shipped: all Rust + NSH contract tests passed. macOS, Windows, Linux, iOS, Android & Web builds ready."
  }'`,
      faqs: [
        {
          question: 'How does OarChat prevent constant red-dot interruptions?',
          answer:
            'By default, OarChat only alerts you on direct @mentions and threads you follow. You can also start a Focus Mode timer, schedule recurring Quiet Hours across time zones, park follow-ups in the Later queue, or override notifications per channel.',
        },
        {
          question: 'Can engineers still read history and draft messages on flights or flaky Wi-Fi?',
          answer:
            'Yes. Recent channels, threads, and synced cross-device drafts live in an embedded local SQLite WAL + FTS5 database, giving 0ms channel switching and local search while outgoing replies wait safely in a durable offline outbox until the WebSocket reconnects.',
        },
        {
          question: 'Why does ~55 MB native RAM matter when running Docker, Rust, and IDEs locally?',
          answer:
            'Electron chat apps like Slack (~1,240 MB) and Teams (~1,080 MB) compete directly with your IDE, local Docker containers, and browser tabs on 16 GB laptops. OarChat’s Pure Rust native client holds steady around ~55 MB idle RAM with ~180 ms cold starts.',
        },
        {
          question: 'Is OarChat a good calm async replacement for teams leaving Twist in 2026–2027?',
          answer:
            'Yes. With Twist shutting down on March 1, 2027 (and remaining workspace data deleted May 1, 2027), teams that want quiet asynchronous focus without forcing Zulip-style mandatory topics on every message get docked 1-level threads, mention-only defaults, Quiet Hours, Focus Mode, and a built-in Later queue in OarChat.',
        },
        {
          question: 'Can we migrate our existing Slack, Mattermost, Zulip, or Discord channels cleanly?',
          answer:
            'Yes. OarChat ships native importers for 6 sources (Slack, Mattermost, Zulip, Rocket.Chat, DiscordChatExporter, and OarChat) via Workspace Settings UI or CLI, preserving channels, threads, timestamps, reactions, and attachments.',
        },
      ],
    },
    zh: {
      slug: 'quiet-engineering-teams',
      title: '研发团队安静本地优先沟通协作 — OarChat',
      description:
        '0ms 本地优先切换、一级话题串、稍后处理、文件中心与 CI Webhook，帮产品与研发团队告别红点焦虑与 Electron 卡顿。',
      eyebrow: '核心场景 · 安静专注的研发协作',
      h1: '把深度编码与高信噪比协作还给研发团队',
      verdict:
        'OarChat 通过一级话题串抽屉、默认仅 @提及提醒、专注模式倒计时、稍后处理队列、文件中心以及六端原生 0ms 本地 SQLite 缓存，彻底终结频道刷屏与 Electron 吃内存卡顿。',
      highlights: [
        {
          title: '一级话题串、引用回复与稍后处理',
          body: '主时间线永远克制清晰，深入的技术评审沉淀在右侧一级话题串抽屉中；需要跟进的事项一键归入「稍后处理」，不再靠翻聊天记录记待办。',
        },
        {
          title: '文件中心、富链接预览与全文检索',
          body: '系统截图 ⌘V 直接粘贴上传、服务端自动生成 WebP 缩略图并在文件中心集中检索；支持安全富链接卡片预览与毫秒级 PostgreSQL 全文搜索。',
        },
        {
          title: '轻量 CI 与发布 Incoming Webhooks',
          body: '通过标准 HTTP Incoming Webhook 把构建结果、版本发布与线上告警推送到指定频道，并支持工作区级限流与一键吊销。',
        },
      ],
      codeTitle: '示例：通过 Incoming Webhook 推送版本发布通知',
      codeSnippet: `curl -X POST https://chat.yourcompany.com/v1/hooks/<token> \\
  -H "Content-Type: application/json" \\
  -d '{
    "text": "v1.0.2 已发布：Rust + NSH 契约测试全部通过，六端原生安装包已就绪。"
  }'`,
      faqs: [
        {
          question: 'OarChat 如何减少高频红点打扰、守卫专注时间？',
          answer:
            '默认仅在直接 @提及 和你关注的话题串触发提醒；同时内置专注模式倒计时、定时勿扰（Quiet Hours）以及按频道粒度的通知策略覆盖。',
        },
        {
          question: '在高铁、飞机或弱网环境下能正常查阅消息和写回复吗？',
          answer:
            '可以。已加载频道、话题串与草稿保存在本地 SQLite WAL + FTS5 数据库中，断网时可直接阅读历史并发送消息，消息会进入持久离线队列并在重连后自动按序同步。',
        },
      ],
    },
  },
  'self-hosted-team-chat': {
    en: {
      slug: 'self-hosted-team-chat',
      title: 'Self-Hosted Team Chat (Rust + PostgreSQL 16) — OarChat',
      description:
        'Self-host uncapped AGPLv3 team chat ($0 forever) in 1 command (Caddy HTTPS / CF Tunnel), Railway, or Coolify: 2 containers, 55 MB apps & ID-Only mobile push.',
      eyebrow: 'Use Case · Self-Hosted & Sovereign Team Chat',
      h1: 'Private self-hosted team chat in 2 containers ($0 forever under AGPLv3)',
      verdict:
        'OarChat compiles into a single Rust/Axum binary backed by standard PostgreSQL 16 (2 containers total, optional Redis 7 for multi-node fanout) so 50–200+ teammates run smoothly on a single $14–$32/mo European VPS. Unlike Mattermost v11 (10k-message Entry / 250-user Team limits) or Rocket.Chat (50-user Starter / MongoDB Replica Set), OarChat AGPLv3 Self-Hosted has zero seat or message caps, deploys in 1 command via install.sh (Caddy Auto-HTTPS or zero-port Cloudflare Tunnel), Railway, or Coolify, includes 1,500 free/mo ID-Only mobile push relay alerts (optional $9/mo pack for 500k/mo), and imports history natively from 6 platforms.',
      highlights: [
        {
          title: '2 containers, zero microservice sprawl',
          body: 'No Elasticsearch, no Kafka, no RabbitMQ, no MongoDB Replica Set, no JVM tuning. Auto-migrations, rate limiting, server-side WebP thumbnails, full-text PostgreSQL search, and Prometheus /metrics ship in one compiled Rust binary.',
        },
        {
          title: 'Bring your own disk, S3, Cloudflare R2, or MinIO',
          body: 'Store attachments on local disk for completely air-gapped networks or point S3_* environment variables to Cloudflare R2, AWS S3, or MinIO with presigned URLs and zero vendor lock-in.',
        },
        {
          title: 'ID-Only zero-payload mobile push relay',
          body: 'Your team installs the official Pure Rust clients (signed Android APK live today; iOS App Store & Google Play currently in store review) with no custom builds needed. Get free VAPID Web Push, Android UnifiedPush (ntfy), 1,500 free/mo official ID-Only alerts, and an optional $9/mo ($90/yr) 500k/mo pack.',
        },
        {
          title: 'Isolated Zero-Peek Pure Rust Ops Console',
          body: 'Manage workspaces, SAML/OIDC SSO, SCIM provisioning, quotas, and system health on 127.0.0.1:9091, isolated at compile time from private DM or unsent draft bodies.',
        },
      ],
      comparisonTables: [
        {
          kicker: '3 DEPLOYMENT PATHS',
          heading: 'Choose your fastest path to self-hosted OarChat',
          intro: 'All three paths deploy the exact same uncapped AGPLv3 Rust/Axum + PostgreSQL 16 stack with zero proprietary cloud database lock-in.',
          headers: ['Deploy Path', 'Best For', 'HTTPS & Networking', 'Secrets & Ops', 'Launch Time'],
          rows: [
            {
              cells: [
                '1-Line install.sh (Caddy or CF Tunnel)',
                'Hetzner, DigitalOcean, Bare-Metal VPS & Homelabs',
                'Auto Let’s Encrypt HTTPS (Caddy) or zero open inbound ports (Cloudflare Tunnel)',
                'Auto-generates POSTGRES_PASSWORD & 64-char JWT_SECRET (chmod 600)',
                '~60 seconds',
              ],
              highlight: true,
            },
            {
              cells: [
                '1-Click Railway (railway.toml)',
                'Teams wanting managed PaaS without SSH',
                'Automatic Railway HTTPS + custom domains + /readyz healthcheck',
                'Pairs directly with Railway Managed PostgreSQL 16 + Volume or R2',
                '~3 minutes',
              ],
            },
            {
              cells: [
                'Coolify Template (/deploy/coolify)',
                'Existing Coolify clusters on Hetzner or on-prem',
                'Automatic Traefik/Caddy proxy via SERVICE_URL_OARCHAT_8091',
                'Zero manual secrets via Coolify magic password generators',
                '~2 minutes',
              ],
            },
          ],
        },
        {
          kicker: 'SERVER RESOURCE & LICENSE COMPARISON',
          heading: '2-container Rust + PostgreSQL 16 vs competing self-hosted chat stacks',
          intro: 'Compare infrastructure complexity, typical minimum server RAM, desktop client efficiency, and free self-hosted ceilings in 2026.',
          headers: ['Self-Hosted Tool', 'Server Stack', 'Min Server RAM', 'Desktop Client RAM', '2026 Free Self-Host Limits'],
          rows: [
            {
              cells: ['OarChat (AGPLv3)', '2 containers: Rust binary + PostgreSQL 16', '1–2 GB (50–200+ users on 4 GB)', '~55 MB Pure Rust native', 'Unlimited users & messages · SSO included · 1,500/mo free push relay'],
              highlight: true,
            },
            {
              cells: ['Mattermost v11', 'Go server + PostgreSQL', '2–4 GB', '~680 MB Electron', 'Entry capped at 10k messages; Team capped at 250 active users; SSO paid'],
            },
            {
              cells: ['Zulip', '6 services: Django, Tornado, PG, RabbitMQ, Redis, Memcached', '4+ GB minimum', '~590 MB Electron', 'Uncapped OSS; paid push gateway above free cap'],
            },
            {
              cells: ['Rocket.Chat', 'Node.js / Meteor + MongoDB Replica Set (Oplog)', '4+ GB', '~740 MB Electron', 'Starter 50-user cap; Community 100 concurrent / 10k monthly push cap'],
            },
            {
              cells: ['Element (Matrix Synapse)', 'Python Synapse + PostgreSQL + federation worker', '4+ GB', '~650 MB Electron', 'Uncapped OSS; E2EE key management & server-side search friction'],
            },
          ],
        },
      ],
      deepSections: [
        {
          kicker: '6-SOURCE LOSSLESS IMPORTER',
          heading: 'Migrate existing self-hosted or SaaS chat history without starting over',
          body: 'Moving to self-hosted OarChat brings your team’s entire institutional memory with you in one afternoon:',
          bullets: [
            '6 native archive importers built directly into oarchat-server: Slack (--import-slack), Mattermost (--import-mattermost), Zulip (--import-zulip), Rocket.Chat (--import-rocketchat), DiscordChatExporter (--import-discord), and OarChat exports.',
            'Safe dry-run validation: Preview channel, user, thread, and attachment counts with --dry-run before committing to PostgreSQL 16.',
            'Zero-Peek export portability: Export public and workspace channels anytime as a Slack-compatible ZIP (with DMs included only under unanimous export_dm_consent).',
          ],
        },
        {
          kicker: 'HOW SELF-HOSTED MOBILE PUSH WORKS',
          heading: 'Official iOS & Android lock-screen alerts without Apple/Google cert maintenance',
          body: 'Traditional self-hosted chat dies on mobile because maintaining custom APNs/FCM builds is painful. OarChat solves mobile push cleanly while keeping plaintext 100% private:',
          bullets: [
            'Zero plaintext leaves your server: Your server sends only an opaque device token + event_id wake-up ping to the relay; the phone fetches the message directly from your server over TLS 1.3.',
            '1,500 free monthly alerts included ($0 forever): Resets every UTC calendar month, alongside unlimited free browser VAPID Web Push and Android UnifiedPush (ntfy).',
            'Optional $9/mo ($90/yr) Push Relay Pack: Raises your server’s official ID-Only mobile push quota from 1,500/mo to 500,000/mo flat (never per seat), with a 14-day grace period and clean fallback to 1,500/mo free without locking your data.',
          ],
        },
      ],
      codeTitle: '1-line installer (Caddy Auto-HTTPS or Cloudflare Tunnel) + Railway / Coolify',
      codeSnippet: `# Interactive 1-line installer (Caddy Auto-HTTPS, Cloudflare Tunnel, or Local 2-container stack):
curl -fsSL https://oarchat.com/install.sh | sh
# Headless Auto-HTTPS (Caddy):
#   curl -fsSL https://oarchat.com/install.sh | sh -s -- --mode caddy --domain chat.example.com --non-interactive
# Also ships 1-click Railway (railway.toml) and Coolify (/deploy/coolify/docker-compose.yml)
# API: http://127.0.0.1:8091 (/readyz)  |  Zero-Peek Ops: 127.0.0.1:9091  |  Metrics: /metrics`,
      faqs: [
        {
          question: 'Can OarChat run completely air-gapped on an internal corporate network?',
          answer:
            'Yes. With local disk (or internal MinIO) attachment storage and PostgreSQL 16 on your private network, OarChat makes zero mandatory outbound calls to any external cloud service.',
        },
        {
          question: 'How does OarChat scale when our team grows beyond one server?',
          answer:
            'Enable optional Redis 7 Pub/Sub fanout and run multiple stateless oarchat-server replicas behind Caddy, Nginx, or Cloudflare Tunnel while sharing PostgreSQL 16 and S3/R2/MinIO storage.',
        },
        {
          question: 'Are SAML 2.0 / OIDC SSO and SCIM included on $0 AGPLv3 Self-Hosted?',
          answer:
            'Yes. Unlike Mattermost and Rocket.Chat, which gate SAML/OIDC SSO behind per-seat Enterprise tiers, OarChat AGPLv3 Self-Hosted includes OIDC, SAML 2.0, SCIM 2.0, and SIEM audit streaming at $0 forever.',
        },
        {
          question: 'What VPS hardware do we need for 50–200 active users?',
          answer:
            'A standard 2–4 vCPU, 4–8 GB RAM European production VPS ($14–$32/mo from Hetzner, Netcup, or DigitalOcean) comfortably runs both the Rust/Axum container and PostgreSQL 16 for 50–200+ users.',
        },
        {
          question: 'Does self-hosted OarChat work with the official desktop and mobile apps?',
          answer:
            'Yes. All official signed desktop apps (macOS 14+, Windows 10 1903+/11, Linux GTK 4), signed Android APK, and mobile store apps let users enter any custom self-hosted server URL right on the sign-in screen.',
        },
      ],
    },
    zh: {
      slug: 'self-hosted-team-chat',
      title: 'Rust + PostgreSQL 私有化团队沟通 — OarChat',
      description:
        '5 分钟轻量部署私有化团队聊天（PostgreSQL 16 + S3/R2 或本地硬盘）：支持官方手机推送中继、审计日志与零窥探运维台。',
      eyebrow: '核心场景 · 私有化与数据主权',
      h1: '一台欧洲生产级 VPS（$14–$32/月）就能稳跑的私有化团队沟通平台',
      verdict:
        'OarChat 后端编译为单个 Rust/Axum 二进制文件，仅需 2 个容器（Rust + PostgreSQL 16，多节点可选 Redis 7）。基于 AGPLv3 开源协议永久 $0 私有部署（含每月 1,500 条免费官方 ID-Only 手机推送中继，超额可选 $9/月扩容包），聊天记录、附件与审计日志 100% 留在你的基础设施中。',
      highlights: [
        {
          title: '拒绝微服务与中间件膨胀',
          body: '不需要部署 Elasticsearch、Kafka 或调优 JVM。数据库自动迁移、限流、服务端 WebP 缩略图与全文检索全部内建于单一二进制中。',
        },
        {
          title: '灵活对接本地存储或 S3 / R2',
          body: '内网隔离环境可直接存本地磁盘；云上部署支持一键对接 Cloudflare R2、AWS S3 或自建 MinIO。',
        },
        {
          title: '严格隔离的运维管理后台',
          body: '独立的管理端绑定端口，提供 RBAC 权限、CSRF 防护与工作区治理，且架构上严格禁止读取私密消息正文。',
        },
      ],
      codeTitle: '一行命令极速自建（Caddy 自动 HTTPS / Cloudflare Tunnel）与一键云模板',
      codeSnippet: `# 一行命令自动生成密钥并可选 Caddy 自动 HTTPS、Cloudflare Tunnel 零端口暴露或本地 2 容器：
curl -fsSL https://oarchat.com/install.sh | sh
# 同时内置 Railway（railway.toml）与 Coolify（/deploy/coolify/docker-compose.yml）一键模板
# API: http://127.0.0.1:8091 (/readyz)  |  零窥探管理台: 127.0.0.1:9091  |  监控: /metrics`,
      faqs: [
        {
          question: 'OarChat 支持完全离线/纯内网环境部署吗？',
          answer:
            '完全支持。将附件存储设为本地磁盘并连接内网 PostgreSQL，OarChat 服务端不会发起任何强制性的外部云端请求。',
        },
        {
          question: '团队规模扩大后如何横向扩容？',
          answer:
            '开启 Redis 7 Pub/Sub 广播后，可在 Nginx / Caddy 负载均衡后部署多个无状态 oarchat-server 副本，共享同一个 PostgreSQL 与 S3/R2 存储。',
        },
      ],
    },
  },
};
