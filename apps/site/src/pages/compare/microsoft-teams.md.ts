import type { APIRoute } from 'astro';
import { COMPARISONS } from '../../data/comparisons';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const d = COMPARISONS["microsoft-teams"].en;
  const deepMd = (d.deepDiveSections ?? [])
    .map(
      (s) =>
        `\n## ${s.heading}\n${s.body}${s.bullets?.length ? `\n${s.bullets.map((b) => `- ${b}`).join('\n')}` : ''}`,
    )
    .join('\n');
  const md = `# ${d.h1}
Canonical: ${origin}/compare/microsoft-teams/
Updated: ${SITE_LAST_MODIFIED}

## TL;DR Verdict
${d.verdict}

## Side-by-Side Comparison
| Dimension | OarChat | ${d.competitorName} |
| --- | --- | --- |
${d.rows.map((r) => `| ${r.dimension} | ${r.oarchat} | ${r.competitor} |`).join('\n')}

## When to Choose OarChat
${d.chooseOarChat.map((x) => `- ${x}`).join('\n')}

## When ${d.competitorName} Fits Better
${d.chooseCompetitor.map((x) => `- ${x}`).join('\n')}
${deepMd}

## FAQ
${d.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;
  return new Response(md, { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
};
