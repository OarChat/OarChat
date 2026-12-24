import type { FaqItem } from '../lib/seo';
import type { Locale } from '../lib/site';

export interface ComparisonRow {
  dimension: string;
  oarchat: string;
  competitor: string;
}

export type ComparisonSlug =
  | 'slack'
  | 'mattermost'
  | 'zulip'
  | 'rocketchat'
  | 'discord'
  | 'microsoft-teams'
  | 'pumble'
  | 'campfire';

export interface ComparisonDeepDive {
  kicker: string;
  heading: string;
  body: string;
  bullets?: string[];
}

export interface ComparisonPageData {
  slug: ComparisonSlug;
  competitorName: string;
  title: string;
  description: string;
  eyebrow: string;
  h1: string;
  verdict: string;
  rows: ComparisonRow[];
  chooseOarChat: string[];
  chooseCompetitor: string[];
  deepDiveSections?: ComparisonDeepDive[];
  faqs: FaqItem[];
}

export const COMPARISONS: Record<ComparisonSlug, Record<Locale, ComparisonPageData>> = {
  slack: {
    en: {
      slug: 'slack',
      competitorName: 'Slack',
      title: 'OarChat vs Slack (2026) — 55 MB Open-Source Alternative',
      description:
        'Compare OarChat vs Slack (2026): 55 MB Pure Rust vs 1.24 GB Electron, no 90-day hide or 1-year free deletion, $0/seat flat pricing & 6-platform import.',
      eyebrow: 'Comparison · OarChat vs Slack',
      h1: 'OarChat vs Slack: Native 55 MB speed & flat pricing vs per-seat SaaS lock-in',
      verdict:
        'Choose OarChat if you want an open-source Slack alternative that uses ~55 MB RAM instead of 1.24 GB Electron, switches channels in 0ms offline, keeps 100% of your history forever (no 90-day cutoff or 1-year free deletion), and charges $0/seat ($0 AGPLv3 self-host, permanent $0 Cloud Free 5 GB, $288/yr Cloud Team, or $948/yr Cloud Business with SAML SSO). Choose Slack if your sales team depends daily on Slack Connect with external enterprises and 2,600+ closed SaaS marketplace apps.',
      rows: [
        {
          dimension: 'Desktop client architecture',
          oarchat: '100% Pure Rust NSH native (macOS 14+, Win10 1903+/11, Linux GTK 4) · ~55 MB RAM, ~180 ms cold start',
          competitor: 'Electron (Chromium + Node.js) · 800 MB–1.5 GB RAM, ~3,200 ms cold start',
        },
        {
          dimension: 'Channel switching & offline',
          oarchat: '0ms local SQLite WAL + FTS5 + synced drafts + durable offline outbox',
          competitor: 'Network-dependent loading (~380 ms switch); limited offline queueing',
        },
        {
          dimension: 'History retention & data ownership',
          oarchat: 'Permanent searchable history on every tier; $0 AGPLv3 self-hosted (Rust + PG 16) or Germany/EU Cloud + R2 EU',
          competitor: 'Closed US SaaS only; Free hides messages at 90 days and permanently deletes them after 1 year',
        },
        {
          dimension: 'Pricing (50–100 person team)',
          oarchat: 'Unlimited members · $0 AGPLv3 Self-Host · $0 Cloud Free (5 GB) · $288/yr Team · $948/yr Business (SSO included)',
          competitor: '$4,350–$18,000/year (Pro $7.25–$8.75 / Business+ raised to $15/user/mo for bundled features & SAML SSO)',
        },
        {
          dimension: 'External clients & guests',
          oarchat: 'Unlimited single-channel (Team) & multi-channel (Business) Magic Link guests at $0/seat',
          competitor: 'Multi-channel guests billed as full paid seats; single-channel guest ratios capped on paid tiers',
        },
        {
          dimension: 'DM privacy & workspace exports',
          oarchat: 'Zero-Peek isolated Ops Console; exports include public/workspace channels + DMs only with unanimous export_dm_consent',
          competitor: 'Business+ & Enterprise Grid allow Corporate Exports of private channels and DMs without per-DM consent',
        },
        {
          dimension: 'Migration & portability',
          oarchat: 'Native 6-platform lossless importer (Slack, Mattermost, Zulip, Rocket.Chat, Discord, OarChat) + 1-click ZIP export',
          competitor: 'Restrictive self-service export on Free/Pro; no self-hosted escape path',
        },
      ],
      chooseOarChat: [
        'Your team wants to leave behind 1.2 GB Electron RAM drain, hot MacBooks, and 90-day/1-year free history loss.',
        'You have 15–500+ employees, contractors, or client guests and refuse to pay $5,000–$18,000+/yr in per-seat & SSO bills.',
        'You want EU GDPR sovereignty (Germany/EU hosting + R2 EU or $0 AGPLv3 self-hosting) and a Zero-Peek privacy boundary.',
      ],
      chooseCompetitor: [
        'Your revenue and customer-success teams rely daily on Slack Connect shared channels across external companies.',
        'Your workflow depends on closed-source commercial Slack App Directory bots that cannot be replaced with standard webhooks or official integrations.',
      ],
      deepDiveSections: [
        {
          kicker: '2026 PRICING & RETENTION TRAPS',
          heading: 'Three hidden costs pushing teams off Slack in 2026',
          body: 'Slack’s headline per-user price rarely reflects what growing teams actually pay at renewal. Three structural policies quietly multiply annual spend:',
          bullets: [
            '90-day visibility wall + 1-year permanent deletion on Free: Slack Free hides history after 90 days and permanently deletes messages and files after 1 year, making free workspaces unsafe for long-term company records.',
            'Business+ $15/user/mo bundled price hike & SSO Tax: Needing Okta, Entra ID, or Google SAML SSO forces every single active user onto Business+, turning a 100-person chat bill into $15,000–$18,000/yr.',
            'Multi-channel guest seat trap: Adding an agency, client stakeholder, or contractor to more than one channel converts them into a full billable seat. OarChat includes unlimited members and Magic Link guests at one flat workspace rate.',
          ],
        },
        {
          kicker: 'MIGRATION & PRIVACY BOUNDARY',
          heading: 'Zero-Peek DM privacy + 6-platform lossless migration',
          body: 'Moving off Slack does not mean starting with empty channels, and it should never require trusting a vendor admin panel with private employee chats.',
          bullets: [
            '6-platform lossless importer: Import Slack ZIP exports (plus Mattermost, Zulip, Rocket.Chat, DiscordChatExporter, and OarChat archives) via Workspace Settings UI or CLI while preserving channels, 1-level threads, timestamps, reactions, and files.',
            'Zero-Peek unanimous-consent exports: OarChat’s isolated Pure Rust Ops Console cannot query private DM or draft bodies, and workspace ZIP exports include DMs only when every participant grants explicit export_dm_consent.',
            'Zero AI training commitment: OarChat never trains AI models on customer messages, files, or workspace metadata.',
          ],
        },
      ],
      faqs: [
        {
          question: 'Why is Slack so expensive compared to OarChat in 2026?',
          answer:
            'Slack charges every active employee and multi-channel guest $7.25–$8.75/user/mo on Pro and up to $15/user/mo on Business+ for SAML SSO, totaling $5,250 to $18,000/yr for 50–100 people. Because OarChat’s single-binary Rust server and local-first SQLite clients run efficiently, we charge flat workspace rates ($0 AGPLv3 self-hosted, permanent $0 Cloud Free 5 GB, $288/yr Cloud Team, $948/yr Cloud Business with unlimited SSO/SCIM).',
        },
        {
          question: 'Does Slack delete free messages after 90 days or 1 year?',
          answer:
            'On Slack Free, messages and files older than 90 days are hidden from view and search, and Slack permanently deletes them after 1 year. Every OarChat tier (including $0 AGPLv3 Self-Hosted and permanent $0 Cloud Free 5 GB) keeps 100% of history searchable forever.',
        },
        {
          question: 'Is OarChat really faster than Slack on macOS, Windows, and Linux?',
          answer:
            'Yes. OarChat compiles to 100% Pure Rust native binaries via longbridge/nsh (AppKit on macOS 14+, Win32/Direct2D on Windows 10 1903+/11, GTK 4.14+ on Linux) sharing 92%+ code across 6 targets, with ~55 MB idle RAM, ~180 ms cold start, and 0 ms local SQLite WAL + FTS5 channel switching.',
        },
        {
          question: 'Can we invite clients and freelancers to OarChat without paying per seat?',
          answer:
            'Yes. Unlike Slack, where multi-channel guests bill as full seats, OarChat charges $0/seat. Cloud Team includes unlimited single-channel Magic Link guests, Cloud Business adds unlimited multi-channel unbranded guests, and AGPLv3 Self-Hosted has zero seat caps.',
        },
        {
          question: 'Can my boss or workspace admin see my private DMs on Slack vs OarChat?',
          answer:
            'On Slack Business+ and Enterprise Grid, workspace owners can run Corporate Exports covering private DMs and private channels. OarChat’s isolated Zero-Peek Ops Console has no API to read private DMs or unsent drafts, and workspace ZIP exports include DMs only when all participants grant unanimous export_dm_consent.',
        },
      ],
    },
    zh: {
      slug: 'slack',
      competitorName: 'Slack',
      title: 'OarChat 对比 Slack（2026）— 55 MB 开源极速替代',
      description:
        '硬核对比 OarChat 与 Slack：55 MB Pure Rust 原生内存 vs 1.2 GB Electron、0ms 本地切换、AGPLv3 私有部署与无限成员一口价。',
      eyebrow: '深度对比 · OarChat vs Slack',
      h1: 'OarChat 对比 Slack：原生极速与数据主权 vs 高昂 SaaS 席位税',
      verdict:
        '如果你想要一款可私有化部署、桌面仅占约 55 MB 内存（而非 Electron 1.2 GB）、0ms 离线秒切频道、历史消息永久免费检索且数据完全留在自有 PostgreSQL 中的团队聊天工具，首选 OarChat。如果你的业务强依赖 Slack Connect 跨公司沟通或海量商业 SaaS 应用市场，则 Slack 更合适。',
      rows: [
        {
          dimension: '桌面客户端架构',
          oarchat: '100% Pure Rust NSH 原生（macOS/Windows/Linux）· 约 55 MB 内存',
          competitor: 'Electron（Chromium + Node）· 800 MB–1.5 GB 内存',
        },
        {
          dimension: '切频道速度与离线能力',
          oarchat: '0ms 本地 SQLite WAL + FTS5 直出 + 草稿同步 + 持久离线发送队列',
          competitor: '依赖网络加载，离线编辑与排队能力受限',
        },
        {
          dimension: '数据主权与历史留存',
          oarchat: '100% 私有化（单二进制 Rust + PostgreSQL + S3/R2），永久留存',
          competitor: '闭源 SaaS 云端托管；免费版仅保留 90 天历史消息',
        },
        {
          dimension: '50–100 人团队年度成本',
          oarchat: '全档位无限成员 · AGPLv3 自建 $0 · Cloud Free 5 GB $0 · Team $288/年 · Business $948/年',
          competitor: '约 $5,250–$18,000/年（Pro $8.75 / Business+ $15 每人每月）',
        },
        {
          dimension: '通知与专注体验',
          oarchat: '默认安静：仅提及与关注话题串提醒，内置专注模式与稍后处理',
          competitor: '默认红点噪声较高，需要手动逐频道调优',
        },
        {
          dimension: '文件检索与集成能力',
          oarchat: '内置文件中心、PostgreSQL 全文检索与轻量 Incoming Webhooks',
          competitor: '云端文件库 + 庞大的商业第三方应用目录',
        },
      ],
      chooseOarChat: [
        '产品与研发团队受够了 Electron 吃内存、掉帧以及高频红点打扰。',
        '对数据合规、私有化部署和无限期全文历史检索有刚需，不想按人数缴纳高额年费。',
        '需要原生六端流畅手感、克制的一级话题串与轻量 GitHub / CI Webhook 推送。',
      ],
      chooseCompetitor: [
        '销售或客服团队强依赖 Slack Connect 与外部客户公司实时建群。',
        '公司完全不希望自行维护任何服务器，且深度绑定 Slack 商业应用市场插件。',
      ],
      faqs: [
        {
          question: 'OarChat 在 macOS 和 Windows 上真的比 Slack 更快、更省内存吗？',
          answer:
            '是的。OarChat 通过 Pure Rust Native Shell（macOS AppKit / Windows Win32+Direct2D / Linux GTK 4）原生编译并直接从本地嵌入式 SQLite WAL + FTS5 读取消息，切频道耗时 0ms，桌面常驻内存约 55 MB，远低于 Electron 架构的 Slack。',
        },
        {
          question: '50 人团队从 Slack 切换到 OarChat 一年能省多少钱？',
          answer:
            '按 Slack Pro 每人每月 $8.75 计算，50 人团队年费为 $5,250。使用 OarChat Cloud Team 一口价仅 $288/年（创始锁价 $199/年）立省 95%；若选择 AGPLv3 开源自建，一台欧洲生产级 VPS（$14–$32/月）全年仅约 $168–$384。',
        },
        {
          question: 'Slack 免费版超过 90 天的历史消息怎么处理？OarChat 会限制吗？',
          answer:
            'Slack 免费版会把超过 90 天的历史聊天和文件隐藏锁定，不按人数升级就搜不到。OarChat 所有开源自建（AGPLv3）与托管云档位都永久保留全部历史消息，随时毫秒级全文检索。',
        },
        {
          question: '邀请外部客户、外包和实习生加入 OarChat，会像 Slack 那样按人数加费吗？',
          answer:
            '不会。OarChat 全部档位不限正式员工与外部访客人数，只按工作区基础设施一口价计费，彻底消除多频道访客账单陷阱。',
        },
        {
          question: '老板或管理员能在后台偷看员工的私聊消息吗？',
          answer:
            '在 Slack 高级企业档位中，管理员可通过企业导出查看私有频道与私信；而 OarChat 的隔离运维管理台在架构级禁止读取私聊正文与草稿，把权限治理与员工日常沟通隐私彻底隔离。',
        },
      ],
    },
  },
  mattermost: {
    en: {
      slug: 'mattermost',
      competitorName: 'Mattermost',
      title: 'OarChat vs Mattermost (2026) — Pricing, v11 & Speed',
      description:
        'Compare Mattermost vs OarChat & Slack (2026): escape Mattermost v11 10k-message & 250-user caps, OIDC paywalls & 680 MB Electron with 55 MB AGPLv3 Rust.',
      eyebrow: 'Comparison · OarChat vs Mattermost (v11 & Pricing)',
      h1: 'OarChat vs Mattermost (2026): Pure Rust AGPLv3 without v11 caps or per-seat pricing',
      verdict:
        'Comparing Mattermost vs Slack and OarChat after Mattermost v11 (Oct 2025)? Mattermost tightened its free tiers, introducing a 10,000-message cap on Entry and a 250 active-user limit on Team Edition while keeping OIDC/SAML SSO behind $10+/user/mo Enterprise pricing and a ~680 MB Electron desktop wrapper. Choose OarChat for AGPLv3 $0 self-hosting with zero message or seat caps, 55 MB Pure Rust native clients (0ms offline switching), 1-line install.sh / Railway / Coolify deployment, 1,500 free/mo ID-Only mobile push relay alerts, and native Mattermost ZIP import. Choose Mattermost if your defense or enterprise org requires legacy AD/LDAP compliance modules and existing Mattermost Go plugins.',
      rows: [
        {
          dimension: 'Free self-hosted limits (2026)',
          oarchat: 'AGPLv3 $0 forever · Unlimited messages, unlimited active users, zero artificial cutoffs',
          competitor: 'Mattermost v11 (Oct 2025): Entry capped at 10,000 messages; Team Edition capped at 250 active users',
        },
        {
          dimension: 'Mattermost pricing vs OarChat (100 seats + SSO)',
          oarchat: '$0 AGPLv3 Self-Host (SSO/SCIM included) or flat $948/yr Cloud Business ($288/yr Cloud Team)',
          competitor: '$10+/user/mo Enterprise ($12,000+/yr per seat for SAML/OIDC SSO & enterprise controls)',
        },
        {
          dimension: 'Desktop & mobile clients',
          oarchat: 'Unified 100% Pure Rust NSH across 6 platforms (~55 MB desktop RAM, 92%+ shared code)',
          competitor: 'Electron desktop wrapper (~680 MB RAM) + React Native mobile app',
        },
        {
          dimension: 'Local-first & offline sync',
          oarchat: 'True local SQLite WAL + FTS5 + monotonic seq delta sync + durable offline outbox (0 ms switch)',
          competitor: 'Server-first web architecture (~240 ms channel switch; reload spinners on reconnect)',
        },
        {
          dimension: 'Deployment & mobile push relay',
          oarchat: '1-line install.sh (Caddy Auto-HTTPS / CF Tunnel), Railway & Coolify; 1,500 free/mo ID-Only push relay (opt. $9/mo for 500k/mo)',
          competitor: 'Go server + PostgreSQL; free push proxy rate-limited, full mobile security gated to paid plans',
        },
        {
          dimension: 'Migration path',
          oarchat: 'Built-in native Mattermost importer (--import-mattermost & Settings UI) + Slack/Zulip/Rocket.Chat/Discord',
          competitor: 'Requires mmctl export tooling; moving off Enterprise locks compliance formats',
        },
      ],
      chooseOarChat: [
        'You hit Mattermost v11’s 10,000-message Entry cap, 250-user Team Edition limit, or OIDC/SAML SSO paywall.',
        'You want a self-hosted Slack alternative that feels like a native macOS/Windows/Linux/iOS/Android app (~55 MB RAM) instead of a 680 MB Electron tab.',
        'You want 1-command self-hosting (install.sh, Railway, Coolify), built-in ID-Only mobile push (1,500 free/mo; $9/mo 500k pack), and native Mattermost ZIP import.',
      ],
      chooseCompetitor: [
        'Your enterprise or public-sector org is already standardized on Mattermost Enterprise Incident Playbooks and legacy AD/LDAP modules.',
        'You maintain custom Go server plugins built exclusively for the Mattermost plugin API.',
      ],
      deepDiveSections: [
        {
          kicker: 'MATTERMOST V11 CHANGES (OCT 2025)',
          heading: 'Why teams are evaluating Mattermost alternatives in 2026',
          body: 'For years, Mattermost was the default open-source answer to “Mattermost vs Slack.” That calculus shifted sharply with Mattermost v11 and its licensing changes:',
          bullets: [
            'Hard message & active-user ceilings: Mattermost v11 introduced a 10,000-message ceiling on Entry deployments and capped open-source Team Edition at 250 active users, pushing growing engineering teams into per-seat Enterprise contracts.',
            'OIDC & SAML SSO paywall: Connecting Okta, Entra ID, Keycloak, or Google Workspace SSO remains locked behind per-seat Mattermost Enterprise tiers ($10+/user/mo, or $12,000+/yr for 100 people).',
            'OarChat keeps self-hosting genuinely uncapped under AGPL-3.0-only: unlimited users, unlimited searchable PostgreSQL 16 history, built-in OIDC/SAML/SCIM on self-hosted ($0) or flat $948/yr on Cloud Business.',
          ],
        },
        {
          kicker: 'OPS & NATIVE MIGRATION',
          heading: '2-container Rust deployment + native Mattermost archive import',
          body: 'Switching from Mattermost to OarChat takes one afternoon, without compiling custom mobile apps or rewriting your infrastructure:',
          bullets: [
            '3 fast deploy paths: run curl -fsSL https://oarchat.com/install.sh | sh (auto-HTTPS Caddy or zero-port Cloudflare Tunnel), click Deploy on Railway, or point Coolify at /deploy/coolify/docker-compose.yml.',
            'Built-in ID-Only mobile push: AGPLv3 self-hosted instances get free VAPID Web Push, Android UnifiedPush, and 1,500 free monthly official ID-Only mobile push relay alerts (expandable to 500k/mo for $9/mo flat, never per seat).',
            'Direct Mattermost import: Export your Mattermost archive and run oarchat-server --import-mattermost (or upload in Workspace Settings) to bring over teams, channels, threads, and attachments cleanly.',
          ],
        },
      ],
      faqs: [
        {
          question: 'Is Mattermost still open source in 2026?',
          answer:
            'Mattermost maintains an open-source Team Edition repository, but Mattermost v11 (October 2025) tightened free usage with a 10,000-message cap on Entry and a 250 active-user cap on Team Edition while reserving OIDC/SAML SSO, compliance, and scale controls for per-seat Enterprise licensing. OarChat is AGPL-3.0-only with zero message or user limits forever.',
        },
        {
          question: 'Is there a free version of Mattermost without message or user caps, or a better alternative?',
          answer:
            'Once a free Mattermost workspace crosses v11 limits or requires SSO, you must upgrade to per-seat Enterprise pricing ($10+/user/mo). OarChat Self-Hosted (AGPLv3) is $0 forever with unlimited users, unlimited history, ~55 MB Pure Rust native apps, and 1,500 free/mo ID-Only mobile push alerts.',
        },
        {
          question: 'Mattermost vs Slack vs OarChat: which costs less for a 50–100 person team?',
          answer:
            'For 100 people needing SAML SSO, Slack Business+ costs $15,000–$18,000/yr and Mattermost Enterprise starts around $12,000+/yr. OarChat Cloud Business costs a flat $948/yr ($79/mo) for unlimited members, and AGPLv3 Self-Hosted costs $0 in license fees (running cleanly on a $14–$32/mo European VPS).',
        },
        {
          question: 'Can we migrate existing channels and messages from Mattermost to OarChat?',
          answer:
            'Yes. OarChat includes a native Mattermost archive importer (available both in Workspace Settings UI and via CLI: oarchat-server --import-mattermost) that preserves channels, threads, timestamps, and files.',
        },
      ],
    },
    zh: {
      slug: 'mattermost',
      competitorName: 'Mattermost',
      title: 'OarChat 对比 Mattermost — 本地优先开源替代',
      description:
        '对比私有化开源聊天工具 OarChat 与 Mattermost：55 MB Pure Rust 原生客户端 vs Electron 套壳、0ms 本地切换与零 SSO 付费墙。',
      eyebrow: '深度对比 · OarChat vs Mattermost',
      h1: 'OarChat 对比 Mattermost：原生本地优先体验 vs 传统企业网页套壳',
      verdict:
        'OarChat 和 Mattermost 都支持开源私有化部署。如果你更看重原生客户端流畅度（约 55 MB 内存、0ms 离线切频道）、清爽防打扰的深浅护眼界面、更轻量的 Rust 运维以及无企业付费墙的开箱即用体验，选 OarChat；如果你的大企业已深度依赖 Mattermost 商业版 AD/LDAP 合规插件与旧版 Playbooks，则可继续用 Mattermost。',
      rows: [
        {
          dimension: '桌面与移动端架构',
          oarchat: '统一 100% Pure Rust NSH 六端交付（桌面约 55 MB 内存）',
          competitor: 'Electron 网页套壳桌面端 + React Native 移动端',
        },
        {
          dimension: '本地优先与离线同步',
          oarchat: '真本地 SQLite WAL + FTS5 + 递增 seq 增量同步 + 持久离线队列',
          competitor: '服务端优先网页架构，弱网重连常出现加载转圈',
        },
        {
          dimension: '后端栈与资源占用',
          oarchat: '单二进制 Rust/Axum + PostgreSQL 16（多节点可选 Redis）',
          competitor: 'Go 服务端 + PostgreSQL，商业功能分层较重',
        },
        {
          dimension: '界面美学与降噪能力',
          oarchat: '清爽防打扰的深浅护眼界面，内置专注模式与稍后处理队列',
          competitor: '传统仿 Slack 企业后台风格，视觉元素较密集',
        },
        {
          dimension: 'OIDC / SAML 单点登录与计费',
          oarchat: 'Business 一口价不按人数收费：托管云 $948/年（自托管 AGPLv3 永久 $0）',
          competitor: 'SAML/AD 单点登录锁在 $10+/人/月 企业付费版',
        },
      ],
      chooseOarChat: [
        '你希望私有部署的聊天工具拥有原生 macOS/iOS 级手感，而不是 Electron 网页套壳。',
        '看重 0ms 离线秒开、安静无打扰的通知机制与极简服务器维护。',
        '希望文件中心、全文搜索、Prometheus 监控与 R2/S3 存储开箱即用，不受商业版分层限制。',
      ],
      chooseCompetitor: [
        '大型传统企业强依赖 Mattermost 商业版合规审计模块与历史 AD/LDAP 集成。',
        '内部已经开发了大量基于 Mattermost Go 插件体系的定制扩展。',
      ],
      faqs: [
        {
          question: '同样是开源私有化部署，为什么研发团队更推荐 OarChat 而不是 Mattermost？',
          answer:
            'Mattermost 桌面端本质上是 Electron 套壳网页，且以服务端优先渲染；OarChat 从第一行代码就按本地优先设计，100% Pure Rust 原生 NSH 客户端仅占约 55 MB 内存，切频道 0ms 直出，后端是单个 Rust 二进制。',
        },
        {
          question: 'OarChat 会像 Mattermost 那样按人数收取企业授权费吗？',
          answer:
            '不会。OarChat AGPLv3 开源自建永久 $0 包含六端原生客户端、文件中心、全文搜索、Prometheus 监控、S3/R2 存储、Webhook 与每月 1,500 条推送中继（超额按需可选 $9/月扩容包）；托管云提供永久免费 Cloud Free（5 GB）与工作区一口价 Team（$288/年）/ Business（$948/年），永不按人数收费。',
        },
      ],
    },
  },
  zulip: {
    en: {
      slug: 'zulip',
      competitorName: 'Zulip',
      title: 'OarChat vs Zulip (2026) — 55 MB Rust vs 6-App Stack',
      description:
        'Compare OarChat vs Zulip: 55 MB Pure Rust vs 590 MB Electron, 2-container Rust+PG vs 6-app Python stack, native Zulip import & calm async threads.',
      eyebrow: 'Comparison · OarChat vs Zulip',
      h1: 'OarChat vs Zulip: Native 55 MB speed & 2 containers vs 6-service Python stack',
      verdict:
        'Both OarChat and Zulip focus on calm, structured communication, making both popular choices for teams leaving Slack or Twist (shutting down March 1, 2027). Choose OarChat if you want 55 MB Pure Rust native apps (vs 590 MB Electron), a 2-container Rust + PostgreSQL 16 stack instead of Python/Django/RabbitMQ/Memcached, familiar zero-training channels with 1-level threads & Later queue, native Zulip archive import, and flat $0/$288/$948 pricing. Choose Zulip if your open-source community strongly prefers mandatory email-style topic headers on every single message.',
      rows: [
        {
          dimension: 'Desktop client & idle RAM',
          oarchat: '100% Pure Rust (longbridge/nsh) · ~55 MB RAM, ~180 ms cold start',
          competitor: 'Electron wrapper around web UI · ~590 MB RAM, ~1,900 ms cold start',
        },
        {
          dimension: 'Self-hosted stack',
          oarchat: '2 containers: single Rust/Axum binary + PostgreSQL 16 (+ optional Redis)',
          competitor: '6 services: Python/Django + PostgreSQL + RabbitMQ + Redis + Memcached + Tornado',
        },
        {
          dimension: 'Channel switching & offline',
          oarchat: '0ms local SQLite WAL + FTS5 + durable offline outbox',
          competitor: 'Server-first web architecture (~190ms switch)',
        },
        {
          dimension: 'Calm async UX (post-Twist 2027)',
          oarchat: 'Familiar channels + docked 1-level threads + Later queue + Focus Mode + Quiet Hours',
          competitor: 'Mandatory stream + topic hierarchy (steeper friction for non-engineering staff)',
        },
        {
          dimension: 'Cloud pricing (100 people)',
          oarchat: 'Flat $288/yr Team ($24/mo) or $948/yr Business ($79/mo) for unlimited seats',
          competitor: '$6.67–$8/user/mo ($8,000–$9,600/year per-seat cloud pricing)',
        },
        {
          dimension: 'Migration & self-hosted mobile push',
          oarchat: 'Native Zulip importer (--import-zulip) + 1,500/mo free ID-Only push relay (opt. $9/mo for 500k/mo)',
          competitor: 'Push gateway free tier capped; paid gateway scales per user',
        },
      ],
      chooseOarChat: [
        'You are migrating from Slack or Twist (shutting down March 1, 2027; data deleted May 1, 2027) and want calm async workflows without forcing every quick reply into a named topic.',
        'You want 2 containers (Rust binary + PostgreSQL 16) via install.sh, Railway, or Coolify instead of maintaining RabbitMQ, Memcached, Tornado, and Django.',
        'You want 55 MB native speed, native Zulip archive import, and flat $0/$288/$948 pricing instead of $6.67–$8/user/mo seat fees.',
      ],
      chooseCompetitor: [
        'You run a large asynchronous open-source community (like Rust or Lean) that loves mandatory email-style topic headers on every message.',
        'Your team is already comfortable operating Zulip’s multi-service Python/RabbitMQ stack.',
      ],
      deepDiveSections: [
        {
          kicker: 'CALM ASYNC WITHOUT TOPIC FRICTION',
          heading: 'Leaving Twist (2027 sunset) or noisy Slack? Structured calm vs mandatory topics',
          body: 'With Doist retiring Twist on March 1, 2027 (with final workspace data deletion on May 1, 2027), calm-first remote teams are weighing Zulip against OarChat. Both eliminate chat chaos, but with very different daily ergonomics:',
          bullets: [
            'Zero-training adoption across departments: Zulip forces designers, marketers, and clients to pick or rename a topic header before posting. OarChat pairs familiar Slack-grade channels with docked 1-level threads, mention-only defaults, Quiet Hours, Focus Mode, and a built-in Later queue.',
            'Fraction of the ops burden: Running Zulip self-hosted requires tuning 6 backend components (Django, Tornado, RabbitMQ, Redis, Memcached, PostgreSQL). OarChat ships as 2 containers: one compiled Rust binary plus PostgreSQL 16.',
            'Native Zulip migration included: Moving an existing Zulip org to OarChat preserves streams, topics-as-threads, and attachments via oarchat-server --import-zulip or Workspace Settings.',
          ],
        },
      ],
      faqs: [
        {
          question: 'Why is OarChat easier to self-host than Zulip?',
          answer:
            'Zulip runs a 6-component stack requiring Django, Tornado, RabbitMQ, Redis, Memcached, and PostgreSQL, typically needing 4+ GB RAM just to idle. OarChat compiles into a single Rust binary backed by PostgreSQL 16, deploying in 1 command on a $14–$32/mo European VPS.',
        },
        {
          question: 'How does OarChat prevent noisy channels without Zulip’s mandatory topics?',
          answer:
            'OarChat keeps main channels calm using docked 1-level threads, quote replies, a built-in Later queue, mention-only notification defaults, Quiet Hours, and Focus Mode. Teams get Twist and Zulip-level calm without forcing every quick message into a named topic.',
        },
        {
          question: 'Can we import our existing Zulip export archive into OarChat?',
          answer:
            'Yes. OarChat ships a built-in Zulip importer (Settings UI or CLI --import-zulip) alongside native importers for Slack, Mattermost, Rocket.Chat, DiscordChatExporter, and OarChat archives.',
        },
      ],
    },
    zh: {
      slug: 'zulip',
      competitorName: 'Zulip',
      title: 'OarChat 对比 Zulip — 55 MB 原生 Rust 替代',
      description:
        '对比 OarChat 与 Zulip：55 MB 原生客户端 vs 590 MB 网页套壳、5 分钟轻量部署 vs 6 组件栈、直觉频道上手与一口价无限成员。',
      eyebrow: '深度对比 · OarChat vs Zulip',
      h1: 'OarChat 对比 Zulip：55 MB 原生单二进制 vs 多组件 Python 栈',
      verdict:
        'OarChat 与 Zulip 都非常重视异步与降噪沟通。如果你想要 55 MB Pure Rust 原生客户端（而非 590 MB Electron）、单二进制 Rust + PostgreSQL 极简运维（替代 Django/RabbitMQ/Memcached）以及全档位无限成员一口价，选 OarChat；如果你的大型开源社区极度偏爱每条消息强制填邮件式 Topic 标题，则可选 Zulip。',
      rows: [
        {
          dimension: '桌面客户端与待机内存',
          oarchat: '100% Pure Rust（longbridge/nsh）· 约 55 MB 内存',
          competitor: 'Electron 网页套壳 · 约 590 MB 内存',
        },
        {
          dimension: '私有化运维架构',
          oarchat: '单 Rust/Axum 二进制 + PostgreSQL 16（可选 Redis）',
          competitor: 'Python / Django + PostgreSQL + RabbitMQ + Redis + Memcached + Tornado',
        },
        {
          dimension: '切频道速度与离线体验',
          oarchat: '0ms 本地 SQLite WAL + FTS5 + 持久离线发送队列',
          competitor: '服务端优先网页架构（切换约 190ms）',
        },
        {
          dimension: '团队上手门槛与降噪',
          oarchat: '零学习成本频道 + 右侧一级话题串 + 稍后处理 + 专注模式',
          competitor: '强制 Stream + Topic 层级（非研发成员上手门槛较高）',
        },
        {
          dimension: '100 人托管云年度成本',
          oarchat: '一口价 $288/年 Team（$24/月）或 $948/年 Business（$79/月 · 无限成员）',
          competitor: '按人数 $6.67–$8/人/月（约 $8,000–$9,600/年）',
        },
        {
          dimension: '私有部署移动推送',
          oarchat: 'AGPLv3 自建赠 1,500 条/月 ID-Only 中继 · 可选 $9/月扩容至 50 万条',
          competitor: '官方推送网关免费额度受限，付费按人数计费',
        },
      ],
      chooseOarChat: [
        '希望研发、产品、设计第一天就能零摩擦上手，同时保持高信噪比安静体验。',
        '希望用 2 容器（Rust 二进制 + PostgreSQL）极简部署，拒绝运维 RabbitMQ / Memcached / Django 套件。',
        '希望告别 $6.67–$8/人/月 席位费，享受无限成员一口价托管云（$288/年）或 AGPLv3 开源自建。',
      ],
      chooseCompetitor: [
        '运营大型超异步开源社区，所有成员都习惯邮件列表式的强制 Topic 标题讨论模型。',
        '运维团队已深度熟悉并正在维护 Zulip 的 Python / RabbitMQ 集群。',
      ],
      faqs: [
        {
          question: '为什么 OarChat 比 Zulip 私有化部署简单得多？',
          answer:
            'Zulip 服务端包含 Django、Tornado、RabbitMQ、Redis、Memcached 和 PostgreSQL 等多个组件，通常需要 4 GB 以上内存才能稳定运行；OarChat 编译为单个 Rust 二进制文件，单节点仅依赖 PostgreSQL 16，入门级 VPS 5 分钟即可跑起来。',
        },
        {
          question: '没有 Zulip 的强制 Topic 标题，OarChat 如何防止频道刷屏？',
          answer:
            'OarChat 通过右侧一级话题串抽屉收敛长讨论、配合引用回复、「稍后处理」队列、默认仅 @提及提醒与专注模式，在零学习门槛的前提下同样实现极高的信噪比。',
        },
      ],
    },
  },
  rocketchat: {
    en: {
      slug: 'rocketchat',
      competitorName: 'Rocket.Chat',
      title: 'OarChat vs Rocket.Chat (2026) — Unlimited Rust vs Mongo',
      description:
        'Compare OarChat vs Rocket.Chat (2026): AGPLv3 unlimited seats vs 50-user Starter / 100-concurrent Community caps, 55 MB Rust & PostgreSQL 16 vs MongoDB.',
      eyebrow: 'Comparison · OarChat vs Rocket.Chat',
      h1: 'OarChat vs Rocket.Chat: Uncapped AGPLv3 & PostgreSQL 16 vs Community limits & MongoDB',
      verdict:
        'Choose OarChat if you want AGPLv3 self-hosting with zero seat or concurrency caps (avoiding Rocket.Chat’s 50-user Starter ceiling, 100 concurrent-user Community limit, and 10,000 monthly push cap), ~55 MB Pure Rust native clients (vs 740 MB Electron), standard PostgreSQL 16 instead of a MongoDB Replica Set, and native Rocket.Chat archive import. Choose Rocket.Chat only if you specifically need an omnichannel customer-support contact center routing WhatsApp, SMS, and website livechat.',
      rows: [
        {
          dimension: 'Free self-hosted seat & concurrency caps',
          oarchat: 'AGPLv3 $0 forever · Unlimited active users, unlimited concurrent connections, zero workspace caps',
          competitor: 'Starter capped at 50 users; Community limited to 100 concurrent connections & gates features behind Pro ($7+/seat)',
        },
        {
          dimension: 'Desktop client & idle RAM',
          oarchat: '100% Pure Rust (longbridge/nsh) · ~55 MB RAM, ~180 ms cold start',
          competitor: 'Electron wrapper · ~740 MB RAM, ~2,700 ms cold start',
        },
        {
          dimension: 'Backend & database ops',
          oarchat: '2 containers: Rust/Axum binary + PostgreSQL 16 (install.sh, Railway, Coolify)',
          competitor: 'Node.js / Meteor + mandatory MongoDB Replica Set (Oplog tailing & version upgrades)',
        },
        {
          dimension: 'Self-hosted mobile push',
          oarchat: 'Free VAPID/UnifiedPush + 1,500/mo free ID-Only relay · Optional $9/mo flat pack raises cap to 500k/mo',
          competitor: 'Community capped at 10,000 monthly push alerts; exceeding cap requires per-seat Pro/Enterprise',
        },
        {
          dimension: 'Channel switching & offline',
          oarchat: '0ms local SQLite WAL + FTS5 + durable offline outbox',
          competitor: 'DDP WebSocket reconnect delays (~290ms switch)',
        },
        {
          dimension: 'Migration & admin privacy',
          oarchat: 'Native Rocket.Chat importer (--import-rocketchat) + Zero-Peek isolated Ops Console',
          competitor: 'Shared Meteor admin interface; complex MongoDB export tooling',
        },
      ],
      chooseOarChat: [
        'You hit Rocket.Chat’s 50-user Starter ceiling, 100 concurrent-user limit, or 10,000/mo push notification cap.',
        'You want to stop babysitting MongoDB Replica Sets, Oplog errors, and Node.js memory spikes on modest VPS hardware.',
        'You want ~55 MB Pure Rust native apps, PostgreSQL 16 durability, native Rocket.Chat import, and $0 AGPLv3 or flat $288–$948/yr Cloud.',
      ],
      chooseCompetitor: [
        'Your primary use case is an omnichannel customer-service contact center bridging WhatsApp, SMS, and website livechat widgets.',
      ],
      deepDiveSections: [
        {
          kicker: 'ESCAPING COMMUNITY CAPS',
          heading: 'Rocket.Chat’s 50/100/10k self-hosted limits vs uncapped AGPLv3',
          body: 'Many teams originally picked Rocket.Chat for free self-hosting, only to get surprised by progressively tighter workspace limits:',
          bullets: [
            'User & concurrency ceilings: Rocket.Chat’s Starter plan caps workspaces at 50 users and Community deployments hit 100 concurrent-connection ceilings plus gated compliance/SSO controls, pushing teams onto $7+/seat/mo commercial licensing.',
            '10,000 monthly push cap: Active mobile teams quickly exhaust Rocket.Chat’s 10k/mo Community push gateway ceiling. OarChat Self-Hosted includes free VAPID Web Push, Android UnifiedPush, 1,500 free/mo ID-Only official mobile push alerts, and an optional flat $9/mo ($90/yr) Push Relay Pack raising the cap to 500,000/mo for unlimited users.',
            'Predictable flat Cloud fallback: Prefer managed hosting? OarChat Cloud Team ($288/yr) and Cloud Business ($948/yr with SAML/OIDC SSO & SCIM) stay flat regardless of headcount.',
          ],
        },
        {
          kicker: 'POSTGRESQL 16 VS MONGODB REPLICA SET',
          heading: 'Drop MongoDB Oplog ops and import Rocket.Chat history cleanly',
          body: 'Running a chat server should not require operating a stateful MongoDB Replica Set on top of Node.js/Meteor:',
          bullets: [
            '2-container simplicity: OarChat compiles to one Rust/Axum binary paired with standard PostgreSQL 16 (ACID transactions, pg_trgm/tsvector full-text search, standard pg_dump backups) running easily on a $14–$32/mo European VPS.',
            'Direct Rocket.Chat importer: Export your Rocket.Chat archive and ingest channels, messages, threads, and files directly via Workspace Settings UI or CLI (oarchat-server --import-rocketchat).',
          ],
        },
      ],
      faqs: [
        {
          question: 'Is Rocket.Chat still free for self-hosting without user limits?',
          answer:
            'Rocket.Chat offers a Starter tier capped at 50 users and a Community Edition limited to 100 concurrent connections and 10,000 monthly push alerts, with SSO and scale controls gated to per-seat paid tiers. OarChat Self-Hosted (AGPLv3) is $0 forever with unlimited users and concurrent connections.',
        },
        {
          question: 'Why migrate from Rocket.Chat MongoDB to OarChat PostgreSQL 16?',
          answer:
            'PostgreSQL 16 gives engineering teams ACID transactions, built-in full-text search, simple SQL backups, and low RAM overhead, eliminating MongoDB Replica Set Oplog maintenance and Node.js/Meteor container bloat.',
        },
        {
          question: 'Can we import our Rocket.Chat history directly into OarChat?',
          answer:
            'Yes. OarChat includes a native Rocket.Chat importer in Workspace Settings and via CLI (oarchat-server --import-rocketchat) alongside Slack, Mattermost, Zulip, DiscordChatExporter, and OarChat imports.',
        },
        {
          question: 'How does OarChat self-hosted mobile push compare to Rocket.Chat’s 10k cap?',
          answer:
            'OarChat AGPLv3 Self-Hosted includes free browser VAPID Web Push, free Android UnifiedPush (ntfy), plus 1,500 free/mo official ID-Only mobile push alerts. Teams needing high-volume iOS/Android lock-screen push add one flat $9/mo ($90/yr) pack for 500,000 alerts/mo, still at $0/seat.',
        },
      ],
    },
    zh: {
      slug: 'rocketchat',
      competitorName: 'Rocket.Chat',
      title: 'OarChat 对比 Rocket.Chat — 无限人数开源替代',
      description:
        '对比 OarChat 与 Rocket.Chat：AGPLv3 无限成员 vs 社区版人数上限、55 MB Rust 原生与 PostgreSQL 极简运维。',
      eyebrow: '深度对比 · OarChat vs Rocket.Chat',
      h1: 'OarChat 对比 Rocket.Chat：AGPLv3 无限人数 + PostgreSQL vs Meteor/MongoDB',
      verdict:
        '如果你厌倦了 Rocket.Chat 社区版的人数配额限制与 MongoDB 副本集运维，想要 AGPLv3 无限人数自建、55 MB Pure Rust 原生客户端（对比 740 MB Electron）以及标准 PostgreSQL 16 极简部署，直接选 OarChat。仅当你把聊天软件当成全渠道客服中心（接入 WhatsApp/短信/网页客服）时才需考虑 Rocket.Chat。',
      rows: [
        {
          dimension: '桌面客户端与待机内存',
          oarchat: '100% Pure Rust（longbridge/nsh）· 约 55 MB 内存',
          competitor: 'Electron 网页套壳 · 约 740 MB 内存',
        },
        {
          dimension: '后端与数据库运维',
          oarchat: '2 容器：单 Rust/Axum 二进制 + 标准 PostgreSQL 16',
          competitor: 'Node.js / Meteor + 强制 MongoDB 副本集（Oplog）',
        },
        {
          dimension: '开源协议与人数限制',
          oarchat: 'AGPLv3 自建永久 $0 无限成员 · Cloud Free 5 GB 永久 $0 · Team $288/年',
          competitor: '社区版存在人数与功能配额限制，规模化需买 Pro（$7+/人/月）',
        },
        {
          dimension: '私有部署移动推送',
          oarchat: '免费 VAPID/UnifiedPush + 1,500 次/月 ID-Only 中继 · 可选 $9/月扩容至 50 万次/月',
          competitor: '社区版官方推送网关有条数上限，超额需按席位付费',
        },
        {
          dimension: '切频道速度与离线体验',
          oarchat: '0ms 本地 SQLite WAL + FTS5 + 持久离线队列',
          competitor: 'DDP WebSocket 重连延迟明显（切换约 290ms）',
        },
        {
          dimension: '运维管理隐私边界',
          oarchat: '零窥探独立 Pure Rust 运维管理台',
          competitor: '共享 Meteor 后台管理界面',
        },
      ],
      chooseOarChat: [
        '受够了 Rocket.Chat 社区版席位收紧，或不想再维护脆弱的 MongoDB 副本集。',
        '追求 55 MB 极致原生流畅度、标准 PostgreSQL 16 资产沉淀与 AGPLv3 无限成员自建。',
        '需要按工作区/实例一口价的透明预算，而不是按人数递增的商业授权。',
      ],
      chooseCompetitor: [
        '核心需求是面向外部客户的全渠道客服工作台（WhatsApp / SMS / 网站在线客服工单路由）。',
      ],
      faqs: [
        {
          question: 'OarChat 自托管版会像 Rocket.Chat 那样限制活跃成员人数吗？',
          answer:
            '不会。OarChat AGPLv3 开源自建永久 $0，永不限制成员人数与历史消息，并赠送每月 1,500 条免费官方 ID-Only 推送中继；重度手机办公团队可按需选购 $9/月（$90/年）推送中继包扩容至 50 万条/月，依然不限人数。',
        },
        {
          question: '为什么 OarChat 选择 PostgreSQL 16 而不是 MongoDB？',
          answer:
            'PostgreSQL 16 兼具强 ACID 事务、原生全文检索、极简备份与全行业通用生态，无需为了聊天软件单独运维 MongoDB 副本集与 Oplog 监听。',
        },
      ],
    },
  },

  discord: {
    en: {
      slug: 'discord',
      competitorName: 'Discord',
      title: 'OarChat vs Discord (2026) — Slack Alternative for Work',
      description:
        'Deciding between Slack vs Discord for work? OarChat keeps Discord’s $0/seat unlimited members with 55 MB native speed, SSO, EU GDPR & native Discord import.',
      eyebrow: 'Comparison · OarChat vs Discord (Slack vs Discord for Work)',
      h1: 'OarChat vs Discord for Work: Professional calm & governance without per-seat bills',
      verdict:
        'Weighing Slack vs Discord for a growing startup or agency? Teams start on Discord because it is free with unlimited seats. Eventually personal gaming servers distract staff, age-verification prompts and consumer account rules break company governance, clients question the gaming UI, or 10 MB upload caps and GDPR audits hit. OarChat keeps unlimited members at $0/seat ($0 AGPLv3 self-host, permanent $0 Cloud Free 5 GB, or $288/yr Cloud Team) with a calm, client-ready workspace, ~55 MB Pure Rust native apps, SAML/OIDC SSO offboarding, EU GDPR compliance, and native DiscordChatExporter ZIP import. Keep Discord for public gaming or creator voice communities.',
      rows: [
        {
          dimension: 'Professional look & focus',
          oarchat: 'Calm, distraction-free business workspace clients and enterprise buyers trust on day one',
          competitor: 'Gaming-first UI with Nitro upsells, stickers, and personal gaming servers in the same sidebar',
        },
        {
          dimension: 'Account governance & offboarding',
          oarchat: 'Company-managed workspace, OIDC/SAML 2.0 SSO + SCIM, 1-click offboarding kill-switch & audit logs',
          competitor: 'Personal consumer accounts, regional age-verification friction, no company SSO or instant session revocation',
        },
        {
          dimension: 'Clear tier boundaries (Free / Team / Biz)',
          oarchat: 'Cloud Free $0 (5 GB, Desktop/Web) · Team $288/yr (100 GB, native mobile push, Magic Link guests) · Biz $948/yr (500 GB, SSO/SCIM)',
          competitor: 'Free core chat capped at 10 MB uploads; larger files require per-user Nitro or recurring server boosts',
        },
        {
          dimension: 'Data privacy & EU GDPR compliance',
          oarchat: '100% self-hostable (AGPLv3) or Germany/EU Cloud + R2 EU storage; Zero-Peek Ops Console',
          competitor: 'US consumer platform; no self-hosting, no EU data residency, no B2B GDPR DPA',
        },
        {
          dimension: 'Desktop memory & offline search',
          oarchat: '100% Pure Rust native (~55 MB RAM) · 0ms offline SQLite search on flights',
          competitor: 'Electron wrapper (~450–700 MB RAM) · requires live internet to browse history',
        },
        {
          dimension: 'Migration from Discord',
          oarchat: 'Native DiscordChatExporter archive importer (--import-discord & Settings UI)',
          competitor: 'No official workspace export; history stays locked inside Discord servers',
        },
      ],
      chooseOarChat: [
        'Your startup, studio, or agency outgrew Discord for work, and clients expect a clean business workspace without gaming servers or Nitro banners.',
        'You need proper company identity governance (SSO, offboarding kill-switch, 250–500 MB file uploads, EU GDPR) without Slack’s per-seat bill.',
        'You want to bring over existing Discord server history cleanly using OarChat’s native DiscordChatExporter importer.',
      ],
      chooseCompetitor: [
        'You are running a public gaming, creator, or hobbyist community with thousands of casual visitors.',
        'Always-on drop-in voice lounges and game streaming are your primary daily workflow.',
      ],
      deepDiveSections: [
        {
          kicker: 'SLACK VS DISCORD FOR WORK',
          heading: 'Why teams leave Discord for work without paying Slack’s seat tax',
          body: 'Every “Slack vs Discord” thread ends in the same compromise: Discord is free per seat but unsuited for business governance, while Slack is built for work but charges $8.75–$15/user/mo. OarChat bridges that exact gap:',
          bullets: [
            'No consumer account or age-verification friction: Employees sign in with work email or company SSO instead of mixing personal gaming profiles, consumer policy popups, and company IP in one sidebar.',
            'Clear Free → Team → Business boundaries: Start on permanent $0 Cloud Free (5 GB EU R2, unlimited members, Desktop & Web alerts), step up to flat $288/yr Cloud Team for 100 GB (250 MB/file), native iOS/Android push & Magic Link guests, or $948/yr Cloud Business for 500 GB & SAML/OIDC SSO.',
            'Bring your Discord history with you: Export channels with DiscordChatExporter and import them directly into OarChat via Workspace Settings or CLI (--import-discord).',
          ],
        },
      ],
      faqs: [
        {
          question: 'Why do people use Slack instead of Discord for work, and where does OarChat fit?',
          answer:
            'Teams choose Slack over Discord because Discord centers on personal consumer accounts, gaming notifications, and 10 MB free file caps, lacking clean 1-level work threads, B2B GDPR DPAs, SAML SSO, and instant employee offboarding. OarChat gives teams Slack-grade structure and governance while keeping Discord’s $0/seat unlimited-member freedom.',
        },
        {
          question: 'Why are teams leaving Discord for internal work communication in 2026?',
          answer:
            'Growing teams move off Discord because personal servers distract staff, consumer policy & age-verification checks disrupt work access, clients view Discord as unprofessional, and compliance/GDPR audits require company-owned storage and clean offboarding.',
        },
        {
          question: 'Can we import our existing Discord server history into OarChat?',
          answer:
            'Yes. OarChat ships a built-in DiscordChatExporter archive importer (via Workspace Settings UI or CLI: oarchat-server --import-discord) that imports channels, messages, threads, and attachments cleanly.',
        },
        {
          question: 'Is OarChat faster than Discord on MacBook and Windows laptops?',
          answer:
            'Yes. Discord Desktop runs inside Electron (~450–700 MB RAM). OarChat compiles natively in 100% Pure Rust (~55 MB RAM, ~180 ms cold start) with local SQLite caching so channels open in 0ms, even offline.',
        },
      ],
    },
    zh: {
      slug: 'discord',
      competitorName: 'Discord',
      title: 'OarChat 对比 Discord（2026）— 专业团队办公聊天',
      description:
        '用 Discord 办公显得不够专业？对比 OarChat：同样不按人数收费、无限成员，但界面更安静商务、原生 55 MB 极速且支持私有部署与 EU GDPR。',
      eyebrow: '深度对比 · OarChat vs Discord（团队办公）',
      h1: 'OarChat 对比 Discord：告别杂乱游戏群，零席位费升级专业工作区',
      verdict:
        '很多初创团队和工作室一开始用 Discord 办公，是因为它不像 Slack 那样按人数收天价年费；但团队一长大、要拉甲方客户或过合规审计时，游戏化界面、私人游戏群混杂、10 MB 文件限制和无法自主管数据很快就会变成硬伤。选 OarChat 可以完整保留「无限成员与外部客户、不按人数收费」的自由，同时升级为清爽商务工作区、55 MB 真原生客户端与可控数据主权；如果你运营的是公开玩家/粉丝语音社区，则继续用 Discord 更合适。',
      rows: [
        {
          dimension: '商务专业度与防打扰',
          oarchat: '克制清爽的商务协作界面，拉客户/投资人进群大方体面',
          competitor: '游戏化视觉与 Nitro 弹窗，员工私人游戏服务器与公司频道混在一起',
        },
        {
          dimension: '成员与外部客户收费',
          oarchat: '全档位无限成员与访客（AGPLv3 自建 $0 / 云托管一口价 $288/年起）',
          competitor: '基础免费，但传大文件需按个人买 Nitro 或服务器加成',
        },
        {
          dimension: '公司数据归属与 GDPR 合规',
          oarchat: '支持 100% 私有部署或德国/欧盟原生机房 + R2 欧盟存储，数据完全归公司所有',
          competitor: '美国消费级平台，不支持私有部署、无欧盟数据驻留与企业级审计',
        },
        {
          dimension: '桌面内存与离线可用性',
          oarchat: 'Pure Rust 真原生（~55 MB 内存）· 断网照常秒查历史记录',
          competitor: 'Electron 网页套壳（约 450–700 MB 内存）· 弱网/离线体验受限',
        },
        {
          dimension: '协作秩序与文件传输',
          oarchat: '清爽一级话题串、稍后处理队列、统一文件中心（单文件 250–500 MB）',
          competitor: '消息流刷屏快，免费单文件仅限 10 MB，设计稿与视频发不出去',
        },
        {
          dimension: '员工入离职与单点登录',
          oarchat: '全系零 SSO 税（OIDC/SAML）、离职一键收回权限与完整导出',
          competitor: '绑定员工个人账号，无企业单点登录，聊天资产难以导出归档',
        },
      ],
      chooseOarChat: [
        '公司一直用 Discord 办公，但拉客户、外包或大企业合作方时觉得太像游戏语音房。',
        '不想让员工的私人游戏频道和工作频道混在同一个侧边栏里天天分心。',
        '想保留不按人数收费的爽感，同时拥有 250 MB+ 大文件传输、企业 SSO 与完全属于自己的数据。',
      ],
      chooseCompetitor: [
        '核心用途是面向数千名外部玩家、创作者或开源爱好者的公开语音社区。',
      ],
      faqs: [
        {
          question: '有没有像 Discord 一样不按人数收费、但更适合正式公司办公的聊天软件？',
          answer:
            'OarChat 正是为此设计：既有 Slack 级别的专业频道、话题串、全文检索和商务质感，又彻底取消了按人数收取的席位费。AGPLv3 开源自建永久 $0、Cloud Free 5 GB 永久免费，升级官方托管云 Team 一口价仅 $288/年（创始锁价 $199/年），团队加人、拉客户都不多收一分钱。',
        },
        {
          question: '为什么很多成长型团队最后都会从 Discord 迁出来办公？',
          answer:
            '主要是四个痛点：工作和个人娱乐群混杂导致分心、免费 10 MB 文件上限传不动文档和设计稿、员工离职无法靠企业 SSO 统一回收账号，以及无法满足欧洲 GDPR 或客户的数据合规要求。',
        },
      ],
    },
  },

  'microsoft-teams': {
    en: {
      slug: 'microsoft-teams',
      competitorName: 'Microsoft Teams',
      title: 'OarChat vs Microsoft Teams (2026) — Fast, Calm Chat',
      description:
        'Evaluating Slack vs Teams or a lightweight Microsoft Teams alternative? Compare 55 MB Pure Rust OarChat vs 1.08 GB Teams across Linux, guests & EU GDPR.',
      eyebrow: 'Comparison · OarChat vs Microsoft Teams (Slack vs Teams)',
      h1: 'OarChat vs Microsoft Teams: 55 MB chat-first clarity vs bloated 1 GB suite',
      verdict:
        'Deciding between Slack vs Microsoft Teams, or looking for a faster Microsoft Teams alternative just for daily chat? Teams Essentials starts at $4/user/mo and Microsoft 365 Business runs $6–$12.50/user/mo, yet employees routinely fight 1.08 GB WebView2 memory bloat, dropped Linux desktop support, clunky external tenant switching, and US CLOUD Act jurisdiction. Choose OarChat for ~55 MB Pure Rust native apps across all 6 platforms (including GTK 4 Linux), 0ms offline SQLite search, flat $0/$288/$948 pricing for unlimited employees & external guests, Entra ID SAML/OIDC SSO, and Germany/EU or AGPLv3 self-hosted sovereignty. Stay on Teams if real-time Office 365 doc co-authoring and PSTN telephony are your core needs.',
      rows: [
        {
          dimension: 'Speed & desktop memory footprint',
          oarchat: '100% Pure Rust native (~55 MB RAM, 180 ms cold start, 0 ms channel switch)',
          competitor: 'Heavy WebView2 / web shell (~1,080 MB RAM, 3,600 ms cold start, 420 ms switch)',
        },
        {
          dimension: 'Everyday usability & clarity',
          oarchat: 'Chat-first channels, clean 1-level threads, Focus Mode & instant ⌘K search',
          competitor: 'Cluttered sidebar mixing SharePoint folders, tabs, calendars, and nested chats',
        },
        {
          dimension: 'Platform parity (Linux & Mac)',
          oarchat: 'First-class native apps on macOS 14+, Windows 10 1903+/11, Linux (GTK 4.14+), iOS 15+, Android 8.0+ & Web',
          competitor: 'Dropped official Linux desktop app (PWA only); sluggish on macOS laptops',
        },
        {
          dimension: 'Pricing for growing teams & guests',
          oarchat: 'Flat pricing ($0 AGPLv3 Self-Host · $0 Cloud Free 5 GB · $288–$948/yr Cloud, unlimited seats & Magic Link guests)',
          competitor: 'Per-user Microsoft 365 licensing ($4–$22/user/mo) + painful external tenant switching',
        },
        {
          dimension: 'Data sovereignty & EU GDPR',
          oarchat: '100% self-hostable ($0 AGPLv3, full SSO/SCIM included) or Germany/EU Cloud + R2 EU',
          competitor: 'US-headquartered cloud (subject to US CLOUD Act); zero on-premise self-hosting',
        },
        {
          dimension: 'Offline work & search',
          oarchat: 'Local SQLite WAL + FTS5 full-text search & durable reply outbox offline',
          competitor: 'Degraded offline access; slow cloud-only search across channels',
        },
      ],
      chooseOarChat: [
        'Your team is caught between Slack’s $15/seat cost and Microsoft Teams’ 1 GB WebView2 bloat.',
        'You have macOS or Linux engineers who need true native speed instead of browser PWAs and slow SharePoint tabs.',
        'You want Microsoft Entra ID SSO without paying per seat ($948/yr flat Cloud Business or $0 AGPLv3 self-hosted) plus real EU data sovereignty.',
      ],
      chooseCompetitor: [
        'Your entire company relies heavily on real-time Word/Excel/PowerPoint co-authoring, Outlook calendars, and Teams enterprise phone/video meetings in one Microsoft 365 bill.',
      ],
      deepDiveSections: [
        {
          kicker: 'BREAKING THE SLACK VS TEAMS DEADLOCK',
          heading: 'Why engineering & EU teams replace Microsoft Teams for daily chat',
          body: 'Many organizations default to Microsoft Teams because it comes bundled with M365, then discover employees still spin up shadow Slack or Discord channels to escape the friction:',
          bullets: [
            '19× lighter desktop footprint: Teams consumes ~1,080 MB idle RAM and ~3.6 seconds to cold-start inside WebView2. OarChat runs natively at ~55 MB RAM with 180 ms startup and 0 ms channel switching, even on flights.',
            'Native Linux & simple external guests: Unlike Teams (which discontinued its native Linux desktop client and forces painful tenant switching for clients), OarChat ships native GTK 4 Linux builds and passwordless Magic Link guests at $0/seat.',
            'Keep Microsoft Entra ID (Azure AD): Pair OarChat with your existing Entra ID via standard SAML 2.0 / OIDC + SCIM on Cloud Business ($948/yr flat) or AGPLv3 Self-Hosted ($0), and launch Teams/Meet/Zoom calls cleanly with /meet cards.',
          ],
        },
      ],
      faqs: [
        {
          question: 'What is a simpler, faster alternative to Microsoft Teams just for team chat?',
          answer:
            'OarChat is built specifically for fast, calm team chat rather than a bloated office suite. It uses ~55 MB of RAM, switches channels in 0ms, supports macOS, Windows, Linux, iOS, and Android natively, and pairs cleanly with your existing Google Meet, Zoom, or Office tools.',
        },
        {
          question: 'Why do European companies look for alternatives to Microsoft Teams?',
          answer:
            'Microsoft is a US-headquartered provider subject to the US CLOUD Act, and Teams cannot be self-hosted on your own servers. OarChat can be 100% self-hosted for $0 forever under AGPLv3 on your own European infrastructure (with SAML/OIDC SSO & SCIM included), or hosted on OarChat’s Germany/EU cloud with R2 EU storage.',
        },
        {
          question: 'How much does Microsoft Teams cost in 2026 compared to OarChat?',
          answer:
            'Microsoft Teams pricing starts at $4/user/month for Teams Essentials, $6/user/month for Microsoft 365 Business Basic, and $12.50/user/month for Business Standard (billed annually). A 100-person team spends $4,800 to $15,000/year. OarChat charges $0 forever for AGPLv3 self-hosting (and permanent $0 Cloud Free 5 GB), or a flat $288/yr ($24/mo) Cloud Team / $948/yr ($79/mo) Cloud Business workspace for unlimited employees and external guests.',
        },
        {
          question: 'Are Microsoft Teams chats monitored by admins, and how does OarChat protect employee privacy?',
          answer:
            'In Microsoft 365, Purview eDiscovery and compliance policies allow administrators to inspect private Teams chats. OarChat’s isolated Zero-Peek Admin Console is architecturally prohibited from reading private DM or unsent draft bodies, keeping IT security governance separate from private employee chats.',
        },
        {
          question: 'Can we still use Microsoft Entra ID (Azure AD) login with OarChat?',
          answer:
            'Yes. OarChat supports standard OIDC and SAML 2.0 + SCIM (including Microsoft Entra ID, Google Workspace, and Okta) at a flat rate with zero per-seat SSO tax: $948/yr on Cloud Business for unlimited seats.',
        },
      ],
    },
    zh: {
      slug: 'microsoft-teams',
      competitorName: 'Microsoft Teams',
      title: 'OarChat 对比 Microsoft Teams — 告别臃肿卡顿',
      description:
        '团队嫌 Microsoft Teams 臃肿卡顿？对比 OarChat：55 MB 真原生极速、一眼清爽的频道话题串、全平台支持与一口价无限成员。',
      eyebrow: '深度对比 · OarChat vs Microsoft Teams',
      h1: 'OarChat 对比 Microsoft Teams：55 MB 清爽聊天体验 vs 臃肿庞大办公套件',
      verdict:
        '虽然 Microsoft Teams 常随 Microsoft 365 附带，但无数团队每天都在吐槽它启动慢、吃 1 GB 内存、聊天记录藏在 SharePoint 迷宫里找不到、在 Mac 和 Linux 上体验糟糕。如果你的团队想要一个专注高效沟通、打开即用的清爽工作区（六端真原生 ~55 MB、0ms 切频道、自由拉外部客户不按人数收费，并支持私有部署或欧盟本土机房），选 OarChat；如果你高度依赖 Office 文档多人实时协同和企业电话系统，则继续使用 Teams 更顺手。',
      rows: [
        {
          dimension: '启动速度与电脑内存占用',
          oarchat: 'Pure Rust 真原生（~55 MB 内存、180 ms 冷启动、0 ms 秒切频道）',
          competitor: '重型 WebView2 网页壳（常占 800 MB–1.4 GB 内存，频繁卡顿转圈）',
        },
        {
          dimension: '界面清晰度与搜索体验',
          oarchat: '为沟通而生：清晰频道 + 一级话题串 + 专注模式 + ⌘K 本地秒搜',
          competitor: '聊天、SharePoint 目录、插件页签混杂，找半年前的一条消息非常费劲',
        },
        {
          dimension: 'Mac 与 Linux 支持',
          oarchat: 'macOS / Windows / Linux（GTK 4）/ iOS / Android 六端一等真原生',
          competitor: '已砍掉官方 Linux 桌面端（仅剩网页 PWA），Mac 端耗电发烫严重',
        },
        {
          dimension: '外部协作与计费模式',
          oarchat: '全档位无限成员与客户（AGPLv3 自建 $0 · Cloud Free 5 GB $0 · 托管云 $288–$948/年）',
          competitor: '按人数买 M365 许可，邀请外部组织需反复切换租户，体验割裂',
        },
        {
          dimension: '数据主权与欧盟 GDPR',
          oarchat: '支持 100% 私有化自建（AGPLv3 永久 $0 含全量 SSO/SCIM）或德国/欧盟机房 + R2 欧盟存储',
          competitor: '美国云厂商闭源托管，不支持完全自主私有化部署',
        },
        {
          dimension: '断网与弱网可用性',
          oarchat: '本地 SQLite 全文检索 + 离线写回复自动排队送达',
          competitor: '强依赖云端在线连接，弱网下翻历史与搜索明显卡顿',
        },
      ],
      chooseOarChat: [
        '团队受够了 Microsoft Teams 的臃肿界面、内存占用和找不到历史消息的挫败感。',
        '研发或设计团队使用 macOS / Linux，需要真正原生、不卡电脑不发烫的沟通工具。',
        '重视欧盟 GDPR 数据主权、私有化可控，或经常拉外部合作方一起顺滑协作。',
      ],
      chooseCompetitor: [
        '公司已深度绑定 Word/Excel/PPT 实时协同、Outlook 日历和 Teams 语音电话会议系统。',
      ],
      faqs: [
        {
          question: '团队嫌 Microsoft Teams 太复杂、太卡，有没有更简单清爽的工作聊天软件？',
          answer:
            'OarChat 专注把「团队沟通」做到极致清爽：没有冗余套件弹窗、55 MB 真原生秒开、结构清晰的频道与一级话题串，同时能轻松配合你们现有的 Zoom、Google Meet 或 Office 文档工作流。',
        },
        {
          question: '2026 年 Microsoft Teams 怎么收费？和 OarChat 相比能省多少钱？',
          answer:
            'Microsoft Teams Essentials 按人数收 $4/人/月，Microsoft 365 Business Basic 为 $6/人/月，Business Standard 为 $12.50/人/月（年付）——100 人团队一年支出 $4,800 到 $15,000。OarChat AGPLv3 自托管永久 $0，官方托管云按工作区一口价 Cloud Team $288/年（$24/月）或 Business $948/年（$79/月），全员与外部客户人数均不设上限。',
        },
        {
          question: 'Teams 聊天会被管理员监控吗？OarChat 在员工私聊隐私上有什么不同？',
          answer:
            '在 Microsoft 365 中，合规审查策略允许管理员调阅员工私聊；OarChat 则在架构层把运维管理台与私聊正文彻底隔离（Zero-Peek 零窥探设计），管理员负责单点登录、配额与操作审计，无法偷看私聊或草稿正文。',
        },
        {
          question: '用 OarChat 还能继续用公司现有的微软 Entra ID（Azure AD）单点登录吗？',
          answer:
            '完全可以。OarChat 支持标准 OIDC、SAML 2.0 与 SCIM（兼容 Microsoft Entra ID、Google Workspace、Okta），Cloud Business $948/年一口价覆盖无限全员，不按人数加收 SSO 税。',
        },
      ],
    },
  },
  pumble: {
    en: {
      slug: 'pumble',
      competitorName: 'Pumble',
      title: 'OarChat vs Pumble (2026) — Open-Source Flat-Rate Chat',
      description:
        'Compare OarChat vs Pumble (2026): AGPLv3 open-source self-hosting, 55 MB Pure Rust speed & flat $288/$948 pricing vs closed-source per-seat Pumble.',
      eyebrow: 'Comparison · OarChat vs Pumble (2026)',
      h1: 'OarChat vs Pumble: AGPLv3 open-source & flat pricing vs closed-source per-seat SaaS',
      verdict:
        'Pumble appeals to teams leaving Slack Free because it removes Slack’s 90-day cutoff. Still, Pumble remains closed-source SaaS with no self-hosting, charges per seat on Pro ($2.49–$2.99/user/mo), Business ($3.99–$4.99), and Enterprise ($6.99–$7.99 for SAML SSO), and wraps a ~520 MB Electron desktop app. Choose OarChat for AGPL-3.0-only $0 self-hosting, permanent $0 Cloud Free (5 GB EU R2), flat $288/yr Team or $948/yr Business (unlimited seats & SAML/OIDC SSO), ~55 MB Pure Rust speed, and 6-platform archive import. Choose Pumble if you already bundle CAKE.com (Clockify + Plaky) and want built-in video meetings inside a low-cost closed SaaS.',
      rows: [
        {
          dimension: 'Open source & self-hosting',
          oarchat: '100% AGPL-3.0-only open source · 2-container Docker self-host ($0 forever)',
          competitor: 'Closed-source proprietary SaaS only (zero self-hosted option)',
        },
        {
          dimension: 'Pricing model (50–100 people)',
          oarchat: 'Flat per workspace: $0 Self-Hosted / $0 Cloud Free / $288/yr Team / $948/yr Business (unlimited seats)',
          competitor: 'Per-seat SaaS: Pro $2.49–$2.99 · Business $3.99–$4.99 · Enterprise $6.99–$7.99/user/mo',
        },
        {
          dimension: '100-seat SAML SSO annual bill',
          oarchat: '$0 AGPLv3 Self-Hosted or $948/yr flat Cloud Business (zero SSO tax)',
          competitor: '$8,388–$9,588/yr on Pumble Enterprise (SAML SSO gated to top per-seat tier)',
        },
        {
          dimension: 'Desktop client & idle RAM',
          oarchat: '100% Pure Rust native (~55 MB RAM, ~180 ms cold start, 0ms offline SQLite switch)',
          competitor: 'Electron desktop wrapper (~520 MB idle RAM, online-first channel loading)',
        },
        {
          dimension: 'EU data sovereignty & admin privacy',
          oarchat: 'Germany/EU Cloud + Cloudflare R2 EU + Zero-Peek isolated Ops Console + unanimous DM export consent',
          competitor: 'Vendor-controlled US/cloud SaaS; Enterprise retention & compliance exports controlled by admin',
        },
        {
          dimension: 'Migration & portability',
          oarchat: '6-platform lossless importer (Slack, Mattermost, Zulip, Rocket.Chat, Discord, OarChat) + Zero-Peek ZIP export anytime',
          competitor: 'Slack importer available on paid plans; data export gated by workspace tier',
        },
      ],
      chooseOarChat: [
        'You want flat-rate predictability as headcount and external clients grow, paying $288/yr or $948/yr instead of $3,000–$9,588/yr in per-seat Pumble tiers.',
        'You require AGPLv3 open-source auditability, EU GDPR Germany hosting, or 100% private self-hosting (2 containers: Rust + PostgreSQL 16).',
        'You want ~55 MB Pure Rust native apps (0ms offline switching) instead of another 500+ MB Electron wrapper.',
      ],
      chooseCompetitor: [
        'Your company already standardizes on the CAKE.com suite (Clockify + Plaky + Pumble) and wants bundled billing.',
        'You want built-in 1:1 and group video/voice calls inside a closed-source SaaS rather than linking `/meet` cards to Zoom, Meet, or Jitsi.',
      ],
      deepDiveSections: [
        {
          kicker: 'PUMBLE VS SLACK VS OARCHAT IN 2026',
          heading: 'Why “cheap per-seat” still adds up past 15 people',
          body: 'Many teams compare Pumble vs Slack to escape Slack’s $8.75–$15/seat/mo bills. Pumble is genuinely cheaper than Slack at small team sizes, yet per-seat pricing still punishes growth as soon as you need guest access, larger storage, or SAML SSO:',
          bullets: [
            'Break-even happens fast: For a 25-person team needing external guest controls or custom retention, Pumble Business ($3.99–$4.99/user/mo) runs $1,197–$1,497/yr, already 4×–5× OarChat Cloud Team ($288/yr flat; Founding 100 lock $199/yr).',
            'The SAML SSO cliff: Turning on SAML SSO for 100 people on Pumble Enterprise costs $8,388–$9,588/yr. OarChat Cloud Business includes unlimited SAML 2.0 / OIDC SSO, SCIM auto-provisioning, and 1-click offboarding kill-switch at $948/yr flat (or $0 forever self-hosted).',
            'True exit freedom: With closed-source SaaS, if pricing changes tomorrow you are stuck migrating again. OarChat runs identical AGPLv3 code on Official Cloud and Self-Hosted. Export a Slack-compatible ZIP anytime and move to your own European VPS in minutes.',
          ],
        },
        {
          kicker: 'NATIVE SPEED & CALM WORKFLOWS',
          heading: '55 MB Pure Rust native clients vs Chromium desktop wrappers',
          body: 'Switching away from Slack’s 1.24 GB Electron footprint only to land on another 520 MB Electron app leaves laptops warm and battery-drained:',
          bullets: [
            '100% Pure Rust clients (92%+ shared core): Notarized macOS 14+ (AppKit), Windows 10 1903+/11 (Win32/Direct2D), Linux GTK 4.14+, signed Android 8.0+ APK live now (iOS App Store & Google Play currently in store review), plus instant WebAssembly.',
            '0ms local-first SQLite WAL + FTS5: Read channel history, search past decisions, and queue replies on flights or weak Wi-Fi without blank spinners.',
            'Calm by default: Docked 1-level threads, mention-only defaults, timed Focus Mode, scheduled Quiet Hours, and a built-in Later queue keep teams focused without noise.',
          ],
        },
      ],
      faqs: [
        {
          question: 'Which is better in 2026: Slack, Pumble, or OarChat?',
          answer:
            'Slack leads in closed enterprise app integrations (Slack Connect & 2,600+ apps) at $8.75–$15/seat/mo. Pumble is a lower-cost closed-source Slack clone ($2.49–$7.99/seat/mo) bundled with CAKE.com tools. OarChat is the strongest fit for teams wanting AGPLv3 open-source ownership, flat $0/seat workspace pricing ($0 Self-Hosted, $0 Cloud Free 5 GB, $288/yr Team, $948/yr Business SSO), EU GDPR hosting, and ~55 MB Pure Rust native apps.',
        },
        {
          question: 'How much does Pumble cost compared to OarChat for 25 to 100 users?',
          answer:
            'Pumble Pro ($2.49–$2.99/user/mo) costs $747–$897/yr for 25 people and $2,988–$3,588/yr for 100 people; Pumble Enterprise with SAML SSO ($6.99–$7.99/user/mo) costs $8,388–$9,588/yr for 100 people. OarChat costs $0 forever self-hosted (AGPLv3), $0 forever on Cloud Free (5 GB), $288/yr flat on Cloud Team (Founding 100 $199/yr), or $948/yr flat on Cloud Business with unlimited SAML/OIDC SSO & SCIM.',
        },
        {
          question: 'Can Pumble be self-hosted on our own European servers?',
          answer:
            'No. Pumble is closed-source cloud SaaS with no self-hosted or on-premise option. OarChat ships as 2 Docker containers (single Rust binary + PostgreSQL 16) under AGPL-3.0-only for $0 forever, deploying via 1-line install.sh (Caddy Auto-HTTPS or Cloudflare Tunnel), Railway, or Coolify.',
        },
        {
          question: 'Can we migrate off Slack cleanly without losing our history?',
          answer:
            'Yes. Upload a standard Slack ZIP archive in Workspace Settings (or run oarchat-server --import-slack) alongside native importers for Mattermost, Zulip, Rocket.Chat, DiscordChatExporter, and OarChat to keep channels, 1-level threads, timestamps, reactions, and files intact.',
        },
      ],
    },
    zh: {
      slug: 'pumble',
      competitorName: 'Pumble',
      title: 'OarChat vs Pumble (2026)',
      description: 'Compare OarChat vs Pumble across pricing, open-source self-hosting, and desktop RAM.',
      eyebrow: 'Comparison · OarChat vs Pumble',
      h1: 'OarChat vs Pumble',
      verdict: 'Compare OarChat AGPLv3 flat pricing against Pumble per-seat SaaS.',
      rows: [],
      chooseOarChat: [],
      chooseCompetitor: [],
      faqs: [],
    },
  },
  campfire: {
    en: {
      slug: 'campfire',
      competitorName: 'Campfire',
      title: 'OarChat vs Basecamp Campfire (2026) — AGPLv3 & 6 Native Apps',
      description:
        'Compare OarChat vs ONCE Campfire (2026): AGPLv3 $0 self-hosting, 1-level threads, 6 native Rust apps (~55 MB), 6-source import & flat SSO vs $299 Campfire.',
      eyebrow: 'Comparison · OarChat vs Basecamp Campfire (ONCE)',
      h1: 'OarChat vs Basecamp Campfire: AGPLv3, 1-level threads & 6 native apps vs $299 web chat',
      verdict:
        '37signals’ ONCE Campfire ($299 one-time source-available Rails/SQLite web app) proved teams are eager to escape monthly per-seat SaaS rent. However, Campfire intentionally omits threaded replies, SAML/OIDC SSO & SCIM, native Pure Rust desktop/mobile apps, and 6-platform archive importers. Choose OarChat if you want $0 AGPL-3.0-only open-source self-hosting (or optional Germany/EU Cloud $0/$288/$948), docked 1-level threads, Later queue, ~55 MB Pure Rust native clients, PostgreSQL 16 scale, and 6-platform Slack/Mattermost/Discord migration. Choose Campfire if you specifically want a minimal single-stream Rails chat room with no threads and a 37signals one-time license.',
      rows: [
        {
          dimension: 'License & self-hosted cost',
          oarchat: 'AGPL-3.0-only open source ($0 forever; optional $9/mo 500k push relay pack)',
          competitor: '$299 one-time commercial source-available license (ONCE by 37signals)',
        },
        {
          dimension: 'Clients & offline speed',
          oarchat: '100% Pure Rust native desktop/mobile (~55 MB RAM, 0ms offline SQLite WAL + FTS5) + Web',
          competitor: 'Rails web app / PWA wrapper (no native Pure Rust desktop/mobile SQLite engine)',
        },
        {
          dimension: 'Threads & async focus tools',
          oarchat: 'Docked 1-level threads, quote replies, Later queue, Focus Mode & Quiet Hours',
          competitor: 'Flat single-stream rooms only (intentionally omits reply threads)',
        },
        {
          dimension: 'Enterprise SSO, SCIM & governance',
          oarchat: 'SAML 2.0 / OIDC SSO, SCIM auto-sync, offboarding kill-switch, SIEM audit logs & Zero-Peek Ops',
          competitor: 'Basic email/password & invite links; no native SAML/OIDC SSO or SCIM provisioning',
        },
        {
          dimension: 'Backend & migration importers',
          oarchat: '2 containers (Rust/Axum + PostgreSQL 16 + S3/R2) + 6-platform lossless archive importer',
          competitor: 'Ruby on Rails + single-node SQLite container; no native 6-platform archive importer',
        },
        {
          dimension: 'Managed EU Cloud option',
          oarchat: 'Optional Germany/EU Cloud: $0 Cloud Free (5 GB), $288/yr Team, $948/yr Business',
          competitor: 'Self-hosted only (no official managed EU GDPR cloud tier)',
        },
      ],
      chooseOarChat: [
        'Your team relies on clean 1-level reply threads, quote replies, Later queue, and Focus Mode so parallel engineering or client discussions never collide in one flat stream.',
        'You want true ~55 MB Pure Rust native clients (notarized macOS/Windows/Linux + signed Android APK live now; iOS App Store & Google Play in review) with 0ms offline switching.',
        'You need $0 AGPLv3 open-source freedom, PostgreSQL 16 + S3/R2 scalability, SAML/OIDC SSO + SCIM, 6-platform Slack/Discord/Mattermost import, or a managed Germany/EU Cloud option.',
      ],
      chooseCompetitor: [
        'You love 37signals’ opinionated flat-room philosophy with zero threads and prefer modifying a Ruby on Rails codebase.',
        'You want a one-time $299 self-hosted web chat for a small team that does not need native desktop/mobile apps, SSO, or historical Slack migration.',
      ],
      deepDiveSections: [
        {
          kicker: 'FLAT-RATE PHILOSOPHY, FULL TEAM CAPABILITY',
          heading: 'Why teams comparing Basecamp Campfire alternatives upgrade to OarChat',
          body: 'Campfire sparked a healthy rebellion against $15/seat/month SaaS chat tax. Once teams evaluate Campfire for daily engineering and client operations, four practical gaps usually decide the choice:',
          bullets: [
            '1-level threads prevent room chaos: Flat rooms work for 6 people in one time zone, but once 20+ teammates discuss bugs, deploys, and customer issues across time zones, docked 1-level threads and a Later queue keep the main channel readable.',
            'Native desktop & mobile speed: OarChat compiles 92%+ shared Pure Rust directly to AppKit (macOS 14+), Win32/Direct2D (Windows 10 1903+/11), GTK 4.14+ (Linux), UIKit (iOS 15+), and Android Views (API 26+) with local SQLite WAL + FTS5, plus 1,500 free/mo ID-Only mobile push alerts on self-hosted servers.',
            'PostgreSQL 16 + 6-source migration: Instead of starting from an empty room, import your existing Slack, Mattermost, Zulip, Rocket.Chat, or DiscordChatExporter history cleanly in one afternoon and deploy in 60 seconds via install.sh, Railway, or Coolify.',
            'Both paths under one roof: Self-host AGPLv3 for $0 forever today, or run on Germany/EU Official Cloud ($0 Free / $288/yr Team / $948/yr Business) with Zero-Peek Slack-compatible ZIP portability between the two anytime.',
          ],
        },
      ],
      faqs: [
        {
          question: 'What is the best open-source alternative to Basecamp ONCE Campfire in 2026?',
          answer:
            'OarChat is a true AGPL-3.0-only open-source alternative ($0 forever self-hosted vs Campfire’s $299 commercial source-available license) that adds docked 1-level threads, ~55 MB Pure Rust native clients, PostgreSQL 16 + S3/R2 storage, SAML 2.0 / OIDC SSO + SCIM, 1,500 free/mo ID-Only mobile push alerts, and 6-platform archive import.',
        },
        {
          question: 'Does OarChat support reply threads unlike Basecamp Campfire?',
          answer:
            'Yes. OarChat includes clean docked 1-level reply threads, quote replies, a built-in Later queue, Focus Mode, and Quiet Hours, giving teams structured discussions without Slack’s clutter.',
        },
        {
          question: 'Can we self-host OarChat as easily as Campfire without running Kubernetes?',
          answer:
            'Yes. OarChat deploys as just 2 Docker containers (one Rust/Axum binary + PostgreSQL 16) using our 1-line installer (curl -fsSL https://oarchat.com/install.sh | sh with Caddy Auto-HTTPS or zero-port Cloudflare Tunnel), or 1-click Railway and Coolify templates.',
        },
        {
          question: 'Can we import our old Slack or Discord channels when choosing OarChat over Campfire?',
          answer:
            'Yes. OarChat includes built-in importers for 6 sources (Slack, Mattermost, Zulip, Rocket.Chat, DiscordChatExporter, and OarChat) to import channels, threads, timestamps, reactions, and files via Workspace Settings UI or CLI.',
        },
      ],
    },
    zh: {
      slug: 'campfire',
      competitorName: 'Campfire',
      title: 'OarChat vs Basecamp Campfire (2026)',
      description: 'Compare OarChat vs ONCE Campfire across AGPLv3 licensing, threads, and native clients.',
      eyebrow: 'Comparison · OarChat vs Campfire',
      h1: 'OarChat vs Basecamp Campfire',
      verdict: 'Compare OarChat AGPLv3 native team chat against ONCE Campfire.',
      rows: [],
      chooseOarChat: [],
      chooseCompetitor: [],
      faqs: [],
    },
  },
};
