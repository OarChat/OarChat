import type { APIRoute } from 'astro';
import { SITE_LAST_MODIFIED, SITE_URL } from '../../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');

  const md = `# Slack Pricing (2026) & Cost Calculator — Escape Seat & SSO Taxes
Canonical: ${origin}/tools/slack-cost-calculator/
Updated: ${SITE_LAST_MODIFIED}

## Direct Summary
Slack Free hides messages and files older than 90 days. Slack Pro pricing starts at $7.25/user/mo billed annually ($8.75 monthly) and excludes SAML SSO. Requiring Okta, Google, or Microsoft SAML SSO forces every seat onto Business+ at $12.50-$15/user/mo ($7,500-$18,000/yr for 50-100 people). OarChat charges $0/seat: $0 AGPLv3 Self-Hosted (1,500 free/mo push relay, optional $9/mo pack), permanent $0 Cloud Free (5 GB EU R2, Desktop & Web alerts), $288/yr Cloud Team (Founding 100 lock $199/yr, native iOS/Android push), and $948/yr Cloud Business (unlimited SAML/OIDC SSO & SCIM). All USD prices are net excluding VAT/GST.

## 2026 Slack List Prices vs Flat OarChat
| Plan | Published Rate | 50-Person Team / Yr | 100-Person Team / Yr | Key Limits & Gotchas |
| --- | --- | --- | --- | --- |
| Slack Free | $0 | $0 (90-day cutoff) | $0 (90-day cutoff) | History & files older than 90 days hidden from search; no SAML SSO |
| Slack Pro | $7.25 annual / $8.75 monthly | $4,350 - $5,250/yr | $8,700 - $10,500/yr | No SAML SSO; multi-channel guests count as paid seats |
| Slack Business+ (SSO) | $12.50 annual / $15.00 monthly | $7,500 - $9,000/yr | $15,000 - $18,000/yr | Mandatory company-wide jump just for SAML SSO ("SSO Tax") |
| OarChat Cloud Free | $0 forever | $0/yr (5 GB EU R2) | $0/yr (5 GB EU R2) | Unlimited members & history, Desktop & Web alerts, never freezes |
| OarChat Official Cloud | $288/yr Team · $948/yr Business | $288/yr (Team) · $948/yr (SSO) | $288/yr (Team) · $948/yr (SSO) | Unlimited members & history; Germany/EU + R2 EU; native iOS/Android push; zero per-seat SSO tax |
| OarChat Self-Hosted (AGPLv3) | $0 forever (+ opt. $9/mo push relay) | $0 + EU VPS ($14–$32/mo) | $0 + EU VPS ($14–$32/mo) | 2 containers (Rust + PG 16); 1,500 free/mo push relay (500k on $9/mo pack) |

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
