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
  | 'microsoft-teams';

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
  faqs: FaqItem[];
}

export const COMPARISONS: Record<ComparisonSlug, Record<Locale, ComparisonPageData>> = {
  slack: {
    en: {
      slug: 'slack',
      competitorName: 'Slack',
      title: 'OarChat vs Slack (2026) — 55 MB Open-Source Alternative',
      description:
        'Compare OarChat vs Slack: 55 MB native app vs 1.2 GB Electron, 0ms offline switching, AGPLv3 self-hosting, and flat unlimited-member pricing.',
      eyebrow: 'Comparison · OarChat vs Slack',
      h1: 'OarChat vs Slack: Native speed & data ownership vs SaaS seat-tax',
      verdict:
        'Choose OarChat if you want a self-hosted, open-source team chat that uses ~55 MB RAM instead of 1.2 GB Electron, switches channels in 0ms offline, charges $0/seat, and keeps all engineering history in your own PostgreSQL database. Choose Slack if you rely on its 2,600+ commercial SaaS marketplace integrations and Slack Connect with external clients.',
      rows: [
        {
          dimension: 'Desktop client architecture',
          oarchat: '100% Pure Rust NSH native (macOS, Windows, Linux) · ~55 MB RAM',
          competitor: 'Electron (Chromium + Node.js) · 800 MB–1.5 GB RAM',
        },
        {
          dimension: 'Channel switching & offline',
          oarchat: '0ms local SQLite WAL + FTS5 + synced drafts + durable offline outbox',
          competitor: 'Network-dependent loading; limited offline queueing',
        },
        {
          dimension: 'Data ownership & hosting',
          oarchat: '100% self-hosted (single Rust binary + PostgreSQL + S3/R2)',
          competitor: 'Closed SaaS cloud only; 90-day history cap on free tier',
        },
        {
          dimension: 'Pricing (50–100 person team)',
          oarchat: 'Unlimited members · $0 AGPLv3 Self-Host · $0 Cloud Free (5 GB) · $288/yr Team · $948/yr Business',
          competitor: '$5,250–$18,000/year (Pro $8.75 / Business+ $15/user/mo for SSO)',
        },
        {
          dimension: 'Notification philosophy',
          oarchat: 'Quiet by default: mentions & followed threads, Focus Mode, Later',
          competitor: 'High-noise channel badges unless manually tuned per workspace',
        },
        {
          dimension: 'Files, search & integrations',
          oarchat: 'Built-in Files Center, PostgreSQL full-text search & Incoming Webhooks',
          competitor: 'Cloud file storage + extensive third-party commercial app directory',
        },
      ],
      chooseOarChat: [
        'You are an engineering or product team tired of Electron RAM drain and notification fatigue.',
        'You need full data sovereignty, compliance, or unlimited searchable history without paying per-seat SaaS fees.',
        'You want fast native desktop + mobile apps, clean 1-level threads, and lightweight CI/GitHub webhooks.',
      ],
      chooseCompetitor: [
        'Your sales or customer-success teams heavily depend on Slack Connect with external organizations.',
        'You require turnkey commercial integrations from the Slack App Directory with zero self-hosting.',
      ],
      faqs: [
        {
          question: 'Is OarChat really faster than Slack on macOS and Windows?',
          answer:
            'Yes. OarChat compiles to 100% Pure Rust native binaries via Native Shell (AppKit on macOS, Win32/Direct2D on Windows, GTK 4 on Linux) and reads recent messages directly from embedded SQLite WAL + FTS5, resulting in 0ms channel switching and ~55 MB desktop RAM compared to Slack’s Electron shell.',
        },
        {
          question: 'How much money can a 50-person team save switching from Slack to OarChat?',
          answer:
            'At Slack Pro ($8.75/user/month), a 50-person team spends $5,250 per year. OarChat Cloud Team costs a flat $288/yr ($24/mo; Founding 100 lock $199/yr), saving 95%—and AGPLv3 self-hosting on a $14–$32/mo European VPS costs roughly $168–$384/yr.',
        },
        {
          question: 'What happens to our messages after 90 days on Slack Free vs OarChat?',
          answer:
            'On Slack’s free plan, messages and files older than 90 days are hidden behind a paywall—forcing you to pay per seat just to search last quarter’s decisions. Every OarChat tier (AGPLv3 Self-Hosted $0, permanent Cloud Free 5 GB, Cloud Team, and Cloud Business) keeps 100% of your message and file history searchable forever.',
        },
        {
          question: 'Can we invite clients and freelancers to OarChat without paying per person?',
          answer:
            'Yes. Unlike Slack—where multi-channel guests quickly turn into paid seats—OarChat never charges per user. You can invite employees, contractors, agencies, and clients into channels at $0/seat.',
        },
        {
          question: 'Can my boss or workspace admin see my private DMs on Slack vs OarChat?',
          answer:
            'On Slack Business+ and Enterprise Grid, workspace owners can request Corporate Exports that expose private DMs and private channels. OarChat separates governance from snooping: its isolated Zero-Peek Admin Console lets operators manage billing, SSO, and security without any API ability to read private DM or draft bodies.',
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
      title: 'OarChat vs Mattermost (2026) — 55 MB Pure Rust Chat',
      description:
        'Compare OarChat vs Mattermost: 55 MB native clients vs Electron wrapper, 0ms instant offline switching, simpler ops, and zero SSO paywalls.',
      eyebrow: 'Comparison · OarChat vs Mattermost',
      h1: 'OarChat vs Mattermost: Local-first native craft vs enterprise web wrapper',
      verdict:
        'Both OarChat and Mattermost are open-source and self-hostable. Choose OarChat for a dramatically lighter, faster 100% Pure Rust native experience (~55 MB RAM, 0ms offline switching), simpler Rust/Axum operations, and calm focus workflows without enterprise paywalls. Choose Mattermost if you need legacy enterprise compliance plugins like AD/LDAP playbooks and existing Mattermost Go plugins.',
      rows: [
        {
          dimension: 'Desktop & mobile clients',
          oarchat: 'Unified 100% Pure Rust NSH across 6 platforms (~55 MB desktop)',
          competitor: 'Electron desktop wrapper + React Native mobile app',
        },
        {
          dimension: 'Local-first & offline sync',
          oarchat: 'True local SQLite WAL + FTS5 + monotonic seq delta sync + outbox',
          competitor: 'Server-first web architecture; reload spinners on reconnect',
        },
        {
          dimension: 'Backend stack & footprint',
          oarchat: 'Single Rust/Axum binary + PostgreSQL 16 (+ optional Redis)',
          competitor: 'Go server + PostgreSQL; heavier memory & enterprise feature tiers',
        },
        {
          dimension: 'UI craft & noise control',
          oarchat: 'Calm, distraction-free light/dark UI with Focus Mode & Later queue built-in',
          competitor: 'Traditional Slack-clone layout with dense enterprise chrome',
        },
        {
          dimension: 'OIDC / SAML SSO & pricing',
          oarchat: 'Flat Business rate (Zero per-seat SSO tax): $948/yr Cloud Business ($0 AGPLv3 Self-Host)',
          competitor: 'SAML/AD SSO locked behind $10+/user/mo Enterprise tiers',
        },
      ],
      chooseOarChat: [
        'You want a self-hosted Slack alternative that feels like a native macOS/iOS app—not a browser tab in Electron.',
        'You value zero-latency offline reading, quiet focus workflows, and minimal server maintenance.',
        'You want Files Center, full-text search, Prometheus metrics, and S3/R2 support without enterprise license tiers.',
      ],
      chooseCompetitor: [
        'You require Mattermost Enterprise Edition features such as legacy SAML/AD compliance modules and Incident Playbooks.',
        'Your organization already runs custom Mattermost Go plugins.',
      ],
      faqs: [
        {
          question: 'Why choose OarChat over Mattermost for a self-hosted engineering team?',
          answer:
            'Mattermost’s desktop client is an Electron wrapper around its web app and remains server-first. OarChat is built local-first from day one with 100% Pure Rust native NSH clients (~55 MB RAM), 0ms channel switching, and a single Rust/Axum binary.',
        },
        {
          question: 'Does OarChat gate core features behind per-seat Enterprise licenses like Mattermost?',
          answer:
            'No. OarChat Self-Hosted (AGPLv3) ships all six native clients, Files Center, full-text PostgreSQL search, Prometheus metrics, S3/R2 storage, webhooks, and 1,500 free/mo push relay alerts for $0 forever (optional $9/mo Push Relay Pack for 500k/mo). Official Cloud starts with permanent $0 Cloud Free (5 GB) and flat Team ($288/yr) / Business ($948/yr)—never per user.',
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
      title: 'OarChat vs Zulip (2026) — 55 MB Native Rust vs Electron',
      description:
        'Compare OarChat vs Zulip: 55 MB Pure Rust native clients vs 590 MB Electron, single Rust binary vs Python/RabbitMQ stack, and flat unlimited-member pricing.',
      eyebrow: 'Comparison · OarChat vs Zulip',
      h1: 'OarChat vs Zulip: Native 55 MB speed & 1 binary vs Python/RabbitMQ stack',
      verdict:
        'Both OarChat and Zulip excel at calm, structured engineering communication. Choose OarChat if you want 55 MB Pure Rust native desktop/mobile apps (vs 590 MB Electron), a 2-container Rust + PostgreSQL stack instead of Python/Django/RabbitMQ/Memcached, and $0 AGPLv3 self-hosting / $0 Cloud Free (5 GB) / flat $288–$948/yr Cloud. Choose Zulip if your community strongly prefers email-style mandatory topic names on every single message.',
      rows: [
        {
          dimension: 'Desktop client & idle RAM',
          oarchat: '100% Pure Rust (longbridge/nsh) · ~55 MB RAM',
          competitor: 'Electron wrapper around web UI · ~590 MB RAM',
        },
        {
          dimension: 'Self-hosted stack',
          oarchat: 'Single Rust/Axum binary + PostgreSQL 16 (+ optional Redis)',
          competitor: 'Python / Django + PostgreSQL + RabbitMQ + Redis + Memcached + Tornado',
        },
        {
          dimension: 'Channel switching & offline',
          oarchat: '0ms local SQLite WAL + FTS5 + durable offline outbox',
          competitor: 'Server-first web architecture (~190ms switch)',
        },
        {
          dimension: 'Thread & focus ergonomics',
          oarchat: 'Familiar channels + docked 1-level threads + Later queue + Focus Mode',
          competitor: 'Mandatory stream + topic hierarchy (steeper learning curve for non-devs)',
        },
        {
          dimension: 'Cloud pricing (100 people)',
          oarchat: 'Flat $288/yr Team ($24/mo) or $948/yr Business ($79/mo) — unlimited seats',
          competitor: '$6.67–$8/user/mo ($8,000–$9,600/year per-seat cloud pricing)',
        },
        {
          dimension: 'Self-hosted mobile push',
          oarchat: '1,500/mo free ID-Only relay (AGPLv3) · Optional $9/mo pack (500k/mo)',
          competitor: 'Push gateway free tier capped; paid plans scale per user',
        },
      ],
      chooseOarChat: [
        'You want a familiar Slack-grade workflow that product, design, and engineering adopt on day one without mandatory topic-naming friction.',
        'You want 2 containers (Rust binary + PostgreSQL 16) instead of maintaining RabbitMQ, Memcached, Tornado, and Django workers.',
        'You want 55 MB native speed and $0 self-hosting / $0 Cloud Free (5 GB) / $288/yr Cloud Team instead of $6.67–$8/user/mo seat fees.',
      ],
      chooseCompetitor: [
        'You run a large asynchronous open-source community (like Rust or Lean) that loves mandatory email-style topic headers on every message.',
        'Your team is already comfortable operating Zulip’s multi-service Python/RabbitMQ stack.',
      ],
      faqs: [
        {
          question: 'Why is OarChat easier to self-host than Zulip?',
          answer:
            'Zulip runs a multi-component stack requiring Django, Tornado, RabbitMQ, Redis, Memcached, and PostgreSQL—typically needing 4+ GB RAM just to boot. OarChat compiles into one single Rust binary backed by PostgreSQL 16, running cleanly on a $15/mo VPS.',
        },
        {
          question: 'How does OarChat prevent noisy channels without Zulip’s mandatory topics?',
          answer:
            'OarChat keeps main channels calm using docked 1-level threads, quote replies, a built-in Later queue, mention-only notification defaults, and Focus Mode—giving teams async clarity without forcing every casual message into a named topic.',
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
      title: 'OarChat vs Rocket.Chat (2026) — Pure Rust vs MongoDB',
      description:
        'Compare OarChat vs Rocket.Chat: AGPLv3 unlimited seats vs Community caps, 55 MB Pure Rust vs 740 MB Electron, and PostgreSQL 16 vs MongoDB.',
      eyebrow: 'Comparison · OarChat vs Rocket.Chat',
      h1: 'OarChat vs Rocket.Chat: AGPLv3 unlimited seats & Rust vs Meteor/MongoDB',
      verdict:
        'Choose OarChat if you want AGPLv3 self-hosting with zero seat caps, 55 MB Pure Rust native clients (vs 740 MB Electron), and clean PostgreSQL 16 operations instead of a Node.js/Meteor + MongoDB Replica Set. Choose Rocket.Chat only if you specifically need omnichannel customer-support livechat widgets and WhatsApp/SMS contact-center routing.',
      rows: [
        {
          dimension: 'Desktop client & idle RAM',
          oarchat: '100% Pure Rust (longbridge/nsh) · ~55 MB RAM',
          competitor: 'Electron wrapper · ~740 MB RAM',
        },
        {
          dimension: 'Backend & database ops',
          oarchat: '2 containers: Rust/Axum binary + PostgreSQL 16',
          competitor: 'Node.js / Meteor + mandatory MongoDB Replica Set (Oplog)',
        },
        {
          dimension: 'Open-source license & caps',
          oarchat: 'AGPLv3 Self-Hosted ($0 forever, unlimited seats) · Cloud Free $0 (5 GB) · Team $288/yr',
          competitor: 'Community Edition caps workspaces/seats & gates features behind Pro ($7+/seat)',
        },
        {
          dimension: 'Self-hosted mobile push',
          oarchat: '1,500/mo free ID-Only relay + VAPID/UnifiedPush · Optional $9/mo pack (500k/mo)',
          competitor: 'Community push gateway quota-capped; paid licensing scales per seat',
        },
        {
          dimension: 'Channel switching & offline',
          oarchat: '0ms local SQLite WAL + FTS5 + durable offline outbox',
          competitor: 'DDP WebSocket reconnect delays (~290ms switch)',
        },
        {
          dimension: 'Admin privacy boundary',
          oarchat: 'Zero-Peek isolated Pure Rust Ops Console',
          competitor: 'Shared Meteor admin interface',
        },
      ],
      chooseOarChat: [
        'You were burned by Rocket.Chat Community Edition seat caps, per-seat licensing surprises, or MongoDB Replica Set upgrade headaches.',
        'You want a rock-solid AGPLv3 Rust codebase on standard PostgreSQL 16 with ~55 MB native clients.',
        'You want $0 AGPLv3 self-hosting, permanent $0 Cloud Free (5 GB), or flat Cloud ($288–$948/yr) with zero per-seat billing.',
      ],
      chooseCompetitor: [
        'Your primary use case is an omnichannel customer-service contact center bridging WhatsApp, SMS, and website livechat.',
      ],
      faqs: [
        {
          question: 'Does OarChat impose Community Edition seat caps like Rocket.Chat?',
          answer:
            'No. OarChat AGPLv3 Self-Hosted is $0 forever with zero seat caps and zero 90-day history cutoffs, and includes 1,500 free monthly official ID-Only push relay alerts plus free VAPID/UnifiedPush. Heavy mobile teams can optionally add the $9/mo ($90/yr) Push Relay Pack for 500k/mo—still unlimited users.',
        },
        {
          question: 'Why does OarChat use PostgreSQL 16 instead of MongoDB?',
          answer:
            'PostgreSQL 16 gives engineering teams ACID transactions, built-in full-text search (pg_trgm/tsvector), standard SQL backups, and predictable operations without maintaining a MongoDB Replica Set and Oplog tailing.',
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
      title: 'OarChat vs Discord for Work (2026) — Calm Business Chat',
      description:
        'Looking for an open-source, self-hosted Discord alternative for work? Clean business channels, 55 MB native speed, unlimited members & EU GDPR.',
      eyebrow: 'Comparison · OarChat vs Discord for Work',
      h1: 'OarChat vs Discord for Work: Professional calm & data ownership without per-seat bills',
      verdict:
        'Looking for an open-source, self-hosted Discord alternative for work? Many startups and indie teams start on Discord because it is free and does not charge per person—until clients complain it feels like a gaming server, work chats mix with personal gaming servers, or privacy/GDPR audits arrive. Choose OarChat to keep unlimited members and zero per-seat pricing while upgrading to a clean, client-ready workspace with ~55 MB native apps, full ownership of company data, and EU GDPR compliance. Keep Discord if you run a public gamer/creator community centered around drop-in voice rooms.',
      rows: [
        {
          dimension: 'Professional look & client readiness',
          oarchat: 'Calm, distraction-free business workspace clients trust immediately',
          competitor: 'Gaming-first UI with Nitro upsells, stickers, and personal servers in the same sidebar',
        },
        {
          dimension: 'Pricing for teams & guests',
          oarchat: 'Unlimited members & Magic Link guests ($0 AGPLv3 self-host or flat $288/yr Cloud Team)',
          competitor: 'Free core chat, but larger file uploads require per-user Nitro / server boosts',
        },
        {
          dimension: 'Data privacy & EU GDPR compliance',
          oarchat: '100% self-hostable (AGPLv3) or Germany/EU Cloud + R2 EU storage; zero data resale',
          competitor: 'US consumer platform; no self-hosting, no EU data residency, weak enterprise admin controls',
        },
        {
          dimension: 'Desktop memory & laptop battery',
          oarchat: '100% Pure Rust native (~55 MB RAM) · zero fan spin, instant offline search',
          competitor: 'Electron wrapper (~450–700 MB RAM) · requires live internet to browse history',
        },
        {
          dimension: 'Work organization & files',
          oarchat: 'Clean 1-level threads, Later queue, synced drafts, unified Files Center & 250–500 MB uploads',
          competitor: 'Fast-scrolling chat streams; free file upload limit capped at 10 MB',
        },
        {
          dimension: 'Company admin & SSO security',
          oarchat: 'OIDC / SAML 2.0 SSO (Zero SSO Tax), employee offboarding, audit logs & Zero-Peek Admin',
          competitor: 'Personal user accounts; no company SAML SSO or clean workspace data export',
        },
      ],
      chooseOarChat: [
        'Your startup or agency uses Discord for work, but inviting clients, investors, or enterprise partners feels unprofessional.',
        'Teammates keep getting distracted by personal gaming servers sitting right next to company channels.',
        'You want to keep unlimited members & guests with zero per-seat fees, while gaining real company ownership, 250 MB+ file uploads, SSO offboarding, and EU GDPR compliance.',
      ],
      chooseCompetitor: [
        'You are running a public gaming, creator, or hobbyist community with thousands of casual visitors.',
        'Always-on drop-in voice lounges and game streaming are your primary daily workflow.',
      ],
      faqs: [
        {
          question: 'Is there an open-source, self-hosted Discord alternative for work that does not charge per seat?',
          answer:
            'Yes—OarChat is an AGPLv3 open-source, self-hosted Discord alternative built for real business teams. You get professional channels, 1-level threads, ⌘K search, and client-ready polish without Slack’s per-seat bills ($0 forever AGPLv3 self-hosted, permanent $0 Cloud Free 5 GB, or flat $288/yr Cloud Team for unlimited people).',
        },
        {
          question: 'Why do growing companies move off Discord for internal work communication?',
          answer:
            'Three practical reasons: (1) personal Discord accounts blur work and private gaming servers, (2) there is no clean company offboarding, SSO, or EU GDPR data residency, and (3) free 10 MB file upload caps and noisy feeds slow down real project work.',
        },
        {
          question: 'Is OarChat faster than Discord on MacBook and Windows laptops?',
          answer:
            'Yes. Discord Desktop runs inside Electron (typically 450–700 MB RAM). OarChat is compiled natively in Pure Rust (~55 MB RAM) with local SQLite caching so channels open in 0ms—even on flights with no Wi-Fi.',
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
      title: 'OarChat vs Microsoft Teams (2026) — Fast, Calm Work Chat',
      description:
        'Compare OarChat vs Microsoft Teams (features & 2026 pricing): 55 MB native chat vs 1 GB+ bloat, Linux support, unlimited guests & EU GDPR.',
      eyebrow: 'Comparison · OarChat vs Microsoft Teams',
      h1: 'OarChat vs Microsoft Teams: Fast, chat-first clarity vs bloated enterprise suite',
      verdict:
        'Comparing OarChat vs Microsoft Teams pricing and daily usability? Teams Essentials starts at $4/user/month and Microsoft 365 Business Basic/Standard runs $6–$12.50/user/month—yet employees routinely complain Teams is slow, confusing, and buries conversations inside SharePoint mazes and heavy WebView shells (800 MB–1.4 GB RAM). Choose OarChat if your team wants a fast, calm, chat-first workspace (~55 MB native RAM across macOS, Windows, Linux, iOS & Android), zero per-seat pricing for contractors and guests, and true EU-owned data sovereignty without US CLOUD Act exposure. Stay on Microsoft Teams if your organization lives inside live co-editing of Office 365 docs and enterprise PSTN phone calling.',
      rows: [
        {
          dimension: 'Speed & desktop memory footprint',
          oarchat: '100% Pure Rust native (~55 MB RAM, 180 ms cold start, 0 ms channel switch)',
          competitor: 'Heavy WebView2 / web shell (~800 MB–1.4 GB RAM, frequent UI stalls)',
        },
        {
          dimension: 'Everyday usability & clarity',
          oarchat: 'Chat-first channels, clean 1-level threads, Focus Mode & instant ⌘K search',
          competitor: 'Cluttered sidebar mixing SharePoint folders, tabs, calendars, and nested chats',
        },
        {
          dimension: 'Platform parity (Linux & Mac)',
          oarchat: 'First-class native apps on macOS, Windows, Linux (GTK 4), iOS, Android & Web',
          competitor: 'Dropped official Linux desktop app (PWA only); sluggish on macOS laptops',
        },
        {
          dimension: 'Pricing for growing teams & guests',
          oarchat: 'Flat pricing ($0 AGPLv3 Self-Host · $0 Cloud Free 5 GB · $288–$948/yr Cloud — unlimited seats)',
          competitor: 'Per-user Microsoft 365 licensing ($4–$22/user/mo) + clunky external tenant switching',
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
        'Your team finds Microsoft Teams bloated, slow, and confusing for fast daily messaging and engineering collaboration.',
        'You have macOS or Linux developers who hate browser-wrapped chat apps and broken Linux support.',
        'You are a European or privacy-conscious company seeking genuine EU data sovereignty or on-premise control.',
      ],
      chooseCompetitor: [
        'Your entire company relies heavily on real-time Word/Excel/PowerPoint co-authoring, Outlook calendars, and Teams enterprise phone/video meetings in one Microsoft 365 bill.',
      ],
      faqs: [
        {
          question: 'What is a simpler, faster alternative to Microsoft Teams just for team chat?',
          answer:
            'OarChat is purpose-built for fast, calm team chat—not a bloated office suite. It uses ~55 MB of RAM, switches channels in 0ms, supports macOS, Windows, Linux, iOS, and Android natively, and works seamlessly alongside your existing Google Meet, Zoom, or Office tools.',
        },
        {
          question: 'Why do European companies look for alternatives to Microsoft Teams?',
          answer:
            'Microsoft is a US-headquartered provider subject to the US CLOUD Act, and Teams cannot be self-hosted on your own servers. OarChat can be 100% self-hosted for $0 forever under AGPLv3 on your own European infrastructure (with SAML/OIDC SSO & SCIM included)—or hosted on OarChat’s Germany/EU cloud with R2 EU storage.',
        },
        {
          question: 'How much does Microsoft Teams cost in 2026 compared to OarChat?',
          answer:
            'Microsoft Teams pricing starts at $4/user/month for Teams Essentials, $6/user/month for Microsoft 365 Business Basic, and $12.50/user/month for Business Standard (billed annually)—so a 100-person team spends $4,800 to $15,000/year. OarChat charges $0 forever for AGPLv3 self-hosting (and permanent $0 Cloud Free 5 GB), or a flat $288/yr ($24/mo) Cloud Team / $948/yr ($79/mo) Cloud Business workspace for unlimited employees and external guests.',
        },
        {
          question: 'Are Microsoft Teams chats monitored by admins—and how does OarChat protect employee privacy?',
          answer:
            'In Microsoft 365, Purview eDiscovery and compliance policies allow administrators to inspect private Teams chats. OarChat’s isolated Zero-Peek Admin Console is architecturally prohibited from reading private DM or unsent draft bodies—enforcing clean separation between IT security governance and private employee chats.',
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
};
