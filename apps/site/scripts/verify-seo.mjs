import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import vm from 'node:vm';

const siteRoot = process.cwd();
const distDir = path.resolve(siteRoot, 'dist');
const errors = [];

const NOINDEX_DIRS = new Set(['verify', 'reset', 'invite', 'oauth', 'magic-link', 'sso']);
const STALE_TWIST_JAN_2027_RE =
  /(?:Jan(?:uary)?\s+31,?\s*2027|\bTwist\b[^.\n]{0,120}\bJan(?:uary)?\s*(?:31,?\s*)?2027|\bJan(?:uary)?\s*(?:31,?\s*)?2027[^.\n]{0,80}\b(?:Twist|sunset|shut\s*down|discontinu))/i;

// Enforce Zero-Framework SSG (`astro` as sole runtime dependency) and zero `.wasm` bundles in `dist/`.
const pkgJson = JSON.parse(fs.readFileSync(path.resolve(siteRoot, 'package.json'), 'utf8'));
const runtimeDeps = Object.keys(pkgJson.dependencies || {});
if (runtimeDeps.length !== 1 || runtimeDeps[0] !== 'astro') {
  errors.push(`package.json must keep "astro" as its sole runtime dependency (found: ${runtimeDeps.join(', ')})`);
}
for (const depName of [...runtimeDeps, ...Object.keys(pkgJson.devDependencies || {})]) {
  if (/^(react|react-dom|vue|svelte|solid-js|preact|@astrojs\/(react|vue|svelte|solid-js|preact))$/i.test(depName)) {
    errors.push(`package.json contains forbidden client UI framework dependency: ${depName}`);
  }
}

function walkWasm(dir, list = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walkWasm(full, list);
    } else if (entry.name.endsWith('.wasm')) {
      list.push(path.relative(distDir, full));
    }
  }
  return list;
}
if (fs.existsSync(distDir)) {
  for (const wasmRel of walkWasm(distDir)) {
    errors.push(`${wasmRel}: forbidden client WASM bundle in zero-framework static site`);
  }
}

function walkHtml(dir, list = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      walkHtml(full, list);
    } else if (entry.name.endsWith('.html')) {
      list.push(full);
    }
  }
  return list;
}

const requiredFiles = [
  'sitemap.xml',
  'rss.xml',
  'install.sh',
  'robots.txt',
  '_headers',
  '404.html',
  'og-image.png',
  'llms.txt',
  'llms-full.txt',
  // 1:1 Markdown twin files (all public routes)
  'index.md',
  'download.md',
  'pricing.md',
  'compare/index.md',
  'compare/slack.md',
  'compare/mattermost.md',
  'compare/zulip.md',
  'compare/rocketchat.md',
  'compare/discord.md',
  'compare/microsoft-teams.md',
  'compare/pumble.md',
  'compare/campfire.md',
  'benchmarks/team-chat-ram-2026.md',
  'migrate/from-slack.md',
  'security.md',
  'guides/open-source-slack-alternatives-2026.md',
  'guides/twist-alternatives-2027.md',
  'guides/slack-guest-pricing-for-agencies.md',
  'guides/slack-alternatives-for-nonprofits.md',
  'tools/slack-cost-calculator.md',
  'use-cases/quiet-engineering-teams.md',
  'use-cases/self-hosted-team-chat.md',
  'docs/index.md',
  'changelog.md',
  'privacy.md',
  'terms.md',
  'dpa.md',
  // AgentReady .well-known & OpenAPI / Machine Catalog / RFC 9116 artifacts
  '.well-known/api-catalog',
  '.well-known/agent-card.json',
  '.well-known/mcp/server-card.json',
  '.well-known/agent-skills/index.json',
  '.well-known/agent-skills/oarchat-self-host/SKILL.md',
  '.well-known/agent-skills/oarchat-migrate-slack/SKILL.md',
  '.well-known/agent-skills/oarchat-tco-evaluator/SKILL.md',
  '.well-known/security.txt',
  'openapi.json',
  'api/catalog.json',
];

for (const rel of requiredFiles) {
  const full = path.join(distDir, rel);
  if (!fs.existsSync(full) || !fs.statSync(full).isFile() || fs.statSync(full).size < 40) {
    errors.push(`Missing or empty SEO/GEO/AgentReady artifact: ${rel}`);
    continue;
  }
  if (/\.(md|txt|xml|json)$/.test(rel) || rel === '.well-known/api-catalog') {
    const text = fs.readFileSync(full, 'utf8');
    if (/[\u4e00-\u9fff]/.test(text)) {
      errors.push(`${rel}: machine/Markdown artifact must not contain stray CJK characters`);
    }
    if (text.includes('/zh/')) {
      errors.push(`${rel}: machine/Markdown artifact must not reference deprecated /zh/ paths`);
    }
    if (STALE_TWIST_JAN_2027_RE.test(text)) {
      errors.push(`${rel}: outdated Twist sunset date (must be March 1, 2027, not Jan 2027)`);
    }
  }
}

const sitemap = fs.readFileSync(path.join(distDir, 'sitemap.xml'), 'utf8');
if (sitemap.includes('/zh/') || sitemap.includes('zh-Hans')) {
  errors.push('sitemap.xml must be pure English-only without /zh/ or zh-Hans alternates');
}
const sitemapLocs = [...sitemap.matchAll(/<loc>(https?:\/\/[^<]+)<\/loc>/g)].map((m) => m[1]);
if (sitemapLocs.length !== 27) {
  errors.push(`sitemap.xml expected exactly 27 canonical English URLs, found ${sitemapLocs.length}`);
}

const robots = fs.readFileSync(path.join(distDir, 'robots.txt'), 'utf8');
for (const token of [
  'Disallow: /oauth/',
  'Content-Signal: ai-train=yes, search=yes, ai-input=yes',
  'OAI-SearchBot',
  'ClaudeBot',
  'PerplexityBot',
  'Applebot-Extended',
]) {
  if (!robots.includes(token)) {
    errors.push(`robots.txt missing required rule/signal: ${token}`);
  }
}
if (robots.includes('/zh/')) {
  errors.push('robots.txt must not disallow /zh/ paths (edge 301 redirect must remain crawlable)');
}

const securityTxt = fs.readFileSync(path.join(distDir, '.well-known/security.txt'), 'utf8');
for (const token of ['Contact: mailto:admin@oarchat.com', 'Expires:', 'Canonical:', 'Policy:']) {
  if (!securityTxt.includes(token)) {
    errors.push(`.well-known/security.txt missing RFC 9116 field: ${token}`);
  }
}

const canonicalInstallSh = path.resolve(siteRoot, '../../scripts/install.sh');
const distInstallSh = path.join(distDir, 'install.sh');
if (fs.existsSync(canonicalInstallSh) && fs.existsSync(distInstallSh)) {
  if (!fs.readFileSync(canonicalInstallSh).equals(fs.readFileSync(distInstallSh))) {
    errors.push('apps/site/public/install.sh is out of sync with scripts/install.sh');
  }
}

const rss = fs.readFileSync(path.join(distDir, 'rss.xml'), 'utf8');
for (const token of ['<rss version="2.0"', 'application/rss+xml', '<item>', '<pubDate>', '/changelog/#']) {
  if (!rss.includes(token)) {
    errors.push(`rss.xml missing required RSS 2.0 element: ${token}`);
  }
}

const headersTxt = fs.readFileSync(path.join(distDir, '_headers'), 'utf8');
for (const token of [
  'Strict-Transport-Security:',
  'Content-Security-Policy:',
  "frame-src 'self' https://*.oarchat.com;",
  'Cross-Origin-Opener-Policy: same-origin',
  'Content-Signal: ai-train=yes, search=yes, ai-input=yes',
  'Vary: Accept',
  'rel="api-catalog"',
  'application/linkset+json',
  'application/rss+xml',
  '/.well-known/agent-skills/*/SKILL.md',
  '/install.sh\n  Content-Type: text/plain; charset=utf-8\n  X-Content-Type-Options: nosniff\n  X-Robots-Tag: noindex',
]) {
  if (!headersTxt.includes(token)) {
    errors.push(`_headers missing required AgentReady directive: ${token}`);
  }
}
if (/^\/\.well-known\/agent-skills\/\*\s*$/m.test(headersTxt)) {
  errors.push('_headers uses overly broad /.well-known/agent-skills/* which overrides index.json Content-Type');
}

// Validate AgentReady JSON manifests & exact SHA-256 digests
function readJsonArtifact(rel) {
  const full = path.join(distDir, rel);
  if (!fs.existsSync(full)) return null;
  try {
    return JSON.parse(fs.readFileSync(full, 'utf8'));
  } catch (err) {
    errors.push(`${rel}: invalid JSON (${err.message})`);
    return null;
  }
}

const apiCatalog = readJsonArtifact('.well-known/api-catalog');
if (apiCatalog) {
  if (!Array.isArray(apiCatalog.linkset) || apiCatalog.linkset.length === 0) {
    errors.push('.well-known/api-catalog: missing RFC 9727 linkset array');
  } else {
    const first = apiCatalog.linkset[0];
    if (!first.anchor || !Array.isArray(first['service-desc']) || !Array.isArray(first['service-doc'])) {
      errors.push('.well-known/api-catalog: primary linkset entry missing anchor/service-desc/service-doc');
    }
  }
}

const skillsIndex = readJsonArtifact('.well-known/agent-skills/index.json');
if (skillsIndex) {
  if (!skillsIndex.$schema || !Array.isArray(skillsIndex.skills) || skillsIndex.skills.length < 3) {
    errors.push('.well-known/agent-skills/index.json: missing $schema or skills array');
  } else {
    for (const skill of skillsIndex.skills) {
      if (!skill.name || !skill.url || !skill.digest || !skill.digest.startsWith('sha256:')) {
        errors.push(`.well-known/agent-skills/index.json: invalid skill entry ${JSON.stringify(skill)}`);
        continue;
      }
      const pathname = new URL(skill.url, 'https://oarchat.com').pathname.replace(/^\/+/, '');
      const skillFile = path.join(distDir, pathname);
      if (!fs.existsSync(skillFile)) {
        errors.push(`Agent skill file missing from dist: ${pathname}`);
        continue;
      }
      const raw = fs.readFileSync(skillFile);
      const actualDigest = `sha256:${crypto.createHash('sha256').update(raw).digest('hex')}`;
      if (actualDigest !== skill.digest) {
        errors.push(`Agent skill digest mismatch for ${skill.name}: index has ${skill.digest}, actual is ${actualDigest}`);
      }
    }
  }
}

