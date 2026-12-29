/**
 * Cloudflare Pages Functions Middleware:
 *   1. Permanent 301 redirect from legacy `/zh` and `/zh/*` paths to canonical English routes
 *   2. AgentReady Markdown Content Negotiation (`Accept: text/markdown` -> static `.md` twin)
 *   3. Regional Privacy Consent Mode (`data-consent-mode="opt-in" | "opt-out"`)
 *      - Strict opt-in jurisdictions (EEA, UK, Switzerland, Quebec, China, South Korea, Brazil,
 *        India, South Africa, Thailand, Turkey, Vietnam, Indonesia, Saudi Arabia, plus unknown/Tor
 *        fail-closed) receive `opt-in`: GA4 stays blocked until explicit banner acceptance.
 *      - Opt-out jurisdictions (US, Japan, Singapore, Hong Kong, Taiwan, Australia, New Zealand,
 *        Canada outside Quebec, etc.) receive `opt-out`: GA4 (with IP anonymization and zero ad
 *        signals) runs by default unless GPC is enabled or the visitor opts out in footer settings.
 */

const NOINDEX_PREFIXES = [
  '/verify',
  '/reset',
  '/invite',
  '/oauth',
  '/magic-link',
  '/sso',
];

// Countries requiring prior opt-in consent before loading GA4 analytics cookies.
// Unknown / missing country codes and Tor (`T1`) / anonymous (`XX`) always fail closed to `opt-in`.
export const STRICT_OPT_IN_COUNTRIES = new Set([
  // EU 27
  'AT', 'BE', 'BG', 'HR', 'CY', 'CZ', 'DK', 'EE', 'FI', 'FR', 'DE', 'GR', 'HU',
  'IE', 'IT', 'LV', 'LT', 'LU', 'MT', 'NL', 'PL', 'PT', 'RO', 'SK', 'SI', 'ES', 'SE',
  // EEA / EFTA + Switzerland
  'IS', 'LI', 'NO', 'CH',
  // UK, Gibraltar & Crown Dependencies (UK GDPR / PECR)
  'GB', 'GI', 'GG', 'JE', 'IM',
  // European microstates closely aligned with EEA/EU GDPR
  'AD', 'MC', 'SM', 'VA',
  // Non-EU strict opt-in / prior-consent privacy frameworks
  'CN', // China (PIPL)
  'KR', // South Korea (PIPA)
  'BR', // Brazil (LGPD)
  'IN', // India (DPDP Act)
  'ZA', // South Africa (POPIA)
  'TH', // Thailand (PDPA)
  'TR', // Turkey (KVKK)
  'VN', // Vietnam (Decree 13 PDPD)
  'ID', // Indonesia (PDP Law)
  'SA', // Saudi Arabia (PDPL)
]);

const ISO_COUNTRY_RE = /^[A-Z]{2}$/;

/**
 * Resolve whether a visitor requires prior opt-in consent (`opt-in`) or may default-collect
 * analytics with notice + GPC + footer opt-out (`opt-out`).
 * Always fails closed to `opt-in` when geo metadata is missing, unknown (`XX`), or Tor (`T1`).
 */
export function resolveConsentMode(cf, headers) {
  if (cf && String(cf.isEUCountry) === '1') {
    return 'opt-in';
  }
  const rawCountry =
    (cf && typeof cf.country === 'string' && cf.country) ||
    (headers && typeof headers.get === 'function' && headers.get('CF-IPCountry')) ||
    '';
  const country = rawCountry.trim().toUpperCase();

  if (!ISO_COUNTRY_RE.test(country) || country === 'XX' || country === 'T1') {
    return 'opt-in';
  }
  if (STRICT_OPT_IN_COUNTRIES.has(country)) {
    return 'opt-in';
  }
  // Canada: federal PIPEDA is opt-out for standard analytics, but Quebec Law 25 requires opt-in.
  if (country === 'CA') {
    const region = (cf && typeof cf.regionCode === 'string' ? cf.regionCode : '').trim().toUpperCase();
    if (!region || region === 'QC') {
      return 'opt-in';
    }
  }
  return 'opt-out';
}

