import type { FaqItem } from '../lib/seo';
import type { Locale } from '../lib/site';

export interface UseCaseData {
  slug: 'quiet-engineering-teams' | 'self-hosted-team-chat';
  title: string;
  description: string;
  eyebrow: string;
  h1: string;
  verdict: string;
  highlights: { title: string; body: string }[];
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
        'Protect deep engineering focus with 0ms instant offline switching, 1-level threads, Later queue, Files Center, and lightweight CI/GitHub webhooks.',
      eyebrow: 'Use Case · Engineering Collaboration',
      h1: 'A calm, zero-lag workspace built for deep engineering work',
      verdict:
        'OarChat eliminates chat fatigue by keeping main timelines quiet with 1-level thread drawers, mention-only defaults, Focus Mode timers, a built-in Later queue, Files Center, and 0ms local-first SQLite performance across macOS, Windows, Linux, iOS, Android, and Web.',
      highlights: [
        {
          title: '1-level threads, quote replies & Later queue',
          body: 'Keep channel feeds scannable instead of noisy walls of replies. Deep design discussions live inside docked thread sheets, and follow-ups park cleanly in your Later queue.',
        },
        {
          title: 'Files Center, rich link previews & full-text search',
          body: 'Paste screenshots via Cmd/Ctrl+V, browse shared artifacts in the workspace Files Center with server-side WebP thumbnails, and search every channel and thread in milliseconds.',
        },
        {
          title: 'Lightweight CI & release Incoming Webhooks',
          body: 'Route GitHub releases, build failures, or alerting notifications into dedicated channels using standard HTTP Incoming Webhooks—with workspace-level rate limits and instant revoke controls.',
        },
      ],
      codeTitle: 'Example: Posting a release notification via Incoming Webhook',
      codeSnippet: `curl -X POST https://chat.yourcompany.com/v1/hooks/<token> \\
  -H "Content-Type: application/json" \\
  -d '{
    "text": "v1.0.2 shipped: all Rust + NSH contract tests passed. macOS, Windows, Linux, iOS, Android & Web builds ready."
  }'`,
      faqs: [
        {
          question: 'How does OarChat prevent constant red-dot interruptions?',
          answer:
            'By default, OarChat only alerts you on direct @mentions and threads you follow. You can also start a Focus Mode timer, schedule Quiet Hours, or override notifications per channel.',
        },
        {
          question: 'Can engineers still read history and draft messages on flights or flaky Wi-Fi?',
          answer:
            'Yes. Recent channels, threads, and synced drafts live in a local SQLite WAL + FTS5 database, and outgoing messages queue cleanly in a durable offline outbox until the WebSocket reconnects.',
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
      title: 'Self-Hosted Team Chat (Rust + PostgreSQL) — OarChat',
      description:
        'Self-host private team chat in 5 minutes with one Rust binary, PostgreSQL 16, S3/R2 storage, Prometheus metrics, and Zero-Peek admin isolation.',
      eyebrow: 'Use Case · Self-Hosted & Sovereign',
      h1: 'Private team chat that runs on a single $14–$32 European VPS',
      verdict:
        'OarChat’s backend compiles into a single Rust/Axum binary requiring only PostgreSQL 16 (2 containers total, plus optional Redis 7 for multi-node fanout). Self-host under AGPLv3 for $0 forever (including 1,500 free/mo ID-Only mobile push relay alerts, with an optional $9/mo push relay pack for 500k/mo) on your own server or private network with 100% ownership of messages, files, and audit logs.',
      highlights: [
        {
          title: 'Zero microservice sprawl',
          body: 'No Elasticsearch, no Kafka, no JVM tuning. Auto-migrations, rate limiting, WebP server-side thumbnails, and full-text search are built right into the binary.',
        },
        {
          title: 'Bring your own S3 / R2 storage',
          body: 'Store attachments on local disk for air-gapped networks or point directly to Cloudflare R2, AWS S3, or MinIO with presigned URLs.',
        },
        {
          title: 'Isolated Official Web Admin Console',
          body: 'Manage workspaces, operator RBAC, rate limits, and system health via a dedicated admin bind interface—strictly isolated from private message bodies.',
        },
      ],
      codeTitle: '1-line installer (Caddy Auto-HTTPS or Cloudflare Tunnel) + Railway / Coolify',
      codeSnippet: `# Interactive 1-line installer (Caddy Auto-HTTPS, Cloudflare Tunnel, or Local 2-container stack):
curl -fsSL https://oarchat.com/install.sh | sh
# Also ships 1-click Railway (railway.toml) and Coolify (/deploy/coolify/docker-compose.yml)
# API: http://127.0.0.1:8091 (/readyz)  |  Zero-Peek Ops: 127.0.0.1:9091  |  Metrics: /metrics`,
      faqs: [
        {
          question: 'Can OarChat run completely air-gapped on an internal corporate network?',
          answer:
            'Yes. With local disk attachment storage and PostgreSQL on your private network, OarChat makes zero mandatory outbound calls to third-party cloud services.',
        },
        {
          question: 'How does OarChat scale when our team grows beyond one server?',
          answer:
            'Enable Redis 7 Pub/Sub fanout and run multiple stateless oarchat-server replicas behind Nginx, Caddy, or Cloudflare Tunnel while sharing PostgreSQL and S3/R2.',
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