const agentCard = readJsonArtifact('.well-known/agent-card.json');
if (agentCard) {
  if (!Array.isArray(agentCard.supportedInterfaces) || !Array.isArray(agentCard.skills) || !agentCard.capabilities?.webMcp) {
    errors.push('.well-known/agent-card.json: missing A2A v1.0 supportedInterfaces/skills/capabilities.webMcp');
  }
}

const mcpCard = readJsonArtifact('.well-known/mcp/server-card.json');
if (mcpCard) {
  if (!mcpCard.protocolVersion || !mcpCard.serverInfo || !Array.isArray(mcpCard.tools) || mcpCard.tools.length < 4) {
    errors.push('.well-known/mcp/server-card.json: missing protocolVersion/serverInfo/tools');
  }
}

const openapi = readJsonArtifact('openapi.json');
if (openapi) {
  const reqPaths = [
    '/healthz',
    '/v1/workspaces',
    '/v1/hooks/{token}',
    '/v1/workspaces/{workspace_id}/guests',
    '/v1/workspaces/{workspace_id}/sso',
    '/scim/v2/Users',
    '/v1/workspaces/{workspace_id}/billing/checkout',
  ];
  if (openapi.openapi !== '3.1.0' || reqPaths.some((p) => !openapi.paths?.[p])) {
    errors.push(`openapi.json: expected OpenAPI 3.1.0 with real backend paths (${reqPaths.join(', ')})`);
  }
}

const catalogJson = readJsonArtifact('api/catalog.json');
if (catalogJson) {
  if (!catalogJson.product || !catalogJson.pricing || !catalogJson.benchmarks2026 || !catalogJson.agentDiscovery) {
    errors.push('api/catalog.json: missing core catalog sections');
  }
}

const htmlFiles = walkHtml(distDir);
const seenTitles = new Map();
let publicCount = 0;

let authCount = 0;

for (const file of htmlFiles) {
  const rel = path.relative(distDir, file);
  const segments = rel.split(path.sep);
  const topSegment = segments[0];
  if (topSegment === 'zh') {
    errors.push(`${rel}: unexpected /zh/ HTML output (site is English-only with edge 301 redirect)`);
    continue;
  }
  const authSegment = topSegment;
  const html = fs.readFileSync(file, 'utf8');

  if (rel === '404.html') {
    if (!html.includes('content="noindex, nofollow"')) {
      errors.push('404.html must have noindex, nofollow');
    }
    continue;
  }

  if (NOINDEX_DIRS.has(authSegment)) {
    authCount++;
    if (!html.includes('content="noindex, nofollow"')) {
      errors.push(`${rel}: auth handoff page must have noindex, nofollow`);
    }
    if (!html.includes('lang="en"')) {
      errors.push(`${rel}: auth handoff page expected lang="en"`);
    }
    if (/<h1[^>]*>[^<]*[\u4e00-\u9fff]/.test(html)) {
      errors.push(`${rel}: English auth handoff page must not render hardcoded Chinese H1`);
    }
    for (const [badMarker, label] of [
      ['googletagmanager.com', 'GA4 script'],
      ['id="oarchat-consent-banner"', 'cookie consent banner'],
      ['data-consent-mode=', 'consent mode attribute'],
      ['/_pulse/f.js', 'Pulse analytics script'],
      ['data-consent-free=', 'Pulse tracker tag'],
      ['data-oarchat-key=', 'Live Support widget script'],
    ]) {
      if (html.includes(badMarker)) {
        errors.push(`${rel}: noindex auth handoff route must not embed ${label} (${badMarker})`);
      }
    }
    continue;
  }

  publicCount++;
  const titleMatch = html.match(/<title>([^<]+)<\/title>/i);
  if (!titleMatch) {
    errors.push(`${rel}: missing <title>`);
  } else {
    const t = titleMatch[1].replace(/&amp;/g, '&').trim();
    if (seenTitles.has(t)) {
      errors.push(`${rel}: duplicate <title> with ${seenTitles.get(t)}`);
    } else {
      seenTitles.set(t, rel);
    }
    const maxTitle = 64;
    if (t.length > maxTitle) {
      errors.push(`${rel}: <title> length ${t.length} exceeds SERP bound ${maxTitle} ("${t}")`);
    }
  }

  const descMatch = html.match(/<meta\s+name="description"\s+content="([^"]+)"/i);
  if (!descMatch || descMatch[1].length < 30) {
    errors.push(`${rel}: missing or too short meta description`);
  } else {
    const d = descMatch[1].replace(/&amp;/g, '&').trim();
    const maxDesc = 162;
    if (d.length > maxDesc) {
      errors.push(`${rel}: meta description length ${d.length} exceeds SERP bound ${maxDesc}`);
    }
  }

  if (!/<link\s+rel="canonical"\s+href="https?:\/\/[^"]+"/i.test(html)) {
    errors.push(`${rel}: missing canonical link`);
  }
  if (!html.includes('hreflang="en"') || !html.includes('hreflang="x-default"')) {
    errors.push(`${rel}: missing English hreflang links`);
  }
  if (html.includes('hreflang="zh-Hans"') || html.includes('og-image-zh.png') || html.includes('locale-suggest-bar')) {
    errors.push(`${rel}: must not emit legacy zh-Hans hreflang, og-image-zh.png, or locale-suggest-bar`);
  }
  if (/[\u4e00-\u9fff]/.test(html)) {
    const sample = (html.match(/[\u4e00-\u9fff]+/g) || []).slice(0, 5).join(', ');
    errors.push(`${rel}: pure English public HTML must not contain stray CJK text (found: ${sample})`);
  }
  if (html.includes('/zh/')) {
    errors.push(`${rel}: pure English public HTML must not contain legacy /zh/ links or scripts`);
  }
  for (const [label, re] of [
    ['"0 AI" / "Zero AI App" claim', /\b(0\s*AI|Zero\s+AI\s+App|Zero\s+AI\s+bloat)\b/i],
    ['stale macOS 12 minimum OS', /\bmacOS\s+12(\.\d+)?\+/i],
    ['stale Windows 10 1809 minimum OS', /Windows\s+10\s*\(?(1809)\)?/i],
    ['stale iOS 16 minimum OS', /\biOS\s+16(\.\d+)?\+/i],
    ['stale 98% code share claim', /\b98%\s+(shared|code)/i],
    ['stale 380ms cold start', /~?380\s*ms\s+cold/i],
    ['outdated Twist Jan 2027 sunset date', STALE_TWIST_JAN_2027_RE],
  ]) {
    if (re.test(html)) {
      errors.push(`${rel}: contains forbidden/stale copy (${label})`);
    }
  }
  if (rel === 'pricing/index.html' && !html.includes('verdict-box')) {
    errors.push('pricing/index.html: missing GEO Direct Answer / verdict-box summary block');
  }
  if (rel === 'security/index.html' && !/CLOUD Act/i.test(html)) {
    errors.push('security/index.html: missing US CLOUD Act mitigation coverage');
  }
  if (/<h2[^>]*id="oarchat-consent-modal-title"/i.test(html)) {
    errors.push(`${rel}: ConsentBanner modal title must use <p>, not <h2>`);
  }
  for (const imgMatch of html.matchAll(/<img\b([^>]*)>/gi)) {
    const attrs = imgMatch[1];
    const altVal = attrs.match(/\balt="([^"]*)"/i);
    if (!altVal || !altVal[1].trim()) {
      errors.push(`${rel}: <img> missing non-empty alt attribute (${imgMatch[0].slice(0, 120)})`);
    }
  }
  if (!html.includes('rel="alternate" type="text/markdown"')) {
    errors.push(`${rel}: missing Markdown alternate link for GEO/AgentReady`);
  }
  if (!html.includes('rel="alternate" type="text/plain"')) {
    errors.push(`${rel}: missing llms.txt discovery link`);
  }
  if (!html.includes('rel="api-catalog"')) {
    errors.push(`${rel}: missing RFC 9727 rel="api-catalog" discovery link`);
  }
  if (!html.includes('rel="service-desc"')) {
    errors.push(`${rel}: missing rel="service-desc" OpenAPI discovery link`);
  }
  if (!html.includes('rel="alternate" type="application/json"')) {
    errors.push(`${rel}: missing JSON catalog alternate link`);
  }
  if (!html.includes('rel="alternate" type="application/rss+xml"')) {
    errors.push(`${rel}: missing RSS 2.0 discovery link`);
  }
  if (!html.includes('window.oarchatTrack')) {
    errors.push(`${rel}: missing privacy-first conversion tracker hook`);
  }
  if (!html.includes('modelContext.registerTool') || !html.includes("name: 'open_oarchat_web_client'")) {
    errors.push(`${rel}: missing WebMCP tool registration`);
  }
  if (!html.includes('class="skip-link"')) {
    errors.push(`${rel}: missing accessible skip-link`);
  }
  if (!html.includes('og-image.png')) {
    errors.push(`${rel}: expected og-image.png`);
  }

  // Verify accessible form inputs/selects have name= and explicit label/aria-label
  const labelForIds = new Set();
  for (const m of html.matchAll(/<label\b[^>]*\bfor="([^"]+)"/gi)) {
    labelForIds.add(m[1]);
  }
  for (const m of html.matchAll(/<(input|select|textarea)\b([^>]*)>/gi)) {
    const attrs = m[2];
    if (!/\bname="[^"]+"/i.test(attrs)) {
      errors.push(`${rel}: <${m[1]}> missing name attribute for agent/form readiness`);
    }
    const idMatch = attrs.match(/\bid="([^"]+)"/i);
    const hasAriaLabel = /\baria-label="[^"]+"/i.test(attrs);
    if (!hasAriaLabel && (!idMatch || !labelForIds.has(idMatch[1]))) {
      errors.push(`${rel}: <${m[1]}> missing explicit <label for> or aria-label`);
    }
  }

  const ldMatch = html.match(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/i);
  if (!ldMatch) {
    errors.push(`${rel}: missing JSON-LD structured data`);
  } else {
    const parsed = JSON.parse(ldMatch[1]);
    const types = (parsed['@graph'] || []).map((n) => n['@type']);
    if (!types.includes('WebPage')) {
      errors.push(`${rel}: JSON-LD @graph missing WebPage node`);
    }
    const wp = (parsed['@graph'] || []).find((n) => n['@type'] === 'WebPage');
    if (!wp || !wp.speakable) {
      errors.push(`${rel}: JSON-LD WebPage missing speakable specification`);
    }
  }

  const h1Count = (html.match(/<h1[\s>]/gi) || []).length;
  if (h1Count !== 1) {
    errors.push(`${rel}: expected exactly 1 <h1>, found ${h1Count}`);
  }
}

