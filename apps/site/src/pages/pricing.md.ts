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
  const zh = PRICING_DATA.zh;

  const md = `# OarChat Pricing — $0 Self-Hosted, $0 Cloud Free (5 GB) & Flat EU Cloud ($0/Seat)
Canonical: ${origin}/pricing/
Chinese Pricing Page: ${origin}/zh/pricing/
Repository (AGPLv3): ${GITHUB_URL}
Support & Sales Contact: ${SUPPORT_EMAIL}
Updated: ${SITE_LAST_MODIFIED}

## TL;DR Pricing Policy
- **Zero Per-Seat Fees & Unlimited History**: Every tier includes **unlimited members and unlimited searchable history (no 90-day cutoff)**.
- **Three Frictionless $0 Entry Paths (No Card, No Expiry Freeze)**: (1) Instant Pure Rust Web Client at \`${APP_URL}\` (zero downloads required); (2) Permanent **$0 Cloud Free** at \`${appRegisterUrl('free')}\` (5 GB Cloudflare R2 EU storage, 20 MB/file, real-time Desktop & Web alerts, 1-click export anytime); (3) **$0 AGPLv3 Self-Hosted** (2 containers: Rust + PG 16, free VAPID & UnifiedPush, plus 1,500 free/mo ID-Only mobile push relay alerts). Add-on packs & workspace billing live at \`${APP_BILLING_URL}\`.
- **Natural Mobile Push Upgrade Boundary**: Cloud Free delivers real-time Desktop & Web notifications for $0 forever; turnkey native **iOS & Android lock-screen push** via official App Store / Google Play apps unlocks on **Cloud Team** ($24/mo billed $288/yr; monthly $29/mo; Founding 100 lock **$199/yr** or **$19/mo**).
- **Net USD & Indirect Taxes**: All listed USD prices are **net excluding indirect taxes (VAT / GST)**. Waffo checkout auto-calculates tax by billing jurisdiction; EU businesses with a valid VAT ID receive B2B reverse charge (0% VAT).
- **30-Day Refund & Zero Lock-In**: New first-time paid purchases include a 30-day unconditional refund guarantee. Export a full Slack-compatible ZIP archive anytime—including from Cloud Free.

## 4-Tier Flat Pricing Matrix (Unlimited Members & History)
| Plan | Annual Price | Monthly Price | Members & History | Storage, Push & Key Capabilities |
| --- | --- | --- | --- | --- |
| Self-Hosted (AGPLv3) | **$0 forever** | **$0 forever** | Unlimited | Own server (2 containers: Rust + PG 16), 6 native clients (~55 MB RAM), zero-peek Admin Console, free VAPID & UnifiedPush, **1,500 free/mo** official ID-Only mobile push relay (optional $9/mo pack for 500k/mo) |
| Cloud Free | **$0/mo forever** | **$0/mo forever** | Unlimited | Germany/EU hosting, **5 GB R2 EU** (20 MB/file), real-time Desktop & Web notifications, 10 webhooks, 1-click Slack import & ZIP export, no card, never freezes |
| Cloud Team (Recommended) | **$288/yr ($24/mo)** · Founding 100: **$199/yr** | $29/mo · Founding: $19/mo | Unlimited | Germany/EU hosting, **100 GB R2 EU** (250 MB/file), **native iOS & Android lock-screen push**, unlimited single-channel Magic Link guests, 50 webhooks, official 1-click integrations, \`/meet\` cards, daily encrypted backups |
| Cloud Business (Zero SSO Tax) | **$948/yr ($79/mo)** | $99/mo | Unlimited | Everything in Team + **500 GB R2 EU** (500 MB/file), **SAML 2.0 / OIDC SSO & SCIM** ($0/seat), unlimited multi-channel guests, unbranded guest portal, 1-click offboarding kill-switch, SIEM audit logs, priority email support |

### Optional Elastic Add-Ons
${en.addons.map((a) => `- **${a.title} (${a.price} ${a.unit})**: ${a.description}`).join('\n')}
- **AGPLv3 Commercial Exemption / OEM / Custom Enterprise SLA**: Available for enterprises prohibiting AGPLv3 or requiring custom contracts (${SUPPORT_EMAIL}).

## 2026 Slack Pricing Breakdown vs Flat OarChat
| Plan | Published Rate | 50-Person Team / Yr | 100-Person Team / Yr | Key Limits & Gotchas |
| --- | --- | --- | --- | --- |
| Slack Free | $0 | $0 (90-day cutoff) | $0 (90-day cutoff) | Messages & files older than 90 days hidden from search; no SAML SSO |
| Slack Pro | $7.25 annual / $8.75 monthly | $4,350 – $5,250/yr | $8,700 – $10,500/yr | Excludes SAML SSO; multi-channel external guests count as paid seats |
| Slack Business+ (SSO) | $12.50 annual / $15.00 monthly | $7,500 – $9,000/yr | $15,000 – $18,000/yr | Forces company-wide upgrade just for Okta/Entra/Google SAML SSO |
| OarChat Cloud Free | $0 forever | $0/yr (5 GB EU R2) | $0/yr (5 GB EU R2) | Unlimited members & history, Desktop & Web alerts, never freezes |
| OarChat Official Cloud | $288/yr Team · $948/yr Business | $288/yr (Team) · $948/yr (SSO) | $288/yr (Team) · $948/yr (SSO) | Unlimited members, Germany/EU + R2 EU, iOS/Android push, zero per-seat SSO tax (Founding 100 Team $199/yr) |
| OarChat Self-Hosted (AGPLv3) | $0 forever (+ opt. $9/mo push relay) | $0 + EU VPS ($14–$32/mo) | $0 + EU VPS ($14–$32/mo) | 2 containers (Rust + PG 16), 1,500 free/mo push relay, zero vendor lock-in |

---

## 简体中文四档定价摘要（全档位无限成员，美元净价不含 VAT/GST）
- **三种零门槛 $0 起步**：直达 Pure Rust Web 客户端 \`${APP_URL}\`（浏览器免安装）、永久免费 **Cloud Free**（\`${appRegisterUrl('free')}\`，5 GB 欧盟 R2 空间、桌面/Web 通知、永不冻结）、**AGPLv3 开源自托管**（$0 永久免费，2 容器部署，含每月 1,500 条免费官方手机推送中继）；扩容包与订阅管理直达 \`${APP_BILLING_URL}\`。
- **四档透明结构**：
  - **开源自托管（AGPLv3）**：**$0 永久免费** — 无限成员与历史、2 容器（Rust + PG 16）、全平台原生客户端、Web Push & UnifiedPush 免费、每月含 1,500 条官方手机推送中继（可选 **$9/月** 或 **$90/年** 扩容至 50 万条/月）。
  - **Cloud Free**：**$0/月 永久免费** — 免绑卡不冻结；无限成员与永久历史、**5 GB R2 欧盟空间**（单文件 20 MB）、桌面/Web 实时通知、10 个 Webhook、随时一键导出。
  - **Cloud Team（主力推荐）**：**$24/月**（年付 **$288/年**，月付 $29；**创始前 100 名锁价 $199/年** 或 $19/月）— 100 GB 空间（单文件 250 MB）、开箱即用 **iOS/Android 官方锁屏推送**、Magic Link 外部访客、官方集成、每日异地加密备份。
  - **Cloud Business（零 SSO 税）**：**$79/月**（年付 **$948/年**，月付 $99）— 500 GB 空间（单文件 500 MB）、全员 SAML/OIDC SSO + SCIM（不按人数加价）、多频道访客与去品牌页、审计日志/SIEM、一键离职熔断。
- **可选云存储扩容（零流量出站费）**：**+$5/月（或 $50/年）** / +100 GB；**+$20/月** / +500 GB。
- ${zh.taxFootnote}
- ${zh.lockinText}
`;

  return new Response(md, { headers: { 'Content-Type': 'text/markdown; charset=utf-8' } });
};
