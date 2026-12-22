/**
 * Cloudflare Pages Functions Middleware — AgentReady Markdown Content Negotiation
 *
 * When an AI agent requests any public HTML route with `Accept: text/markdown`
 * (and without prioritizing `text/html`), this edge middleware serves the exact
 * pre-rendered static `.md` twin from Astro's static build output along with:
 *   - Content-Type: text/markdown; charset=utf-8
 *   - Vary: Accept
 *   - x-markdown-tokens: <estimated LLM token count>
 *   - Content-Signal: ai-train=yes, search=yes, ai-input=yes
 *   - RFC 8288 Link discovery headers
 *
 * Human browsers (`Accept: text/html`) pass through directly to static HTML.
 */

const NOINDEX_PREFIXES = [
  '/verify',
  '/reset',
  '/invite',
  '/oauth',
  '/magic-link',
  '/sso',
  '/zh/verify',
  '/zh/reset',
  '/zh/invite',
  '/zh/oauth',
  '/zh/magic-link',
  '/zh/sso',
];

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
  ['/benchmarks/team-chat-ram-2026/', '/benchmarks/team-chat-ram-2026.md'],
  ['/migrate/from-slack/', '/migrate/from-slack.md'],
  ['/security/', '/security.md'],
  ['/guides/open-source-slack-alternatives-2026/', '/guides/open-source-slack-alternatives-2026.md'],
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

export function resolveMarkdownAssetPath(pathname) {
  if (NOINDEX_PREFIXES.some((p) => pathname === p || pathname.startsWith(`${p}/`))) {
    return null;
  }
  if (pathname.includes('.') && !pathname.endsWith('/')) {
    return null;
  }
  let normalized = pathname.endsWith('/') ? pathname : `${pathname}/`;
  if (normalized === '/zh/') {
    normalized = '/';
  } else if (normalized.startsWith('/zh/')) {
    normalized = normalized.slice(3);
  }
  return ROUTE_TO_MARKDOWN.get(normalized) || null;
}

export function estimateMarkdownTokens(markdownText) {
  return Math.max(1, Math.ceil(markdownText.length / 4));
}

export async function onRequest(context) {
  const { request, env, next } = context;
  const method = request.method.toUpperCase();
  if (method !== 'GET' && method !== 'HEAD') {
    return next();
  }

  const url = new URL(request.url);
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
  return updated;
}
