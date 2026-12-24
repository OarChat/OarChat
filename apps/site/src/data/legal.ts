import type { FaqItem } from '../lib/seo';
import { SUPPORT_EMAIL, type Locale } from '../lib/site';

export type LegalSlug = 'privacy' | 'terms' | 'dpa';

export interface LegalTable {
  caption: string;
  headers: string[];
  rows: string[][];
}

export interface LegalSection {
  id: string;
  heading: string;
  paragraphs: string[];
  bullets?: string[];
  table?: LegalTable;
}

export interface LegalDocData {
  slug: LegalSlug;
  title: string;
  description: string;
  eyebrow: string;
  h1: string;
  effectiveDate: string;
  verdict: string;
  summaryPoints: { label: string; value: string }[];
  sections: LegalSection[];
  faqs: FaqItem[];
}

export const LEGAL_EFFECTIVE_DATE = '2026-12-21';

export const LEGAL_DOCS: Record<LegalSlug, Record<Locale, LegalDocData>> = {
  privacy: {
    en: {
      slug: 'privacy',
      title: 'Privacy Policy — OarChat (GDPR, Mobile Apps & Cloud)',
      description:
        'How OarChat protects your privacy across Germany/EU Cloud, AGPLv3 self-hosting, and native apps. Zero ads, zero AI training, Zero-Peek Admin.',
      eyebrow: 'Legal & Privacy · App Store, Google Play & GDPR',
      h1: 'Privacy Policy',
      effectiveDate: LEGAL_EFFECTIVE_DATE,
      verdict:
        'OarChat never sells your data, never shows ads, never trains AI models on your messages, and architecturally prevents our support staff from reading private DMs or drafts (Zero-Peek Admin Console). When you self-host under AGPLv3, 100% of your workspace content stays on your own server.',
      summaryPoints: [
        { label: 'Message & File Ownership', value: '100% owned by your workspace; 1-click ZIP export anytime' },
        { label: 'AI Training & Ad Tracking', value: 'Never (zero ad trackers, zero third-party ad SDKs)' },
        { label: 'Official Cloud Hosting', value: 'Germany / EU hosting + Cloudflare R2 EU storage' },
        { label: 'Privacy Contact', value: SUPPORT_EMAIL },
      ],
      sections: [
        {
          id: 'scope',
          heading: '1. Scope & Deployment Modes',
          paragraphs: [
            'This Privacy Policy explains how OarChat ("OarChat", "we", "us") collects, uses, stores, and protects personal data across (a) our public website (oarchat.com) and Pure Rust Web Client (app.oarchat.com), (b) Official Managed Cloud workspaces (Cloud Free, Cloud Team, and Cloud Business), (c) our official native client applications for macOS, Windows, Linux, iOS, Android, and Web, and (d) our official ID-Only zero-payload Mobile Push Relay for self-hosted instances.',
            'If your organization self-hosts OarChat using our AGPLv3 open-source server without our Push Relay, your organization acts as the sole Data Controller and host: OarChat receives zero messages, zero account credentials, and zero workspace telemetry from your private server.',
          ],
        },
        {
          id: 'data-collected',
          heading: '2. Information We Collect & Why',
          paragraphs: [
            'We follow strict data minimization under GDPR Article 5. We collect only the minimum data necessary to operate your workspace, deliver messages reliably across devices, prevent abuse, and process billing via Waffo.',
          ],
          table: {
            caption: 'Data categories, purposes, and storage periods',
            headers: ['Category', 'Examples', 'Purpose & Legal Basis', 'Storage Duration'],
            rows: [
              [
                'Account & Profile',
                'Work email, display name, avatar, workspace role, OIDC/SAML/SCIM subject ID',
                'Account authentication & workspace access (Contract performance)',
                'Until account or workspace deletion',
              ],
              [
                'Workspace Content (Official Cloud)',
                'Channel messages, threads, direct messages, drafts, reactions, uploaded files',
                'Core messaging & full-text search solely for your workspace (Data Processor)',
                'Active workspace; Cloud Free workspaces with zero logins for 180 consecutive days receive advance email notice before archival, or deleted within 30 days of manual deletion',
              ],
              [
                'Mobile Push Tokens',
                'iOS APNs / Android FCM device tokens & notification preferences',
                'Delivering real-time lock-screen alerts (Contract / Consent)',
                'Deleted immediately on sign-out or token revocation',
              ],
              [
                'Billing, Tax & License Records',
                'Company name, billing email, VAT/GST ID, plan SKU, license jti (cards handled by Waffo)',
                'Subscription invoicing, automated VAT/GST calculation & EU B2B reverse charge (Legal obligation)',
                'Statutory tax archiving period (typically 7–10 years)',
              ],
              [
                'Security & Audit Logs',
                'Login timestamps, IP address, user-agent, admin audit events (never DM bodies)',
                'Abuse prevention, rate limiting & SIEM export (Legitimate interest)',
                'Up to 90 days (Cloud Team) or SIEM-exported (Cloud Business)',
              ],
            ],
          },
        },
        {
          id: 'mobile-push',
          heading: '3. Native Mobile Apps & ID-Only Zero-Payload Push Relay',
          paragraphs: [
            'Our official iOS (App Store) and Android (Google Play) apps store your local message cache strictly on your device inside an OS-sandboxed SQLite database so channel switching stays instant and offline-capable. Our apps include zero third-party advertising SDKs and zero cross-app tracking frameworks (no IDFA / GAID tracking).',
            'When a self-hosted server uses our official ID-Only Mobile Push Relay (1,500 free monthly alerts on AGPLv3 Self-Hosted; 500,000/month with the optional $9/mo Push Relay Pack), your private server sends only an opaque wake-up signal (device token + event ID / unread count) through our relay to Apple APNs or Google FCM. Message bodies, attachments, and sender plaintext stay strictly on your own server and are fetched directly by the client device over TLS 1.3.',
          ],
        },
        {
          id: 'zero-peek',
          heading: '4. Zero-Peek Privacy & Zero AI Model Training',
          paragraphs: [
            'We enforce privacy in architecture, not merely in policy:',
          ],
          bullets: [
            'Zero-Peek Ops Console & Export Consent: Our isolated operations backend manages workspace lifecycle, billing, Sponsored Cloud status, and health metrics only. It has no endpoint and no database capability to read private direct messages, private channels, or unsent drafts. Workspace ZIP exports cover public and workspace-owned channels, and include DMs only when every participant grants explicit unanimous export_dm_consent.',
            'Zero AI Training: We never use customer messages, files, code snippets, or workspace metadata to train, fine-tune, or evaluate third-party or in-house AI models.',
            'Zero Ads & Zero Data Brokering: OarChat is funded exclusively by transparent flat-rate Official Cloud subscriptions, optional Cloud storage packs, optional Self-Hosted push relay packs, and enterprise exemptions, never by advertising or selling user profiles.',
          ],
        },
        {
          id: 'hosting-transfers',
          heading: '5. Germany / EU Hosting, Security & International Transfers',
          paragraphs: [
            'Official Managed Cloud workspaces run in Germany / European Union data centers, with attachment object storage and daily encrypted off-site backups stored strictly in Cloudflare R2 EU-region buckets using AES-256 encryption.',
            'All data in transit is protected via TLS 1.3, and stored attachments and backups are encrypted at rest (AES-256). Where any cross-border transfer outside the EEA/UK/Switzerland occurs (for example, push wake-up transport to Apple/Google mobile devices or Waffo payment processing), we rely on European Commission Standard Contractual Clauses (SCCs) and applicable adequacy frameworks as detailed in our GDPR DPA (/dpa/).',
          ],
        },
        {
          id: 'your-rights',
          heading: '6. Your Privacy Rights & Account Deletion',
          paragraphs: [
            'Under the EU GDPR, UK GDPR, Swiss FADP, and CCPA/CPRA, you have the right to access, rectify, export, restrict, object to, or erase your personal data. Workspace Owners can trigger a 1-click Slack-compatible ZIP export (covering public & workspace channels plus DMs with unanimous participant consent under Zero-Peek privacy) or delete a workspace at any time, including on Cloud Free.',
            `Individual users can delete their account directly inside OarChat client Settings → Account → Delete Account, or by emailing ${SUPPORT_EMAIL}. We verify and complete deletion requests within 30 days (with encrypted backup rotation completing within 35 days).`,
          ],
        },
        {
          id: 'cookies-children-contact',
          heading: '7. Cookies, Children’s Privacy & Contact',
          paragraphs: [
            'Our public website (oarchat.com) uses zero advertising cookies and zero cross-site ad tracking, storing only your optional light/dark theme and privacy preference in browser localStorage. We use cookieless Cloudflare Web Analytics for aggregate performance telemetry and Google Analytics 4 (GA4) via Google Consent Mode v2 (with IP anonymization enabled and ad storage/personalization permanently denied) to measure visits and client downloads. In opt-in jurisdictions (including the EEA, UK, Switzerland, Quebec, China, South Korea, Brazil, India, South Africa, Thailand, Turkey, Vietnam, Indonesia, and Saudi Arabia), GA4 stays completely blocked until you grant explicit consent via our cookie banner. In opt-out jurisdictions (such as the United States, Japan, Singapore, Hong Kong, Taiwan, Australia, New Zealand, and Canada outside Quebec), GA4 runs by default unless your browser sends a Global Privacy Control (GPC) signal or you opt out. You can review, decline, or withdraw analytics anytime via "Cookie Settings" in the footer; see how Google processes data at https://policies.google.com/technologies/partner-sites. Authenticated OarChat web sessions use strictly necessary HttpOnly, Secure, SameSite session cookies.',
            'OarChat is a business and team communication service not directed to children under 16 years of age. We do not knowingly collect personal data from children under 16.',
            `For privacy inquiries, GDPR requests, or to contact our Data Protection contact, email ${SUPPORT_EMAIL}. We respond to all privacy inquiries within 3 business days.`,
          ],
        },
      ],
      faqs: [
        {
          question: 'Does OarChat train AI models on our team messages or files?',
          answer:
            'No. OarChat never uses customer messages, threads, drafts, or attachments to train or fine-tune any AI model.',
        },
        {
          question: 'How do I permanently delete my OarChat account or workspace?',
          answer: `You can delete your account directly in the OarChat app under Settings → Account → Delete Account, or email ${SUPPORT_EMAIL}. Workspace Owners can also export a Slack-compatible ZIP archive (public & workspace channels plus DMs with unanimous participant consent) in 1 click and permanently erase the workspace; active data is deleted immediately and encrypted backups expire within 35 days.`,
        },
        {
          question: 'What data does an AGPLv3 self-hosted instance send to OarChat?',
          answer:
            'By default, zero workspace content leaves your server. Only if you opt into our official ID-Only Push Relay does your server send opaque wake-up IDs (never message plaintext) to trigger iOS/Android notifications.',
        },
      ],
    },
    zh: {
      slug: 'privacy',
      title: '隐私政策 — OarChat（GDPR 与托管云）',
      description:
        'OarChat 隐私政策：说明德国/欧盟托管云、AGPLv3 开源自建与六端原生客户端的数据最小化、零广告、零 AI 训练与账号删除。',
      eyebrow: '法律与隐私 · App Store、Google Play 与 EU GDPR',
      h1: '隐私政策（Privacy Policy）',
      effectiveDate: LEGAL_EFFECTIVE_DATE,
      verdict:
        'OarChat 绝不出售用户数据、绝不投放广告、绝不使用您的团队消息或文件训练任何 AI 模型，并通过架构级「零窥探运维后台」禁止内部运维人员读取私聊或草稿。使用 AGPLv3 开源私有部署时，100% 工作区内容留在您自己的服务器上。',
      summaryPoints: [
        { label: '消息与文件所有权', value: '100% 归属您的工作区，随时一键导出 ZIP' },
        { label: 'AI 训练与广告追踪', value: '绝对禁止（零广告 SDK、零跨应用追踪）' },
        { label: '官方托管云基础设施', value: '德国 / 欧盟机房 + Cloudflare R2 欧盟区存储' },
        { label: '隐私与数据保护联系', value: SUPPORT_EMAIL },
      ],
      sections: [
        {
          id: 'scope',
          heading: '1. 适用范围与部署模式',
          paragraphs: [
            '本隐私政策说明 OarChat（以下简称「我们」）在以下场景中如何收集、使用、存储与保护个人数据：(a) 官方网站（oarchat.com）与官方 Pure Rust Web 客户端（app.oarchat.com）；(b) 官方托管云工作区（Cloud Free 永久免费版、Cloud Team 与 Cloud Business）；(c) macOS、Windows、Linux、iOS、Android 与 Web 官方原生客户端；(d) 面向自托管实例的官方 ID-Only 零正文移动端推送中继。',
            '如果您的组织使用 AGPLv3 开源服务端在自有服务器上部署且未启用官方推送中继，您的组织是唯一的数据控制者与托管方：OarChat 不会从您的私有服务器接收任何消息、账号凭证或遥测数据。',
          ],
        },
        {
          id: 'data-collected',
          heading: '2. 我们收集哪些数据及用途',
          paragraphs: [
            '我们严格遵循 GDPR 第 5 条的数据最小化原则，仅收集保障工作区登录、多端消息同步、防滥用与通过 Waffo 完成账单税务结算所必需的最少信息。',
          ],
          table: {
            caption: '个人数据类别、处理目的与存储周期',
            headers: ['数据类别', '具体示例', '用途与合法性基础', '存储周期'],
            rows: [
              [
                '账号与个人资料',
                '工作邮箱、显示名称、头像、工作区角色、OIDC/SAML/SCIM 身份标识',
                '账号认证与工作区权限管理（履行服务合同）',
                '直至账号或工作区被删除',
              ],
              [
                '工作区内容（官方托管云）',
                '频道消息、话题串回复、私信、草稿、Emoji 回应与上传附件',
                '为您提供团队沟通与全文检索服务（受托处理者）',
                '工作区活跃期长期保留；Cloud Free 连续 180 天零登录将提前 14 天邮件通知后归档，或主动注销后 30 天内清除',
              ],
              [
                '移动端推送令牌',
                'iOS APNs / Android FCM 设备令牌与免打扰通知设置',
                '发送实时锁屏消息提醒（合同履行 / 用户授权）',
                '退出登录或撤销授权后立即删除',
              ],
              [
                '账单、税务与授权记录',
                '公司名称、财务邮箱、VAT/GST 税号、订阅 SKU、离线证书 jti（银行卡由 Waffo 处理）',
                '订阅开票、自动 VAT/GST 计税与欧盟 B2B 逆向征税（法定义务）',
                '依法定财税归档周期留存（通常 7–10 年）',
              ],
              [
                '安全与审计日志',
                '登录时间、IP 地址、客户端版本与管理操作审计（绝不含私聊正文）',
                '防暴力破解、限流与 SIEM 审计导出（正当利益）',
                'Cloud Team 最长 90 天；Cloud Business 支持 SIEM 导出',
              ],
            ],
          },
        },
        {
          id: 'mobile-push',
          heading: '3. 原生移动端 App 与 ID-Only 零正文推送中继',
          paragraphs: [
            '我们的官方 iOS（App Store）与 Android（Google Play）客户端仅在设备沙盒内的本地 SQLite 数据库中缓存您的消息，以实现 0ms 切频道与断网查阅。客户端内零第三方广告 SDK，零跨应用追踪（不采集 IDFA / GAID）。',
            '当自托管服务器使用官方 ID-Only 移动推送中继（AGPLv3 开源自建每月含 1,500 条免费额度，可选 $9/月扩容包享 50 万条/月）时，您的私有服务器仅发送不含正文的唤醒信号（设备令牌 + 事件 ID / 未读角标）经中继转交 Apple APNs 或 Google FCM。消息正文、附件与发送人明文始终留在您自己的服务器上，由手机客户端通过 TLS 1.3 直连拉取。',
          ],
        },
        {
          id: 'zero-peek',
          heading: '4. 零窥探隐私架构与绝不用于 AI 训练',
          paragraphs: ['我们通过代码架构强制落地隐私边界，而不仅仅停留在口头承诺：'],
          bullets: [
            '零窥探运维后台（Zero-Peek Ops Console）：我们的运维管理后台与业务客户端在编译期严格隔离，仅处理工作区生命周期、公益赞助审核、账单与健康度，在 API 与数据库权限层严禁读取任何私信、私有频道或未发草稿正文。',
            '绝不训练 AI：我们绝不会将客户的聊天记录、附件、代码片段或工作区元数据用于训练、微调或评测任何内部或第三方 AI 模型。',
            '零广告与零数据交易：OarChat 的商业模式完全依赖透明的一口价托管云订阅、存储增购与可选推送中继包，绝不依靠广告或出售用户画像盈利。',
          ],
        },
        {
          id: 'hosting-transfers',
          heading: '5. 德国 / 欧盟托管、加密安全与跨境传输',
          paragraphs: [
            '官方托管云工作区运行于德国 / 欧盟机房，附件对象存储与每日异地加密备份严格存放于 Cloudflare R2 欧盟区存储桶，采用 AES-256 静态加密。',
            '所有网络传输强制使用 TLS 1.3 加密，持久化附件与备份采用 AES-256 静态加密。若涉及 EEA/英国/瑞士境外的必要传输（例如向 Apple/Google 设备下发推送唤醒或通过 Waffo 完成支付结算），我们严格依据欧盟委员会标准合同条款（SCCs）与 GDPR 数据处理协议（/zh/dpa/）执行。',
          ],
        },
        {
          id: 'your-rights',
          heading: '6. 您的数据权利与永久删除账号',
          paragraphs: [
            '依据 EU GDPR、UK GDPR、瑞士 FADP 与加州 CCPA/CPRA，您享有访问、更正、导出、限制处理、反对处理与删除个人数据的完整权利。工作区所有者任何时候（包含 Cloud Free 免费版）均可一键导出完整 Slack 兼容 ZIP 归档或主动注销工作区。',
            `个人用户可直接在 OarChat 客户端「设置 → 账号 → 删除账号」中自助注销，或发送邮件至 ${SUPPORT_EMAIL} 提交请求。我们在核验身份后 30 天内完成彻底删除（加密冷备份最晚在 35 天轮换周期内自动失效）。`,
          ],
        },
        {
          id: 'cookies-children-contact',
          heading: '7. Cookie、未成年人保护与联系方式',
          paragraphs: [
            '官网（oarchat.com）零广告 Cookie、零跨站广告追踪，仅在浏览器 localStorage 中保存您主动选择的深浅色主题与隐私偏好。我们启用无 Cookie 的 Cloudflare Web Analytics 聚合性能统计，并通过 Google Consent Mode v2 使用 Google Analytics 4（GA4，开启 IP 匿名化且永久关闭广告存储与个性化信号）统计访问量与客户端下载转化。在要求事前同意的法域（包括欧洲经济区 EEA、英国、瑞士、加拿大魁北克、中国大陆、韩国、巴西、印度、南非、泰国、土耳其、越南、印度尼西亚与沙特阿拉伯等），GA4 在您明确点击同意前保持完全拦截；在允许默认收集与退出的法域（如美国、日本、新加坡、中国香港、中国台湾、澳大利亚、新西兰与加拿大非魁北克地区等），除非浏览器发送 Global Privacy Control（GPC）信号或您主动关闭，否则 GA4 默认运行。您随时可通过页脚「Cookie 偏好设置」关闭或撤回分析授权（Google 数据处理说明见 https://policies.google.com/technologies/partner-sites）。已登录的 OarChat Web 应用仅使用严格必需的 HttpOnly、Secure、SameSite 会话 Cookie。',
            'OarChat 面向企业与团队办公协作，不面向 16 周岁以下未成年人提供服务，也不会故意收集 16 岁以下未成年人的个人数据。',
            `如有隐私咨询、GDPR 权利请求或联系数据保护事务，请致信 ${SUPPORT_EMAIL}，我们将在 3 个工作日内回复。`,
          ],
        },
      ],
      faqs: [
        {
          question: 'OarChat 会用我们的团队聊天记录或文件去训练 AI 模型吗？',
          answer: '绝对不会。OarChat 绝不使用任何客户消息、话题串、草稿或附件去训练或微调任何 AI 模型。',
        },
        {
          question: '如何彻底删除我的 OarChat 账号或整个工作区？',
          answer: `您可直接在客户端「设置 → 账号 → 删除账号」自助删除，或联系 ${SUPPORT_EMAIL}。工作区管理员亦可随时一键导出完整 Slack 兼容 ZIP 并注销工作区，线上数据即时清除，加密冷备最晚 35 天内自动轮换销毁。`,
        },
        {
          question: 'AGPLv3 开源私有部署版本会向 OarChat 官方回传任何数据吗？',
          answer: '默认不会回传任何工作区正文。仅当您主动启用官方 ID-Only 推送中继时，服务器才会发送不含正文内容的设备唤醒 ID，聊天正文始终留在您的服务器上。',
        },
      ],
    },
  },

  terms: {
    en: {
      slug: 'terms',
      title: 'Terms of Service — OarChat (AGPLv3, Cloud Free & Refunds)',
      description:
        'OarChat Terms of Service: $0 AGPLv3 self-hosting, permanent $0 Cloud Free (5 GB), flat Cloud Team/Business, 7-day grace, 30-day refund & net VAT/GST.',
      eyebrow: 'Legal · AGPLv3, Cloud Free, Flat Billing & 30-Day Refund',
      h1: 'Terms of Service',
      effectiveDate: LEGAL_EFFECTIVE_DATE,
      verdict:
        'OarChat Self-Hosted is licensed under GNU AGPL-3.0-only ($0 forever with 1,500 free/mo ID-Only mobile push relay alerts and an optional $9/mo push relay pack). Official Managed Cloud provides permanent $0 Cloud Free (5 GB Cloudflare R2 EU, Desktop & Web alerts, never freezes) alongside flat-rate Cloud Team ($288/yr) and Cloud Business ($948/yr), a 7-day writable renewal grace period, net USD pricing excluding VAT/GST (auto-calculated at Waffo checkout with EU B2B reverse charge), and a 30-day unconditional refund on first-time paid purchases.',
      summaryPoints: [
        { label: 'Self-Hosted License', value: 'AGPL-3.0-only ($0 forever · optional $9/mo Push Relay Pack)' },
        { label: 'Cloud Free Forever', value: '$0/mo · 5 GB R2 EU · Desktop & Web alerts · No freeze' },
        { label: 'First-Purchase Refund', value: '30-day unconditional refund on new first-time paid orders' },
        { label: 'Tax & Checkout', value: 'Net USD excl. VAT/GST · Waffo auto-tax & EU B2B reverse charge' },
      ],
      sections: [
        {
          id: 'agreement',
          heading: '1. Acceptance & Open-Source License (AGPLv3)',
          paragraphs: [
            'By accessing oarchat.com, downloading official OarChat clients, deploying self-hosted OarChat, or creating an Official Managed Cloud workspace, you agree to these Terms of Service ("Terms"). If you register on behalf of a company or organization, you represent that you have authority to bind that entity.',
            'OarChat is open source under GNU AGPL-3.0-only with optional commercial hosting and enterprise exemptions:',
          ],
          bullets: [
            'Self-Hosted (AGPL-3.0-only · $0 Forever): OarChat is open source under GNU AGPL-3.0-only (LICENSE). Any team of any size may self-host on their own server at $0 forever with unlimited members and history, subject to AGPLv3 source-sharing obligations for modified network deployments.',
            'Optional Self-Hosted Mobile Push Relay Pack ($9/mo or $90/yr): Self-hosted servers receive 1,500 free monthly official ID-Only mobile push relay alerts (UTC reset). Teams needing high-volume push without managing Apple/Google certificates may optionally subscribe to the $9/mo Push Relay Pack (500,000 alerts/mo; 14-day grace period, smooth fallback to 1,500/mo free quota without locking or deleting self-hosted data).',
            'Commercial Exemption / OEM / Custom Enterprise SLA: Organizations whose internal legal policies restrict AGPLv3, or vendors embedding OarChat in commercial appliances, may request a tailored Commercial Exemption / OEM agreement via ' +
              SUPPORT_EMAIL +
              '.',
          ],
        },
        {
          id: 'pricing-taxes',
          heading: '2. 4-Tier Flat Pricing, Net USD & Indirect Taxes (VAT / GST)',
          paragraphs: [
            'OarChat charges flat rates per Official Cloud workspace, never per user seat. Adding employees, contractors, or external guests does not increase your subscription price.',
          ],
          bullets: [
            'Self-Hosted (AGPLv3): $0 forever (2 containers: Rust + PostgreSQL 16, free VAPID/UnifiedPush, 1,500 free/mo ID-Only push relay; optional $9/mo or $90/yr 500k/mo Push Relay Pack).',
            'Cloud Free ($0/mo Forever): Germany/EU hosting, 5 GB Cloudflare R2 EU storage (20 MB/file), unlimited members & searchable history, real-time Desktop & Web notifications, 10 webhooks, and 1-click export anytime.',
            'Cloud Team & Cloud Business (Germany/EU + Cloudflare R2 EU): Cloud Team at $288/yr ($24/mo) or $29/mo monthly (Founding 100 lock: $199/yr or $19/mo) adds native iOS/Android lock-screen push, 100 GB R2 EU storage (250 MB/file), Magic Link guests, official integrations & daily backups; Cloud Business at $948/yr ($79/mo) or $99/mo monthly adds 500 GB storage (500 MB/file), SAML/OIDC SSO, SCIM, multi-channel unbranded guests, offboarding kill-switch & SIEM export. Optional storage packs: +$5/mo ($50/yr) per +100 GB, +$20/mo per +500 GB ($0 egress).',
            'Net USD Prices & Automated Indirect Tax: All published USD prices are net amounts excluding Value-Added Tax (VAT), Goods and Services Tax (GST), or local sales tax. Our payment processor (Waffo) automatically calculates and collects applicable indirect tax at checkout based on your billing jurisdiction. Eligible European Union businesses providing a valid VAT ID qualify for EU B2B reverse charge (0% VAT).',
          ],
        },
        {
          id: 'cloud-free-lifecycle',
          heading: '3. Permanent Cloud Free Policy & 180-Day Inactivity Notice',
          paragraphs: [
            'Cloud Free is permanently $0/mo with no credit card required and no expiry freeze. To keep EU hosting sustainable and prevent abandoned file-host abuse:',
          ],
          bullets: [
            'Cloud Free Quotas: Unlimited members and searchable history, 5 GB Cloudflare R2 EU storage (20 MB max per file), 10 webhooks, and real-time Desktop & Web notifications. Built-in native iOS & Android lock-screen push is reserved for Cloud Team and Cloud Business.',
            '180-Day Inactivity Archival Notice: Free workspaces with zero member logins for 180 consecutive days receive at least 14 days advance email notice before archival or storage cleanup. Signing in once resets the inactivity timer.',
            'Anti-Abuse Limits: Cloud Free may not be used as a public file-sharing CDN, automated spam relay, or multi-account storage farm; we enforce email verification and reasonable per-user free workspace limits.',
          ],
        },
        {
          id: 'grace-refunds',
          heading: '4. 7-Day Renewal Grace Period, 30-Day First-Order Refund & Chargebacks',
          paragraphs: [
            'We protect active paid teams from accidental card declines while maintaining fair refund rules:',
          ],
          bullets: [
            '7-Day Writable Renewal Grace Period: If an automatic renewal payment fails (past due), your paid Official Cloud workspace enters a 7-day writable Grace Period and notifies Workspace Owners/Admins by email to update their payment method via Waffo. If unpaid after Day 7, the workspace steps back cleanly to Cloud Free limits (preserving read access and 1-click Slack-compatible ZIP export) until payment is updated.',
            '30-Day Unconditional First-Purchase Refund: Every new first-time paid order (Cloud Team, Cloud Business, or optional Self-Hosted Push Relay Pack) is eligible for a 100% unconditional refund within 30 calendar days of initial payment by emailing ' +
              SUPPORT_EMAIL +
              '.',
            'Effect of Cancellation, Refund, or Chargeback: Voluntary cancellations and 30-day refunds revert paid Cloud entitlements cleanly to permanent Cloud Free while keeping 1-click ZIP export unlocked. Read-only account freezes apply strictly to payment chargebacks/disputes (with 1-click export still preserved so you never lose your data). For an optional Self-Hosted Push Relay Pack, cancellation or refund reverts the relay cleanly to the 1,500/mo free AGPLv3 quota.',
          ],
        },
        {
          id: 'data-ownership',
          heading: '5. Customer Data Ownership & Zero Lock-In Portability',
          paragraphs: [
            'As between you and OarChat, you retain 100% ownership and all intellectual property rights in all messages, threads, files, code, and other content submitted to your workspace ("Customer Data"). You grant OarChat only a limited, non-exclusive license to host, transmit, back up, and index Customer Data solely as required to provide the service to your workspace.',
            'We never trap your history behind 90-day cutoffs or block 1-click Slack-compatible ZIP export to a self-hosted AGPLv3 server.',
          ],
        },
        {
          id: 'acceptable-use',
          heading: '6. Acceptable Use & Fair Relay Policy',
          paragraphs: [
            'You agree not to use Official Managed Cloud, app.oarchat.com, or our ID-Only Push Relay to:',
          ],
          bullets: [
            'Distribute malware, phishing campaigns, unsolicited spam, or illegal content under applicable EU or local law;',
            'Attempt unauthorized access, probe security boundaries of other tenants, abuse Cloud Free as a public file host, or launch denial-of-service attacks;',
            'Abuse push relay fair-use quotas (1,500/mo free on Self-Hosted; 500k/mo on Push Relay Pack) via automated spam scripts or resell accounts without written authorization.',
          ],
        },
        {
          id: 'liability-governing',
          heading: '7. Warranty Disclaimer, Liability Cap & Updates',
          paragraphs: [
            'Services are provided "as is" and "as available" with commercially reasonable engineering care, daily encrypted off-site backups (Cloud Team & Business), and zero-downtime rolling upgrades. To the maximum extent permitted by applicable law, neither party is liable for indirect, incidental, or consequential damages, and OarChat’s aggregate liability under these Terms will not exceed the total fees paid by you to OarChat during the twelve (12) months preceding the claim (or $100 USD for unpaid Cloud Free / Self-Hosted users). Nothing in these Terms limits liability where prohibited by mandatory European consumer or data protection law.',
            `Material updates to these Terms will be announced at least 30 days in advance via email to Workspace Owners. Questions regarding billing, refunds, or commercial AGPLv3 exemptions may be sent to ${SUPPORT_EMAIL}.`,
          ],
        },
      ],
      faqs: [
        {
          question: 'How does the 30-day unconditional refund work?',
          answer: `Every new first-time paid purchase (Cloud Team, Cloud Business, or Push Relay Pack) is covered by a 30-day unconditional refund guarantee. Email ${SUPPORT_EMAIL} within 30 calendar days of payment; upon refund, paid features revert while full 1-click ZIP export remains preserved.`,
        },
        {
          question: 'Does Cloud Free expire or hide messages after 90 days?',
          answer:
            'No. Cloud Free is $0/mo forever with no credit card, no expiry freeze, and no 90-day history cutoff. It includes 5 GB Cloudflare R2 EU storage (20 MB/file), Desktop & Web alerts, and 1-click export anytime. Only completely abandoned free workspaces with zero logins for 180 consecutive days receive advance email notice before archival.',
        },
        {
          question: 'Are listed USD prices inclusive of VAT or GST?',
          answer:
            'No. All listed USD prices are net excluding VAT/GST. Waffo checkout automatically calculates indirect tax based on your billing jurisdiction, and EU businesses with a valid VAT ID receive 0% VAT B2B reverse charge.',
        },
      ],
    },
    zh: {
      slug: 'terms',
      title: '服务条款 — OarChat（Cloud Free、自建与退款）',
      description:
        'OarChat 服务条款：明确 AGPLv3 永久免费自建、Cloud Free 5 GB 永久免费、付费托管 7 天宽限期、首单 30 天退款及净价自动计税规则。',
      eyebrow: '法律条款 · AGPLv3、Cloud Free、一口价与 30 天退款',
      h1: '服务条款（Terms of Service）',
      effectiveDate: LEGAL_EFFECTIVE_DATE,
      verdict:
        'OarChat 开源自托管遵循 GNU AGPL-3.0-only 协议永久 $0（含每月 1,500 条免费官方手机推送中继，超额可选 $9/月扩容包）。官方托管云提供永久免费的 Cloud Free（5 GB 欧盟 R2 空间、桌面/Web 通知、永不冻结）、一口价 Cloud Team（$288/年）与 Cloud Business（$948/年），付费续费享 7 天可写宽限期，美元净价不含 VAT/GST（Waffo 结账自动计税并支持欧盟 B2B 逆向征税），付费方案新购首单享 30 天无理由退款保障。',
      summaryPoints: [
        { label: '自托管开源协议', value: 'AGPL-3.0-only（永久 $0 · 可选 $9/月推送中继包）' },
        { label: 'Cloud Free 永久免费', value: '$0/月 · 5 GB R2 欧盟空间 · 桌面/Web 通知 · 不冻结' },
        { label: '首单退款保障', value: '付费方案新购首单 30 个自然日内无理由全额退款' },
        { label: '税务与结算说明', value: '美元净价不含 VAT/GST · Waffo 自动计税 / 欧盟 B2B 逆向征税' },
      ],
      sections: [
        {
          id: 'agreement',
          heading: '1. 条款适用与开源协议（AGPLv3）',
          paragraphs: [
            '访问 oarchat.com、下载官方客户端、私有部署 OarChat 或创建官方托管云工作区，即表示您同意本服务条款。如果您代表公司或组织注册，您确认已获得该实体的正式授权。',
            'OarChat 坚持清晰透明的开源与云托管边界：',
          ],
          bullets: [
            '开源自托管（AGPL-3.0-only · 永久 $0）：OarChat 遵循 GNU AGPL-3.0-only（LICENSE）开源。任何规模的团队均可永久 $0 私有部署且不限成员数与历史记录，若对外提供修改后的网络服务需遵守 AGPLv3 源码开放条款。',
            '可选自托管手机推送中继包（$9/月 或 $90/年）：自建服务器每月附赠 1,500 条免费官方 ID-Only 推送中继（UTC 自然月重置）。重度移动团队可按需选购 $9/月推送中继扩容包（50 万条/月，14 天宽限期，逾期平滑回退至 1,500 条/月免费额度，绝不锁定或删除本地数据）。',
            'AGPLv3 商业免除与 OEM / 企业专属 SLA：内部法务政策禁用 AGPLv3 的中大型企业，或需 OEM 嵌入与专属合同支持的组织，可致信 ' +
              SUPPORT_EMAIL +
              ' 洽谈定制授权。',
          ],
        },
        {
          id: 'pricing-taxes',
          heading: '2. 四档一口价、净价计税（VAT / GST）与存储增购',
          paragraphs: [
            'OarChat 官方托管云按工作区一口价计费，全系永不按成员人数收费。',
          ],
          bullets: [
            '开源自托管（AGPLv3）：永久 $0（2 容器部署、免费 VAPID / UnifiedPush、每月含 1,500 条免费官方手机推送中继，可选 $9/月扩容至 50 万条/月）。',
            'Cloud Free（$0/月永久免费）：德国/欧盟机房托管、5 GB R2 欧盟空间（单文件 20 MB）、无限成员与永久历史、桌面与 Web 实时通知、10 个 Webhook 与随时一键导出。',
            'Cloud Team 与 Cloud Business（德国/欧盟机房 + R2 欧盟存储）：Cloud Team 年付 $288/年（折 $24/月）或月付 $29/月（前 100 家创始锁价 $199/年 或 $19/月），解锁开箱即用 iOS/Android 锁屏推送、100 GB 存储（单文件 250 MB）、Magic Link 访客、官方集成与每日加密备份；Cloud Business 年付 $948/年（折 $79/月）或月付 $99/月，含 500 GB 存储（单文件 500 MB）、SAML/OIDC SSO、SCIM、多频道访客、离职熔断与 SIEM 导出。弹性存储增购 +$5/月（或 $50/年）/ +100 GB、+$20/月 / +500 GB（免出站流量费）。',
            '不含间接税的净价与自动计税：所有公开美元标价均为不含间接税（VAT / GST）的净价。结账时支付服务商 Waffo 将按您的账单所在地自动计算并代收适用税费；持有有效 VAT ID 的欧盟企业适用 B2B 逆向征税（0% VAT）。',
          ],
        },
        {
          id: 'cloud-free-lifecycle',
          heading: '3. Cloud Free 永久免费政策与 180 天不活跃提醒',
          paragraphs: [
            'Cloud Free 永久 $0/月，无需绑定信用卡，亦不设到期冻结。为保障欧盟机房长期稳健运行并防止被滥用为公开网盘：',
          ],
          bullets: [
            'Cloud Free 配额：无限成员与永久历史、5 GB 欧盟 R2 存储（单文件上限 20 MB）、10 个 Webhook 以及桌面端与浏览器端实时消息通知；iOS / Android 官方 App 原生锁屏推送归属 Cloud Team 与 Cloud Business。',
            '180 天零登录不活跃提醒：若免费工作区连续 180 个自然日无任何成员登录，我们将至少提前 14 天发送邮件通知后执行归档或清理；任意成员登录一次即可重置计时。',
            '合理防滥用限制：禁止将 Cloud Free 作为公开外链图床/分发网盘或批量注册刷号；系统启用邮箱验证与合理的单账号免费工作区数量上限。',
          ],
        },
        {
          id: 'grace-refunds',
          heading: '4. 续费失败 7 天宽限期、首单 30 天退款与拒付处理',
          paragraphs: [
            '我们在保障业务连续性的同时，对付费方案首单退款与拒付制定清晰透明的规则：',
          ],
          bullets: [
            '续费扣款失败 7 天可写宽限期（Grace Period）：若付费托管云自动续费扣款失败（past_due），工作区将进入 7 天可写宽限期并向所有者/管理员发送提醒邮件。7 天内补缴成功即无缝恢复；逾期未补缴则暂停付费增值功能（完整保留阅读检索与一键全量导出），直至补缴或回退至 Cloud Free 配额范围内。',
            '付费方案新购首单 30 天无理由退款：所有新购首单付费订阅（Cloud Team、Cloud Business 或可选自托管推送中继包）自首次付款起 30 个自然日内可致信 ' +
              SUPPORT_EMAIL +
              ' 申请 100% 无理由全额退款。',
            '全额退款或拒付（Chargeback）处理：经 Waffo 回调确认全额退款或拒付后，(a) 托管云付费权益即时收回，但完整保留一键导出 Slack 兼容 ZIP 能力绝不锁数据；(b) 自托管可选推送中继包凭证将平滑回退至每月 1,500 条免费 AGPLv3 额度。',
          ],
        },
        {
          id: 'data-ownership',
          heading: '5. 客户数据所有权与零锁定可携性',
          paragraphs: [
            '您对提交至工作区的所有消息、话题串、文件、代码与其他内容（「客户数据」）保留 100% 所有权与全部知识产权。您仅授予 OarChat 为您提供托管、传输、加密备份与全文索引所必需的有限、非排他许可。',
            '我们绝不以 90 天历史过期挟持您的知识资产，也绝不阻止您随时一键导出完整 Slack 兼容 ZIP 迁回 AGPLv3 开源自建。',
          ],
        },
        {
          id: 'acceptable-use',
          heading: '6. 合理使用与推送中继公平使用规范',
          paragraphs: ['使用官方托管云、app.oarchat.com Web 客户端或 ID-Only 推送中继时，您同意不从事以下行为：'],
          bullets: [
            '传播恶意软件、钓鱼欺诈、垃圾群发或违反适用欧盟/当地法律法规的内容；',
            '未经授权尝试访问其他租户资源、将 Cloud Free 滥用为公开网盘分发站或对基础设施发起拒绝服务攻击；',
            '使用自动化垃圾脚本滥用推送中继公平上限（自托管免费 1,500 条/月、扩容包 50 万条/月）或未经书面授权转售账号。',
          ],
        },
        {
          id: 'liability-governing',
          heading: '7. 免责声明、责任上限与联系方式',
          paragraphs: [
            '我们将以商业合理的工程水准、每日异地加密备份（Cloud Team 与 Business）与不停机滚动升级持续维护服务，在适用法律允许的最大范围内服务按「现状」与「可用」提供。在法律允许范围内，任一方均不对间接、附带或衍生损失承担责任，OarChat 在本条款下的累计赔偿上限不超过索赔前 12 个月您实际支付给 OarChat 的费用总额（免费版与开源用户上限为 $100 美元）。本条款不限制适用欧盟强制性消费者或数据保护法所规定的法定权利。',
            `条款如有重大变更，我们将提前至少 30 天通过邮件通知工作区所有者。账单、30 天退款或 AGPLv3 商业免除洽谈请联系 ${SUPPORT_EMAIL}。`,
          ],
        },
      ],
      faqs: [
        {
          question: '付费方案新购首单 30 天无理由退款怎么申请？退款后会怎样？',
          answer: `所有新购首单付费订阅（Cloud Team / Business 或推送中继包）在首次付款后 30 个自然日内发邮件至 ${SUPPORT_EMAIL} 即可办理全额退款。退款确认后付费权益收回，完整保留一键导出 Slack 兼容 ZIP 能力。`,
        },
        {
          question: 'Cloud Free 会到期冻结或 90 天隐藏历史消息吗？',
          answer:
            '完全不会。Cloud Free 永久 $0/月、无需绑卡、不设到期冻结也不限 90 天历史，包含 5 GB 欧盟 R2 存储、桌面与 Web 实时通知以及随时一键导出；仅对连续 180 天零登录的僵尸免费工作区在提前 14 天邮件提醒后再归档。',
        },
        {
          question: '页面标价含增值税（VAT / GST）吗？欧盟公司能免 VAT 吗？',
          answer: '不含。所有美元价格均为不含间接税的净价，Waffo 结账页按账单所在地自动计税；持有有效 VAT ID 的欧盟企业适用 B2B 逆向征税（0% VAT）。',
        },
      ],
    },
  },

  dpa: {
    en: {
      slug: 'dpa',
      title: 'GDPR Data Processing Agreement & Subprocessors — OarChat',
      description:
        'OarChat GDPR Article 28 DPA & Subprocessors: Germany/EU hosting, Cloudflare R2 EU storage, Waffo billing, APNs/FCM & TOMs.',
      eyebrow: 'EU GDPR Article 28 · DPA & Subprocessors',
      h1: 'Data Processing Agreement (GDPR DPA) & Subprocessors',
      effectiveDate: LEGAL_EFFECTIVE_DATE,
      verdict:
        'This GDPR Article 28 Data Processing Agreement governs how OarChat processes workspace data on behalf of Official Managed Cloud customers. Official Cloud runs in Germany/EU data centers with Cloudflare R2 EU-region object storage and daily encrypted off-site backups, protected by TLS 1.3, AES-256 encryption, 48-hour breach notification, and Zero-Peek Admin isolation.',
      summaryPoints: [
        { label: 'GDPR Role Split', value: 'Customer = Controller · OarChat = Processor' },
        { label: 'EU Compute & Storage', value: 'Germany / EU hosting + Cloudflare R2 EU' },
        { label: 'Breach Notification', value: 'Without undue delay, within 48 hours of confirmation' },
        { label: 'Countersigned PDF DPA', value: `Included on Business · Request at ${SUPPORT_EMAIL}` },
      ],
      sections: [
        {
          id: 'roles',
          heading: '1. Roles, Subject Matter & Processing Instructions',
          paragraphs: [
            'This Data Processing Agreement ("DPA") forms an integral part of the OarChat Terms of Service for all Official Managed Cloud workspaces subject to Regulation (EU) 2016/679 (EU GDPR), UK GDPR, or Swiss FADP. Customer acts as Data Controller and OarChat acts as Data Processor.',
            'OarChat processes Customer Personal Data strictly on documented instructions from Customer (to host, sync, back up, index, and export your workspace messages, profiles, and attachments), and never for independent marketing, profiling, or AI training.',
            'Note: Organizations running self-hosted AGPLv3 OarChat on their own servers do not require a hosting DPA with OarChat for workspace storage, because OarChat never receives or processes your workspace content.',
          ],
        },
        {
          id: 'subprocessors',
          heading: '2. Authorized Subprocessors List',
          paragraphs: [
            'To deliver fast, resilient, EU-sovereign cloud messaging with minimal vendor surface area, OarChat relies on a strictly limited set of audited infrastructure subprocessors. We provide at least 30 days advance notice to Workspace Owners before adding or replacing any subprocessor.',
          ],
          table: {
            caption: 'Current OarChat Official Cloud & Push Relay Subprocessors',
            headers: ['Subprocessor', 'Location / Jurisdiction', 'Processing Scope', 'Safeguards & Certifications'],
            rows: [
              [
                'European Union Compute Provider (Germany / EU)',
                'Germany / European Union (EU-Central)',
                'Primary Official Cloud compute, PostgreSQL 16 database, and Redis nodes',
                'EU-owned infrastructure · ISO/IEC 27001 certified data centers · EU GDPR native',
              ],
              [
                'Cloudflare, Inc. (R2 EU Jurisdiction)',
                'European Union (R2 EU) & Global Edge',
                'EU-pinned attachment storage (R2 EU), daily encrypted off-site backups, DDoS mitigation & TLS edge',
                'ISO 27001 / SOC 2 Type II · EU SCCs & EU-US Data Privacy Framework',
              ],
              [
                'Apple Inc. (APNs) & Google LLC (FCM)',
                'Global Push Transport (Opt-in Mobile Alerts)',
                'ID-Only zero-payload mobile lock-screen wake-up signaling (zero message plaintext on relay)',
                'TLS 1.3 transport encryption · EU SCCs',
              ],
              [
                'Waffo & Transactional Email Provider',
                'Payment Checkout & Transactional Mail',
                'Subscription billing, automated VAT/GST & EU B2B reverse charge, account verification & dunning emails',
                'PCI-DSS compliant billing · EU SCCs · Zero access to chat content',
              ],
            ],
          },
        },
        {
          id: 'toms',
          heading: '3. Technical & Organizational Measures (TOMs · GDPR Art. 32)',
          paragraphs: [
            'OarChat maintains verifiable engineering safeguards mapped directly to GDPR Article 32:',
          ],
          bullets: [
            'Encryption in Transit & at Rest: Mandatory TLS 1.3 for all client-server, WebSocket, and webhook traffic; AES-256 encryption for PostgreSQL backups, R2 EU object storage, and encrypted volumes.',
            'Zero-Peek Administrative Isolation: Our Pure Rust Ops Console is compiled and deployed with zero code dependency on client crates and zero API endpoints capable of querying private direct messages, private channel bodies, or unsent drafts.',
            'Enterprise Identity & Access Control: Flat-rate SAML 2.0 / OIDC SSO, SCIM auto-provisioning, and 1-click offboarding kill-switch (instant revocation of all sessions and tokens) on Business tiers, plus Argon2id password hashing, HttpOnly CSRF-protected admin sessions, and RBAC.',
            'Resilience & Cross-Provider Backups: Automated daily encrypted PostgreSQL snapshots replicated off-site to Cloudflare R2 EU so a hardware failure cannot destroy workspace history.',
            'Audit Logging & Portability: Immutable workspace security audit logs (with SIEM export on Cloud Business) and 1-click Slack-compatible ZIP export (available anytime, including on Cloud Free) for instant GDPR Art. 20 data portability.',
          ],
        },
        {
          id: 'breach-rights',
          heading: '4. Incident Notification, Data Subject Assistance & Deletion',
          paragraphs: [
            'Personal Data Breach Notification: In the event of a confirmed personal data breach affecting Customer Data, OarChat will notify affected Workspace Owners without undue delay, and no later than 48 hours after confirmation, providing the nature of the breach, affected records, mitigation steps taken, and contact details to assist Controller notifications under GDPR Articles 33–34.',
            'Data Subject Requests: OarChat provides self-service account deletion, workspace export, and message deletion tools, and will promptly assist Controllers in fulfilling GDPR Chapter III requests (access, rectification, erasure, portability).',
            'Return & Deletion Upon Termination: Customers may export all workspace data in 1 click anytime (including on Cloud Free). Upon manual workspace deletion, OarChat permanently erases active database records and R2 EU object storage within 30 days (with encrypted backups expiring within 35 days). Abandoned Cloud Free workspaces with zero logins for 180 consecutive days undergo archival/cleanup only after at least 14 days advance email notice.',
          ],
        },
        {
          id: 'audit-execute',
          heading: '5. Audits & Requesting a Countersigned DPA',
          paragraphs: [
            'Because OarChat’s core server and client codebase is open source under AGPL-3.0-only on GitHub, your security team can directly inspect our authentication, cryptography, Zero-Peek isolation, and export implementation at any time.',
            `This online DPA is automatically incorporated into every Official Managed Cloud workspace. If your legal or procurement team requires a countersigned PDF copy with your company’s legal entity details, email ${SUPPORT_EMAIL} with subject "GDPR DPA Request" and we will return a signed copy within 2 business days.`,
          ],
        },
      ],
      faqs: [
        {
          question: 'Does OarChat Official Cloud keep compute and attachment storage inside the EU?',
          answer:
            'Yes. Official Managed Cloud runs in Germany/EU data centers with attachment storage and daily encrypted off-site backups pinned to Cloudflare R2 EU-region buckets.',
        },
        {
          question: 'How do we get a signed GDPR DPA for our vendor compliance review?',
          answer: `This DPA applies automatically to Official Managed Cloud workspaces. For a countersigned PDF with your company details, email ${SUPPORT_EMAIL} and we will return it within 2 business days.`,
        },
        {
          question: 'Do air-gapped or AGPLv3 self-hosted users need a hosting DPA with OarChat?',
          answer:
            'No. When you self-host OarChat on your own servers, OarChat never accesses or stores your workspace data. A DPA is only relevant if you use Official Managed Cloud or our official ID-Only Push Relay.',
        },
      ],
    },
    zh: {
      slug: 'dpa',
      title: 'GDPR 数据处理协议（DPA）与子处理商清单 — OarChat',
      description:
        'OarChat GDPR 第 28 条数据处理协议与子处理商清单：德国/欧盟托管、R2 欧盟区加密备份、Waffo 计费与 48 小时通报。',
      eyebrow: 'EU GDPR 第 28 条 · 数据处理协议（DPA）与子处理商',
      h1: 'GDPR 数据处理协议（DPA）与子处理商清单',
      effectiveDate: LEGAL_EFFECTIVE_DATE,
      verdict:
        '本 GDPR 第 28 条数据处理协议（DPA）规范 OarChat 为官方托管云客户处理工作区数据的法律与技术义务。官方托管云运行于德国 / 欧盟机房，附件与每日异地加密备份存放于 Cloudflare R2 欧盟区，全链路采用 TLS 1.3 + AES-256 加密、零窥探管理台隔离与 48 小时内安全事件通报机制。',
      summaryPoints: [
        { label: 'GDPR 角色划分', value: '客户 = 数据控制者 · OarChat = 数据处理者' },
        { label: '欧盟算力与存储', value: '德国 / 欧盟机房 + Cloudflare R2 欧盟区' },
        { label: '安全事件通报时限', value: '确认后无不当延迟，48 小时内书面通知' },
        { label: '获取双方签署版 PDF', value: `Business 档包含 · 随时致信 ${SUPPORT_EMAIL}` },
      ],
      sections: [
        {
          id: 'roles',
          heading: '1. 角色划分、处理范围与客户书面指令',
          paragraphs: [
            '本数据处理协议（DPA）构成 OarChat 服务条款的组成部分，适用于所有受欧盟《通用数据保护条例》（EU GDPR）、英国 UK GDPR 或瑞士 FADP 管辖的官方托管云工作区。客户为数据控制者（Data Controller），OarChat 为数据处理者（Data Processor）。',
            'OarChat 严格按照客户的书面指示（即托管、同步、加密备份、索引及导出工作区消息、成员资料与附件）处理个人数据，绝不将其用于独立营销、用户画像或任何 AI 模型训练。',
            '说明：在自有服务器或内网环境部署 AGPLv3 开源版 OarChat 的组织，因 OarChat 从不接触或存储其工作区数据，无需就存储环节与 OarChat 签署托管 DPA。',
          ],
        },
        {
          id: 'subprocessors',
          heading: '2. 授权子处理商清单（Subprocessors）',
          paragraphs: [
            '为在最小化第三方暴露面的前提下提供高可用、欧盟主权托管服务，OarChat 仅引入极少量经过严格审计的基础设施子处理商。新增或更换子处理商前，我们将至少提前 30 天通知工作区所有者。',
          ],
          table: {
            caption: 'OarChat 官方托管云与推送中继授权子处理商列表',
            headers: ['子处理商实体', '机房位置 / 司法管辖', '处理范围', '合规认证与保障机制'],
            rows: [
              [
                '欧盟核心算力提供商（德国 / 欧盟）',
                '德国 / 欧盟区（EU-Central）',
                '官方托管云核心计算节点、PostgreSQL 16 主数据库与 Redis 节点',
                '欧盟本土机房 · ISO/IEC 27001 认证 · 原生符合 EU GDPR',
              ],
              [
                'Cloudflare, Inc.（R2 欧盟区）',
                '欧盟区 R2 对象存储与全球边缘防护',
                '严格驻留欧盟区的附件存储（R2 EU）、每日异地加密备份、DDoS 防护与 TLS 边缘',
                'ISO 27001 / SOC 2 Type II · 欧盟 SCCs 与 EU-US DPF',
              ],
              [
                'Apple Inc. (APNs) & Google LLC (FCM)',
                '全球推送传输通道（移动端提醒）',
                '仅传输 ID-Only 零正文锁屏唤醒信号（推送中继全程零正文接触）',
                'TLS 1.3 传输加密 · 欧盟标准合同条款（SCCs）',
              ],
              [
                'Waffo 支付与事务邮件服务商',
                '账单结算与系统通知邮件',
                '订阅扣款、自动 VAT/GST 与欧盟 B2B 逆向征税开票、账号验证及续费/清理预警邮件',
                'PCI-DSS 合规支付 · 欧盟 SCCs · 零聊天内容访问权限',
              ],
            ],
          },
        },
        {
          id: 'toms',
          heading: '3. 技术与组织安全措施（TOMs · GDPR 第 32 条）',
          paragraphs: ['OarChat 落实以下可直接核验的工程级安全措施：'],
          bullets: [
            '全链路与静态加密：全部客户端、WebSocket 与 Webhook 流量强制 TLS 1.3；PostgreSQL 备份、R2 欧盟区对象存储附件与磁盘卷均采用 AES-256 加密。',
            '零窥探运维隔离（Zero-Peek Isolation）：Pure Rust 运维后台在编译期与客户端零依赖隔离，架构上不存在读取私信、私有频道或未发草稿的 API 端点。',
            '企业身份认证与离职熔断：Business 档一口价支持 SAML 2.0 / OIDC 单点登录、SCIM 自动同步与离职一键全令牌熔断（秒级吊销全端会话），配合 Argon2id 密码哈希、HttpOnly + CSRF 防护与 RBAC 权限模型。',
            '跨云灾备高可用：生产数据库每日自动加密快照并跨云异地同步至 Cloudflare R2 欧盟区，避免单机故障造成历史消息丢失。',
            '合规审计与一键可携权：提供不可篡改操作审计日志（Cloud Business 支持 SIEM 导出）与随时一键全量导出 Slack 兼容 ZIP（含 Cloud Free），完整落实 GDPR 第 20 条数据可携权。',
          ],
        },
        {
          id: 'breach-rights',
          heading: '4. 安全事件 48 小时通报、主体权利协助与终止销毁',
          paragraphs: [
            '数据泄露通报：一旦确认发生影响客户数据的个人数据泄露事件，OarChat 将在确认后无不当延迟、最晚 48 小时内书面通知受影响工作区所有者，提供事件范围、已采取的缓解措施与联系人信息，协助客户履行 GDPR 第 33–34 条监管通报义务。',
            '数据主体权利协助：我们提供自助账号注销、消息删除与工作区全量导出能力，并及时协助客户响应 GDPR 第三章各项主体权利请求。',
            '服务终止与不活跃清理：客户任何时候（含 Cloud Free）均可一键全量导出数据。主动注销工作区后，我们将在 30 天内彻底清除线上数据库与 R2 欧盟区附件（加密冷备最晚 35 天轮换失效）；连续 180 天零登录的免费工作区仅在提前 14 天邮件预警后才执行归档清理。',
          ],
        },
        {
          id: 'audit-execute',
          heading: '5. 代码可审计性与索取双方签署版 DPA',
          paragraphs: [
            '得益于 OarChat 核心服务端与客户端代码在 GitHub 上以 AGPL-3.0-only 开源，贵司安全团队可随时直接审查认证逻辑、加密实现、零窥探隔离边界与导出机制。',
            `本在线 DPA 自动适用于所有官方托管云工作区。如果贵司法务或供应商审核流程需要加盖双方签章的 PDF 版本，请发送公司法定名称与注册地址至 ${SUPPORT_EMAIL}（邮件主题注明「GDPR DPA Request」），我们将在 2 个工作日内回传签署版。`,
          ],
        },
      ],
      faqs: [
        {
          question: '官方托管云的计算节点和附件存储都在欧盟境内吗？',
          answer:
            '是的。官方托管云运行在德国 / 欧盟机房，附件对象存储与每日异地加密备份均严格驻留 Cloudflare R2 欧盟区。',
        },
        {
          question: '公司采购合规审核需要双方签署的 GDPR DPA PDF，怎么获取？',
          answer: `本页 DPA 已自动对托管云工作区生效；如需带贵司抬头与签章的 PDF 文件，请邮件联系 ${SUPPORT_EMAIL}，我们将在 2 个工作日内回传。`,
        },
        {
          question: '我们选择 AGPLv3 开源或纯内网气隙自建，还需要和 OarChat 签托管 DPA 吗？',
          answer:
            '不需要。私有部署模式下您的数据全程留在自己的服务器，OarChat 绝不接触工作区内容；仅使用官方托管云或官方 ID-Only 推送中继时才涉及受托处理。',
        },
      ],
    },
  },
};

