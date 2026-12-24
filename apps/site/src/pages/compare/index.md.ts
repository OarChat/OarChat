import type { APIRoute } from 'astro';
import { COMPARISONS } from '../../data/comparisons';
import { PRICING_DATA } from '../../data/pricing';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const matrix = PRICING_DATA.en.matrixRows;
  const fmt = (c: { value: string; note: string }) => `${c.value} (${c.note})`;

  const md = `# OarChat vs Slack, Microsoft Teams, Discord, Mattermost, Zulip, Rocket.Chat, Pumble & Campfire
Canonical: ${origin}/compare/
Updated: ${SITE_LAST_MODIFIED}

## Direct Summary
Unlike Electron and WebView2 browser wrappers (590-1,240 MB RAM) that charge per-seat fees and SSO markups, OarChat compiles 100% Pure Rust native apps via longbridge/nsh (~55 MB RAM, 0ms offline switching) with a 2-container Rust/Axum + PostgreSQL 16 backend, $0 AGPLv3 self-hosting, permanent $0 Cloud Free (5 GB), and flat unlimited-member EU Cloud pricing ($288/yr Team · $948/yr Business).

## 5-Way Core Matrix
| Dimension | OarChat | Slack | Mattermost | Zulip | Rocket.Chat |
| --- | --- | --- | --- | --- | --- |
${matrix.map((r) => `| ${r.dimension} | ${fmt(r.oarchat)} | ${fmt(r.slack)} | ${fmt(r.mattermost)} | ${fmt(r.zulip)} | ${fmt(r.rocketchat)} |`).join('\n')}

## Individual 1v1 Comparisons (HTML + Raw Markdown)
${Object.values(COMPARISONS)
  .map(
    (c) =>
      `- **OarChat vs ${c.en.competitorName}**: ${origin}/compare/${c.en.slug}/ (Markdown: ${origin}/compare/${c.en.slug}.md)\n  ${c.en.verdict}`,
  )
  .join('\n\n')}
`;

  return new Response(md, {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
};