if (publicCount !== 27) {
  errors.push(`Expected exactly 27 English public HTML pages, found ${publicCount}`);
}
if (authCount !== 6) {
  errors.push(`Expected 6 English auth handoff HTML pages, found ${authCount}`);
}

// Verify Cloudflare Pages Edge 301 Redirect + Markdown Content Negotiation middleware
const middlewarePath = path.resolve(siteRoot, 'functions/_middleware.js');
if (!fs.existsSync(middlewarePath)) {
  errors.push('Missing functions/_middleware.js for AgentReady Accept: text/markdown negotiation');
} else {
  const mw = await import(pathToFileURL(middlewarePath).href);
  if (mw.prefersMarkdown('text/markdown') !== true) {
    errors.push('middleware prefersMarkdown("text/markdown") expected true');
  }
  if (mw.prefersMarkdown('text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8') !== false) {
    errors.push('middleware prefersMarkdown(browser Accept) expected false');
  }
  if (mw.prefersMarkdown('text/markdown;q=1.0, text/html;q=0.8') !== true) {
    errors.push('middleware prefersMarkdown(md q=1.0 > html q=0.8) expected true');
  }
  if (mw.prefersMarkdown('text/html;q=0.9, text/markdown;q=0.5') !== false) {
    errors.push('middleware prefersMarkdown(html q=0.9 > md q=0.5) expected false');
  }
  if (mw.resolveMarkdownAssetPath('/') !== '/index.md') {
    errors.push('middleware resolveMarkdownAssetPath("/") expected /index.md');
  }
  if (mw.resolveMarkdownAssetPath('/download/') !== '/download.md') {
    errors.push('middleware resolveMarkdownAssetPath("/download/") expected /download.md');
  }
  if (mw.resolveMarkdownAssetPath('/pricing/') !== '/pricing.md') {
    errors.push('middleware resolveMarkdownAssetPath("/pricing/") expected /pricing.md');
  }
  if (mw.resolveMarkdownAssetPath('/tools/slack-cost-calculator/') !== '/tools/slack-cost-calculator.md') {
    errors.push('middleware resolveMarkdownAssetPath("/tools/slack-cost-calculator/") mismatch');
  }
  if (mw.resolveMarkdownAssetPath('/privacy/') !== '/privacy.md') {
    errors.push('middleware resolveMarkdownAssetPath("/privacy/") expected /privacy.md');
  }
  if (mw.resolveMarkdownAssetPath('/dpa/') !== '/dpa.md') {
    errors.push('middleware resolveMarkdownAssetPath("/dpa/") expected /dpa.md');
  }
  if (mw.resolveMarkdownAssetPath('/changelog/') !== '/changelog.md') {
    errors.push('middleware resolveMarkdownAssetPath("/changelog/") expected /changelog.md');
  }
  for (const [routePath, expectedMd] of [
    ['/compare/pumble/', '/compare/pumble.md'],
    ['/compare/campfire/', '/compare/campfire.md'],
    ['/guides/twist-alternatives-2027/', '/guides/twist-alternatives-2027.md'],
    ['/guides/slack-guest-pricing-for-agencies/', '/guides/slack-guest-pricing-for-agencies.md'],
    ['/guides/slack-alternatives-for-nonprofits/', '/guides/slack-alternatives-for-nonprofits.md'],
  ]) {
    if (mw.resolveMarkdownAssetPath(routePath) !== expectedMd) {
      errors.push(`middleware resolveMarkdownAssetPath("${routePath}") expected ${expectedMd}`);
    }
  }
  if (mw.resolveMarkdownAssetPath('/verify/') !== null) {
    errors.push('middleware must not negotiate Markdown for /verify/ auth pages');
  }

  const mockAssets = {
    async fetch(req) {
      const p = new URL(req.url).pathname.replace(/^\/+/, '');
      const full = path.join(distDir, p);
      if (!fs.existsSync(full)) return new Response('Not Found', { status: 404 });
      return new Response(fs.readFileSync(full, 'utf8'), {
        status: 200,
        headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
      });
    },
  };

  // Verify permanent 301 redirect from legacy /zh and /zh/* routes (preserving query strings)
  for (const [legacyUrl, expectedLoc] of [
    ['https://oarchat.com/zh', 'https://oarchat.com/'],
    ['https://oarchat.com/zh/', 'https://oarchat.com/'],
    ['https://oarchat.com/zh/pricing/?utm=test', 'https://oarchat.com/pricing/?utm=test'],
    ['https://oarchat.com/zh/compare/mattermost/', 'https://oarchat.com/compare/mattermost/'],
    ['https://oarchat.com/zh/invite/?code=ABC', 'https://oarchat.com/invite/?code=ABC'],
  ]) {
    const redirRes = await mw.onRequest({
      request: new Request(legacyUrl, { headers: { Accept: 'text/html' } }),
      env: { ASSETS: mockAssets },
      next: async () => new Response('Should not reach next()', { status: 200 }),
    });
    if (redirRes.status !== 301 || redirRes.headers.get('Location') !== expectedLoc) {
      errors.push(`middleware /zh redirect for ${legacyUrl} expected 301 -> ${expectedLoc}, got ${redirRes.status} -> ${redirRes.headers.get('Location')}`);
    }
  }

  // S7-1 regression: /zh//* and /zh/\* must collapse leading slashes/backslashes and never redirect off-origin
  for (const [evilUrl, expectedSafeLoc] of [
    ['https://oarchat.com/zh//evil.example/path?x=1', 'https://oarchat.com/evil.example/path?x=1'],
    ['https://oarchat.com/zh/\\evil.example', 'https://oarchat.com/evil.example'],
    ['https://oarchat.com/zh///\\\\evil.example/a?b=2', 'https://oarchat.com/evil.example/a?b=2'],
  ]) {
    const evilParsed = new URL(evilUrl);
    const resolved = mw.resolveZhRedirect(evilParsed);
    if (!resolved || new URL(resolved).origin !== 'https://oarchat.com' || resolved !== expectedSafeLoc) {
      errors.push(`middleware resolveZhRedirect(${evilUrl}) must stay same-origin -> ${expectedSafeLoc}, got ${resolved}`);
    }
    const redirRes = await mw.onRequest({
      request: new Request(evilUrl, { headers: { Accept: 'text/html' } }),
      env: { ASSETS: mockAssets },
      next: async () => new Response('Should not reach next()', { status: 200 }),
    });
    const loc = redirRes.headers.get('Location');
    if (redirRes.status !== 301 || !loc || new URL(loc).origin !== 'https://oarchat.com' || loc !== expectedSafeLoc) {
      errors.push(`middleware onRequest open-redirect guard for ${evilUrl} expected 301 -> ${expectedSafeLoc}, got ${redirRes.status} -> ${loc}`);
    }
  }

  const mdRes = await mw.onRequest({
    request: new Request('https://oarchat.com/pricing/', {
      headers: { Accept: 'text/markdown' },
    }),
    env: { ASSETS: mockAssets },
    next: async () => new Response('<html></html>', { status: 200 }),
  });

  if (
    mdRes.status !== 200 ||
    !mdRes.headers.get('Content-Type')?.includes('text/markdown') ||
    mdRes.headers.get('Vary') !== 'Accept' ||
    !(Number(mdRes.headers.get('x-markdown-tokens')) > 100) ||
    !mdRes.headers.get('Content-Signal')?.includes('ai-input=yes') ||
    !mdRes.headers.get('Link')?.includes('rel="api-catalog"')
  ) {
    errors.push('middleware onRequest(Accept: text/markdown) failed AgentReady header assertions');
  }

  const htmlRes = await mw.onRequest({
    request: new Request('https://oarchat.com/', {
      headers: { Accept: 'text/html,application/xhtml+xml' },
    }),
    env: { ASSETS: mockAssets },
    next: async () =>
      new Response('<!doctype html><html lang="en" data-consent-mode="opt-in"></html>', {
        status: 200,
        headers: { 'Content-Type': 'text/html; charset=utf-8' },
      }),
  });

  if (
    htmlRes.status !== 200 ||
    !htmlRes.headers.get('Content-Type')?.includes('text/html') ||
    htmlRes.headers.get('Vary') !== 'Accept' ||
    htmlRes.headers.get('X-OarChat-Consent-Mode') !== 'opt-in' ||
    !htmlRes.headers.get('Cache-Control')?.includes('private') ||
    !htmlRes.headers.get('Link')?.includes('rel="alternate"; type="text/markdown"')
  ) {
    errors.push('middleware onRequest(Accept: text/html, missing geo) failed fail-closed opt-in/Link assertions');
  }

  // Regional consent mode matrix assertions (strict opt-in vs default-collect opt-out)
  const mustOptIn = [
    { label: 'Germany (EU)', cf: { country: 'DE', isEUCountry: '1' } },
    { label: 'Norway (EEA)', cf: { country: 'NO' } },
    { label: 'United Kingdom', cf: { country: 'GB' } },
    { label: 'Switzerland', cf: { country: 'CH' } },
    { label: 'Canada Quebec (Law 25)', cf: { country: 'CA', regionCode: 'QC' } },
    { label: 'Canada unknown province (fail-closed)', cf: { country: 'CA' } },
    { label: 'China (PIPL)', cf: { country: 'CN' } },
    { label: 'South Korea (PIPA)', cf: { country: 'KR' } },
    { label: 'Brazil (LGPD)', cf: { country: 'BR' } },
    { label: 'India (DPDP)', cf: { country: 'IN' } },
    { label: 'Tor exit (T1)', cf: { country: 'T1' } },
    { label: 'Unknown (XX)', cf: { country: 'XX' } },
    { label: 'Missing cf', cf: undefined },
  ];
  for (const tc of mustOptIn) {
    if (mw.resolveConsentMode(tc.cf) !== 'opt-in') {
      errors.push(`middleware resolveConsentMode(${tc.label}) must fail-safe to opt-in`);
    }
  }
  const mustOptOut = [
    { label: 'United States', cf: { country: 'US', regionCode: 'CA' } },
    { label: 'Singapore', cf: { country: 'SG' } },
    { label: 'Japan', cf: { country: 'JP' } },
    { label: 'Hong Kong', cf: { country: 'HK' } },
    { label: 'Taiwan', cf: { country: 'TW' } },
    { label: 'Australia', cf: { country: 'AU' } },
    { label: 'New Zealand', cf: { country: 'NZ' } },
    { label: 'Canada Ontario', cf: { country: 'CA', regionCode: 'ON' } },
  ];
  for (const tc of mustOptOut) {
    if (mw.resolveConsentMode(tc.cf) !== 'opt-out') {
      errors.push(`middleware resolveConsentMode(${tc.label}) expected opt-out`);
    }
  }

  // Verify middleware rewrites data-consent-mode="opt-out" for US visitors and preserves opt-in for EU visitors
  const usReq = new Request('https://oarchat.com/', {
    headers: { Accept: 'text/html,application/xhtml+xml', 'CF-IPCountry': 'US' },
  });
  const usRes = await mw.onRequest({
    request: usReq,
    env: { ASSETS: mockAssets },
    next: async () =>
      new Response('<!doctype html><html lang="en" data-consent-mode="opt-in"></html>', {
        status: 200,
        headers: { 'Content-Type': 'text/html; charset=utf-8' },
      }),
  });
  const usBody = await usRes.text();
  if (usRes.headers.get('X-OarChat-Consent-Mode') !== 'opt-out' || !usBody.includes('data-consent-mode="opt-out"')) {
    errors.push('middleware onRequest(US) failed to inject data-consent-mode="opt-out"');
  }

  const deReq = new Request('https://oarchat.com/', {
    headers: { Accept: 'text/html,application/xhtml+xml', 'CF-IPCountry': 'DE' },
  });
  const deRes = await mw.onRequest({
    request: deReq,
    env: { ASSETS: mockAssets },
    next: async () =>
      new Response('<!doctype html><html lang="en" data-consent-mode="opt-in"></html>', {
        status: 200,
        headers: { 'Content-Type': 'text/html; charset=utf-8' },
      }),
  });
  const deBody = await deRes.text();
  if (deRes.headers.get('X-OarChat-Consent-Mode') !== 'opt-in' || !deBody.includes('data-consent-mode="opt-in"')) {
    errors.push('middleware onRequest(DE) must preserve data-consent-mode="opt-in"');
  }
}

