import type { APIRoute } from 'astro';
import { SECURITY_PAGE } from '../data/growthPages';
import { SITE_LAST_MODIFIED, SITE_URL, SUPPORT_EMAIL } from '../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const d = SECURITY_PAGE.en;
  const auditMd = d.pushAuditSnippet ? `\n\`\`\`bash\n${d.pushAuditSnippet}\n\`\`\`\n` : '';
  const continuityMd = d.continuityGuarantees?.length
    ? `\n## Data Continuity & Billing Safeguards\n${d.continuityGuarantees
        .map((g) => `- **${g.title}**: ${g.detail}`)
        .join('\n')}\n`
    : '';

  const md = `# ${d.h1}
Canonical: ${origin}/security/
Updated: ${SITE_LAST_MODIFIED}
Security & Compliance Contact: ${SUPPORT_EMAIL}

## Direct Summary
${d.verdict}

## Core Security & EU Sovereignty Pillars
${d.pillars.map((p) => `### ${p.title}\n${p.body}\n${p.bullets.map((b) => `- ${b}`).join('\n')}`).join('\n\n')}

## OIDC & SAML 2.0 SSO Matrix (Zero Per-Seat SSO Tax)
| Identity Provider | Protocol | Self-Hosted (AGPLv3) | Cloud Business |
| --- | --- | --- | --- |
${d.ssoRows.map((r) => `| ${r.provider} | ${r.protocol} | ${r.mitSelfHost} | ${r.cloudBusiness} |`).join('\n')}

## Self-Hosted Mobile Push (ID-Only Zero-Payload Relay)
${d.pushBody}
${d.pushSteps.map((s) => `- **${s.label}**: ${s.detail}`).join('\n')}
${auditMd}${continuityMd}
## FAQ
${d.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;
  return new Response(md, { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
};
