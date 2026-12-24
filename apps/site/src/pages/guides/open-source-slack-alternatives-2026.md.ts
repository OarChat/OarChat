import type { APIRoute } from 'astro';
import { GUIDE_ALTERNATIVES_PAGE } from '../../data/growthPages';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const d = GUIDE_ALTERNATIVES_PAGE.en;
  const md = `# ${d.h1}
Canonical: ${origin}/guides/open-source-slack-alternatives-2026/
Updated: ${SITE_LAST_MODIFIED}

## Direct Summary
${d.verdict}

## Best Match by Team Bottleneck
${d.scenarios.map((s) => `- **${s.pain}** → **${s.pick}**: ${s.why}`).join('\n')}

## 2026 Comparison Shortlist
| # | Tool | Desktop RAM | Pricing Model | Self-Hosting |
| --- | --- | --- | --- | --- |
${d.options.map((o) => `| ${o.rank} | ${o.name} | ${o.desktopRam} | ${o.pricing} | ${o.selfHost} |`).join('\n')}

## Detailed Notes (Strengths & Trade-Offs)
${d.options
  .map(
    (o) =>
      `### ${o.rank}. ${o.name}\n- **Best for**: ${o.bestFor}\n- **Strengths**: ${o.pros.join('; ')}\n- **Trade-offs**: ${o.cons.join('; ')}`,
  )
  .join('\n\n')}

## FAQ
${d.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;
  return new Response(md, { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
};
