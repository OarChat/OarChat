import { LATEST_VERSION, MOBILE_STORE_STATUS } from '../data/downloads';
import {
  APP_URL,
  GITHUB_URL,
  LOCALES,
  SITE_LAST_MODIFIED,
  SITE_NAME,
  SITE_URL,
  SUPPORT_EMAIL,
  localizePath,
  type Locale,
} from './site';

export interface FaqItem {
  question: string;
  answer: string;
}

export interface BreadcrumbItem {
  name: string;
  url: string;
}

export function buildCoreGraph(locale: Locale, origin = SITE_URL) {
  const lang = LOCALES[locale].htmlLang;
  const orgId = `${origin}/#organization`;
  const siteId = `${origin}/#website`;
  const appId = `${origin}/#software`;
  const pricingUrl = new URL(localizePath('/pricing/', locale), origin).toString();
  const ogImg = `${origin}/og-image.png`;

  const description =
    locale === 'en'
      ? 'OarChat is an AGPLv3 open-source Slack and Mattermost alternative built around flat workspace pricing ($0/seat), unlimited members and permanent searchable history, zero per-seat SSO tax, 6-platform lossless import, Germany/EU GDPR hosting, and 2-container self-hosting (Rust/Axum + PostgreSQL 16), paired with ~55 MB Pure Rust native apps across 6 platforms.'
      : 'OarChat 是一款按工作区一口价（永不按人数收费）、全档位无限成员与永久历史的 AGPLv3 开源 Slack 与 Mattermost 替代方案，支持 2 容器自建与德国/欧盟 GDPR 托管、六源无损导入及 ~55 MB 六端 Pure Rust 原生客户端。';

  return [
    {
      '@type': 'Organization',
      '@id': orgId,
      name: SITE_NAME,
      url: origin,
      email: SUPPORT_EMAIL,
      foundingDate: '2026',
      contactPoint: [
        {
          '@type': 'ContactPoint',
          contactType: 'customer support',
          email: SUPPORT_EMAIL,
          availableLanguage: ['English'],
        },
        {
          '@type': 'ContactPoint',
          contactType: 'sales',
          email: SUPPORT_EMAIL,
          availableLanguage: ['English'],
        },
      ],
      logo: {
        '@type': 'ImageObject',
        url: `${origin}/oarchat-icon-512.png`,
        width: 512,
        height: 512,
      },
      sameAs: [
        GITHUB_URL,
        'https://github.com/OarChat',
        APP_URL,
        ...(MOBILE_STORE_STATUS.googlePlayLive && MOBILE_STORE_STATUS.googlePlayUrl
          ? [MOBILE_STORE_STATUS.googlePlayUrl]
          : []),
        ...(MOBILE_STORE_STATUS.iosAppStoreLive && MOBILE_STORE_STATUS.iosAppStoreUrl
          ? [MOBILE_STORE_STATUS.iosAppStoreUrl]
          : []),
        'https://www.g2.com/products/oarchat/reviews',
        'https://www.capterra.com/p/10323664/OarChat/',
        'https://www.getapp.com/all-software/a/oarchat/',
        'https://www.softwareadvice.com/product/831209-OarChat/',
        'https://railway.com/deploy/oarchat',
        'https://dev.to/oarchat',
        'https://www.libhunt.com/r/OarChat',
        'https://www.youtube.com/@OarChat',
      ],
      knowsAbout: [
        'Slack alternative',
        'Best team communication app',
        'Business messaging app',
        'Team messaging app',
        'Apps like Slack without 90-day limit',
        'Open source Discord alternative',
        'Self-hosted Discord alternative',
        'Discord alternative for work',
        'Microsoft Teams alternative',
        'Microsoft Teams pricing alternative',
        'Non-Electron lightweight team chat',
        'Flat-rate team chat with unlimited members',
        'EU-hosted Slack alternative',
        'GDPR compliant messaging app',
        'GDPR compliant team chat',
        'Self-hosted team chat with mobile push',
        'Hetzner self-hosted chat',
        'Local-first software',
        'Pure Rust GUI',
        'longbridge/nsh',
        'Zero SSO Tax',
        'AGPLv3 open-source team chat',
        'PostgreSQL full-text search',
        'Mattermost v11 alternative',
        'Twist by Doist alternative',
        'Slack single-channel guest pricing',
        'Nonprofit Slack alternative',
        '6-platform lossless chat migration',
        'Zero-Peek unanimous-consent DM export',
      ],
    },
    {
      '@type': 'WebSite',
      '@id': siteId,
      url: origin,
      name: SITE_NAME,
      inLanguage: lang,
      publisher: { '@id': orgId },
    },
    {
      '@type': 'SoftwareApplication',
      '@id': appId,
      name: SITE_NAME,
      applicationCategory: 'BusinessApplication',
      applicationSubCategory: 'Team Communication & Chat',
      operatingSystem: 'macOS, Windows, Linux, iOS, Android, Web',
      softwareVersion: LATEST_VERSION,
      datePublished: SITE_LAST_MODIFIED,
      dateModified: SITE_LAST_MODIFIED,
      isAccessibleForFree: true,
      fileSize: '25.4 MB',
      memoryRequirements: '55 MB RAM desktop client',
      softwareRequirements: 'PostgreSQL 16 (self-hosted server); native OS (desktop & mobile clients)',
      screenshot: ogImg,
      inLanguage: ['en'],
      description,
      url: origin,
      installUrl: APP_URL,
      downloadUrl: new URL(localizePath('/download/', locale), origin).toString(),
      releaseNotes: new URL(localizePath('/changelog/', locale), origin).toString(),
      codeRepository: GITHUB_URL,
      license: 'https://www.gnu.org/licenses/agpl-3.0.html',
      publisher: { '@id': orgId },
      featureList:
        locale === 'en'
          ? [
              '100% Pure Rust native clients via longbridge/nsh (~55 MB desktop RAM, 92%+ shared code across macOS 14+, Windows 10 1903+/11, Linux GTK 4.14+, iOS 15+, Android 8.0+, and Web)',
              '0ms local-first channel switching via embedded SQLite WAL + FTS5 and durable offline outbox',
              'Simple flat pricing: unlimited members and searchable history with zero per-seat fees',
              'Permanent $0 Cloud Free (5 GB Cloudflare R2 EU, desktop & web alerts, never freezes) + flat Germany/EU Cloud ($288/yr Team · $948/yr Business)',
              '2-container AGPLv3 self-hosting ($0 forever) via 1-line install.sh (Caddy Auto-HTTPS / Cloudflare Tunnel), Railway, or Coolify with 1,500 free/mo ID-Only mobile push relay & optional $9/mo pack',
              '6-platform lossless importer (Slack, Mattermost, Zulip, Rocket.Chat, Discord, OarChat), flat-rate SAML/OIDC SSO + SCIM + offboarding kill-switch, and Zero-Peek Slack-compatible export',
            ]
          : [
              '100% Pure Rust + longbridge/nsh 六端原生客户端（桌面仅占约 55 MB 内存，覆盖 macOS/Windows/Linux/iOS/Android/Web）',
              'SQLite WAL + FTS5 本地优先存储，0ms 切频道、草稿同步与离线发送队列',
              '极简四档一口价：全档位无限成员与永久历史，永不按人数收费',
              '德国/欧盟官方托管云（Cloud Free 5 GB 永久免费不冻结、Team $288/年、Business $948/年）',
              '2 容器 AGPLv3 开源自建永久 $0（Rust + PostgreSQL 16），含每月 1,500 条免费 ID-Only 推送中继与可选 $9/月扩容包',
              '一键导入 Slack ZIP、Business 一口价 SAML/OIDC SSO + SCIM + 离职熔断及随时一键全量导出',
            ],
      offers: [
        {
          '@type': 'Offer',
          name: locale === 'en' ? 'Self-Hosted (AGPLv3)' : '开源自托管（AGPLv3）',
          price: '0',
          priceCurrency: 'USD',
          availability: 'https://schema.org/InStock',
          url: pricingUrl,
          description:
            locale === 'en'
              ? '$0 forever AGPL-3.0-only 2-container self-hosting with unlimited members, VAPID/UnifiedPush & 1,500 free monthly ID-Only mobile push relay alerts (optional $9/mo push relay pack).'
              : 'AGPL-3.0-only 开源自托管永久 $0，2 容器极简部署，不限成员与历史，含每月 1,500 条免费官方 ID-Only 移动推送中继（可选 $9/月扩容包）。',
        },
        {
          '@type': 'Offer',
          name: locale === 'en' ? 'Cloud Free (5 GB Forever)' : 'Cloud Free 永久免费云（5 GB）',
          price: '0',
          priceCurrency: 'USD',
          availability: 'https://schema.org/InStock',
          url: pricingUrl,
          description:
            locale === 'en'
              ? '$0/mo forever in Germany/EU with no credit card and no freeze: unlimited members & history, 5 GB R2 EU storage (20 MB/file), Desktop & Web real-time alerts, 1-click export.'
              : '德国/欧盟机房永久 $0/月（免绑卡不冻结）：无限成员与永久历史、5 GB R2 欧盟存储（单文件 20 MB）、桌面/Web 实时通知与随时一键导出。',
        },
        {
          '@type': 'Offer',
          name: locale === 'en' ? 'Cloud Team (Annual)' : 'Cloud Team 团队托管（年付）',
          price: '288',
          priceCurrency: 'USD',
          availability: 'https://schema.org/InStock',
          url: pricingUrl,
          priceSpecification: {
            '@type': 'UnitPriceSpecification',
            price: '288',
            priceCurrency: 'USD',
            billingDuration: 'P1Y',
          },
          description:
            locale === 'en'
              ? 'Flat $288/yr ($24/mo; monthly $29/mo; Founding 100 lock $199/yr or $19/mo, net excl. VAT/GST) for unlimited members, 100 GB R2 EU storage, native iOS/Android lock-screen push, Magic Link guests & daily backups.'
              : '按工作区一口价 $288/年（折 $24/月，月付 $29，创始前 100 名 $199/年或 $19/月，净价不含税）：无限成员、100 GB R2 欧盟存储、官方 iOS/Android 锁屏推送与 Magic Link 访客。',
        },
        {
          '@type': 'Offer',
          name: locale === 'en' ? 'Cloud Business (Annual)' : 'Cloud Business 企业托管（年付）',
          price: '948',
          priceCurrency: 'USD',
          availability: 'https://schema.org/InStock',
          url: pricingUrl,
          priceSpecification: {
            '@type': 'UnitPriceSpecification',
            price: '948',
            priceCurrency: 'USD',
            billingDuration: 'P1Y',
          },
          description:
            locale === 'en'
              ? 'Flat $948/yr ($79/mo; monthly $99/mo, net excl. VAT/GST) for unlimited members, 500 GB R2 EU storage, SAML/OIDC SSO, SCIM, offboarding kill-switch, multi-channel guests, SIEM export & unbranded portal.'
              : '按工作区一口价 $948/年（折 $79/月，月付 $99，净价不含税）：无限成员、500 GB R2 欧盟存储、SAML/OIDC SSO、SCIM、离职熔断、SIEM 导出与访客页去品牌。',
        },
        {
          '@type': 'Offer',
          name: locale === 'en' ? 'Self-Hosted Push Relay Pack (Optional)' : '自托管官方手机推送中继包（可选）',
          price: '9',
          priceCurrency: 'USD',
          availability: 'https://schema.org/InStock',
          url: pricingUrl,
          priceSpecification: {
            '@type': 'UnitPriceSpecification',
            price: '9',
            priceCurrency: 'USD',
            billingDuration: 'P1M',
          },
          description:
            locale === 'en'
              ? 'Optional $9/mo ($90/yr) high-volume ID-Only mobile push relay (500,000 alerts/mo) for self-hosted servers.'
              : '自托管按需可选 $9/月（或 $90/年）官方 ID-Only 手机推送中继扩容包（50 万条/月）。',
        },
      ],
    },
  ];
}

