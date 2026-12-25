import type { APIRoute } from 'astro';
import { HOME_DATA } from '../data/home';
import { LATEST_TAG, MOBILE_STORE_STATUS } from '../data/downloads';
import { PRICING_DATA } from '../data/pricing';
import { APP_URL, GITHUB_URL, SITE_LAST_MODIFIED, SITE_URL, SUPPORT_EMAIL } from '../lib/site';

/**
 * Concise Home Page Markdown Twin (`/index.md`)
 * Served directly via `Accept: text/markdown` on `/` for optimal AgentReady token efficiency.
 */
export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const home = HOME_DATA.en;
  const pricing = PRICING_DATA.en;

  const md = `# OarChat — ${home.heroTitle.replace('\n', ' ')}
Canonical: ${origin}/
Updated: ${SITE_LAST_MODIFIED}
License: AGPL-3.0-only (${GITHUB_URL})
Support & Sales: ${SUPPORT_EMAIL}

## Direct Summary
${home.verdict}

## Key Outcomes
${home.trustPoints.map((p) => `- ${p}`).join('\n')}

## 4-Tier Flat Pricing (Net USD excl. VAT/GST · Unlimited Members)
${pricing.tiers.map((t) => `- **${t.name}** [${t.trackLabel}]: ${t.annualPrice}${t.period === 'forever' ? ' forever' : t.period} — ${t.unlimitedLabel}. ${t.tagline}`).join('\n')}

Full pricing & Slack 2026 comparison: ${origin}/pricing.md

## Security & EU Data Sovereignty
- **Germany / EU Hosting**: Official Cloud runs in Germany/EU with Cloudflare R2 EU-region object storage and daily encrypted off-site backups (Cloud Team & Business).
- **Zero-Peek Admin Console**: Isolated Pure Rust Ops Console architecturally prohibited from reading private DMs or draft bodies.
- **Zero Per-Seat SSO Tax**: SAML 2.0 / OIDC SSO, SCIM, offboarding kill-switch, and SIEM export included flat-rate on Cloud Business ($948/yr for unlimited seats).

Security specification: ${origin}/security.md

## 5-Minute AGPLv3 Self-Hosting Quickstart
\`\`\`bash
${home.quickstartCode}
\`\`\`

## 2026 Desktop Performance vs Electron Apps (Engineering Proof)
${home.benchMetrics[0].rows.map((r) => `- **${r.name}** (${r.stack}): ${r.display}`).join('\n')}

Full reproducible benchmarks: ${origin}/benchmarks/team-chat-ram-2026.md

## Native Clients (${LATEST_TAG}) & Pure Rust Web App
- **Instant Web Client (Zero Install)**: ${APP_URL}
- **Native Downloads (macOS .dmg arm64/x64/Universal · Windows x64/ARM64 · Linux x64/ARM64 · Android Google Play & Signed APK · iOS in review)**: ${origin}/download/ (Markdown: ${origin}/download.md${MOBILE_STORE_STATUS.googlePlayLive && MOBILE_STORE_STATUS.googlePlayUrl ? ` · Google Play: ${MOBILE_STORE_STATUS.googlePlayUrl}` : ''})

## Machine & Agent Discovery Endpoints
- API Catalog (RFC 9727): ${origin}/.well-known/api-catalog
- OpenAPI 3.1 Spec: ${origin}/openapi.json
- Structured JSON Catalog: ${origin}/api/catalog.json
- Agent Skills Index: ${origin}/.well-known/agent-skills/index.json
- A2A Agent Card: ${origin}/.well-known/agent-card.json
- MCP Server Card: ${origin}/.well-known/mcp/server-card.json
- LLMs Index: ${origin}/llms.txt
- Complete Reference: ${origin}/llms-full.txt
`;

  return new Response(md, {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
};