// Runtime behavioral gate for DownloadView.astro & DownloadSection.astro:
// verifies Linux ARM64 never falls back to x64 and per-platform versions never drift.
function extractDownloadInlineScript(html, marker) {
  for (const m of html.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/gi)) {
    if (m[1].includes(marker)) return m[1];
  }
  return null;
}

function makeMockDomFromHtml(html) {
  const attrRe = /([a-zA-Z0-9_-]+)(?:="([^"]*)")?/g;
  const stack = [];
  const allEls = [];

  function makeEl(tag, rawAttrs) {
    const attrs = new Map();
    for (const am of rawAttrs.matchAll(attrRe)) {
      if (am[1]) attrs.set(am[1], am[2] ?? '');
    }
    const clsSet = new Set((attrs.get('class') || '').split(/\s+/).filter(Boolean));
    const el = {
      tag: tag.toLowerCase(),
      id: attrs.get('id') || '',
      attrs,
      hidden: attrs.has('hidden'),
      textContent: '',
      children: [],
      classList: {
        add(c) { clsSet.add(c); },
        remove(c) { clsSet.delete(c); },
        contains(c) { return clsSet.has(c); },
      },
      getAttribute(k) { return attrs.has(k) ? attrs.get(k) : null; },
      setAttribute(k, v) { attrs.set(k, String(v)); if (k === 'id') this.id = String(v); },
      removeAttribute(k) { attrs.delete(k); },
      addEventListener() {},
      matches(sel) {
        if (sel.startsWith('#')) return this.id === sel.slice(1);
        if (sel === '.dl-arch-row.is-primary-arch') {
          return this.classList.contains('dl-arch-row') && this.classList.contains('is-primary-arch');
        }
        const eq = sel.match(/^\[([a-z0-9_-]+)="([^"]*)"\]$/i);
        if (eq) return this.attrs.get(eq[1]) === eq[2];
        const bare = sel.match(/^\[([a-z0-9_-]+)\]$/i);
        if (bare) return this.attrs.has(bare[1]);
        return false;
      },
      querySelectorAll(sel) {
        const out = [];
        const visit = (n) => {
          for (const ch of n.children) {
            if (ch.matches(sel)) out.push(ch);
            visit(ch);
          }
        };
        visit(this);
        return out;
      },
      querySelector(sel) { return this.querySelectorAll(sel)[0] || null; },
    };
    return el;
  }

  const voidTags = new Set(['area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'param', 'source', 'track', 'wbr', 'path', 'circle', 'rect', 'line', 'polyline', 'polygon']);
  const root = makeEl('document', '');
  stack.push(root);

  const tokenRe = /<\/([a-z0-9-]+)>|<([a-z0-9-]+)\b([^>]*?)>|([^<]+)/gi;
  for (const tm of html.matchAll(tokenRe)) {
    if (tm[1]) {
      const closing = tm[1].toLowerCase();
      for (let i = stack.length - 1; i > 0; i--) {
        if (stack[i].tag === closing) {
          stack.length = i;
          break;
        }
      }
    } else if (tm[2]) {
      const tag = tm[2].toLowerCase();
      const rawAttrs = tm[3] || '';
      const selfClosing = rawAttrs.trimEnd().endsWith('/') || voidTags.has(tag);
      const el = makeEl(tag, rawAttrs);
      stack[stack.length - 1].children.push(el);
      allEls.push(el);
      if (!selfClosing) stack.push(el);
    } else if (tm[4]) {
      const cur = stack[stack.length - 1];
      if (cur) cur.textContent += tm[4];
    }
  }

  return {
    getElementById(id) { return allEls.find((e) => e.id === id) || null; },
    querySelectorAll(sel) { return allEls.filter((e) => e.matches(sel)); },
    querySelector(sel) { return allEls.find((e) => e.matches(sel)) || null; },
  };
}

async function runDownloadScript(html, marker, { ua, platform, maxTouchPoints = 0, highEntropyArch = null, fetchPayload = null, fetchError = false }) {
  const script = extractDownloadInlineScript(html, marker);
  if (!script) throw new Error(`Missing inline download script matching ${marker}`);
  const document = makeMockDomFromHtml(html);
  const storage = new Map();
  const pending = [];
  const navigator = {
    userAgent: ua,
    platform,
    maxTouchPoints,
    userAgentData: highEntropyArch
      ? {
          getHighEntropyValues() {
            const p = Promise.resolve({ architecture: highEntropyArch });
            pending.push(p);
            return p;
          },
        }
      : undefined,
  };
  const fetchFn = () => {
    const p = fetchError
      ? Promise.reject(new Error('network down'))
      : Promise.resolve({ ok: Boolean(fetchPayload), json: async () => fetchPayload });
    pending.push(p);
    return p;
  };
  const sandbox = {
    document,
    navigator,
    sessionStorage: {
      getItem: (k) => (storage.has(k) ? storage.get(k) : null),
      setItem: (k, v) => storage.set(k, String(v)),
    },
    fetch: fetchFn,
    Date,
    Object,
    Array,
    String,
    Number,
    JSON,
    RegExp,
    URL,
    setTimeout,
  };
  vm.runInNewContext(script, sandbox);
  await Promise.allSettled(pending);
  // Drain microtasks for chained `.then(...)` handlers
  for (let i = 0; i < 6; i++) await Promise.resolve();
  return document;
}

const dlEnHtml = fs.readFileSync(path.join(distDir, 'download/index.html'), 'utf8');
const homeEnHtml = fs.readFileSync(path.join(distDir, 'index.html'), 'utf8');

const downloadsSrc = fs.readFileSync(path.join(distDir, '../src/data/downloads.ts'), 'utf8');
const ssrVerMatch = downloadsSrc.match(/export const LATEST_VERSION = '(\d+)\.(\d+)\.(\d+)';/);
const ssrVer = ssrVerMatch ? `${ssrVerMatch[1]}.${ssrVerMatch[2]}.${ssrVerMatch[3]}` : '1.0.3';
const ssrTag = `v${ssrVer}`;
const nextVer = ssrVerMatch ? `${ssrVerMatch[1]}.${ssrVerMatch[2]}.${Number(ssrVerMatch[3]) + 1}` : '1.0.4';
const nextTag = `v${nextVer}`;
const next2Ver = ssrVerMatch ? `${ssrVerMatch[1]}.${ssrVerMatch[2]}.${Number(ssrVerMatch[3]) + 2}` : '1.0.5';
const next2Tag = `v${next2Ver}`;

const desktopOnlyNext = [
  {
    tag_name: nextTag,
    draft: false,
    prerelease: false,
    published_at: '2026-12-28T00:00:00Z',
    assets: [
      { name: `OarChat-${nextVer}-macos-arm64.dmg`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${nextTag}/OarChat-${nextVer}-macos-arm64.dmg`, size: 26600000 },
      { name: `OarChat-${nextVer}-macos-x86_64.dmg`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${nextTag}/OarChat-${nextVer}-macos-x86_64.dmg`, size: 29000000 },
      { name: `OarChat-${nextVer}-windows-x86_64.zip`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${nextTag}/OarChat-${nextVer}-windows-x86_64.zip`, size: 40300000 },
      { name: `OarChat-${nextVer}-linux-x86_64.tar.gz`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${nextTag}/OarChat-${nextVer}-linux-x86_64.tar.gz`, size: 27100000 },
    ],
  },
];

const fullNextWithLinuxArm64AndApk = [
  {
    tag_name: nextTag,
    draft: false,
    prerelease: false,
    published_at: '2026-12-28T00:00:00Z',
    assets: [
      ...desktopOnlyNext[0].assets,
      { name: `OarChat-${nextVer}-linux-aarch64.tar.gz`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${nextTag}/OarChat-${nextVer}-linux-aarch64.tar.gz`, size: 25500000 },
      { name: `OarChat-${nextTag}-android.apk`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${nextTag}/OarChat-${nextTag}-android.apk`, size: 45900000 },
    ],
  },
];

const multiReleaseSplit = [
  {
    tag_name: next2Tag,
    draft: false,
    prerelease: false,
    published_at: '2026-12-30T00:00:00Z',
    assets: [
      { name: `OarChat-${next2Ver}-macos-arm64.dmg`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${next2Tag}/OarChat-${next2Ver}-macos-arm64.dmg`, size: 26600000 },
      { name: `OarChat-${next2Ver}-macos-x86_64.dmg`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${next2Tag}/OarChat-${next2Ver}-macos-x86_64.dmg`, size: 29000000 },
      { name: `OarChat-${next2Ver}-windows-x86_64.zip`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${next2Tag}/OarChat-${next2Ver}-windows-x86_64.zip`, size: 40300000 },
      { name: `OarChat-${next2Ver}-linux-x86_64.tar.gz`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${next2Tag}/OarChat-${next2Ver}-linux-x86_64.tar.gz`, size: 27100000 },
    ],
  },
  fullNextWithLinuxArm64AndApk[0],
];

// 1. Linux ARM64 when API fails: must use SSR aarch64 direct build (never x64)
for (const [label, html] of [['EN', dlEnHtml]]) {
  const doc = await runDownloadScript(html, 'oarchat-gh-releases-v3', {
    ua: 'Mozilla/5.0 (X11; Linux aarch64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36',
    platform: 'Linux aarch64',
    fetchError: true,
  });
  const btn = doc.getElementById('dl-hero-primary-btn');
  const note = doc.getElementById('dl-hero-status-note');
  const armStatus = doc.querySelector('[data-dl-status="linux-arm64"]');
  if (!btn?.getAttribute('href')?.includes(`OarChat-${ssrVer}-linux-aarch64.tar.gz`)) {
    errors.push(`DownloadView (${label}) Linux ARM64 offline must link directly to ${ssrTag} aarch64, got ${btn?.getAttribute('href')}`);
  }
  if (!note?.hidden || !armStatus?.hidden) {
    errors.push(`DownloadView (${label}) Linux ARM64 published build must keep upcoming note/status hidden`);
  }
}

// 2. Linux ARM64 via Chromium frozen x86_64 UA + userAgentData.architecture === 'arm' with x64-only nextTag: must stay on SSR aarch64, never fall back to nextTag x64
{
  const doc = await runDownloadScript(dlEnHtml, 'oarchat-gh-releases-v3', {
    ua: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36',
    platform: 'Linux x86_64',
    highEntropyArch: 'arm',
    fetchPayload: desktopOnlyNext,
  });
  const btn = doc.getElementById('dl-hero-primary-btn');
  const meta = doc.getElementById('dl-hero-meta');
  if (!btn?.getAttribute('href')?.includes(`OarChat-${ssrVer}-linux-aarch64.tar.gz`) || meta?.textContent !== ssrTag) {
    errors.push(`DownloadView Linux ARM64 (via userAgentData) must stay on ${ssrTag} aarch64 and not fall back to x64, got ${btn?.getAttribute('href')} (${meta?.textContent})`);
  }
}

// 3. Linux ARM64 once GitHub Release nextTag publishes linux-aarch64 artifact
{
  const doc = await runDownloadScript(dlEnHtml, 'oarchat-gh-releases-v3', {
    ua: 'Mozilla/5.0 (X11; Linux aarch64) AppleWebKit/537.36',
    platform: 'Linux aarch64',
    fetchPayload: fullNextWithLinuxArm64AndApk,
  });
  const btn = doc.getElementById('dl-hero-primary-btn');
  const meta = doc.getElementById('dl-hero-meta');
  const note = doc.getElementById('dl-hero-status-note');
  const armStatus = doc.querySelector('[data-dl-status="linux-arm64"]');
  if (!btn?.getAttribute('href')?.includes(`OarChat-${nextVer}-linux-aarch64.tar.gz`)) {
    errors.push(`DownloadView Linux ARM64 published ${nextTag} should link directly to aarch64 asset, got ${btn?.getAttribute('href')}`);
  }
  if (meta?.textContent !== nextTag || !note?.hidden || !armStatus?.hidden) {
    errors.push('DownloadView Linux ARM64 published state did not update meta/note/status cleanly');
  }
}

// 4. Split desktop nextTag (no APK) + Android ssrTag on DownloadView (EN)
for (const [label, html] of [['EN', dlEnHtml]]) {
  const doc = await runDownloadScript(html, 'oarchat-gh-releases-v3', {
    ua: 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 Mobile Safari/537.36',
    platform: 'Linux armv8l',
    fetchPayload: desktopOnlyNext,
  });
  const heroMeta = doc.getElementById('dl-hero-meta')?.textContent;
  const androidVer = doc.querySelector('[data-dl-platform-ver="android"]')?.textContent;
  const macVer = doc.querySelector('[data-dl-platform-ver="macos"]')?.textContent;
  const mastheadVer = doc.querySelector('[data-dl-masthead-ver]')?.textContent || '';
  const apkHref = doc.querySelector('[data-dl-asset="android-apk"]')?.getAttribute('href') || '';
  if (heroMeta !== ssrTag || androidVer !== ssrTag || !apkHref.includes(ssrTag)) {
    errors.push(`DownloadView (${label}) Android must stay at ${ssrTag} when ${nextTag} has no APK (hero=${heroMeta}, card=${androidVer}, href=${apkHref})`);
  }
  if (macVer !== nextTag) {
    errors.push(`DownloadView (${label}) macOS card expected ${nextTag}, got ${macVer}`);
  }
  if (!mastheadVer.includes(nextTag) || !mastheadVer.includes(ssrTag)) {
    errors.push(`DownloadView (${label}) masthead must reflect both desktop ${nextTag} and Android ${ssrTag}, got "${mastheadVer}"`);
  }
}

// 5. Multi-release split (next2Tag desktop-only + nextTag with APK) resolves newest available per platform
{
  const doc = await runDownloadScript(dlEnHtml, 'oarchat-gh-releases-v3', {
    ua: 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 Mobile Safari/537.36',
    platform: 'Linux armv8l',
    fetchPayload: multiReleaseSplit,
  });
  const macVer = doc.querySelector('[data-dl-platform-ver="macos"]')?.textContent;
  const androidVer = doc.querySelector('[data-dl-platform-ver="android"]')?.textContent;
  const apkHref = doc.querySelector('[data-dl-asset="android-apk"]')?.getAttribute('href') || '';
  if (macVer !== next2Tag || androidVer !== nextTag || !apkHref.includes(nextTag)) {
    errors.push(`DownloadView multi-release split failed (mac=${macVer}, android=${androidVer}, apk=${apkHref})`);
  }
}

// 6. Split release on homepage DownloadSection (EN)
for (const [label, html] of [['EN', homeEnHtml]]) {
  const doc = await runDownloadScript(html, 'oarchat-gh-releases-v3', {
    ua: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)',
    platform: 'MacIntel',
    fetchPayload: desktopOnlyNext,
  });
  const badge = doc.querySelector('[data-dl-version-badge]')?.textContent || '';
  const macVer = doc.querySelector('[data-dl-platform-ver="macos"]')?.textContent;
  const androidVer = doc.querySelector('[data-dl-platform-ver="android"]')?.textContent;
  const apkHref = doc.querySelector('[data-dl-asset="android-apk"]')?.getAttribute('href') || '';
  if (macVer !== nextTag || androidVer !== ssrTag || !apkHref.includes(ssrTag)) {
    errors.push(`DownloadSection (${label}) split release version mismatch (mac=${macVer}, android=${androidVer}, apk=${apkHref})`);
  }
  if (!badge.includes(nextTag) || !badge.includes(ssrTag)) {
    errors.push(`DownloadSection (${label}) header badge must show both desktop ${nextTag} and Android ${ssrTag}, got "${badge}"`);
  }
}