const ROUTE_TO_MARKDOWN = new Map([
  ['/', '/index.md'],
  ['/download/', '/download.md'],
  ['/pricing/', '/pricing.md'],
  ['/compare/', '/compare/index.md'],
  ['/compare/slack/', '/compare/slack.md'],
  ['/compare/mattermost/', '/compare/mattermost.md'],
  ['/compare/zulip/', '/compare/zulip.md'],
  ['/compare/rocketchat/', '/compare/rocketchat.md'],
  ['/compare/discord/', '/compare/discord.md'],
  ['/compare/microsoft-teams/', '/compare/microsoft-teams.md'],
  ['/compare/pumble/', '/compare/pumble.md'],
  ['/compare/campfire/', '/compare/campfire.md'],
  ['/benchmarks/team-chat-ram-2026/', '/benchmarks/team-chat-ram-2026.md'],
  ['/migrate/from-slack/', '/migrate/from-slack.md'],
  ['/security/', '/security.md'],
  ['/guides/open-source-slack-alternatives-2026/', '/guides/open-source-slack-alternatives-2026.md'],
  ['/guides/twist-alternatives-2027/', '/guides/twist-alternatives-2027.md'],
  ['/guides/slack-guest-pricing-for-agencies/', '/guides/slack-guest-pricing-for-agencies.md'],
  ['/guides/slack-alternatives-for-nonprofits/', '/guides/slack-alternatives-for-nonprofits.md'],
  ['/tools/slack-cost-calculator/', '/tools/slack-cost-calculator.md'],
  ['/use-cases/quiet-engineering-teams/', '/use-cases/quiet-engineering-teams.md'],
  ['/use-cases/self-hosted-team-chat/', '/use-cases/self-hosted-team-chat.md'],
  ['/docs/', '/docs/index.md'],
  ['/changelog/', '/changelog.md'],
  ['/privacy/', '/privacy.md'],
  ['/terms/', '/terms.md'],
  ['/dpa/', '/dpa.md'],
]);

const DISCOVERY_LINK_HEADER = [
  '</.well-known/api-catalog>; rel="api-catalog"; type="application/linkset+json"',
  '</openapi.json>; rel="service-desc"; type="application/openapi+json"',
  '</docs/>; rel="service-doc"; type="text/html"',
  '</llms.txt>; rel="describedby"; type="text/plain"',
  '</sitemap.xml>; rel="sitemap"; type="application/xml"',
].join(', ');

export function prefersMarkdown(acceptHeader) {
  if (!acceptHeader) return false;
  const parts = acceptHeader.toLowerCase().split(',').map((s) => s.trim());
  let mdQ = -1;
  let htmlQ = -1;
  for (const part of parts) {
    const [media, ...params] = part.split(';').map((x) => x.trim());
    let q = 1.0;
    for (const p of params) {
      if (p.startsWith('q=')) {
        const parsed = Number.parseFloat(p.slice(2));
        if (!Number.isNaN(parsed)) q = parsed;
      }
    }
    if (media === 'text/markdown') mdQ = Math.max(mdQ, q);
    if (media === 'text/html' || media === 'application/xhtml+xml') htmlQ = Math.max(htmlQ, q);
  }
  return mdQ > 0 && mdQ >= htmlQ;
}

export function resolveZhRedirect(url) {
  const { pathname } = url;
  if (pathname !== '/zh' && !pathname.startsWith('/zh/')) {
    return null;
  }
  const rawRest = pathname === '/zh' || pathname === '/zh/' ? '' : pathname.slice(3);
  const cleanPath = `/${rawRest.replace(/^[/\\]+/, '')}`;
  const target = new URL(cleanPath, url.origin);
  if (target.origin !== url.origin) {
    return null;
  }
  target.search = url.search;
  return target.toString();
}

