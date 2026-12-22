import type { APIRoute } from 'astro';
import { DOCS_DATA } from '../../data/docs';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const d = DOCS_DATA.en;
  const md = `# ${d.h1}
Canonical: ${origin}/docs/
Updated: ${SITE_LAST_MODIFIED}

## Direct Answer
${d.verdict}

## 1-Command & 1-Click Deployment Options
${d.deployOptions
  .map(
    (o) =>
      `### ${o.title} (${o.badge} · ${o.priceTag})\n${o.summary}\n${o.code ? `\`\`\`bash\n${o.code}\n\`\`\`\n` : ''}${o.bullets.map((b) => `- ${b}`).join('\n')}\n- Link: ${o.ctaHref.startsWith('http') ? o.ctaHref : `${origin}${o.ctaHref}`}`,
  )
  .join('\n\n')}

## Quickstart Steps
${d.steps.map((s) => `### ${s.name}\n${s.text}\n\`\`\`bash\n${s.code}\n\`\`\``).join('\n\n')}

## Architecture Overview
${d.archPoints.map((p) => `- **${p.label}**: ${p.value}`).join('\n')}

## Environment Variables
| Variable | Requirement | Description |
| --- | --- | --- |
${d.envRows.map((r) => `| \`${r.key}\` | ${r.required} | ${r.desc} |`).join('\n')}

## Self-Hosting & Mobile Push FAQ
${d.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;
  return new Response(md, { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
};