// 7. Unified release (nextTag desktop + APK) shows single clean nextTag everywhere
{
  const doc = await runDownloadScript(homeEnHtml, 'oarchat-gh-releases-v3', {
    ua: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)',
    platform: 'MacIntel',
    fetchPayload: fullNextWithLinuxArm64AndApk,
  });
  const badge = doc.querySelector('[data-dl-version-badge]')?.textContent;
  const androidVer = doc.querySelector('[data-dl-platform-ver="android"]')?.textContent;
  if (badge !== nextTag || androidVer !== nextTag) {
    errors.push(`DownloadSection unified ${nextTag} expected single ${nextTag} badge & android card (badge=${badge}, android=${androidVer})`);
  }
}

// 7b. Windows native -setup.exe takes priority over updater .zip while portable .zip link stays .zip
{
  const winSetupRelease = [
    {
      tag_name: nextTag,
      draft: false,
      prerelease: false,
      published_at: '2026-12-28T00:00:00Z',
      assets: [
        { name: `OarChat-${nextVer}-windows-x86_64.zip`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${nextTag}/OarChat-${nextVer}-windows-x86_64.zip`, size: 40300000 },
        { name: `OarChat-${nextVer}-windows-x86_64-setup.exe`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${nextTag}/OarChat-${nextVer}-windows-x86_64-setup.exe`, size: 28200000 },
        { name: `OarChat-${nextVer}-windows-aarch64.zip`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${nextTag}/OarChat-${nextVer}-windows-aarch64.zip`, size: 38700000 },
        { name: `OarChat-${nextVer}-windows-aarch64-setup.exe`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${nextTag}/OarChat-${nextVer}-windows-aarch64-setup.exe`, size: 27100000 },
      ],
    },
  ];
  const dlDoc = await runDownloadScript(dlEnHtml, 'oarchat-gh-releases-v3', {
    ua: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36',
    platform: 'Win32',
    fetchPayload: winSetupRelease,
  });
  const heroHref = dlDoc.getElementById('dl-hero-primary-btn')?.getAttribute('href') || '';
  const x64Href = dlDoc.querySelector('[data-dl-asset="windows-x64"]')?.getAttribute('href') || '';
  const armHref = dlDoc.querySelector('[data-dl-asset="windows-arm64"]')?.getAttribute('href') || '';
  const portableHref = dlDoc.querySelector('[data-dl-asset="windows-x64-portable"]')?.getAttribute('href') || '';
  if (!heroHref.endsWith(`OarChat-${nextVer}-windows-x86_64-setup.exe`) || !x64Href.endsWith(`OarChat-${nextVer}-windows-x86_64-setup.exe`)) {
    errors.push(`DownloadView Windows x64 must prefer -setup.exe over .zip (hero=${heroHref}, x64=${x64Href})`);
  }
  if (!armHref.endsWith(`OarChat-${nextVer}-windows-aarch64-setup.exe`)) {
    errors.push(`DownloadView Windows ARM64 must prefer -setup.exe over .zip (arm64=${armHref})`);
  }
  if (!portableHref.endsWith(`OarChat-${nextVer}-windows-x86_64.zip`)) {
    errors.push(`DownloadView Windows portable link must keep .zip (portable=${portableHref})`);
  }
  const homeDoc = await runDownloadScript(homeEnHtml, 'oarchat-gh-releases-v3', {
    ua: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36',
    platform: 'Win32',
    fetchPayload: winSetupRelease,
  });
  const homeWinHref = homeDoc.querySelector('[data-dl-asset="windows-x64"]')?.getAttribute('href') || '';
  if (!homeWinHref.endsWith(`OarChat-${nextVer}-windows-x86_64-setup.exe`)) {
    errors.push(`DownloadSection Windows x64 must prefer -setup.exe over .zip (got=${homeWinHref})`);
  }
}

