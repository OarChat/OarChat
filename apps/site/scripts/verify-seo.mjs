import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const siteRoot = process.cwd();
const distDir = path.resolve(siteRoot, 'dist');
const errors = [];

const NOINDEX_DIRS = new Set(['verify', 'reset', 'invite', 'oauth', 'magic-link', 'sso']);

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
  'og-image-zh.png',
  'llms.txt',
  'llms-full.txt',
  // 17 1:1 Markdown twin files (all public routes)
  'index.md',
  'pricing.md',
  'compare/index.md',
  'compare/slack.md',
  'compare/mattermost.md',
  'compare/zulip.md',
  'compare/rocketchat.md',
  'compare/discord.md',
  'compare/microsoft-teams.md',
  'benchmarks/team-chat-ram-2026.md',
  'migrate/from-slack.md',
  'security.md',
  'guides/open-source-slack-alternatives-2026.md',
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
  }
}

const sitemap = fs.readFileSync(path.join(distDir, 'sitemap.xml'), 'utf8');
if (!sitemap.includes('xmlns:xhtml="http://www.w3.org/1999/xhtml"')) {
  errors.push('sitemap.xml missing xmlns:xhtml multilingual namespace');
}
if (!sitemap.includes('hreflang="zh-Hans"') || !sitemap.includes('hreflang="x-default"')) {
  errors.push('sitemap.xml missing hreflang alternates');
}

const robots = fs.readFileSync(path.join(distDir, 'robots.txt'), 'utf8');
for (const token of [
  'Disallow: /oauth/',
  'Disallow: /zh/oauth/',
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
  'Cross-Origin-Opener-Policy: same-origin',
  'Content-Signal: ai-train=yes, search=yes, ai-input=yes',
  'Vary: Accept',
  'rel="api-catalog"',
  'application/linkset+json',
  'application/rss+xml',
  '/.well-known/agent-skills/*/SKILL.md',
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
  const isZh = topSegment === 'zh';
  const authSegment = isZh ? segments[1] : topSegment;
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
    const expectedLang = isZh ? 'lang="zh-Hans"' : 'lang="en"';
    if (!html.includes(expectedLang)) {
      errors.push(`${rel}: auth handoff page expected ${expectedLang}`);
    }
    if (!isZh && /<h1[^>]*>[^<]*[\u4e00-\u9fff]/.test(html)) {
      errors.push(`${rel}: English auth handoff page must not render hardcoded Chinese H1`);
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
    const maxTitle = isZh ? 36 : 64;
    if (t.length > maxTitle) {
      errors.push(`${rel}: <title> length ${t.length} exceeds SERP bound ${maxTitle} ("${t}")`);
    }
  }

  const descMatch = html.match(/<meta\s+name="description"\s+content="([^"]+)"/i);
  if (!descMatch || descMatch[1].length < 30) {
    errors.push(`${rel}: missing or too short meta description`);
  } else {
    const d = descMatch[1].replace(/&amp;/g, '&').trim();
    const maxDesc = isZh ? 92 : 162;
    if (d.length > maxDesc) {
      errors.push(`${rel}: meta description length ${d.length} exceeds SERP bound ${maxDesc}`);
    }
  }

  if (!/<link\s+rel="canonical"\s+href="https?:\/\/[^"]+"/i.test(html)) {
    errors.push(`${rel}: missing canonical link`);
  }
  if (!html.includes('hreflang="en"') || !html.includes('hreflang="zh-Hans"') || !html.includes('hreflang="x-default"')) {
    errors.push(`${rel}: missing bidirectional hreflang links`);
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
  if (!html.includes('modelContext.registerTool') || !html.includes('toolname="reserve_oarchat_cloud_workspace"')) {
    errors.push(`${rel}: missing WebMCP imperative or declarative tool registration`);
  }
  if (!html.includes('class="skip-link"')) {
    errors.push(`${rel}: missing accessible skip-link`);
  }
  const expectedOg = isZh ? 'og-image-zh.png' : 'og-image.png';
  if (!html.includes(expectedOg)) {
    errors.push(`${rel}: expected locale OG image ${expectedOg}`);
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

if (publicCount < 42) {
  errors.push(`Expected at least 42 bilingual public HTML pages, found ${publicCount}`);
}
if (authCount < 12) {
  errors.push(`Expected 12 bilingual auth handoff HTML pages (EN + ZH), found ${authCount}`);
}

// Verify Cloudflare Pages Edge Markdown Content Negotiation middleware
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
  if (mw.resolveMarkdownAssetPath('/zh/pricing/') !== '/pricing.md') {
    errors.push('middleware resolveMarkdownAssetPath("/zh/pricing/") expected /pricing.md');
  }
  if (mw.resolveMarkdownAssetPath('/zh/tools/slack-cost-calculator/') !== '/tools/slack-cost-calculator.md') {
    errors.push('middleware resolveMarkdownAssetPath("/zh/tools/slack-cost-calculator/") mismatch');
  }
  if (mw.resolveMarkdownAssetPath('/privacy/') !== '/privacy.md') {
    errors.push('middleware resolveMarkdownAssetPath("/privacy/") expected /privacy.md');
  }
  if (mw.resolveMarkdownAssetPath('/zh/dpa/') !== '/dpa.md') {
    errors.push('middleware resolveMarkdownAssetPath("/zh/dpa/") expected /dpa.md');
  }
  if (mw.resolveMarkdownAssetPath('/changelog/') !== '/changelog.md') {
    errors.push('middleware resolveMarkdownAssetPath("/changelog/") expected /changelog.md');
  }
  if (mw.resolveMarkdownAssetPath('/verify/') !== null || mw.resolveMarkdownAssetPath('/zh/verify/') !== null) {
    errors.push('middleware must not negotiate Markdown for /verify/ or /zh/verify/ auth pages');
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

  const mdRes = await mw.onRequest({
    request: new Request('https://oarchat.com/zh/pricing/', {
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
      new Response('<!doctype html><html></html>', {
        status: 200,
        headers: { 'Content-Type': 'text/html; charset=utf-8' },
      }),
  });

  if (
    htmlRes.status !== 200 ||
    !htmlRes.headers.get('Content-Type')?.includes('text/html') ||
    htmlRes.headers.get('Vary') !== 'Accept' ||
    !htmlRes.headers.get('Link')?.includes('rel="alternate"; type="text/markdown"')
  ) {
    errors.push('middleware onRequest(Accept: text/html) failed passthrough/Link assertions');
  }
}

if (errors.length > 0) {
  console.error('SEO/GEO/AgentReady build gate FAILED:');
  for (const err of errors) console.error('  -', err);
  process.exit(1);
}

console.log(
  `SEO/GEO/AgentReady build gate PASSED (${publicCount} bilingual public pages + ${requiredFiles.length} machine/AgentReady artifacts + SHA-256 skill digests + Markdown negotiation verified).`,
);
