import { APP_BILLING_URL, APP_URL, appRegisterUrl, type Locale } from '../lib/site';

export interface FunnelStep {
  step: string;
  title: string;
  body: string;
  actionLabel: string;
  actionType: 'web' | 'link';
  href: string;
}

export interface PricingTier {
  id: 'self-hosted' | 'cloud-free' | 'cloud-team' | 'cloud-business';
  track: 'self_hosted' | 'cloud';
  trackLabel: string;
  name: string;
  badge: string;
  tagline: string;
  monthlyPrice: string;
  annualPrice: string;
  strikePrice?: string;
  period: string;
  annualSubnote: string;
  monthlySubnote: string;
  specHighlight: string;
  unlimitedLabel: string;
  cardTagline: string;
  cardAnnualSub: string;
  cardMonthlySub: string;
  cardFeatures: string[];
  features: string[];
  ctaLabel: string;
  ctaType: 'link' | 'web';
  ctaHref: string;
  featured?: boolean;
  primaryCta?: boolean;
}

export interface PricingAddon {
  id: string;
  badge: string;
  title: string;
  price: string;
  unit: string;
  description: string;
  bullets: string[];
  ctaLabel: string;
  ctaHref: string;
}

export interface MatrixCell {
  value: string;
  note: string;
  tone?: 'warn' | 'muted';
}

export interface FiveWayRow {
  category: 'speed' | 'cost' | 'ops';
  dimension: string;
  oarchat: { value: string; note: string };
  slack: MatrixCell;
  mattermost: MatrixCell;
  zulip: MatrixCell;
  rocketchat: MatrixCell;
}

export interface PricingData {
  pageTitle: string;
  pageDescription: string;
  kicker: string;
  heading: string;
  subtitle: string;
  funnelTitle: string;
  funnelSteps: FunnelStep[];
  foundingBadge: string;
  foundingCopy: string;
  foundingCta: string;
  billingAnnual: string;
  billingMonthly: string;
  unlimitedRibbon: string;
  tiers: PricingTier[];
  addonsTitle: string;
  addons: PricingAddon[];
  enterpriseExemptionTitle: string;
  enterpriseExemptionBody: string;
  enterpriseExemptionCta: string;
  taxFootnote: string;
  lockinText: string;
  lockinAction: string;
  matrixKicker: string;
  matrixTitle: string;
  matrixSubtitle: string;
  matrixRows: FiveWayRow[];
  honestChooseOarChatTitle: string;
  honestChooseOarChat: string[];
  honestChooseOthersTitle: string;
  honestChooseOthers: string[];
}