// 7b2. sanitizeReleaseDownloadUrl rejects non-github.com, wrong-repo, non-default-port, query/fragment,
//      Object.prototype hostname, and path-traversal browser_download_url values in both DownloadView & DownloadSection
{
  const maliciousReleases = [
    {
      tag_name: next2Tag,
      draft: false,
      prerelease: false,
      published_at: '2026-12-29T00:00:00Z',
      assets: [
        { name: `OarChat-${next2Ver}-macos-arm64.dmg`, browser_download_url: `https://objects.githubusercontent.com/attacker/OarChat-${next2Ver}-macos-arm64.dmg`, size: 26600000 },
        { name: `OarChat-${next2Ver}-macos-x86_64.dmg`, browser_download_url: `https://github.com/Attacker/OarChat/releases/download/${next2Tag}/OarChat-${next2Ver}-macos-x86_64.dmg`, size: 29000000 },
        { name: `OarChat-${next2Ver}-windows-x86_64-setup.exe`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${next2Tag}/OarChat-${next2Ver}-windows-x86_64-setup.exe?evil=1`, size: 28200000 },
        { name: `OarChat-${next2Ver}-windows-x86_64.zip`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${next2Tag}/OarChat-${next2Ver}-windows-x86_64.zip#frag`, size: 40300000 },
        { name: `OarChat-${next2Ver}-linux-x86_64.tar.gz`, browser_download_url: `https://github.com/OarChat/OarChat/releases/download/${next2Tag}/..%2f..%2fevil.tar.gz`, size: 27100000 },
        { name: `OarChat-${next2Ver}-linux-aarch64.tar.gz`, browser_download_url: `https://constructor/OarChat/OarChat/releases/download/${next2Tag}/OarChat-${next2Ver}-linux-aarch64.tar.gz`, size: 26100000 },
        { name: `OarChat-${next2Ver}-android-arm64.apk`, browser_download_url: `https://github.com:8443/OarChat/OarChat/releases/download/${next2Tag}/OarChat-${next2Ver}-android-arm64.apk`, size: 19500000 },
      ],
    },
  ];
  for (const [label, html] of [
    ['DownloadView', dlEnHtml],
    ['DownloadSection', homeEnHtml],
  ]) {
    const doc = await runDownloadScript(html, 'oarchat-gh-releases-v3', {
      ua: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36',
      platform: 'MacIntel',
      highEntropyArch: 'arm',
      fetchPayload: maliciousReleases,
    });
    const checkedEls = [
      doc.getElementById('dl-hero-primary-btn'),
      ...doc.querySelectorAll('[data-dl-asset]'),
    ].filter(Boolean);
    for (const el of checkedEls) {
      const href = el.getAttribute('href') || '';
      if (
        href.includes(next2Tag) ||
        href.includes('objects.githubusercontent.com') ||
        href.includes('/Attacker/') ||
        href.includes('?evil=1') ||
        href.includes('#frag') ||
        href.includes('%2f') ||
        href.includes('constructor') ||
        href.includes(':8443')
      ) {
        errors.push(`${label} failed to reject malicious browser_download_url: ${href}`);
      }
    }
  }
}

// 7c. Mobile store launch switch (MOBILE_STORE_STATUS) Hero CTA wiring on DownloadView
{
  const iosLive = /iosAppStoreLive:\s*true/.test(downloadsSrc);
  const playLive = /googlePlayLive:\s*true/.test(downloadsSrc);

  const iosDoc = await runDownloadScript(dlEnHtml, 'oarchat-gh-releases-v3', {
    ua: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_2 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148 Safari/604.1',
    platform: 'iPhone',
    maxTouchPoints: 5,
    fetchError: true,
  });
  const iosHref = iosDoc.getElementById('dl-hero-primary-btn')?.getAttribute('href') || '';
  const iosMeta = iosDoc.getElementById('dl-hero-meta')?.textContent || '';
  if (!iosLive && iosHref !== '#ios') {
    errors.push(`DownloadView iPhone Hero CTA must anchor to #ios while iosAppStoreLive=false, got ${iosHref}`);
  }
  if (!iosLive && !/review/i.test(iosMeta)) {
    errors.push(`DownloadView iPhone Hero meta must reflect In review while iosAppStoreLive=false, got "${iosMeta}"`);
  }
  if (iosLive && !iosHref.includes('apps.apple.com')) {
    errors.push(`DownloadView iPhone Hero CTA must point to App Store when iosAppStoreLive=true, got ${iosHref}`);
  }

  const androidDoc = await runDownloadScript(dlEnHtml, 'oarchat-gh-releases-v3', {
    ua: 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 Mobile Safari/537.36',
    platform: 'Linux armv8l',
    maxTouchPoints: 5,
    fetchError: true,
  });
  const androidHref = androidDoc.getElementById('dl-hero-primary-btn')?.getAttribute('href') || '';
  if (!playLive && !androidHref.includes('-android.apk')) {
    errors.push(`DownloadView Android Hero CTA must link to signed APK while googlePlayLive=false, got ${androidHref}`);
  }
  if (playLive && !androidHref.includes('play.google.com')) {
    errors.push(`DownloadView Android Hero CTA must link to Google Play when googlePlayLive=true, got ${androidHref}`);
  }
  if (!dlEnHtml.includes('mobileStores.iosAppStoreLive') || !dlEnHtml.includes('mobileStores.googlePlayLive')) {
    errors.push('DownloadView inline script missing MOBILE_STORE_STATUS Hero CTA switch wiring');
  }
}