export function buildWebPageNode(params: {
  url: string;
  name: string;
  description: string;
  locale: Locale;
  imageUrl: string;
  origin?: string;
}) {
  const origin = params.origin ?? SITE_URL;
  return {
    '@type': 'WebPage',
    '@id': `${params.url}#webpage`,
    url: params.url,
    name: params.name,
    description: params.description,
    inLanguage: LOCALES[params.locale].htmlLang,
    datePublished: SITE_LAST_MODIFIED,
    dateModified: SITE_LAST_MODIFIED,
    isPartOf: { '@id': `${origin}/#website` },
    about: { '@id': `${origin}/#software` },
    primaryImageOfPage: {
      '@type': 'ImageObject',
      url: params.imageUrl,
      width: 1200,
      height: 630,
    },
    speakable: {
      '@type': 'SpeakableSpecification',
      cssSelector: ['h1', '.hero-subtitle', '.page-lead', '.verdict-box'],
    },
  };
}

export function buildWebApplicationNode(params: {
  name: string;
  description: string;
  url: string;
  locale: Locale;
  origin?: string;
}) {
  const origin = params.origin ?? SITE_URL;
  return {
    '@type': 'WebApplication',
    '@id': `${params.url}#webapp`,
    name: params.name,
    description: params.description,
    url: params.url,
    applicationCategory: 'FinanceApplication',
    operatingSystem: 'Any',
    inLanguage: LOCALES[params.locale].htmlLang,
    isAccessibleForFree: true,
    publisher: { '@id': `${origin}/#organization` },
    offers: {
      '@type': 'Offer',
      price: '0',
      priceCurrency: 'USD',
      availability: 'https://schema.org/InStock',
    },
  };
}

