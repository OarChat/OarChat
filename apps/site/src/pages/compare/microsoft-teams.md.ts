import type { APIRoute } from 'astro';
import { COMPARISONS } from '../../data/comparisons';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const d = COMPARISONS['microsoft-teams'].en;
  const md = `# ${d.h1}
Canonical: ${origin}/compare/microsoft-teams/
Updated: ${SITE_LAST_MODIFIED}

## TL;DR Verdict
${d.verdict}

## Side-by-Side Comparison
| Dimension | OarChat | Microsoft Teams |
| --- | --- | --- |
${d.rows.map((r) => `| ${r.dimension} | ${r.oarchat} | ${r.competitor} |`).join('\n')}

## When to Choose OarChat
${d.chooseOarChat.map((x) => `- ${x}`).join('\n')}

## When Microsoft Teams Fits Better
${d.chooseCompetitor.map((x) => `- ${x}`).join('\n')}

## FAQ
${d.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;
  return new Response(md, { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
};