// 8. IndexNow verification key file & GA4 Consent Mode v2 privacy gate
{
  const indexNowKey = 'f66add886a22d33030605495ce3e8f79';
  const keyFile = path.join(distDir, `${indexNowKey}.txt`);
  if (!fs.existsSync(keyFile) || fs.readFileSync(keyFile, 'utf8').trim() !== indexNowKey) {
    errors.push(`Missing or mismatched IndexNow verification key file: ${indexNowKey}.txt`);
  }

  // Static HTML must NEVER directly embed a third-party gtag/js script tag before opt-in consent
  if (homeEnHtml.includes('src="https://www.googletagmanager.com/gtag/js')) {
    errors.push('Static HTML must not load googletagmanager.com/gtag/js prior to explicit user consent');
  }

  const gaEnv = (process.env.PUBLIC_GA_MEASUREMENT_ID || '').trim();
  if (gaEnv) {
    for (const [label, html] of [['EN', homeEnHtml]]) {
      if (!html.includes('data-consent-mode="opt-in"')) {
        errors.push(`Home (${label}) missing fail-closed data-consent-mode="opt-in" attribute on <html>`);
      }
      if (!html.includes("ad_storage: 'denied'") || !html.includes("ad_personalization: 'denied'")) {
        errors.push(`Home (${label}) missing Google Consent Mode v2 ad-denied bootstrap`);
      }
      if (!html.includes('id="oarchat-consent-banner"') || !html.includes('id="oarchat-consent-modal"')) {
        errors.push(`Home (${label}) missing Quiet Precision ConsentBanner or Preferences modal`);
      }
      if (!html.includes('data-open-consent-prefs')) {
        errors.push(`Home (${label}) missing footer Cookie Settings trigger (GDPR Art. 7(3))`);
      }
      if (!html.includes(gaEnv)) {
        errors.push(`Home (${label}) missing configured PUBLIC_GA_MEASUREMENT_ID (${gaEnv})`);
      }
    }
    const verifyHtml = fs.readFileSync(path.join(distDir, 'verify/index.html'), 'utf8');
    if (
      verifyHtml.includes('id="oarchat-consent-banner"') ||
      verifyHtml.includes(gaEnv) ||
      verifyHtml.includes('data-consent-mode=')
    ) {
      errors.push('noindex auth page (/verify/) must not render GA4, consent mode, or cookie consent banner');
    }

    // Runtime behavioral verification of regional ConsentBanner.astro (EU opt-in vs US opt-out vs GPC vs opt-out revocation)
    const consentScript = extractDownloadInlineScript(homeEnHtml, 'oarchat-consent-banner');
    const bootstrapScript = extractDownloadInlineScript(homeEnHtml, 'wait_for_update: 500');
    if (!consentScript || !bootstrapScript) {
      errors.push('Missing Consent Mode v2 bootstrap or ConsentBanner inline script in Home EN');
    } else {
      const runConsentScenario = ({ mode, gpc = false, saved = null, initialCookies = '', initialStorage = {} }) => {
        const doc = makeMockDomFromHtml(homeEnHtml);
        const appendedScripts = [];
        const cookieWrites = [];
        const listeners = new Map();
        const storage = new Map(Object.entries(initialStorage));
        if (saved !== null) storage.set('oarchat-consent-v1', JSON.stringify(saved));

        const wrapEl = (el) => {
          if (!el || el.__wrapped) return el;
          el.__wrapped = true;
          el.addEventListener = (ev, fn) => {
            const key = `${el.id || el.tag}:${ev}`;
            listeners.set(key, fn);
          };
          el.focus = () => {};
          return el;
        };
        const origGetById = doc.getElementById.bind(doc);
        doc.getElementById = (id) => wrapEl(origGetById(id));
        const origQsa = doc.querySelectorAll.bind(doc);
        doc.querySelectorAll = (sel) => origQsa(sel).map(wrapEl);
        doc.documentElement = {
          getAttribute: (k) => (k === 'data-consent-mode' ? mode : null),
        };
        doc.head = {
          appendChild: (node) => {
            appendedScripts.push(node);
          },
        };
        doc.createElement = (tag) => ({
          tag,
          attrs: {},
          setAttribute(k, v) {
            this.attrs[k] = v;
          },
        });
        doc.addEventListener = () => {};
        Object.defineProperty(doc, 'cookie', {
          get: () => initialCookies,
          set: (v) => cookieWrites.push(String(v)),
        });

        const win = {
          location: { hostname: 'oarchat.com' },
        };
        const sandbox = {
          window: win,
          document: doc,
          navigator: { globalPrivacyControl: gpc },
          localStorage: {
            getItem: (k) => (storage.has(k) ? storage.get(k) : null),
            setItem: (k, v) => storage.set(k, String(v)),
            removeItem: (k) => storage.delete(k),
          },
          encodeURIComponent,
          Date,
          JSON,
          Boolean,
        };
        vm.runInNewContext(bootstrapScript, sandbox);
        vm.runInNewContext(consentScript, sandbox);
        return { doc, win, appendedScripts, cookieWrites, storage, listeners };
      };

      // A) Opt-in region (EU/UK/CH/CN/etc.): banner visible, 0 gtag/js scripts, analytics_storage default denied
      const eu = runConsentScenario({ mode: 'opt-in' });
      const euBanner = eu.doc.getElementById('oarchat-consent-banner');
      const euDefaultCall = eu.win.dataLayer.find((args) => args[0] === 'consent' && args[1] === 'default');
      if (
        eu.appendedScripts.length !== 0 ||
        euBanner.hidden !== false ||
        eu.win.oarchatConsent.hasAnalytics() !== false ||
        euDefaultCall?.[2]?.analytics_storage !== 'denied'
      ) {
        errors.push('Consent runtime (opt-in): must block GA4, default denied, and show banner on first visit');
      }

      // B) Opt-out region (US/SG/JP/etc.): banner hidden, gtag/js auto-loaded, analytics_storage default granted, ad_* denied
      const pvKeys = ['_pv_id', '_pv_sid', '_pv_ft', '_pv_v'];
      const seededCookies = '_ga=GA1.1.123; _ga_ZM0MVN4M8J=GS1.1; _pv_id=pv1; _pv_sid=pvs1; _pv_ft=pvft1; _pv_v=1';
      const seededStorage = { _pv_id: 'pv1', _pv_sid: 'pvs1', _pv_ft: 'pvft1', _pv_v: '1' };
      const us = runConsentScenario({
        mode: 'opt-out',
        initialCookies: seededCookies,
        initialStorage: seededStorage,
      });
      const usBanner = us.doc.getElementById('oarchat-consent-banner');
      const usDefaultCall = us.win.dataLayer.find((args) => args[0] === 'consent' && args[1] === 'default');
      if (
        us.appendedScripts.length !== 1 ||
        !us.appendedScripts[0].src.includes(gaEnv) ||
        usBanner.hidden !== true ||
        us.win.oarchatConsent.hasAnalytics() !== true ||
        usDefaultCall?.[2]?.analytics_storage !== 'granted' ||
        usDefaultCall?.[2]?.ad_storage !== 'denied' ||
        us.storage.has('oarchat-consent-v1')
      ) {
        errors.push('Consent runtime (opt-out): must auto-load GA4 silently without persisting implicit localStorage');
      }
      // Revoking default-on analytics in opt-out region must clear _ga* and _pv_* cookies & storage
      us.win.oarchatConsent.set(false);
      if (
        us.win.oarchatConsent.hasAnalytics() !== false ||
        !us.cookieWrites.some((c) => c.startsWith('_ga=; Max-Age=0')) ||
        !us.cookieWrites.some((c) => c.startsWith('_ga_ZM0MVN4M8J=; Max-Age=0')) ||
        !pvKeys.every((k) => us.cookieWrites.some((c) => c.startsWith(`${k}=; Max-Age=0`))) ||
        !pvKeys.every((k) => !us.storage.has(k))
      ) {
        errors.push('Consent runtime (opt-out revocation): opting out from default-on must clear _ga* and _pv_* cookies and storage');
      }

      // B2) Opt-in region explicit rejection ("Essential only"): must also purge stale _ga* and _pv_* cookies & storage
      const euReject = runConsentScenario({
        mode: 'opt-in',
        initialCookies: seededCookies,
        initialStorage: seededStorage,
      });
      euReject.win.oarchatConsent.set(false);
      if (
        euReject.win.oarchatConsent.hasAnalytics() !== false ||
        !euReject.cookieWrites.some((c) => c.startsWith('_ga=; Max-Age=0')) ||
        !euReject.cookieWrites.some((c) => c.startsWith('_ga_ZM0MVN4M8J=; Max-Age=0')) ||
        !pvKeys.every((k) => euReject.cookieWrites.some((c) => c.startsWith(`${k}=; Max-Age=0`))) ||
        !pvKeys.every((k) => !euReject.storage.has(k))
      ) {
        errors.push('Consent runtime (opt-in explicit rejection): choosing Essential only must clear _ga* and _pv_* cookies and storage');
      }

      // C) Opt-out region WITH Global Privacy Control (GPC): must respect GPC, block GA4, keep banner hidden
      const gpcRun = runConsentScenario({ mode: 'opt-out', gpc: true });
      const gpcBanner = gpcRun.doc.getElementById('oarchat-consent-banner');
      const gpcDefaultCall = gpcRun.win.dataLayer.find((args) => args[0] === 'consent' && args[1] === 'default');
      if (
        gpcRun.appendedScripts.length !== 0 ||
        gpcBanner.hidden !== true ||
        gpcRun.win.oarchatConsent.hasAnalytics() !== false ||
        gpcDefaultCall?.[2]?.analytics_storage !== 'denied'
      ) {
        errors.push('Consent runtime (opt-out + GPC): must block GA4 silently when navigator.globalPrivacyControl is true');
      }

      // D) Opt-out region with previously saved explicit opt-out: stays blocked across reloads
      const optedOut = runConsentScenario({
        mode: 'opt-out',
        saved: { v: 1, analytics: false, ts: Date.now() },
      });
      if (optedOut.appendedScripts.length !== 0 || optedOut.win.oarchatConsent.hasAnalytics() !== false) {
        errors.push('Consent runtime (opt-out returning opt-out user): must stay blocked on reload');
      }
    }
  }
}

