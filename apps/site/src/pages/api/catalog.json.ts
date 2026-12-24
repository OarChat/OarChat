import type { APIRoute } from 'astro';
import { COMPARISONS } from '../../data/comparisons';
import { LATEST_RELEASE_DATE, LATEST_RELEASE_PAGE, LATEST_TAG, LATEST_VERSION, MOBILE_STORE_STATUS, RELEASE_ASSETS, UPDATER_PUBLIC_KEY } from '../../data/downloads';
import { BENCHMARK_PAGE, GUIDE_ALTERNATIVES_PAGE, SECURITY_PAGE } from '../../data/growthPages';
import { GUIDE_PLAYBOOKS } from '../../data/guidePlaybooks';
import { HOME_DATA } from '../../data/home';
import { PRICING_DATA } from '../../data/pricing';
import {
  APP_BILLING_URL,
  APP_REGISTER_URL,
  APP_URL,
  GITHUB_URL,
  PUBLIC_BASE_ROUTES,
  SITE_LAST_MODIFIED,
  SITE_URL,
  SUPPORT_EMAIL,
} from '../../lib/site';

/**
 * Structured Machine-Readable Product Catalog (`/api/catalog.json`)
 * Gives AI agents and programmatic evaluators exact structured JSON facts with zero HTML scraping.
 */