export function resolveMarkdownAssetPath(pathname) {
  if (NOINDEX_PREFIXES.some((p) => pathname === p || pathname.startsWith(`${p}/`))) {
    return null;
  }
  if (pathname.includes('.') && !pathname.endsWith('/')) {
    return null;
  }
  const normalized = pathname.endsWith('/') ? pathname : `${pathname}/`;
  return ROUTE_TO_MARKDOWN.get(normalized) || null;
}

export function estimateMarkdownTokens(markdownText) {
  return Math.max(1, Math.ceil(markdownText.length / 4));
}

export async function onRequest(context) {
  const { request, env, next } = context;
  const url = new URL(request.url);
  if (url.pathname === '/_pulse' || url.pathname.startsWith('/_pulse/')) {
    return next();
  }

  const method = request.method.toUpperCase();
  if (method !== 'GET' && method !== 'HEAD') {
    return next();
  }

  const zhRedirectTarget = resolveZhRedirect(url);
  if (zhRedirectTarget) {
    return new Response(null, {
      status: 301,
      headers: {
        Location: zhRedirectTarget,
        'Cache-Control': 'public, max-age=3600',
      },
    });
  }

  const mdPath = resolveMarkdownAssetPath(url.pathname);

  if (mdPath && prefersMarkdown(request.headers.get('Accept')) && env && env.ASSETS) {
    const assetUrl = new URL(mdPath, url.origin);
    const mdResponse = await env.ASSETS.fetch(new Request(assetUrl.toString(), { method: 'GET' }));
    if (mdResponse.ok) {
      const mdBody = await mdResponse.text();
      const headers = new Headers();
      headers.set('Content-Type', 'text/markdown; charset=utf-8');
      headers.set('Vary', 'Accept');
      headers.set('x-markdown-tokens', String(estimateMarkdownTokens(mdBody)));
      headers.set('Content-Signal', 'ai-train=yes, search=yes, ai-input=yes');
      headers.set('Link', `${DISCOVERY_LINK_HEADER}, <${mdPath}>; rel="canonical"`);
      headers.set('Cache-Control', 'public, max-age=3600');
      return new Response(method === 'HEAD' ? null : mdBody, {
        status: 200,
        headers,
      });
    }
  }

  const response = await next();
  if (!mdPath) return response;

  const updated = new Response(response.body, response);
  updated.headers.set('Vary', 'Accept');
  updated.headers.set('Content-Signal', 'ai-train=yes, search=yes, ai-input=yes');
  if (!updated.headers.has('Link')) {
    updated.headers.set('Link', `${DISCOVERY_LINK_HEADER}, <${mdPath}>; rel="alternate"; type="text/markdown"`);
  }

  const contentType = (updated.headers.get('Content-Type') || '').toLowerCase();
  if (response.status === 200 && contentType.includes('text/html')) {
    const consentMode = resolveConsentMode(request.cf, request.headers);
    updated.headers.set('X-OarChat-Consent-Mode', consentMode);
    updated.headers.set('Cache-Control', 'private, max-age=0, must-revalidate');

    if (consentMode === 'opt-out' && method === 'GET') {
      if (typeof HTMLRewriter !== 'undefined') {
        return new HTMLRewriter()
          .on('html', {
            element(el) {
              el.setAttribute('data-consent-mode', 'opt-out');
            },
          })
          .transform(updated);
      }
      // Fallback for non-Workers test harnesses (e.g. Node.js verify-seo.mjs)
      const html = await updated.text();
      const patched = html.replace(/<html\b([^>]*)>/i, (_match, attrs) =>
        /\bdata-consent-mode=/i.test(attrs)
          ? `<html${attrs.replace(/\bdata-consent-mode="[^"]*"/i, 'data-consent-mode="opt-out"')}>`
          : `<html${attrs} data-consent-mode="opt-out">`,
      );
      updated.headers.delete('Content-Length');
      return new Response(patched, {
        status: updated.status,
        headers: updated.headers,
      });
    }
  }

  return updated;
}
