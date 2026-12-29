import type { FaqItem } from '../lib/seo';
import { GITHUB_URL, type Locale } from '../lib/site';

export interface DeployOption {
  id: string;
  badge: string;
  title: string;
  priceTag: string;
  summary: string;
  bullets: string[];
  code?: string;
  ctaLabel: string;
  ctaHref: string;
  external?: boolean;
}

export interface DocsData {
  title: string;
  description: string;
  eyebrow: string;
  h1: string;
  verdict: string;
  deployTitle: string;
  deploySubtitle: string;
  deployOptions: DeployOption[];
  stepsTitle: string;
  steps: { name: string; text: string; code: string }[];
  archTitle: string;
  archPoints: { label: string; value: string }[];
  envTitle: string;
  envRows: { key: string; required: string; desc: string }[];
  faqs: FaqItem[];
}

export const DOCS_DATA: Record<Locale, DocsData> = {
  en: {
    title: 'OarChat Self-Hosting & 1-Command Deploy Docs',
    description:
      'Deploy private OarChat in 1 command (auto-HTTPS Caddy or Cloudflare Tunnel) or 1-click on Railway & Coolify. 2-container Rust + PostgreSQL 16, $0 AGPLv3.',
    eyebrow: 'Documentation · 1-Command Self-Hosting & Templates',
    h1: 'Self-host OarChat in 1 command, or 1 click on Railway & Coolify',
    verdict:
      'Run OarChat AGPLv3 ($0 forever) on any Linux server with one command (curl -fsSL https://oarchat.com/install.sh | sh) supporting automatic Let’s Encrypt HTTPS via Caddy or zero-open-port Cloudflare Tunnel, or deploy in one click on Railway (railway.toml) and Coolify (/deploy/coolify/docker-compose.yml). Standard PostgreSQL 16 + single-binary Rust/Axum with zero cloud vendor lock-in.',
    deployTitle: 'Choose your fastest path to self-hosted OarChat',
    deploySubtitle:
      'Every deployment runs the exact same 2-container Rust/Axum + PostgreSQL 16 stack with OARCHAT_SELF_HOSTED=true, with no Cloudflare Durable Objects lock-in and full portability anytime.',
    deployOptions: [
      {
        id: 'install-sh',
        badge: '1-LINE VPS INSTALLER',
        title: 'Auto-HTTPS (Caddy) or Cloudflare Tunnel',
        priceTag: '$0 OSS',
        summary:
          'Interactive POSIX installer that generates cryptographic secrets, configures Caddy TLS 1.3 or a zero-open-port cloudflared sidecar, and starts the stack.',
        bullets: [
          'Automatic Let’s Encrypt HTTPS (Caddy) or Cloudflare Tunnel mode',
          'Auto-generates POSTGRES_PASSWORD & 64-char JWT_SECRET (chmod 600)',
          'Preserves existing secrets cleanly on re-runs + --dry-run validation',
        ],
        code: 'curl -fsSL https://oarchat.com/install.sh | sh',
        ctaLabel: 'Inspect install.sh source',
        ctaHref: '/install.sh',
        external: true,
      },
      {
        id: 'railway',
        badge: '1-CLICK MANAGED PAAS',
        title: 'Deploy on Railway',
        priceTag: 'Official template',
        summary:
          'Zero-SSH cloud self-hosting: our official Railway Marketplace template pulls the prebuilt multi-arch GHCR image, pairs with Managed PostgreSQL over private networking, and wires /data/files + auto 64-hex JWT_SECRET.',
        bullets: [
          'Prebuilt multi-arch GHCR pull + native /readyz healthcheck out of the box',
          'Managed PostgreSQL + persistent /data/files volume + automatic HTTPS domain',
          'Optional Cloudflare R2 zero-egress storage via S3_* env vars',
        ],
        ctaLabel: 'Deploy on Railway',
        ctaHref: 'https://railway.com/deploy/oarchat',
        external: true,
      },
      {
        id: 'coolify',
        badge: 'SELF-HOSTED PAAS TEMPLATE',
        title: 'Deploy on Coolify',
        priceTag: 'Zero secrets',
        summary:
          'Point Coolify to our GitHub repo with Docker Compose location /deploy/coolify/docker-compose.yml. Coolify auto-generates HTTPS, the DB password, and a 64-char JWT secret.',
        bullets: [
          'Uses Coolify magic vars (SERVICE_URL_OARCHAT_8091, SERVICE_PASSWORD_64_JWT)',
          'Persistent volumes for PostgreSQL 16 & attachments pre-wired',
          'Ideal for Hetzner, DigitalOcean, or homelab Coolify clusters',
        ],
        ctaLabel: 'View Coolify template',
        ctaHref: `${GITHUB_URL}/tree/main/deploy/coolify`,
        external: true,
      },
    ],
    stepsTitle: 'Quickstart: 3 steps to your live workspace',
    steps: [
      {
        name: '1. Run the 1-line installer (Caddy Auto-HTTPS or Cloudflare Tunnel)',
        text: 'On any Linux VPS, home server, or NAS with Docker Compose v2, run the interactive installer or pass flags for headless automation. Choose Caddy for automatic Let’s Encrypt HTTPS on 80/443, or Cloudflare Tunnel for zero open inbound ports.',
        code: `# Interactive setup (prompts for Caddy HTTPS, Cloudflare Tunnel, or Local mode):
curl -fsSL https://oarchat.com/install.sh | sh

# Non-interactive Auto-HTTPS (Caddy):
curl -fsSL https://oarchat.com/install.sh | sh -s -- \\
  --mode caddy --domain chat.yourcompany.com --non-interactive

# Non-interactive Cloudflare Tunnel (zero open inbound ports):
curl -fsSL https://oarchat.com/install.sh | OARCHAT_TUNNEL_TOKEN="<CF_TOKEN>" sh -s -- \\
  --mode tunnel --domain chat.yourcompany.com --non-interactive`,
      },
      {
        name: '2. Or run manual 2-container Docker Compose',
        text: 'Prefer hand-editing .env? Clone the repo, copy backend/.env.docker.example to root .env, and start omachat + postgres:16. SQLx migrations apply automatically on startup and readiness is verified on /readyz.',
        code: `git clone https://github.com/OarChat/OarChat.git && cd OarChat
cp backend/.env.docker.example .env
# Generate secrets: openssl rand -hex 24 (POSTGRES_PASSWORD) & openssl rand -hex 32 (JWT_SECRET)
docker compose up -d
curl -fsS http://127.0.0.1:8091/readyz`,
      },
      {
        name: '3. Bootstrap an Ops Console owner & connect native apps',
        text: 'Create your first official operator account inside the omachat container (embedded Pure Rust Zero-Peek Ops Console binds to 127.0.0.1:9091 by default) and sign in from macOS, Windows, Linux, iOS, Android, or Web.',
        code: `printf '%s\\n' '<strong-password>' | docker compose exec -T omachat oarchat-server --create-admin \\
  --email ops@yourcompany.com \\
  --password-stdin \\
  --name "Official Owner" \\
  --role owner`,
      },
    ],
    archTitle: 'System Architecture at a Glance',
    archPoints: [
      { label: 'Client Runtime', value: '100% Pure Rust NSH (macOS 14+, Windows 10 1903+/11, Linux GTK 4.14+, iOS 15+, Android 8.0+, Web) · 92%+ shared code · ~55 MB desktop RAM' },
      { label: 'Local Storage', value: 'Embedded SQLite WAL + FTS5 + durable offline Outbox + monotonic seq WebSocket delta sync' },
      { label: 'Backend Server', value: 'Single-binary Rust / Axum (REST + WebSocket + /healthz + /readyz + Prometheus /metrics)' },
      { label: 'Primary Database', value: 'PostgreSQL 16 with built-in full-text search & audit logs (zero proprietary cloud DB lock-in)' },
      { label: '1-Command & 1-Click', value: 'install.sh (Caddy Auto-HTTPS or Cloudflare Tunnel), Railway (railway.toml), Coolify (/deploy/coolify/docker-compose.yml)' },
      { label: 'Multi-Node Fanout', value: 'Redis 7 Pub/Sub (optional for single-node deployments)' },
      { label: 'Object Storage', value: 'Local disk, Cloudflare R2, AWS S3, or MinIO with server-side WebP thumbnails' },
      { label: 'Recommended VPS Sizing', value: 'European production VPS (~$14–$32/mo, 2–4 vCPU, 4–8 GB RAM) easily serves 50–200+ users' },
      { label: '6-Platform Importer', value: 'Native lossless import from Slack, Mattermost, Zulip, Rocket.Chat, DiscordChatExporter & OarChat (UI & CLI)' },
      { label: 'License & Self-Hosting', value: 'AGPL-3.0-only ($0 forever · unlimited seats · 1,500 free/mo push relay · optional $9/mo pack)' },
    ],
    envTitle: 'Essential Environment Variables',
    envRows: [
      { key: 'POSTGRES_PASSWORD / DATABASE_URL', required: 'Required', desc: 'PostgreSQL 16 URL-safe password (Docker Compose) or full connection string.' },
      { key: 'JWT_SECRET', required: 'Required', desc: 'At least 32 random characters used to sign auth tokens.' },
      { key: 'OARCHAT_SELF_HOSTED', required: 'Recommended', desc: 'Defaults to true in docker-compose.yml & templates; enables full AGPLv3 capabilities and own-disk storage.' },
      { key: 'DB_MANAGED_CONFIG', required: 'Recommended', desc: 'Set true on first boot to manage Resend, S3/R2, and OAuth cleanly from the Zero-Peek Ops Console.' },
      { key: 'APP_BASE_URL', required: 'Required (prod)', desc: 'Public HTTPS workspace URL (e.g. https://chat.yourcompany.com).' },
      { key: 'RESEND_API_KEY / MAIL_WEBHOOK_URL', required: 'Optional w/ DB config', desc: 'Transactional email delivery for verification, password resets, and Magic Links.' },
      { key: 'S3_BUCKET / S3_ENDPOINT', required: 'Optional', desc: 'Enable Cloudflare R2, AWS S3, or MinIO attachment storage (defaults to local disk).' },
      { key: 'OARCHAT_ADMIN_BIND', required: 'Optional', desc: 'Isolated Zero-Peek Ops Console bind address (default 127.0.0.1:9091).' },
    ],
    faqs: [
      {
        question: 'Can I deploy OarChat with zero open ports using Cloudflare Tunnel?',
        answer:
          'Yes. Run curl -fsSL https://oarchat.com/install.sh | sh and choose Mode 2 (Cloudflare Tunnel), or run curl -fsSL https://oarchat.com/install.sh | OARCHAT_TUNNEL_TOKEN="<TOKEN>" sh -s -- --mode tunnel --domain chat.yourcompany.com --non-interactive (or supply --tunnel-token-file <path>). The installer wires a cloudflared sidecar to http://omachat:8091 so your server needs zero open inbound ports while keeping PostgreSQL 16 and your data 100% on your own machine.',
      },
      {
        question: 'Does self-hosted OarChat actually have a good mobile app and push notifications?',
        answer:
          'Yes. OarChat ships native iOS (UIKit) and Android (Views) apps rather than sluggish web wrappers or fragile iOS PWAs. Self-Hosted (AGPLv3 · $0) includes free VAPID Web Push, Android UnifiedPush (ntfy), and 1,500 free monthly official ID-Only zero-payload push relay alerts (UTC reset). Heavy mobile teams can optionally add the $9/mo ($90/yr) Official Push Relay Pack for 500,000 alerts/month while keeping all message text strictly on your server.',
      },
      {
        question: 'Can I deploy on Railway or Coolify without writing Docker config by hand?',
        answer:
          'Yes. The repository includes root railway.toml (auto-detected by Railway with /readyz healthcheck and dynamic $PORT) and deploy/coolify/docker-compose.yml (using Coolify magic env vars for automatic HTTPS, PostgreSQL password, and 64-char JWT secret).',
      },
    ],
  },
  zh: {
    title: 'OarChat 一行命令自建与 Railway/Coolify 文档',
    description:
      '一行命令自建 OarChat（Caddy HTTPS / Cloudflare Tunnel），或一键部署 Railway 与 Coolify：Rust + PG 16，永久 $0。',
    eyebrow: '技术文档 · 一行命令自建与一键模板',
    h1: '一行命令自建 OarChat，或一键部署到 Railway / Coolify',
    verdict:
      '在任意 Linux 服务器执行一行命令（curl -fsSL https://oarchat.com/install.sh | sh），即可自动生成强密钥并选择 Caddy 自动 HTTPS 或 Cloudflare Tunnel 零端口暴露；也可通过根目录 railway.toml 一键部署到 Railway，或在 Coolify 中直接引用 /deploy/coolify/docker-compose.yml 零手填密钥上线。标准 PostgreSQL 16 + 单二进制 Rust，无云厂商锁定。',
    deployTitle: '选择最适合你的极速自建方式',
    deploySubtitle:
      '三种方式均运行完全一致的 2 容器 Rust/Axum + PostgreSQL 16 架构（默认开启 OARCHAT_SELF_HOSTED=true），数据永远在标准 PostgreSQL 与 S3/R2 中，随时自由迁移。',
    deployOptions: [
      {
        id: 'install-sh',
        badge: '一行命令 VPS 安装',
        title: 'Caddy 自动 HTTPS / Cloudflare Tunnel',
        priceTag: '$0 开源',
        summary:
          '交互式 POSIX 安装脚本：自动生成密码与 JWT 密钥，内置 Caddy 自动 TLS 1.3 证书或零公网端口 Cloudflare Tunnel（cloudflared），60 秒就绪。',
        bullets: [
          '支持 Caddy 自动 HTTPS（80/443）或 Cloudflare Tunnel 零入站端口',
          '自动生成 POSTGRES_PASSWORD 与 64 位 JWT_SECRET（chmod 600）',
          '重跑自动保留已有密钥，并支持 --dry-run 预检与无交互自动化',
        ],
        code: 'curl -fsSL https://oarchat.com/install.sh | sh',
        ctaLabel: '查看 install.sh 源码',
        ctaHref: '/install.sh',
        external: true,
      },
      {
        id: 'railway',
        badge: '一键云端 PaaS',
        title: '一键部署到 Railway',
        priceTag: '官方模板',
        summary:
          '免 SSH 运维：Railway 官方模板市场秒拉多架构 GHCR 预构建镜像，自动配齐私有内网 Managed PostgreSQL、/data/files 持久卷、64 位随机 JWT_SECRET 与自动 HTTPS。',
        bullets: [
          '预构建多架构镜像秒启 + 原生 /readyz 健康检查',
          '自带托管 PostgreSQL、持久化卷与自动 HTTPS 域名',
          '可选配 Cloudflare R2 零流量费对象存储（S3_* 环境变量）',
        ],
        ctaLabel: 'Deploy on Railway',
        ctaHref: 'https://railway.com/deploy/oarchat',
        external: true,
      },
      {
        id: 'coolify',
        badge: '自托管 PaaS 模板',
        title: '一键部署到 Coolify',
        priceTag: '零手填密钥',
        summary:
          '在 Coolify 中新建 Public Repository 并指定 /deploy/coolify/docker-compose.yml，自动生成 HTTPS 域名、数据库密码与 64 位 JWT 密钥。',
        bullets: [
          '原生支持 Coolify 魔法变量（SERVICE_URL_OARCHAT_8091 / SERVICE_PASSWORD_64_JWT）',
          '预置 PostgreSQL 16 与附件持久化卷及健康检查',
          '极度契合 Hetzner、DigitalOcean 或家庭服务器 Coolify 面板',
        ],
        ctaLabel: '查看 Coolify 模板',
        ctaHref: `${GITHUB_URL}/tree/main/deploy/coolify`,
        external: true,
      },
    ],
    stepsTitle: '快速开始：三步拥有自有团队工作区',
    steps: [
      {
        name: '1. 运行一行安装脚本（自动 HTTPS 或 Cloudflare Tunnel）',
        text: '在装有 Docker Compose v2 的 Linux VPS、内网主机或 NAS 上执行交互式命令（或传参自动化）。选 Caddy 自动申请 Let’s Encrypt HTTPS，选 Cloudflare Tunnel 实现零开放入站端口。',
        code: `# 交互式安装（可选 Caddy 自动 HTTPS、Cloudflare Tunnel 或本地模式）：
curl -fsSL https://oarchat.com/install.sh | sh

# 无交互自动 HTTPS（Caddy）：
curl -fsSL https://oarchat.com/install.sh | sh -s -- \\
  --mode caddy --domain chat.yourcompany.com --non-interactive

# 无交互 Cloudflare Tunnel（零开放入站端口）：
curl -fsSL https://oarchat.com/install.sh | OARCHAT_TUNNEL_TOKEN="<CF_TOKEN>" sh -s -- \\
  --mode tunnel --domain chat.yourcompany.com --non-interactive`,
      },
      {
        name: '2. 或使用原生 2 容器 Docker Compose 手动启动',
        text: '偏好手写 .env？克隆仓库并将 backend/.env.docker.example 复制为根目录 .env，执行 docker compose up -d 即可拉起 omachat 与 postgres:16，迁移自动执行。',
        code: `git clone https://github.com/OarChat/OarChat.git && cd OarChat
cp backend/.env.docker.example .env
# 生成密钥：openssl rand -hex 24 (POSTGRES_PASSWORD) & openssl rand -hex 32 (JWT_SECRET)
docker compose up -d
curl -fsS http://127.0.0.1:8091/readyz`,
      },
      {
        name: '3. 初始化零窥探运维管理员并连接原生客户端',
        text: '在 omachat 容器内创建首个官方管理员账号（隔离运维台默认仅监听 127.0.0.1:9091），随后用 macOS / Windows / Linux / iOS / Android / Web 客户端登录即可。',
        code: `printf '%s\\n' '<strong-password>' | docker compose exec -T omachat oarchat-server --create-admin \\
  --email ops@yourcompany.com \\
  --password-stdin \\
  --name "Official Owner" \\
  --role owner`,
      },
    ],
    archTitle: '系统架构总览',
    archPoints: [
      { label: '客户端运行时', value: '100% Pure Rust NSH（macOS / Windows / Linux / iOS / Android / Web）· 桌面约 55 MB 内存' },
      { label: '本地优先存储', value: 'SQLite WAL + FTS5 + 持久离线发送队列 Outbox + 递增 seq WebSocket 增量同步' },
      { label: '服务端引擎', value: '单二进制 Rust / Axum（REST + WebSocket + /healthz + /readyz + Prometheus /metrics）' },
      { label: '主数据库', value: '标准 PostgreSQL 16，内置全文检索、草稿同步与审计日志（无专有云数据库锁定）' },
      { label: '一行命令与一键模板', value: 'install.sh（Caddy 自动 HTTPS / Cloudflare Tunnel）、Railway（railway.toml）、Coolify（/deploy/coolify/docker-compose.yml）' },
      { label: '多节点广播', value: 'Redis 7 Pub/Sub（单节点部署可省略）' },
      { label: '对象存储', value: '本地磁盘、Cloudflare R2、AWS S3 或 MinIO，支持服务端 WebP 缩略图' },
      { label: '推荐自建配置', value: '欧洲生产级 VPS（参考 $14–$32/月，2–4 vCPU / 4–8 GB 内存）即可稳跑 50–200+ 人团队' },
      { label: '开源协议与自建', value: 'AGPL-3.0-only（永久 $0 无限人数 · 含 1,500 条/月推送中继 · 可选 $9/月扩容包）' },
    ],
    envTitle: '核心环境变量说明',
    envRows: [
      { key: 'POSTGRES_PASSWORD / DATABASE_URL', required: '必填', desc: 'PostgreSQL 16 URL 安全密码（Docker Compose）或完整数据库连接串。' },
      { key: 'JWT_SECRET', required: '必填', desc: '不少于 32 位的随机强密钥，用于签发会话令牌。' },
      { key: 'OARCHAT_SELF_HOSTED', required: '推荐开启', desc: 'docker-compose.yml 与一键模板默认 true，完整开放 AGPLv3 全功能与自有磁盘存储。' },
      { key: 'DB_MANAGED_CONFIG', required: '推荐开启', desc: '设为 true 可在首次启动后直接通过零窥探运维后台动态配置邮件、R2/S3 与 OAuth。' },
      { key: 'APP_BASE_URL', required: '生产必填', desc: '对外访问的 HTTPS 域名（如 https://chat.yourcompany.com）。' },
      { key: 'RESEND_API_KEY / MAIL_WEBHOOK_URL', required: '可选（配后台）', desc: '发送邮箱验证、密码重置与外部访客 Magic Link 的邮件通道。' },
      { key: 'S3_BUCKET / S3_ENDPOINT', required: '可选', desc: '配置后自动启用 Cloudflare R2 / AWS S3 / MinIO 附件存储（默认本地磁盘）。' },
      { key: 'OARCHAT_ADMIN_BIND', required: '可选', desc: '隔离运维后台绑定地址（默认 127.0.0.1:9091）。' },
    ],
    faqs: [
      {
        question: '服务器没有公网 IP 或不想开端口，能用 Cloudflare Tunnel 一键部署吗？',
        answer:
          '完全可以。执行 curl -fsSL https://oarchat.com/install.sh | sh 并选择模式 2（Cloudflare Tunnel），或执行 curl -fsSL https://oarchat.com/install.sh | OARCHAT_TUNNEL_TOKEN="<TOKEN>" sh -s -- --mode tunnel --domain chat.yourcompany.com --non-interactive（亦可使用 --tunnel-token-file <path>）。脚本会自动拉起 cloudflared 侧车将流量转发至内网 http://omachat:8091，全程零入站端口暴露，同时 PostgreSQL 16 与聊天数据 100% 留在你自己的机器上。',
      },
      {
        question: '私有部署 OarChat，手机端体验好用吗？锁屏推送怎么解决？',
        answer:
          '好用。OarChat 在 iOS 和 Android 上均提供真原生客户端，不是套壳网页或难配的 iOS PWA。AGPLv3 开源自建免费支持浏览器 VAPID、Android UnifiedPush（ntfy），并赠送每月 1,500 条免费官方 ID-Only 零正文移动端推送中继（UTC 自然月重置）；重度移动团队可按需选购 $9/月（$90/年）官方推送中继包提至 50 万条/月，全员直接用官方商店应用即可秒收锁屏通知（消息正文绝不离开你的服务器）。',
      },
      {
        question: '不想手写 Docker 配置，可以直接部署到 Railway 或 Coolify 吗？',
        answer:
          '可以。仓库已内置根目录 railway.toml（Railway 自动识别构建与 /readyz 健康检查）和 deploy/coolify/docker-compose.yml（内置 Coolify 魔法变量，自动生成 HTTPS 域名、PostgreSQL 密码与 64 位 JWT 密钥）。',
      },
    ],
  },
};

