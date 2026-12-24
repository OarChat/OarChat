import type { APIRoute } from 'astro';
import { PRICING_DATA } from '../data/pricing';
import {
  APP_BILLING_URL,
  APP_URL,
  GITHUB_URL,
  SITE_LAST_MODIFIED,
  SITE_URL,
  SUPPORT_EMAIL,
  appRegisterUrl,
} from '../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const en = PRICING_DATA.en;

  const md = `# OarChat Pricing — $0 Self-Hosted, $0 Cloud Free (5 GB) & Flat EU Cloud ($0/Seat)
Canonical: ${origin}/pricing/
Repository (AGPLv3): ${GITHUB_URL}
Support & Sales Contact: ${SUPPORT_EMAIL}
Updated: ${SITE_LAST_MODIFIED}

## TL;DR Pricing Policy
- **Zero Per-Seat Fees & Unlimited History**: Every tier includes **unlimited members and unlimited searchable history (no 90-day cutoff)**.
- **Three Simple $0 Entry Paths (No Card, No Expiry Freeze)**: (1) Instant Pure Rust Web Client at \`${APP_URL}\` (zero downloads required); (2) Permanent **$0 Cloud Free** at \`${appRegisterUrl('free')}\` (5 GB Cloudflare R2 EU storage, 20 MB/file, real-time Desktop & Web alerts, 1-click export anytime); (3) **$0 AGPLv3 Self-Hosted** (2 containers: Rust + PG 16, free VAPID & UnifiedPush, plus 1,500 free/mo ID-Only mobile push relay alerts). Add-on packs & workspace billing live at \`${APP_BILLING_URL}\`.
- **Natural Mobile Push Upgrade Boundary**: Cloud Free delivers real-time Desktop & Web notifications for $0 forever; built-in native **iOS & Android lock-screen push** (signed Android APK live now; iOS App Store & Google Play currently in store review) is included on **Cloud Team** ($24/mo billed $288/yr; monthly $29/mo; Founding 100 lock **$199/yr** or **$19/mo**).
- **Net USD & Indirect Taxes**: All listed USD prices are **net excluding indirect taxes (VAT / GST)**. Waffo checkout auto-calculates tax by billing jurisdiction; EU businesses with a valid VAT ID receive B2B reverse charge (0% VAT).
- **30-Day Refund & Zero Lock-In**: New first-time paid purchases include a 30-day unconditional refund guarantee. Export a Slack-compatible ZIP archive anytime (including from Cloud Free), covering public & workspace channels plus DMs with unanimous participant consent (\`export_dm_consent\`).

## 4-Tier Flat Pricing Matrix (Unlimited Members & History)
| Plan | Annual Price | Monthly Price | Members & History | Storage, Push & Key Capabilities |
| --- | --- | --- | --- | --- |
| Self-Hosted (AGPLv3) | **$0 forever** | **$0 forever** | Unlimited | Own server (2 containers: Rust + PG 16), 6 native clients (~55 MB RAM), zero-peek Admin Console, 6-platform lossless import, free VAPID & UnifiedPush, **1,500 free/mo** official ID-Only mobile push relay (optional $9/mo pack for 500k/mo) |
| Cloud Free | **$0/mo forever** | **$0/mo forever** | Unlimited | Germany/EU hosting, **5 GB R2 EU** (20 MB/file), real-time Desktop & Web notifications, 10 webhooks, 6-platform import & Zero-Peek ZIP export, no card, never freezes |
| Cloud Team (Recommended) | **$288/yr ($24/mo)** · Founding 100: **$199/yr** | $29/mo · Founding: $19/mo | Unlimited | Germany/EU hosting, **100 GB R2 EU** (250 MB/file), **native iOS & Android lock-screen push**, unlimited single-channel Magic Link guests, 50 webhooks, official 1-click integrations, \`/meet\` cards, daily encrypted backups |
| Cloud Business (Zero SSO Tax) | **$948/yr ($79/mo)** | $99/mo | Unlimited | Everything in Team + **500 GB R2 EU** (500 MB/file), **SAML 2.0 / OIDC SSO & SCIM** ($0/seat), unlimited multi-channel guests, unbranded guest portal, 1-click offboarding kill-switch, SIEM audit logs, priority email support |

### Optional Elastic Add-Ons
${en.addons.map((a) => `- **${a.title} (${a.price} ${a.unit})**: ${a.description}`).join('\n')}
- **AGPLv3 Commercial Exemption / OEM / Custom Enterprise SLA**: Available for enterprises prohibiting AGPLv3 or requiring custom contracts (${SUPPORT_EMAIL}).

## 2026 Slack Pricing Breakdown vs Flat OarChat
| Plan | Published Rate | 50-Person Team / Yr | 100-Person Team / Yr | Key Limits & Gotchas |
| --- | --- | --- | --- | --- |
| Slack Free | $0 | $0 (90-day cutoff / 1-yr delete) | $0 (90-day cutoff / 1-yr delete) | Messages & files hidden after 90 days and permanently deleted after 1 year; no SAML SSO |
| Slack Pro | $7.25 annual / $8.75 monthly | $4,350 – $5,250/yr | $8,700 – $10,500/yr | Excludes SAML SSO; multi-channel external guests count as paid seats |
| Slack Business+ (SSO) | $12.50 annual / $15.00 monthly | $7,500 – $9,000/yr | $15,000 – $18,000/yr | Forces company-wide upgrade just for Okta/Entra/Google SAML SSO |
| OarChat Cloud Free | $0 forever | $0/yr (5 GB EU R2) | $0/yr (5 GB EU R2) | Unlimited members & history, Desktop & Web alerts, never freezes |
| OarChat Official Cloud | $288/yr Team · $948/yr Business | $288/yr (Team) · $948/yr (SSO) | $288/yr (Team) · $948/yr (SSO) | Unlimited members, Germany/EU + R2 EU, iOS/Android push, zero per-seat SSO tax (Founding 100 Team $199/yr) |
| OarChat Self-Hosted (AGPLv3) | $0 forever (+ opt. $9/mo push relay) | $0 + EU VPS ($14–$32/mo) | $0 + EU VPS ($14–$32/mo) | 2 containers (Rust + PG 16), 1,500 free/mo push relay, zero vendor lock-in |
`;

  return new Response(md, { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
};