export function renderLegalMarkdown(slug: LegalSlug, origin: string): string {
  const doc = LEGAL_DOCS[slug].en;
  const lines: string[] = [
    `# ${doc.h1}`,
    `Effective & Updated: ${doc.effectiveDate}`,
    `Canonical URL: ${origin}/${slug}/`,
    `Contact: ${SUPPORT_EMAIL}`,
    '',
    '## Summary (TL;DR)',
    doc.verdict,
    '',
    ...doc.summaryPoints.map((pt) => `- **${pt.label}**: ${pt.value}`),
    '',
  ];

  for (const sec of doc.sections) {
    lines.push(`## ${sec.heading}`);
    for (const p of sec.paragraphs) {
      lines.push(p, '');
    }
    if (sec.bullets) {
      for (const b of sec.bullets) {
        lines.push(`- ${b}`);
      }
      lines.push('');
    }
    if (sec.table) {
      lines.push(`| ${sec.table.headers.join(' | ')} |`);
      lines.push(`| ${sec.table.headers.map(() => '---').join(' | ')} |`);
      for (const row of sec.table.rows) {
        lines.push(`| ${row.join(' | ')} |`);
      }
      lines.push('');
    }
  }

  lines.push('## Frequently Asked Questions');
  for (const f of doc.faqs) {
    lines.push(`### ${f.question}`, f.answer, '');
  }

  return `${lines.join('\n').trim()}\n`;
}