export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const home = HOME_DATA.en;
  const pricing = PRICING_DATA.en;
  const bench = BENCHMARK_PAGE.en;
  const security = SECURITY_PAGE.en;
  const guide = GUIDE_ALTERNATIVES_PAGE.en;

  const payload = {
    schemaVersion: '1.2',
    updated: SITE_LAST_MODIFIED,
    product: {
      name: 'OarChat',
      tagline: home.heroTitle.replace('\n', ' '),
      summary: home.verdict,
      license: 'AGPL-3.0-only',
      licenseUrl: 'https://www.gnu.org/licenses/agpl-3.0.html',
      website: `${origin}/`,
      downloadUrl: `${origin}/download/`,
      webClientUrl: APP_URL,
      webRegisterUrl: APP_REGISTER_URL,
      webBillingUrl: APP_BILLING_URL,
      repository: GITHUB_URL,
      supportEmail: SUPPORT_EMAIL,
      platforms: ['macOS 14+', 'Windows 10 (1903+) / 11', 'Linux (GTK 4.14+)', 'iOS 15+', 'Android 8.0+ (API 26+)', 'Web'],
      clientStack: '100% Pure Rust native via longbridge/nsh (92%+ shared core; zero Electron, zero Chromium, zero QuickJS)',
      serverStack: '2 containers: Rust/Axum binary + PostgreSQL 16 (+ optional Redis 7) + Local Disk / S3 / Cloudflare R2 / MinIO',
      importers: ['Slack', 'Mattermost', 'Zulip', 'Rocket.Chat', 'Discord (DiscordChatExporter)', 'OarChat'],
    },
    downloads: {
      latestVersion: LATEST_VERSION,
      latestTag: LATEST_TAG,
      releaseDate: LATEST_RELEASE_DATE,
      downloadPageUrl: `${origin}/download/`,
      markdownUrl: `${origin}/download.md`,
      githubReleasesUrl: LATEST_RELEASE_PAGE,
      updaterPublicKeyEd25519: UPDATER_PUBLIC_KEY,
      assets: {
        macosAppleSilicon: RELEASE_ASSETS['macos-arm64'].url,
        macosIntel: RELEASE_ASSETS['macos-x64'].url,
        macosUniversal: RELEASE_ASSETS['macos-universal'].url,
        windowsX64: RELEASE_ASSETS['windows-x64'].url,
        windowsArm64: RELEASE_ASSETS['windows-arm64'].url,
        linuxX64: RELEASE_ASSETS['linux-x64'].url,
        linuxArm64: RELEASE_ASSETS['linux-arm64'].url,
        androidApk: RELEASE_ASSETS['android-apk'].url,
        googlePlayStatus: MOBILE_STORE_STATUS.googlePlayLive ? MOBILE_STORE_STATUS.googlePlayUrl : 'google-play-review-in-progress',
        iosStatus: MOBILE_STORE_STATUS.iosAppStoreLive ? MOBILE_STORE_STATUS.iosAppStoreUrl : 'app-store-review-in-progress',
      },
    },
    pricing: {
      model: 'flat-rate-zero-per-seat',
      perSeatFeeUsd: 0,
      unlimitedMembers: true,
      unlimitedHistory: true,
      taxPolicy: 'Net USD excluding indirect taxes (VAT/GST); Waffo checkout auto-calculates tax with EU B2B reverse charge.',
      refundPolicy: '30-day unconditional refund on first-time paid purchases',
      cloudFree: {
        priceUsd: 0,
        permanent: true,
        creditCardRequired: false,
        storageGb: 5,
        maxFileMb: 20,
        webhooks: 10,
        notifications: 'Desktop & Web real-time alerts (native iOS/Android lock-screen push upgrades on Cloud Team)',
        inactivityNoticeDays: 180,
      },
      founding100Lock: {
        yearlyUsd: 199,
        monthlyUsd: 19,
        cap: 100,
      },
      tiers: pricing.tiers.map((t) => ({
        id: t.id,
        track: t.track,
        name: t.name,
        annualMonthlyRate: t.annualPrice,
        monthlyRate: t.monthlyPrice,
        period: t.period,
        members: t.unlimitedLabel,
        features: t.features,
      })),
      addons: pricing.addons.map((a) => ({
        id: a.id,
        title: a.title,
        price: a.price,
        unit: a.unit,
        description: a.description,
      })),
      commercialExemptionOem: 'Custom AGPLv3 commercial exemption, OEM license, or enterprise SLA (admin@oarchat.com)',
    },
    benchmarks2026: {
      methodology: bench.methodSteps,
      desktopClients: bench.rows.map((r) => ({
        app: r.app,
        architecture: r.architecture,
        idleRamMb: r.idleRamMb,
        coldStartMs: r.coldStartMs,
        channelSwitchMs: r.channelSwitchMs,
        offlineSearch: r.offlineSearch,
      })),
    },
    securityAndCompliance: {
      officialCloudHosting: 'Germany / European Union hosting + Cloudflare R2 EU-region storage (EU GDPR native)',
      backups: 'Automated daily encrypted PostgreSQL snapshots to Cloudflare R2 EU (Cloud Team & Business)',
      adminPrivacy: 'Zero-Peek isolated Pure Rust Ops Console (architecturally prohibited from reading private DMs or drafts)',
      selfHostedPushRelay: '1,500 free monthly ID-Only zero-payload push alerts (UTC reset); optional $9/mo pack raises cap to 500,000/mo',
      privacyPolicyUrl: `${origin}/privacy/`,
      termsOfServiceUrl: `${origin}/terms/`,
      gdprDpaUrl: `${origin}/dpa/`,
      securityTxtUrl: `${origin}/.well-known/security.txt`,
      ssoMatrix: security.ssoRows,
    },
    comparisons: Object.values(COMPARISONS).map((entry) => ({
      slug: entry.en.slug,
      competitor: entry.en.competitorName,
      url: `${origin}/compare/${entry.en.slug}/`,
      markdownUrl: `${origin}/compare/${entry.en.slug}.md`,
      verdict: entry.en.verdict,
    })),
    buyerGuideShortlist2026: guide.options.map((o) => ({
      rank: o.rank,
      name: o.name,
      bestFor: o.bestFor,
      desktopRam: o.desktopRam,
      pricing: o.pricing,
      selfHost: o.selfHost,
    })),
    specializedGuides: Object.values(GUIDE_PLAYBOOKS).map((g) => ({
      slug: g.slug,
      title: g.title,
      url: `${origin}/guides/${g.slug}/`,
      markdownUrl: `${origin}/guides/${g.slug}.md`,
      verdict: g.verdict,
    })),
    agentDiscovery: {
      llmsTxt: `${origin}/llms.txt`,
      llmsFullTxt: `${origin}/llms-full.txt`,
      apiCatalog: `${origin}/.well-known/api-catalog`,
      agentSkillsIndex: `${origin}/.well-known/agent-skills/index.json`,
      agentCard: `${origin}/.well-known/agent-card.json`,
      mcpServerCard: `${origin}/.well-known/mcp/server-card.json`,
      openApi: `${origin}/openapi.json`,
      rssFeed: `${origin}/rss.xml`,
      changelog: `${origin}/changelog/`,
      sitemap: `${origin}/sitemap.xml`,
      publicRoutes: PUBLIC_BASE_ROUTES,
    },
  };

  return new Response(JSON.stringify(payload, null, 2) + '\n', {
    headers: { 'Content-Type': 'application/json; charset=utf-8' },
  });
};
