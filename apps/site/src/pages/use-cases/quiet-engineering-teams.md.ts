import type { APIRoute } from 'astro';
import { USE_CASES } from '../../data/useCases';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const d = USE_CASES['quiet-engineering-teams'].en;

  const tablesMd = (d.comparisonTables ?? [])
    .map(
      (t) =>
        `\n## ${t.heading}\n${t.intro}\n\n| ${t.headers.join(' | ')} |\n| ${t.headers.map(() => '---').join(' | ')} |\n${t.rows
          .map((r) => `| ${r.cells.join(' | ')} |`)
          .join('\n')}`,
    )
    .join('\n');

  const deepMd = (d.deepSections ?? [])
    .map(
      (s) =>
        `\n## ${s.heading}\n${s.body}${s.bullets?.length ? `\n${s.bullets.map((b) => `- ${b}`).join('\n')}` : ''}`,
    )
    .join('\n');

  const md = `# ${d.h1}
Canonical: ${origin}/use-cases/quiet-engineering-teams/
Updated: ${SITE_LAST_MODIFIED}

## Direct Summary
${d.verdict}

## Core Capabilities
${d.highlights.map((h) => `- **${h.title}**: ${h.body}`).join('\n')}
${tablesMd}${deepMd}

## ${d.codeTitle}
\`\`\`bash
${d.codeSnippet}
\`\`\`

## FAQ
${d.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;

  return new Response(md, {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
};
