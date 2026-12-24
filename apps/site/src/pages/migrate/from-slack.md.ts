import type { APIRoute } from 'astro';
import { MIGRATE_SLACK_PAGE } from '../../data/growthPages';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const d = MIGRATE_SLACK_PAGE.en;
  const md = `# ${d.h1}
Canonical: ${origin}/migrate/from-slack/
Updated: ${SITE_LAST_MODIFIED}

## Direct Summary
${d.verdict}

## What Transfers Cleanly
| Workspace Data | Status | Details |
| --- | --- | --- |
${d.transfers.map((t) => `| ${t.item} | ${t.status} | ${t.detail} |`).join('\n')}

## Step-by-Step Migration Guide
${d.steps
  .map((s) => `### Step ${s.step}: ${s.name}\n${s.text}${s.code ? `\n\`\`\`bash\n${s.code}\n\`\`\`` : ''}`)
  .join('\n\n')}

## Zero Lock-In
${d.lockinBody}

## FAQ
${d.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;
  return new Response(md, { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
};
