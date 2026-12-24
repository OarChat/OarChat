import type { APIRoute } from 'astro';
import { USE_CASES } from '../../data/useCases';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const d = USE_CASES['quiet-engineering-teams'].en;

  const md = `# ${d.h1}
Canonical: ${origin}/use-cases/quiet-engineering-teams/
Updated: ${SITE_LAST_MODIFIED}

## Direct Summary
${d.verdict}

## Core Capabilities
${d.highlights.map((h) => `- **${h.title}**: ${h.body}`).join('\n')}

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