export function buildFaqNode(faqs: FaqItem[], locale: Locale) {
  return {
    '@type': 'FAQPage',
    inLanguage: LOCALES[locale].htmlLang,
    mainEntity: faqs.map((item) => ({
      '@type': 'Question',
      name: item.question,
      acceptedAnswer: {
        '@type': 'Answer',
        text: item.answer,
      },
    })),
  };
}

export function buildBreadcrumbNode(items: BreadcrumbItem[]) {
  return {
    '@type': 'BreadcrumbList',
    itemListElement: items.map((item, idx) => ({
      '@type': 'ListItem',
      position: idx + 1,
      name: item.name,
      item: item.url,
    })),
  };
}

export function buildTechArticleNode(params: {
  headline: string;
  description: string;
  url: string;
  locale: Locale;
  origin?: string;
}) {
  const origin = params.origin ?? SITE_URL;
  return {
    '@type': 'TechArticle',
    headline: params.headline,
    description: params.description,
    url: params.url,
    inLanguage: LOCALES[params.locale].htmlLang,
    dateModified: SITE_LAST_MODIFIED,
    datePublished: SITE_LAST_MODIFIED,
    author: { '@id': `${origin}/#organization` },
    publisher: { '@id': `${origin}/#organization` },
    about: { '@id': `${origin}/#software` },
  };
}