export const PRICING_DATA: Record<Locale, PricingData> = {
  en: {
    pageTitle: 'OarChat Pricing — $0 Self-Host, $0 Cloud Free & Flat Plans',
    pageDescription:
      'AGPLv3 Self-Hosted $0 forever, permanent $0 Cloud Free (5 GB EU R2), Cloud Team $24/mo ($288/yr) & Cloud Business $79/mo ($948/yr). Unlimited members.',
    kicker: 'Simple Flat Pricing · Never Pay Per Seat',
    heading: 'Unlimited members & history on every tier. Self-host for $0 or pick flat EU Cloud.',
    subtitle:
      'Four crystal-clear tiers with zero per-seat tax and zero expiry lockouts: AGPLv3 Self-Hosted ($0 forever), permanent Cloud Free ($0/mo with 5 GB EU R2 storage), or flat Germany/EU Cloud Team ($24/mo billed annually) & Cloud Business ($79/mo billed annually).',
    funnelTitle: 'Three Simple Ways to Start for $0 (No Credit Card, No Expiry Freeze)',
    funnelSteps: [
      {
        step: '01 · WEB CLIENT',
        title: 'Instant Pure Rust Web App',
        body: 'Launch OarChat straight in your browser at app.oarchat.com with zero downloads, synced live with our desktop and mobile apps.',
        actionLabel: 'Open app.oarchat.com →',
        actionType: 'web',
        href: APP_URL,
      },
      {
        step: '02 · CLOUD FREE ($0 FOREVER)',
        title: '5 GB EU Cloud Workspace, No Card',
        body: 'Unlimited members, permanent searchable history, 5 GB Cloudflare R2 EU storage (20 MB/file), desktop & browser alerts, and 1-click export anytime. Never freezes.',
        actionLabel: 'Create Cloud Free ($0) →',
        actionType: 'web',
        href: appRegisterUrl('free'),
      },
      {
        step: '03 · AGPLv3 SELF-HOSTED ($0)',
        title: '1-Command Install or Railway / Coolify',
        body: 'Run curl -fsSL https://oarchat.com/install.sh | sh (auto-HTTPS via Caddy or zero-port Cloudflare Tunnel) or deploy in 1 click on Railway & Coolify. Includes 1,500 free/mo ID-Only mobile push relay alerts.',
        actionLabel: '1-Command Deploy →',
        actionType: 'link',
        href: '/docs/#one-click',
      },
    ],
    foundingBadge: 'FOUNDING 100 LOCK',
    foundingCopy:
      'First 100 paying teams lock Cloud Team at $199/yr (or $19/mo) forever, including unlimited members, 100 GB R2 EU storage, native iOS/Android lock-screen push, and Magic Link guests.',
    foundingCta: 'Claim $199/yr Lock',
    billingAnnual: 'Annual · Save up to 20%',
    billingMonthly: 'Monthly',
    unlimitedRibbon: 'Unlimited members, channels & searchable history on every tier ($0/seat forever)',
    tiers: [
      {
        id: 'self-hosted',
        track: 'self_hosted',
        trackLabel: 'SELF-HOSTED · AGPLv3',
        name: 'Self-Hosted (AGPLv3)',
        badge: 'FREE FOREVER',
        tagline: 'Run the full 2-container Pure Rust core on your own server with zero per-seat limits.',
        monthlyPrice: '$0',
        annualPrice: '$0',
        period: 'forever',
        annualSubnote: 'AGPL-3.0-only · Unlimited seats & history · Own server',
        monthlySubnote: 'AGPL-3.0-only · Unlimited seats & history · Own server',
        specHighlight: '2 containers · 1,500 push/mo',
        unlimitedLabel: 'Unlimited members & channels',
        cardTagline: 'Run on your own server, AGPLv3.',
        cardAnnualSub: 'AGPLv3 · Unlimited seats',
        cardMonthlySub: 'AGPLv3 · Unlimited seats',
        cardFeatures: [
          'Unlimited seats & history',
          '2-container install (Rust + PG)',
          '6 native apps (~55 MB RAM)',
          'Free Web Push & UnifiedPush',
          '1,500 free/mo mobile push relay',
        ],
        features: [
          '1-line install.sh (Caddy Auto-HTTPS / Cloudflare Tunnel) + Railway & Coolify templates',
          'All 6 native clients (~55 MB desktop RAM) + zero-peek isolated Admin Console',
          'Unlimited members, channels, full-text search, webhooks & /meet cards',
          'Free browser VAPID Web Push & Android UnifiedPush (ntfy) forever',
          '1,500 free/mo official ID-Only mobile push relay (optional $9/mo pack for 500k/mo)',
        ],
        ctaLabel: 'Deploy in 1 Command',
        ctaType: 'link',
        ctaHref: '/docs/#one-click',
      },
      {
        id: 'cloud-free',
        track: 'cloud',
        trackLabel: 'OFFICIAL CLOUD · FREE',
        name: 'Cloud Free',
        badge: 'NO CARD · NO FREEZE',
        tagline: 'Permanent $0 Germany/EU workspace for small teams, communities & side projects.',
        monthlyPrice: '$0',
        annualPrice: '$0',
        period: '/mo',
        annualSubnote: 'Free forever · No credit card · Never expires to read-only',
        monthlySubnote: 'Free forever · No credit card · Never expires to read-only',
        specHighlight: '5 GB R2 EU · Desktop & Web',
        unlimitedLabel: 'Unlimited members & history',
        cardTagline: 'Permanent $0 EU workspace.',
        cardAnnualSub: 'No card · Never freezes',
        cardMonthlySub: 'No card · Never freezes',
        cardFeatures: [
          'Unlimited seats & history',
          '5 GB EU storage (20 MB/file)',
          'Desktop & web real-time alerts',
          '10 webhooks & 6-platform import',
          'Zero-Peek ZIP export anytime',
        ],
        features: [
          'Unlimited members, channels & permanent searchable history (no 90-day cutoff or 1-year free deletion)',
          '5 GB Cloudflare R2 EU storage · 20 MB max per file upload',
          'Real-time Desktop & Web notifications (WebSocket + browser Web Push)',
          'Up to 10 incoming webhooks + 6-platform lossless import (Slack, Mattermost, Zulip, Rocket.Chat, Discord)',
          '1-click Slack-compatible ZIP export anytime under Zero-Peek privacy rules, with zero lock-in',
        ],
        ctaLabel: 'Create Cloud Free',
        ctaType: 'web',
        ctaHref: appRegisterUrl('free'),
      },
      {
        id: 'cloud-team',
        track: 'cloud',
        trackLabel: 'OFFICIAL CLOUD · WORKSPACE',
        name: 'Cloud Team',
        badge: 'MOST POPULAR',
        tagline: 'Managed Germany/EU workspace with native iOS/Android lock-screen push, 100 GB storage & Magic Link guests.',
        monthlyPrice: '$29',
        annualPrice: '$24',
        strikePrice: '$29',
        period: '/mo',
        annualSubnote: 'Billed $288/yr · <strong>Founding 100 lock $199/yr (or $19/mo)</strong>',
        monthlySubnote: 'Billed $29/mo · Save 17% annually (<strong>Founding $199/yr</strong>)',
        specHighlight: '100 GB R2 EU · Mobile Push',
        unlimitedLabel: 'Unlimited members & single-channel guests',
        cardTagline: 'Native mobile push & guest links.',
        cardAnnualSub: '$288/yr · <strong>Founding $199/yr</strong>',
        cardMonthlySub: '$29/mo · <strong>Founding $19/mo</strong>',
        cardFeatures: [
          'Everything in Cloud Free',
          'Native iOS & Android push',
          '100 GB EU storage (250 MB/file)',
          'Unlimited single-channel guests',
          '50 webhooks & daily backups',
        ],
        features: [
          'Built-in native iOS & Android lock-screen push (official App Store / Play apps)',
          'Germany/EU hosting + 100 GB Cloudflare R2 EU storage (250 MB/file, zero egress)',
          'Unlimited single-channel external guests via passwordless Magic Link',
          '50 webhooks, official 1-click integrations (GitHub/Linear/Jira) & /meet cards',
          'Daily encrypted off-site backups & Zero-Peek ZIP export',
        ],
        ctaLabel: 'Upgrade to Cloud Team',
        ctaType: 'web',
        ctaHref: appRegisterUrl('team'),
        featured: true,
        primaryCta: true,
      },
      {
        id: 'cloud-business',
        track: 'cloud',
        trackLabel: 'OFFICIAL CLOUD · WORKSPACE',
        name: 'Cloud Business',
        badge: 'ZERO SSO TAX',
        tagline: 'Enterprise identity, SCIM provisioning, SIEM audit logs & unbranded guest portal at one flat workspace rate.',
        monthlyPrice: '$99',
        annualPrice: '$79',
        strikePrice: '$99',
        period: '/mo',
        annualSubnote: 'Billed $948/yr · Saves <strong>$17,052/yr</strong> vs 100-seat Slack Business+',
        monthlySubnote: 'Billed $99/mo · Save 20% annually ($948/yr)',
        specHighlight: '500 GB R2 EU · SSO + SCIM',
        unlimitedLabel: 'Unlimited members & multi-channel guests',
        cardTagline: 'Flat SSO, SCIM & compliance logs.',
        cardAnnualSub: '$948/yr · Zero SSO tax',
        cardMonthlySub: '$99/mo · Save 20% annually',
        cardFeatures: [
          'Everything in Cloud Team',
          '500 GB EU storage (500 MB/file)',
          'SAML / OIDC SSO & SCIM',
          'Multi-channel unbranded guests',
          'Kill-switch, SIEM & priority support',
        ],
        features: [
          'Everything in Cloud Team + 500 GB R2 EU storage (500 MB/file)',
          'SAML 2.0 / OIDC SSO & SCIM automated user provisioning ($0 per-seat tax)',
          'Unlimited multi-channel external guests + unbranded guest portal',
          '1-click offboarding kill-switch (revokes all sessions & tokens instantly)',
          'Compliance audit logs, SIEM export & priority email support',
        ],
        ctaLabel: 'Start Cloud Business',
        ctaType: 'web',
        ctaHref: appRegisterUrl('business'),
      },
    ],
    addonsTitle: 'Optional Elastic Add-Ons (Zero Egress Cloud Storage & Self-Hosted Mobile Push Relay)',
    addons: [
      {
        id: 'storage-100gb',
        badge: 'CLOUD STORAGE PACK',
        title: '+100 GB Cloudflare R2 EU',
        price: '+$5',
        unit: '/mo (or $50/yr)',
        description:
          'Expand your Cloud Team or Cloud Business attachment capacity in 100 GB increments on EU-resident Cloudflare R2 with zero egress charges.',
        bullets: [
          'Stackable +100 GB packs billed monthly ($5/mo) or annually ($50/yr)',
          'Stored strictly in EU Cloudflare R2 alongside your Germany/EU workspace',
          'Zero bandwidth or download egress fees for media previews & exports',
        ],
        ctaLabel: 'Add +100 GB Pack',
        ctaHref: APP_BILLING_URL,
      },
      {
        id: 'storage-500gb',
        badge: 'VOLUME STORAGE PACK',
        title: '+500 GB Cloudflare R2 EU',
        price: '+$20',
        unit: '/mo (save 20%)',
        description:
          'Built for design, hardware, and media-heavy teams archiving large builds and screen recordings without per-seat storage upsells.',
        bullets: [
          'Adds +500 GB EU R2 storage (5× 100 GB packs bundled at 20% off)',
          'Shared across unlimited workspace members & guests',
          'Included in full 1-click workspace export with zero egress surcharges',
        ],
        ctaLabel: 'Add +500 GB Pack',
        ctaHref: APP_BILLING_URL,
      },
      {
        id: 'push-relay',
        badge: 'SELF-HOSTED OPTIONAL',
        title: 'Official Mobile Push Relay Pack',
        price: '$9',
        unit: '/mo (or $90/yr)',
        description:
          'Optional high-volume ID-Only APNs/FCM push relay for self-hosted servers exceeding the 1,500 free/mo quota. Connect official App Store & Play apps with zero certificate maintenance.',
        bullets: [
          'Raises self-hosted official ID-Only mobile push relay from 1,500/mo to 500,000/mo',
          'Zero message content touches the relay (opaque wake-up IDs only)',
          '14-day grace period and smooth fallback to 1,500/mo free quota without locking data',
        ],
        ctaLabel: 'Add Push Relay ($9/mo)',
        ctaHref: APP_BILLING_URL,
      },
    ],
    enterpriseExemptionTitle: 'Need an AGPLv3 Commercial Exemption, OEM License, or Custom Enterprise SLA?',
    enterpriseExemptionBody:
      'Enterprises whose legal policies restrict AGPLv3 software, or organizations needing custom air-gapped compliance contracts, OEM embedding, or dedicated SLA, can contact our team directly.',
    enterpriseExemptionCta: 'Inquire (admin@oarchat.com)',
    taxFootnote:
      'All listed USD prices are net amounts excluding indirect taxes (VAT / GST). Waffo checkout automatically calculates applicable tax by billing jurisdiction; EU businesses with a valid VAT ID receive B2B reverse charge (0% VAT). New first-time paid purchases include a 30-day unconditional refund guarantee.',
    lockinText:
      'Zero Lock-In Guarantee: Official Cloud and AGPLv3 Self-Hosted run the exact same Pure Rust core and PostgreSQL 16 schema. Export a Slack-compatible ZIP archive anytime, including from Cloud Free (public & workspace channels plus DMs with unanimous participant consent).',
    lockinAction: 'View Docker Quickstart →',
    matrixKicker: 'Side-by-Side Comparison · Honest Trade-Offs',
    matrixTitle: 'OarChat vs Slack, Mattermost, Zulip & Rocket.Chat',
    matrixSubtitle:
      'Compare flat vs per-seat annual costs, SSO policy, self-hosting ops, privacy boundaries, and real desktop memory side by side.',
    matrixRows: [
      {
        category: 'cost',
        dimension: 'Pricing & Free History',
        oarchat: { value: '$0 Free · Flat Cloud', note: 'Unlimited seats & history on all tiers' },
        slack: { value: '$7.25–$15 /seat', note: '90d hide & 1yr deletion on Free', tone: 'warn' },
        mattermost: { value: '$10+ /seat', note: 'v11 Entry 10k msg / Team 250 user caps', tone: 'warn' },
        zulip: { value: '$6.67–$8 /seat', note: 'Per-user Cloud billing', tone: 'muted' },
        rocketchat: { value: '$7+ /seat', note: 'Starter 50 / Community 100 concurrent', tone: 'warn' },
      },
      {
        category: 'cost',
        dimension: '100-Person Annual Cost (SSO)',
        oarchat: { value: '$0 or $948/yr', note: '$0 AGPLv3 Self-Host · $948/yr Cloud Biz' },
        slack: { value: '$18,000 /yr', note: 'Business+ required for SSO', tone: 'warn' },
        mattermost: { value: '$12,000+ /yr', note: 'Enterprise tier forced for SAML', tone: 'warn' },
        zulip: { value: '$8,000–$9,600/yr', note: 'Cloud Standard / Plus seats', tone: 'muted' },
        rocketchat: { value: '$8,400+ /yr', note: 'Pro per-seat annual license', tone: 'muted' },
      },
      {
        category: 'cost',
        dimension: 'Company SSO (OIDC / SAML)',
        oarchat: { value: 'Zero SSO Tax', note: '$948/yr flat Cloud Business (unlimited seats)' },
        slack: { value: '$15/seat wall', note: 'Locked behind Business+ plan', tone: 'warn' },
        mattermost: { value: 'Per-seat Enterprise', note: 'Excluded from OSS Team Edition', tone: 'warn' },
        zulip: { value: 'Paid add-on', note: 'Paid Cloud / Enterprise module', tone: 'muted' },
        rocketchat: { value: 'Per-seat Pro+', note: 'Locked to Pro / Enterprise', tone: 'warn' },
      },
      {
        category: 'ops',
        dimension: 'Self-Hosting Complexity',
        oarchat: { value: '2 containers · $0', note: '1 Rust binary + PG 16 · AGPLv3' },
        slack: { value: 'Not supported', note: 'Closed SaaS cloud only', tone: 'warn' },
        mattermost: { value: 'Go + PG', note: 'Per-seat commercial licensing', tone: 'muted' },
        zulip: { value: '6 backend services', note: 'Python · PG · RabbitMQ · Redis', tone: 'muted' },
        rocketchat: { value: 'Node / Meteor', note: 'Requires MongoDB Replica Set', tone: 'muted' },
      },
      {
        category: 'ops',
        dimension: 'Self-Hosted Mobile Push',
        oarchat: { value: '1,500/mo free relay', note: 'Optional $9/mo pack (500k/mo) · ID-Only' },
        slack: { value: 'Cloud only', note: 'No self-hosted option', tone: 'muted' },
        mattermost: { value: 'Rate-limited', note: 'Free push proxy throttled', tone: 'muted' },
        zulip: { value: 'Quota capped', note: 'Paid gateway above free cap', tone: 'muted' },
        rocketchat: { value: '10k/mo cap', note: 'Community capped at 10,000 push/mo', tone: 'muted' },
      },
      {
        category: 'ops',
        dimension: 'Admin Privacy Boundary',
        oarchat: { value: 'Zero-Peek isolated', note: 'Ops console cannot read DMs' },
        slack: { value: 'Full export', note: 'Paid plans allow DM exports', tone: 'muted' },
        mattermost: { value: 'Shared console', note: 'Standard admin panel access', tone: 'muted' },
        zulip: { value: 'Standard admin', note: 'Shared org settings panel', tone: 'muted' },
        rocketchat: { value: 'Shared panel', note: 'Standard backend admin role', tone: 'muted' },
      },
      {
        category: 'speed',
        dimension: 'Desktop Speed & Memory',
        oarchat: { value: '~55 MB RAM', note: 'Native Pure Rust (longbridge/nsh)' },
        slack: { value: '~1,240 MB', note: 'Electron browser wrapper', tone: 'warn' },
        mattermost: { value: '~680 MB', note: 'Electron browser wrapper', tone: 'muted' },
        zulip: { value: '~590 MB', note: 'Electron browser wrapper', tone: 'muted' },
        rocketchat: { value: '~740 MB', note: 'Electron browser wrapper', tone: 'muted' },
      },
      {
        category: 'speed',
        dimension: 'Channel Switch & Offline',
        oarchat: { value: '0 ms instant', note: 'Local SQLite WAL · Works offline' },
        slack: { value: '~380 ms', note: 'Waits for network · Limited offline', tone: 'muted' },
        mattermost: { value: '~240 ms', note: 'Server-first · Reload spinners', tone: 'muted' },
        zulip: { value: '~190 ms', note: 'Server-first · Web cache only', tone: 'muted' },
        rocketchat: { value: '~290 ms', note: 'Server-first · Slow reconnect', tone: 'muted' },
      },
    ],
    honestChooseOarChatTitle: 'When OarChat is the obvious choice',
    honestChooseOarChat: [
      'Your team wants a calm, super-fast Slack replacement (~55 MB RAM) that feels natural for both non-technical staff and engineers.',
      'You have 15 to 500+ teammates and external partners and refuse to pay $10,000–$90,000/yr in per-seat chat and SSO fees.',
      'You want true zero-lock-in freedom: $0 AGPLv3 self-hosting, permanent $0 Cloud Free (5 GB EU R2), or flat Germany/EU Cloud ($288/yr Team · $948/yr Business).',
    ],
    honestChooseOthersTitle: 'Honest trade-offs: when another tool still fits better',
    honestChooseOthers: [
      'Your sales or customer-success teams rely daily on Slack Connect channels shared across hundreds of external companies.',
      'Your workflow depends on closed-source Slack Marketplace apps or legacy Mattermost Go plugins you cannot move to standard webhooks.',
      'You need built-in 1,000-person video webinars inside chat. OarChat focuses purely on fast text & file collaboration alongside /meet external video cards.',
    ],
  },
  zh: {
    pageTitle: 'OarChat 定价 — 自建 $0 · 云免费 5 GB · 一口价',
    pageDescription:
      'AGPLv3 开源自建永久 $0，Cloud Free 5 GB 永久免费，Team $24/月（$288/年），Business $79/月，全档位无限成员。',
    kicker: '极简四档一口价 · 永不按人数收费',
    heading: '全档位无限成员与永久历史。$0 免费自建，或直接开启永久免费云工作区。',
    subtitle:
      '告别到期冻结焦虑与按人数涨价：开源自托管（AGPLv3）永久 $0，官方 Cloud Free 永久 $0（含 5 GB 欧盟 R2 空间），成长型团队升级德国/欧盟托管云一口价 Team $24/月（年付 $288）或 Business $79/月（年付 $948）。',
    funnelTitle: '三种零门槛 $0 起步方式 — 免绑卡、不到期冻结',
    funnelSteps: [
      {
        step: '01 · 浏览器直达',
        title: '打开 Pure Rust Web 客户端',
        body: '无需安装软件，直达 app.oarchat.com 即可在浏览器中使用完整 Pure Rust 工作区，与六端原生客户端实时同步。',
        actionLabel: '打开 app.oarchat.com →',
        actionType: 'web',
        href: APP_URL,
      },
      {
        step: '02 · CLOUD FREE（永久免费）',
        title: '5 GB 欧盟云空间 · 永不冻结',
        body: '免绑卡即开永久免费云端工作区：无限成员、永久历史检索、5 GB R2 欧盟存储（单文件 20 MB）、桌面与 Web 实时通知、随时一键导出。',
        actionLabel: '免费创建云端工作区 →',
        actionType: 'web',
        href: appRegisterUrl('free'),
      },
      {
        step: '03 · 开源自托管（AGPLv3 · $0）',
        title: '一行命令自建 / Railway & Coolify',
        body: '执行 curl -fsSL https://oarchat.com/install.sh | sh（自带 Caddy 自动 HTTPS 或零端口 Cloudflare Tunnel），或一键部署 Railway / Coolify。含每月 1,500 条免费官方手机推送中继。',
        actionLabel: '查看一行命令与一键模板 →',
        actionType: 'link',
        href: '/zh/docs/#one-click',
      },
    ],
    foundingBadge: '前 100 家创始锁价',
    foundingCopy:
      '前 100 家付费团队可永久锁定 Cloud Team $199/年（或 $19/月）——不限成员与历史，含 100 GB 欧盟存储、iOS/Android 原生锁屏推送与 Magic Link 外部访客。',
    foundingCta: '锁定 $199/年 名额',
    billingAnnual: '年付 · 立省 20%',
    billingMonthly: '月付',
    unlimitedRibbon: '全档位无限成员、无限频道、永久历史全文检索 —— 永不按人数收费',
    tiers: [
      {
        id: 'self-hosted',
        track: 'self_hosted',
        trackLabel: '开源自托管 · AGPLv3',
        name: '开源自托管（AGPLv3）',
        badge: '永久免费',
        tagline: '2 容器极简私有化部署到公司自有服务器，不限人数与历史记录。',
        monthlyPrice: '$0',
        annualPrice: '$0',
        period: '永久免费',
        annualSubnote: 'AGPL-3.0-only · 不限人数与历史 · 自有服务器',
        monthlySubnote: 'AGPL-3.0-only · 不限人数与历史 · 自有服务器',
        specHighlight: '2 容器自建 · 1,500 条/月推送',
        unlimitedLabel: '无限成员与永久历史',
        cardTagline: '部署到自有服务器，完全开源。',
        cardAnnualSub: 'AGPLv3 · 无限成员',
        cardMonthlySub: 'AGPLv3 · 无限成员',
        cardFeatures: [
          '无限成员与永久历史',
          '2 容器一键部署（Rust + PG）',
          '六端纯原生客户端（~55 MB）',
          'Web Push 与 UnifiedPush',
          '1,500 条/月免费推送中继',
        ],
        features: [
          '一行命令 install.sh（Caddy 自动 HTTPS / Cloudflare Tunnel）+ Railway / Coolify 一键模板',
          '六端原生客户端（~55 MB 桌面内存）+ 架构级零窥探独立管理台',
          '完整核心聊天、本地秒级检索、Webhook、/meet 会议卡片与全量导出',
          '永久免费浏览器 VAPID Web Push 与 Android UnifiedPush（ntfy）',
          '每月含 1,500 条免费官方 ID-Only 手机推送中继（可选 $9/月扩容至 50 万条）',
        ],
        ctaLabel: '一行命令免费自建',
        ctaType: 'link',
        ctaHref: '/zh/docs/#one-click',
      },
      {
        id: 'cloud-free',
        track: 'cloud',
        trackLabel: '官方托管云 · 免费版',
        name: 'Cloud Free',
        badge: '免绑卡 · 不冻结',
        tagline: '免运维德国/欧盟永久免费云工作区，适合初创团队、开源社区与轻量协作。',
        monthlyPrice: '$0',
        annualPrice: '$0',
        period: '/月',
        annualSubnote: '永久免费 · 无需绑卡 · 永不到期变只读',
        monthlySubnote: '永久免费 · 无需绑卡 · 永不到期变只读',
        specHighlight: '5 GB 欧盟 R2 · 桌面/Web 通知',
        unlimitedLabel: '无限成员与永久历史',
        cardTagline: '免运维永久免费云工作区。',
        cardAnnualSub: '免绑卡 · 永不冻结',
        cardMonthlySub: '免绑卡 · 永不冻结',
        cardFeatures: [
          '无限成员与永久历史',
          '5 GB 欧盟存储（单文件 20 MB）',
          '桌面与浏览器实时通知',
          '10 个 Webhook 与 Slack 导入',
          '随时一键全量导出',
        ],
        features: [
          '无限成员、频道与永久历史全文检索（彻底告别 90 天过期）',
          '5 GB Cloudflare R2 欧盟区文件存储 · 单文件上限 20 MB',
          '桌面端与浏览器端实时消息通知（WebSocket + 浏览器 Web Push）',
          '支持 10 个 Webhook 自动化提醒与一键导入 Slack 历史压缩包',
          '随时一键导出完整 Slack 兼容 ZIP 归档迁回自建，零厂商锁定',
        ],
        ctaLabel: '免费创建云端工作区',
        ctaType: 'web',
        ctaHref: appRegisterUrl('free'),
      },
      {
        id: 'cloud-team',
        track: 'cloud',
        trackLabel: '官方托管云 · 按工作区',
        name: 'Cloud Team',
        badge: '主力推荐',
        tagline: '一口价德国/欧盟托管，解锁 iOS/Android 官方锁屏推送、100 GB 存储与外部访客。',
        monthlyPrice: '$29',
        annualPrice: '$24',
        strikePrice: '$29',
        period: '/月',
        annualSubnote: '年付 $288/年 · <strong>前 100 家创始锁价 $199/年（或 $19/月）</strong>',
        monthlySubnote: '按月付 $29/月 · 年付立省 17%（<strong>创始锁价 $199/年</strong>）',
        specHighlight: '100 GB 欧盟 R2 · 手机锁屏推送',
        unlimitedLabel: '无限成员与单频道外部访客',
        cardTagline: '解锁原生手机推送与外部访客。',
        cardAnnualSub: '年付 $288 · <strong>创始 $199/年</strong>',
        cardMonthlySub: '月付 $29 · <strong>创始 $19/月</strong>',
        cardFeatures: [
          '含 Cloud Free 全部能力',
          'iOS / Android 官方锁屏推送',
          '100 GB 欧盟存储 (250 MB)',
          '无限单频道 Magic Link 访客',
          '50 个 Webhook 与每日加密备份',
        ],
        features: [
          '开箱即用 iOS / Android 官方 App 原生锁屏推送（不限条数）',
          '德国/欧盟机房托管 + 100 GB R2 欧盟存储（单文件 250 MB，零出站流量费）',
          '无限单频道外部访客（免注册 Magic Link 链接直入协作）',
          '50 个 Webhook、官方一键集成（GitHub / Linear / Jira）与 /meet 卡片',
          '每日异地加密备份与随时一键全量导出迁回免费自建',
        ],
        ctaLabel: '升级 Cloud Team',
        ctaType: 'web',
        ctaHref: appRegisterUrl('team'),
        featured: true,
        primaryCta: true,
      },
      {
        id: 'cloud-business',
        track: 'cloud',
        trackLabel: '官方托管云 · 按工作区',
        name: 'Cloud Business',
        badge: '零 SSO 税',
        tagline: '中大型与合规企业一口价托管：含 SAML/OIDC SSO、SCIM 同步、离职一键熔断与审计日志。',
        monthlyPrice: '$99',
        annualPrice: '$79',
        strikePrice: '$99',
        period: '/月',
        annualSubnote: '年付 $948/年 · 较 100 人 Slack Business+ 年省 <strong>$17,052</strong>',
        monthlySubnote: '按月付 $99/月 · 年付立省 20%（$948/年）',
        specHighlight: '500 GB 欧盟 R2 · SSO + SCIM',
        unlimitedLabel: '无限成员与多频道外部访客',
        cardTagline: '中大型团队 SSO、审计与合规。',
        cardAnnualSub: '年付 $948 · 全员零 SSO 税',
        cardMonthlySub: '月付 $99 · 年付立省 20%',
        cardFeatures: [
          '含 Cloud Team 全部能力',
          '500 GB 欧盟存储 (500 MB)',
          'SAML / OIDC SSO 与 SCIM',
          '多频道访客与去品牌页',
          '离职熔断、SIEM 审计与支持',
        ],
        features: [
          '含 Cloud Team 全部能力 + 500 GB R2 欧盟区存储（单文件 500 MB）',
          '全员 SAML 2.0 / OIDC 单点登录与 SCIM 自动同步（不按人数加价）',
          '无限多频道外部访客 + 访客页去除 OarChat 品牌署名',
          '离职一键全令牌熔断（秒级吊销全端会话与访问凭证）',
          '安全合规审计日志、SIEM 导出与优先邮件技术支持',
        ],
        ctaLabel: '开通 Cloud Business',
        ctaType: 'web',
        ctaHref: appRegisterUrl('business'),
      },
    ],
    addonsTitle: '按需可选增值包（欧盟 R2 零流量存储扩容 · 自托管官方推送中继）',
    addons: [
      {
        id: 'storage-100gb',
        badge: '云存储扩容包',
        title: '+100 GB R2 欧盟存储',
        price: '+$5',
        unit: '/月（或 $50/年）',
        description:
          '按每 100 GB 弹性叠加 Cloud Team 或 Cloud Business 存储空间，存放于欧盟区 Cloudflare R2，零下载与出站流量费。',
        bullets: [
          '支持按需叠加多份（月付 $5/月 或年付 $50/年，每份 +100 GB）',
          '严格驻留欧盟区 Cloudflare R2，与德国/欧盟工作区同域协同',
          '图片预览、附件下载与全量数据导出均免出站流量费',
        ],
        ctaLabel: '增购 +100 GB 存储包',
        ctaHref: APP_BILLING_URL,
      },
      {
        id: 'storage-500gb',
        badge: '大容量存储包',
        title: '+500 GB R2 欧盟存储',
        price: '+$20',
        unit: '/月（立省 20%）',
        description:
          '专为设计、硬件研发与高附件沉淀团队打造的大容量包（等同 5 份 100 GB 直降 20%），全员共享不按人数加价。',
        bullets: [
          '一次性扩容 +500 GB 欧盟区 R2 存储，较单包立省 20%',
          '工作区内无限成员与外部访客统一共享额度',
          '支持随时一键全量导出且无任何出站流量附加费',
        ],
        ctaLabel: '增购 +500 GB 存储包',
        ctaHref: APP_BILLING_URL,
      },
      {
        id: 'push-relay',
        badge: '自托管按需可选',
        title: '官方手机推送中继包',
        price: '$9',
        unit: '/月（或 $90/年）',
        description:
          '自托管团队超出每月 1,500 条免费中继额度后按需选购——免打包、免苹果/谷歌证书运维，直接连接官方商店 iOS/Android App。',
        bullets: [
          '将自托管官方 ID-Only 手机推送中继额度从 1,500 条/月扩容至 50 万条/月',
          '纯 ID-Only 零正文转发架构，官方中继服务器绝不接触任何消息正文',
          '14 天宽限期，到期平滑回退至 1,500 条/月免费额度，绝不锁数据',
        ],
        ctaLabel: '选购推送中继（$9/月）',
        ctaHref: APP_BILLING_URL,
      },
    ],
    enterpriseExemptionTitle: '企业法务禁用 AGPLv3，或需要 OEM 嵌入式授权与专属 SLA？',
    enterpriseExemptionBody:
      '对内部合规政策禁止引入 AGPLv3 协议的中大型企业，或需定制纯内网合规合同、OEM 嵌入与原厂专属 SLA 支持的组织，欢迎直接联系商务团队。',
    enterpriseExemptionCta: '商务洽谈（admin@oarchat.com）',
    taxFootnote:
      '以上所有美元标价均为不含间接税（VAT / GST）的净价，Waffo 结账页将按账单所在地自动计税；持有有效 VAT ID 的欧盟企业支持 B2B 逆向征税（0% VAT）。付费方案新购首单均享 30 天无理由退款保障。',
    lockinText:
      '零锁定承诺：官方托管云与 AGPLv3 开源自托管运行完全一致的 Pure Rust 核心与 PostgreSQL 数据结构。无论免费版还是付费版，随时可一键导出完整 Slack 兼容 ZIP 归档迁回自有服务器。',
    lockinAction: '查看 5 分钟自建指南 →',
    matrixKicker: '全行业横向对比 · 一目了然',
    matrixTitle: '主流团队聊天软件全景对比：OarChat vs Slack 等四大方案',
    matrixSubtitle:
      '从电脑内存占用、切频道流畅度、一口价 vs 按人数年费、单点登录政策到部署难度，一表看清真实差距。',
    matrixRows: [
      {
        category: 'speed',
        dimension: '电脑流畅度与内存占用',
        oarchat: { value: '~55 MB', note: 'Pure Rust 原生 (longbridge/nsh)' },
        slack: { value: '~1,240 MB', note: 'Electron 网页套壳', tone: 'warn' },
        mattermost: { value: '~680 MB', note: 'Electron 网页套壳', tone: 'muted' },
        zulip: { value: '~590 MB', note: 'Electron 网页套壳', tone: 'muted' },
        rocketchat: { value: '~740 MB', note: 'Electron 网页套壳', tone: 'muted' },
      },
      {
        category: 'speed',
        dimension: '切频道速度与断网体验',
        oarchat: { value: '0 ms 秒开', note: 'SQLite 本地缓存 · 断网照常聊' },
        slack: { value: '~380 ms', note: '需联网加载 · 离线能力受限', tone: 'muted' },
        mattermost: { value: '~240 ms', note: '服务端优先 · 弱网易转圈', tone: 'muted' },
        zulip: { value: '~190 ms', note: '服务端优先 · 依赖网页缓存', tone: 'muted' },
        rocketchat: { value: '~290 ms', note: '服务端优先 · 断线重连慢', tone: 'muted' },
      },
      {
        category: 'cost',
        dimension: '收费模式与免费历史留存',
        oarchat: { value: '$0 免费 · 云一口价', note: '全档位无限成员与永久历史' },
        slack: { value: '$8.75–$15/人/月', note: '免费版仅保留 90 天历史', tone: 'warn' },
        mattermost: { value: '$10+/人/月起', note: 'Pro 与企业版按人数收费', tone: 'warn' },
        zulip: { value: '$6.67–$8/人/月', note: '托管云按活跃成员计费', tone: 'muted' },
        rocketchat: { value: '$7+/人/月', note: '社区版限制活跃人数上限', tone: 'warn' },
      },
      {
        category: 'cost',
        dimension: '100 人团队含 SSO 年费',
        oarchat: { value: '$0 或 $948/年', note: '$0 AGPLv3 自建 · $948/年 云 Business' },
        slack: { value: '$18,000 /年', note: '开 SSO 被迫升 Business+', tone: 'warn' },
        mattermost: { value: '$12,000+ /年', note: 'SAML 强制升级企业版', tone: 'warn' },
        zulip: { value: '$8,000–$9,600/年', note: '云端按席位年度计费', tone: 'muted' },
        rocketchat: { value: '$8,400+ /年', note: 'Pro 按席位年度授权', tone: 'muted' },
      },
      {
        category: 'cost',
        dimension: '企业单点登录（OIDC / SAML）',
        oarchat: { value: '不按人数收 SSO 税', note: 'Cloud Business $948/年一口价全员覆盖' },
        slack: { value: '锁在 $15 档', note: '被迫全员升级 Business+', tone: 'warn' },
        mattermost: { value: '锁在企业版', note: '按人数商业授权计费', tone: 'warn' },
        zulip: { value: '付费增值', note: '需付费云或企业增值模块', tone: 'muted' },
        rocketchat: { value: '锁在付费版', note: 'Pro / 企业版按席位收费', tone: 'warn' },
      },
      {
        category: 'ops',
        dimension: '自建部署复杂度',
        oarchat: { value: '2 个容器 · $0', note: '单 Rust 二进制 + PG 16 · AGPLv3' },
        slack: { value: '不支持自建', note: '仅限官方闭源云服务', tone: 'warn' },
        mattermost: { value: 'Go + PG', note: '按人数商业授权分层', tone: 'muted' },
        zulip: { value: '6 套后台组件', note: 'Python · PG · RabbitMQ', tone: 'muted' },
        rocketchat: { value: 'Node / Meteor', note: '依赖 MongoDB 副本集', tone: 'muted' },
      },
      {
        category: 'ops',
        dimension: '自建版手机锁屏推送',
        oarchat: { value: '1,500 条/月免费', note: '可选 $9/月扩容至 50 万条 · ID-Only' },
        slack: { value: '仅限云端', note: '无私有部署选项', tone: 'muted' },
        mattermost: { value: '免费中继限速', note: '高并发需按人数购许可', tone: 'muted' },
        zulip: { value: '免费额度上限', note: '超额需订阅推送服务', tone: 'muted' },
        rocketchat: { value: '社区版限条数', note: '按月限制免费推送额度', tone: 'muted' },
      },
      {
        category: 'ops',
        dimension: '隐私与管理边界',
        oarchat: { value: '架构级零窥探', note: '隔离管理台无法读取私聊正文' },
        slack: { value: '支持全量导出', note: '付费档可导出成员私聊', tone: 'muted' },
        mattermost: { value: '共享管理后台', note: '常规后台管理员体系', tone: 'muted' },
        zulip: { value: '常规管理后台', note: '标准组织管理员面板', tone: 'muted' },
        rocketchat: { value: '共享管理面板', note: '常规后端管理权限', tone: 'muted' },
      },
    ],
    honestChooseOarChatTitle: '什么时候 OarChat 是毋庸置疑的首选',
    honestChooseOarChat: [
      '全公司（产品、设计、运营、研发）都想要一款像 Slack 一样顺手、但完全不卡电脑（~55 MB）的安静聊天工具。',
      '团队规模在 15–500+ 人，拒绝每年为聊天软件和企业单点登录按人数支付数万元高额年费，也受够了 90 天历史记录过期。',
      '希望兼得零锁定自由：既可永久免费自建（AGPLv3 $0）或用 Cloud Free（5 GB 永不冻结），也可一键升级德国/欧盟一口价托管云（Team $288/年 · Business $948/年）。',
    ],
    honestChooseOthersTitle: '坦诚的边界：什么时候继续用其他工具更合适',
    honestChooseOthers: [
      '销售与客服团队每天强依赖 Slack Connect 与数百家外部企业建立跨公司共享群。',
      '公司已深度绑定大量闭源 Slack 应用市场插件，或存量 Mattermost 定制插件短期内无法迁移至标准 Webhook。',
      '需要直接在聊天窗口内召开千人音视频大会——OarChat 专注极致文字与文件协作，可搭配 /meet 外部会议卡片无缝衔接。',
    ],
  },
};
