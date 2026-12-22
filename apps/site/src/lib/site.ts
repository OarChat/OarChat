export const SITE_URL = (
  import.meta.env.PUBLIC_SITE_URL?.trim() || 'https://oarchat.com'
).replace(/\/+$/, '');

export const APP_URL = (
  import.meta.env.PUBLIC_APP_URL?.trim() || 'https://app.oarchat.com'
).replace(/\/+$/, '');

export const APP_REGISTER_URL = `${APP_URL}/#/register`;
export const APP_BILLING_URL = `${APP_URL}/#/settings/billing`;

export function appRegisterUrl(plan?: 'free' | 'team' | 'business'): string {
  return plan ? `${APP_REGISTER_URL}?plan=${plan}` : APP_REGISTER_URL;
}

export function appBillingUrl(addon?: string): string {
  return addon
    ? `${APP_BILLING_URL}?addon=${encodeURIComponent(addon)}`
    : APP_BILLING_URL;
}

export const GITHUB_URL = (
  import.meta.env.PUBLIC_GITHUB_URL?.trim() || 'https://github.com/OarChat/OarChat'
).replace(/\/+$/, '');

export const SITE_NAME = 'OarChat';
export const SUPPORT_EMAIL = 'admin@oarchat.com';
export const SUPPORT_MAILTO = `mailto:${SUPPORT_EMAIL}`;
export const SITE_LAST_MODIFIED = '2026-12-22';

export type Locale = 'en' | 'zh';

export const LOCALES: Record<
  Locale,
  {
    code: Locale;
    htmlLang: string;
    hreflang: string;
    ogLocale: string;
    label: string;
    shortLabel: string;
    prefix: string;
  }
> = {
  en: {
    code: 'en',
    htmlLang: 'en',
    hreflang: 'en',
    ogLocale: 'en_US',
    label: 'English',
    shortLabel: 'EN',
    prefix: '',
  },
  zh: {
    code: 'zh',
    htmlLang: 'zh-Hans',
    hreflang: 'zh-Hans',
    ogLocale: 'zh_CN',
    label: '简体中文',
    shortLabel: '中文',
    prefix: '/zh',
  },
};

export const PUBLIC_BASE_ROUTES = [
  '/',
  '/download/',
  '/pricing/',
  '/compare/',
  '/compare/slack/',
  '/compare/mattermost/',
  '/compare/zulip/',
  '/compare/rocketchat/',
  '/compare/discord/',
  '/compare/microsoft-teams/',
  '/benchmarks/team-chat-ram-2026/',
  '/migrate/from-slack/',
  '/security/',
  '/guides/open-source-slack-alternatives-2026/',
  '/use-cases/quiet-engineering-teams/',
  '/use-cases/self-hosted-team-chat/',
  '/tools/slack-cost-calculator/',
  '/docs/',
  '/changelog/',
  '/privacy/',
  '/terms/',
  '/dpa/',
] as const;

export function localizePath(basePath: string, locale: Locale): string {
  const normalized = basePath.startsWith('/') ? basePath : `/${basePath}`;
  const withSlash = normalized.endsWith('/') ? normalized : `${normalized}/`;
  if (locale === 'en') return withSlash;
  return withSlash === '/' ? '/zh/' : `/zh${withSlash}`;
}

export function stripLocalePrefix(pathname: string): string {
  if (pathname === '/zh' || pathname === '/zh/') return '/';
  if (pathname.startsWith('/zh/')) return pathname.slice(3);
  return pathname;
}

export function getAlternateUrls(basePath: string, origin = SITE_URL) {
  const enUrl = new URL(localizePath(basePath, 'en'), origin).toString();
  const zhUrl = new URL(localizePath(basePath, 'zh'), origin).toString();
  return [
    { hreflang: 'en', href: enUrl },
    { hreflang: 'zh-Hans', href: zhUrl },
    { hreflang: 'x-default', href: enUrl },
  ];
}