export function buildHowToNode(params: {
  name: string;
  description: string;
  steps: { name: string; text: string }[];
  locale: Locale;
}) {
  return {
    '@type': 'HowTo',
    name: params.name,
    description: params.description,
    inLanguage: LOCALES[params.locale].htmlLang,
    totalTime: 'PT5M',
    step: params.steps.map((s, i) => ({
      '@type': 'HowToStep',
      position: i + 1,
      name: s.name,
      text: s.text,
    })),
  };
}

export function buildBenchmarkDatasetNode(
  locale: Locale,
  origin = SITE_URL,
  pagePath?: string,
) {
  const isZh = locale === 'zh';
  const resolvedUrl = pagePath
    ? new URL(pagePath, origin).toString()
    : `${new URL(localizePath('/', locale), origin).toString()}#benchmarks`;
  return {
    '@type': 'Dataset',
    '@id': `${resolvedUrl}#benchmarks-dataset`,
    name: isZh
      ? 'OarChat 与主流团队聊天客户端性能实测对比（内存、启动耗时与切频道延迟）'
      : 'OarChat vs Electron Team Chat Desktop Benchmark Dataset (RAM, Cold Start, Channel Switch)',
    description: isZh
      ? '在 macOS Apple Silicon 相同环境（1 个工作区、24 个活跃频道、10,000 条本地缓存消息）下，对比 OarChat（100% Pure Rust + longbridge/nsh，55 MB 内存 / 180 ms 冷启动 / 0 ms 切频道）与 Zulip、Mattermost、Rocket.Chat、Microsoft Teams、Slack 桌面版的实测数据。'
      : 'Reproducible desktop benchmark comparing OarChat (100% Pure Rust via longbridge/nsh: 55 MB idle RAM, 180 ms cold start, 0 ms channel switch) against Zulip, Mattermost, Rocket.Chat, Microsoft Teams, and Slack desktop clients on macOS Apple Silicon (1 workspace, 24 channels, 10,000 cached messages).',
    url: resolvedUrl,
    inLanguage: LOCALES[locale].htmlLang,
    datePublished: SITE_LAST_MODIFIED,
    dateModified: SITE_LAST_MODIFIED,
    license: 'https://www.gnu.org/licenses/agpl-3.0.html',
    isAccessibleForFree: true,
    creator: { '@id': `${origin}/#organization` },
    about: { '@id': `${origin}/#software` },
    measurementTechnique: isZh
      ? 'macOS Apple Silicon 实机测量（1 工作区、24 频道、10,000 条本地缓存消息）'
      : 'Measured on macOS Apple Silicon with 1 workspace, 24 active channels, and 10,000 cached messages',
    variableMeasured: [
      {
        '@type': 'PropertyValue',
        name: isZh ? '桌面客户端待机内存占用' : 'Desktop Client Idle RAM Footprint',
        value: '55',
        unitText: 'MB',
        description: isZh
          ? 'OarChat 55 MB vs Zulip 590 MB、Mattermost 680 MB、Rocket.Chat 740 MB、Microsoft Teams 1,080 MB、Slack 1,240 MB'
          : 'OarChat 55 MB vs Zulip 590 MB, Mattermost 680 MB, Rocket.Chat 740 MB, Microsoft Teams 1,080 MB, Slack 1,240 MB',
      },
      {
        '@type': 'PropertyValue',
        name: isZh ? '桌面冷启动至可阅读耗时' : 'Desktop Cold Start to Interactive',
        value: '180',
        unitText: 'ms',
        description: isZh
          ? 'OarChat 180 ms vs Zulip 1,900 ms、Mattermost 2,400 ms、Rocket.Chat 2,700 ms、Slack 3,200 ms、Microsoft Teams 3,600 ms'
          : 'OarChat 180 ms vs Zulip 1,900 ms, Mattermost 2,400 ms, Rocket.Chat 2,700 ms, Slack 3,200 ms, Microsoft Teams 3,600 ms',
      },
      {
        '@type': 'PropertyValue',
        name: isZh ? '频道切换首帧延迟' : 'Channel Switch First-Frame Latency',
        value: '0',
        unitText: 'ms',
        description: isZh
          ? 'OarChat 0 ms（SQLite WAL 本地直出）vs Zulip 190 ms、Mattermost 240 ms、Rocket.Chat 290 ms、Slack 380 ms、Microsoft Teams 420 ms'
          : 'OarChat 0 ms (local SQLite WAL) vs Zulip 190 ms, Mattermost 240 ms, Rocket.Chat 290 ms, Slack 380 ms, Microsoft Teams 420 ms',
      },
    ],
  };
}

