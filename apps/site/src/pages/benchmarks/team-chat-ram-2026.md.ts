import type { APIRoute } from 'astro';
import { BENCHMARK_PAGE } from '../../data/growthPages';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const d = BENCHMARK_PAGE.en;
  const md = `# ${d.h1}
Canonical: ${origin}/benchmarks/team-chat-ram-2026/
Updated: ${SITE_LAST_MODIFIED}

## Direct Verdict
${d.verdict}

## Measured 2026 Desktop Benchmarks
| Desktop App | Architecture | Idle RAM | Cold Start | Channel Switch | Offline & Search |
| --- | --- | --- | --- | --- | --- |
${d.rows.map((r) => `| ${r.app} | ${r.architecture} | ${r.idleRamDisplay} | ${r.coldStartDisplay} | ${r.channelSwitchDisplay} | ${r.offlineSearch} |`).join('\n')}

## Why Electron Alternatives Still Slow Down Laptops
${d.whySlowPoints.map((p) => `### ${p.title}\n${p.body}`).join('\n\n')}

## Methodology
${d.methodSteps.map((s) => `- ${s}`).join('\n')}
${d.reproCommand ? `\n### Reproducible Local RSS Measurement Command\n\`\`\`bash\n${d.reproCommand}\n\`\`\`\n` : ''}
## Honest Caveats
${d.caveats.map((c) => `- ${c}`).join('\n')}

## FAQ
${d.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;
  return new Response(md, { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
};
