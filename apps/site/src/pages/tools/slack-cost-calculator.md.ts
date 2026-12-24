import type { APIRoute } from 'astro';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');

  const md = `# Slack Pricing (2026) & Cost Calculator — Escape Seat & SSO Taxes
Canonical: ${origin}/tools/slack-cost-calculator/
Updated: ${SITE_LAST_MODIFIED}

## Direct Summary
Slack Free hides messages and files older than 90 days and permanently deletes them after 1 year. Slack Pro pricing starts at $7.25/user/mo billed annually ($8.75 monthly) and excludes SAML SSO. Requiring Okta, Google, or Microsoft SAML SSO forces every seat onto Business+ at $12.50-$15/user/mo ($7,500-$18,000/yr for 50-100 people). OarChat charges $0/seat: $0 AGPLv3 Self-Hosted (1,500 free/mo push relay, optional $9/mo pack), permanent $0 Cloud Free (5 GB EU R2, Desktop & Web alerts), $288/yr Cloud Team (Founding 100 lock $199/yr, native iOS/Android push), and $948/yr Cloud Business (unlimited SAML/OIDC SSO & SCIM). All USD prices are net excluding VAT/GST.

## 2026 Slack Annual Cost by Team Size (5 to 100 Users)
| Team Size | Slack Pro / Yr | Slack Business+ (SSO) / Yr | OarChat Cloud Team | OarChat Cloud Business (SSO) | OarChat Self-Hosted (AGPLv3) |
| --- | --- | --- | --- | --- | --- |
| 5 users | $435 - $525/yr | $750 - $900/yr | $0 Free or $288/yr | $948/yr | $0 + VPS |
| 10 users | $870 - $1,050/yr | $1,500 - $1,800/yr | $288/yr ($199 Founding lock) | $948/yr | $0 + VPS |
| 25 users | $2,175 - $2,625/yr | $3,750 - $4,500/yr | $288/yr ($199 Founding lock) | $948/yr | $0 + VPS |
| 50 users | $4,350 - $5,250/yr | $7,500 - $9,000/yr | $288/yr (save 93%-95%) | $948/yr (save 87%-89%) | $0 + VPS (~$240/yr) |
| 100 users | $8,700 - $10,500/yr | $15,000 - $18,000/yr | $288/yr (save 97%) | $948/yr (save 94%-95%) | $0 + VPS (~$240/yr) |

## Why Is Slack So Expensive in 2026?
- **90-day hide + 1-year permanent deletion on Free**: Slack Free hides history after 90 days and permanently deletes messages and files after 1 year.
- **Multi-channel guest seat trap**: Adding clients, freelancers, or contractors to multiple channels bills them as full paid seats.
- **Business+ $15/user/mo hike & SSO Tax**: Enabling SAML 2.0 SSO forces a 100% workspace upgrade to Business+.

## Programmatic TCO Formula (WebMCP Tool: \`calculate_slack_savings\`)
- \`competitor_annual = team_size * (require_sso && plan == 'slack-pro' ? 15 : rate_per_seat) * 12\`
- \`oarchat_cloud_annual = require_sso ? 948 : 288\`
- \`oarchat_self_hosted_annual = 0\` (software license; EU prod VPS ~$240/yr + optional $90/yr push relay pack)
- \`annual_savings = max(0, competitor_annual - oarchat_cloud_annual)\`
- Structured JSON Catalog: ${origin}/api/catalog.json
- Agent TCO Skill: ${origin}/.well-known/agent-skills/oarchat-tco-evaluator/SKILL.md
`;

  return new Response(md, {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
};