// 9. OarChat Pulse first-party reverse proxy (`functions/_pulse/[[path]].js`) & script tag verification
{
  const pulseFnPath = path.resolve(siteRoot, 'functions/_pulse/[[path]].js');
  if (!fs.existsSync(pulseFnPath)) {
    errors.push('Missing functions/_pulse/[[path]].js for OarChat Pulse first-party proxy');
  } else {
    const pulseFn = await import(pathToFileURL(pulseFnPath).href);
    let captured = null;
    const mockFetch = async (url, init) => {
      captured = { url, init };
      return new Response(JSON.stringify({ ok: true }), {
        status: 202,
        headers: {
          'Content-Type': 'application/json',
          'Set-Cookie': 'should_be_stripped=1',
        },
      });
    };

    // Valid POST /_pulse/in injects secret proxy token, real IP, HTTP version & strips spoofed/auth headers
    const ingestReq = new Request('https://oarchat.com/_pulse/in', {
      method: 'POST',
      headers: {
        'Content-Type': 'text/plain;charset=UTF-8',
        'User-Agent': 'Mozilla/5.0 OarChatVerify',
        'CF-Connecting-IP': '198.51.100.42',
        'X-Oar-Proxy-Token': 'spoofed_attacker_token',
        'X-Oar-Client-IP': '127.0.0.1',
        'X-Oar-Client-Country': 'US',
        'X-Oar-Client-City': 'FakeCity',
        'Cookie': 'session=secret',
        'Authorization': 'Bearer secret',
      },
      body: JSON.stringify({ s: 'oarchat-166a6df0', u: 'https://oarchat.com/' }),
    });
    Object.defineProperty(ingestReq, 'cf', {
      value: { httpProtocol: 'HTTP/3', country: 'BR', region: 'São Paulo', city: 'São Paulo' },
    });

    const ingestRes = await pulseFn.onRequest({
      request: ingestReq,
      env: {
        OARCHAT_PULSE_ORIGIN: 'https://api.oarchat.com',
        OARCHAT_PULSE_PROXY_TOKEN: 'prx_unit_test_secret_token',
        __PULSE_FETCH: mockFetch,
      },
    });
    if (
      ingestRes.status !== 202 ||
      !captured ||
      captured.url !== 'https://api.oarchat.com/_pulse/in' ||
      captured.init.headers.get('X-Oar-Proxy-Token') !== 'prx_unit_test_secret_token' ||
      captured.init.headers.get('X-Oar-Client-IP') !== '198.51.100.42' ||
      captured.init.headers.get('X-Oar-Client-HTTP-Version') !== 'HTTP/3.0' ||
      captured.init.headers.get('X-Oar-Client-Country') !== 'BR' ||
      captured.init.headers.get('X-Oar-Client-Region') !== 'S%C3%A3o Paulo' ||
      captured.init.headers.get('X-Oar-Client-City') !== 'S%C3%A3o Paulo' ||
      captured.init.headers.has('Cookie') ||
      captured.init.headers.has('Authorization') ||
      ingestRes.headers.has('Set-Cookie') ||
      ingestRes.headers.get('Cache-Control') !== 'no-store'
    ) {
      errors.push('Pulse proxy function failed POST /_pulse/in header injection or sanitization check');
    }

    // Anonymous/Tor country codes (XX / T1) must be omitted instead of forwarded
    captured = null;
    const anonGeoReq = new Request('https://oarchat.com/_pulse/in', {
      method: 'POST',
      headers: { 'CF-Connecting-IP': '198.51.100.43', 'CF-IPCountry': 'XX' },
      body: JSON.stringify({ site_id: 'oarchat-166a6df0' }),
    });
    Object.defineProperty(anonGeoReq, 'cf', { value: { httpProtocol: 'HTTP/2', country: 'T1', city: 'Unknown' } });
    await pulseFn.onRequest({
      request: anonGeoReq,
      env: { OARCHAT_PULSE_PROXY_TOKEN: 'prx_unit_test_secret_token', __PULSE_FETCH: mockFetch },
    });
    if (
      !captured ||
      captured.init.headers.has('X-Oar-Client-Country') ||
      captured.init.headers.has('X-Oar-Client-City')
    ) {
      errors.push('Pulse proxy function must omit T1/XX country and Unknown city headers');
    }

    // Disallowed paths must return 404 without calling upstream
    captured = null;
    for (const badPath of ['/_pulse/edge-ingest', '/_pulse/site123/edge-ingest', '/_pulse/other', '/_pulse/a/b/c']) {
      const badRes = await pulseFn.onRequest({
        request: new Request(`https://oarchat.com${badPath}`, { method: 'POST' }),
        env: { OARCHAT_PULSE_PROXY_TOKEN: 'prx_unit_test_secret_token', __PULSE_FETCH: mockFetch },
      });
      if (badRes.status !== 404 || captured !== null) {
        errors.push(`Pulse proxy function must reject disallowed path ${badPath} with 404`);
      }
    }

    // Wrong HTTP method on /_pulse/f.js must return 405
    const badMethodRes = await pulseFn.onRequest({
      request: new Request('https://oarchat.com/_pulse/f.js', { method: 'POST' }),
      env: { __PULSE_FETCH: mockFetch },
    });
    if (badMethodRes.status !== 405) {
      errors.push(`Pulse proxy function must reject POST /_pulse/f.js with 405 (got ${badMethodRes.status})`);
    }

    // GET /_pulse/f.js MUST NOT leak X-Oar-Proxy-Token or X-Oar-Client-IP/Geo, and MUST force no-store on 5xx
    captured = null;
    const scriptErrReq = new Request('https://oarchat.com/_pulse/f.js', {
      method: 'GET',
      headers: { 'CF-Connecting-IP': '198.51.100.42', 'CF-IPCountry': 'JP' },
    });
    Object.defineProperty(scriptErrReq, 'cf', { value: { country: 'JP', region: 'Tokyo', city: 'Tokyo' } });
    const scriptErrRes = await pulseFn.onRequest({
      request: scriptErrReq,
      env: {
        OARCHAT_PULSE_PROXY_TOKEN: 'prx_unit_test_secret_token',
        __PULSE_FETCH: async (url, init) => {
          captured = { url, init };
          return new Response('err', {
            status: 503,
            headers: { 'Cache-Control': 'public, max-age=3600' },
          });
        },
      },
    });
    if (
      !captured ||
      captured.init.headers.has('X-Oar-Proxy-Token') ||
      captured.init.headers.has('X-Oar-Client-IP') ||
      captured.init.headers.has('X-Oar-Client-Country') ||
      captured.init.headers.has('X-Oar-Client-Region') ||
      captured.init.headers.has('X-Oar-Client-City') ||
      scriptErrRes.headers.get('Cache-Control') !== 'no-store'
    ) {
      errors.push('Pulse proxy function leaked proxy token or geo headers on /_pulse/f.js or cached upstream 5xx');
    }

    // GET /_pulse/f.js MUST NOT cache 3xx redirects without Location, while preserving Cache-Control on 200/304
    const scriptRedirectRes = await pulseFn.onRequest({
      request: new Request('https://oarchat.com/_pulse/f.js', { method: 'GET' }),
      env: {
        __PULSE_FETCH: async () =>
          new Response(null, {
            status: 302,
            headers: { Location: 'https://evil.example/', 'Cache-Control': 'public, max-age=3600' },
          }),
      },
    });
    if (scriptRedirectRes.headers.get('Cache-Control') !== 'no-store' || scriptRedirectRes.headers.has('Location')) {
      errors.push('Pulse proxy function must force Cache-Control: no-store on 3xx responses to /_pulse/f.js');
    }

    const scriptOkRes = await pulseFn.onRequest({
      request: new Request('https://oarchat.com/_pulse/f.js', { method: 'GET' }),
      env: {
        __PULSE_FETCH: async () =>
          new Response('// ok', {
            status: 200,
            headers: { 'Cache-Control': 'public, max-age=3600' },
          }),
      },
    });
    if (scriptOkRes.headers.get('Cache-Control') !== 'public, max-age=3600') {
      errors.push('Pulse proxy function must preserve upstream Cache-Control on 200 /_pulse/f.js');
    }

    // Oversized >64KiB POST payload MUST return 413 without calling upstream (including streamed bodies without Content-Length)
    captured = null;
    const hugeRes = await pulseFn.onRequest({
      request: new Request('https://oarchat.com/_pulse/in', {
        method: 'POST',
        body: 'x'.repeat(70_000),
      }),
      env: { __PULSE_FETCH: mockFetch },
    });
    if (hugeRes.status !== 413 || captured !== null) {
      errors.push(`Pulse proxy function must reject >64KiB POST body with 413 (got ${hugeRes.status})`);
    }

    let streamedPulls = 0;
    let streamedCanceled = false;
    const oversizedStream = new ReadableStream({
      pull(controller) {
        streamedPulls += 1;
        controller.enqueue(new Uint8Array(20_000));
        if (streamedPulls >= 20) controller.close();
      },
      cancel() {
        streamedCanceled = true;
      },
    });
    const streamedHugeRes = await pulseFn.onRequest({
      request: new Request('https://oarchat.com/_pulse/in', {
        method: 'POST',
        duplex: 'half',
        body: oversizedStream,
      }),
      env: { __PULSE_FETCH: mockFetch },
    });
    if (streamedHugeRes.status !== 413 || !streamedCanceled || streamedPulls > 5 || captured !== null) {
      errors.push(
        `Pulse proxy function must incrementally cancel oversized streamed POST body (status=${streamedHugeRes.status}, canceled=${streamedCanceled}, pulls=${streamedPulls})`,
      );
    }

    // Upstream 5xx on /_pulse/v MUST cancel upstream response body and fail-open (200 OK, ok: true)
    let verifyErrCanceled = false;
    const verify5xxRes = await pulseFn.onRequest({
      request: new Request('https://oarchat.com/_pulse/v', {
        method: 'POST',
        body: JSON.stringify({ site_id: 's1' }),
      }),
      env: {
        __PULSE_FETCH: async () =>
          new Response(
            new ReadableStream({
              start(controller) {
                controller.enqueue(new TextEncoder().encode('internal error'));
              },
              cancel() {
                verifyErrCanceled = true;
              },
            }),
            { status: 503 },
          ),
      },
    });
    const verify5xxJson = await verify5xxRes.json();
    if (verify5xxRes.status !== 200 || verify5xxJson.ok !== true || !verifyErrCanceled) {
      errors.push('Pulse proxy function must cancel upstream body and fail-open on 5xx /_pulse/v');
    }

    // Upstream exception on /_pulse/v MUST fail-open (200 OK, ok: true)
    const verifyFailOpenRes = await pulseFn.onRequest({
      request: new Request('https://oarchat.com/_pulse/v', {
        method: 'POST',
        body: JSON.stringify({ site_id: 's1' }),
      }),
      env: {
        __PULSE_FETCH: async () => {
          throw new Error('upstream timeout');
        },
      },
    });
    const verifyFailOpenJson = await verifyFailOpenRes.json();
    if (verifyFailOpenRes.status !== 200 || verifyFailOpenJson.ok !== true) {
      errors.push('Pulse proxy function must fail-open with 200 {ok:true} when /_pulse/v upstream fails');
    }
  }

  const pulseSiteEnv = (process.env.PUBLIC_PULSE_SITE_ID || '').trim();
  if (pulseSiteEnv) {
    const expectedApi = (process.env.PUBLIC_PULSE_API_BASE || '/_pulse').trim().replace(/\/+$/, '');
    if (
      !homeEnHtml.includes(`data-site="${pulseSiteEnv}"`) ||
      !homeEnHtml.includes(`data-api="${expectedApi}"`) ||
      !homeEnHtml.includes('data-consent-free="true"') ||
      !homeEnHtml.includes(`src="${expectedApi}/f.js"`)
    ) {
      errors.push(`Home HTML missing configured consent-free OarChat Pulse script (site=${pulseSiteEnv}, api=${expectedApi})`);
    }
    const verifyHtml = fs.readFileSync(path.join(distDir, 'verify/index.html'), 'utf8');
    if (verifyHtml.includes(pulseSiteEnv) || verifyHtml.includes('/_pulse/f.js')) {
      errors.push('noindex auth page (/verify/) must not render OarChat Pulse script');
    }
  }

  const supportWidgetKeyEnv = (process.env.PUBLIC_SUPPORT_WIDGET_KEY || '').trim();
  if (supportWidgetKeyEnv) {
    const expectedWidgetSrc =
      (process.env.PUBLIC_SUPPORT_WIDGET_SRC || '').trim() ||
      `${(process.env.PUBLIC_API_BASE_URL || 'https://api.oarchat.com').trim().replace(/\/+$/, '')}/widget.js`;
    if (
      !homeEnHtml.includes(`data-oarchat-key="${supportWidgetKeyEnv}"`) ||
      !homeEnHtml.includes(`src="${expectedWidgetSrc}"`)
    ) {
      errors.push(
        `Home HTML missing configured OarChat Live Support widget script (key=${supportWidgetKeyEnv}, src=${expectedWidgetSrc})`,
      );
    }
    const verifyHtml = fs.readFileSync(path.join(distDir, 'verify/index.html'), 'utf8');
    if (verifyHtml.includes(supportWidgetKeyEnv) || verifyHtml.includes('data-oarchat-key')) {
      errors.push('noindex auth page (/verify/) must not render OarChat Live Support widget script');
    }
  }
}

if (errors.length > 0) {
  console.error('SEO/GEO/AgentReady build gate FAILED:');
  for (const err of errors) console.error('  -', err);
  process.exit(1);
}

console.log(
  `SEO/GEO/AgentReady build gate PASSED (${publicCount} English public pages + ${requiredFiles.length} machine/AgentReady artifacts + /zh/* 301 redirect + zero missing alt + SHA-256 skill digests + Markdown negotiation verified).`,
);