export function buildComparisonListNode(locale: Locale, origin = SITE_URL) {
  const isZh = locale === 'zh';
  const compareBase = new URL(localizePath('/compare/', locale), origin).toString();
  const entries = [
    {
      slug: 'slack',
      name: isZh ? 'OarChat 对比 Slack（55 MB 原生 vs 1.2 GB 网页套壳与零席位费）' : 'OarChat vs Slack (55 MB Pure Rust vs 1.2 GB Electron & $0/seat)',
    },
    {
      slug: 'mattermost',
      name: isZh ? 'OarChat 对比 Mattermost（0ms 本地优先与全系零 SSO 税）' : 'OarChat vs Mattermost (0ms Local-First & Zero SSO Tax)',
    },
    {
      slug: 'zulip',
      name: isZh ? 'OarChat 对比 Zulip（单二进制部署 vs 6 组件栈与直觉频道体验）' : 'OarChat vs Zulip (Single Binary vs 6 Services & Familiar Channels)',
    },
    {
      slug: 'rocketchat',
      name: isZh ? 'OarChat 对比 Rocket.Chat（AGPLv3 无限成员无上限 vs 社区版限额）' : 'OarChat vs Rocket.Chat (AGPLv3 Unlimited Seats vs Community Caps)',
    },
    {
      slug: 'discord',
      name: isZh ? 'OarChat 对比 Discord（安静专业工作区 vs 游戏社区聊天）' : 'OarChat vs Discord for Work (Calm Business Workspace vs Gaming Chat)',
    },
    {
      slug: 'microsoft-teams',
      name: isZh ? 'OarChat 对比 Microsoft Teams（55 MB 清爽专注 vs 臃肿庞大套件）' : 'OarChat vs Microsoft Teams (55 MB Chat-First vs Bloated Suite)',
    },
    {
      slug: 'pumble',
      name: 'OarChat vs Pumble (AGPLv3 Open-Source Flat-Rate vs Per-Seat SaaS)',
    },
    {
      slug: 'campfire',
      name: 'OarChat vs Basecamp Campfire ($0 AGPLv3, Threads & 6 Native Apps)',
    },
  ];
  return {
    '@type': 'ItemList',
    '@id': `${compareBase}#comparison-list`,
    name: isZh
      ? 'OarChat 与六大主流团队聊天软件深度对比报告'
      : 'OarChat Head-to-Head Team Chat Comparisons',
    inLanguage: LOCALES[locale].htmlLang,
    numberOfItems: entries.length,
    itemListElement: entries.map((e, idx) => ({
      '@type': 'ListItem',
      position: idx + 1,
      name: e.name,
      url: new URL(localizePath(`/compare/${e.slug}/`, locale), origin).toString(),
    })),
  };
}

export function wrapJsonLdGraph(nodes: Record<string, unknown>[]) {
  return {
    '@context': 'https://schema.org',
    '@graph': nodes,
  };
}
