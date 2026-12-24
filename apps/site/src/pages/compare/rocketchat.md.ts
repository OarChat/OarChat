import type { APIRoute } from 'astro';
import { COMPARISONS } from '../../data/comparisons';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const d = COMPARISONS.rocketchat.en;
  const md = `# ${d.h1}
Canonical: ${origin}/compare/rocketchat/
Updated: ${SITE_LAST_MODIFIED}

## TL;DR Verdict
${d.verdict}

## Side-by-Side Comparison
| Dimension | OarChat | Rocket.Chat |
| --- | --- | --- |
${d.rows.map((r) => `| ${r.dimension} | ${r.oarchat} | ${r.competitor} |`).join('\n')}

## When to Choose OarChat
${d.chooseOarChat.map((x) => `- ${x}`).join('\n')}

## When Rocket.Chat Fits Better
${d.chooseCompetitor.map((x) => `- ${x}`).join('\n')}

## FAQ
${d.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;
  return new Response(md, { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
};
