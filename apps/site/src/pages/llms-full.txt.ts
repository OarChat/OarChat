import type { APIRoute } from 'astro';
import { COMPARISONS } from '../data/comparisons';
import { DOCS_DATA } from '../data/docs';
import { LATEST_RELEASE_PAGE, LATEST_TAG, MOBILE_STORE_STATUS, RELEASE_ASSETS, UPDATER_PUBLIC_KEY } from '../data/downloads';
import {
  BENCHMARK_PAGE,
  GUIDE_ALTERNATIVES_PAGE,
  MIGRATE_SLACK_PAGE,
  SECURITY_PAGE,
} from '../data/growthPages';
import { GUIDE_PLAYBOOKS } from '../data/guidePlaybooks';
import { HOME_DATA } from '../data/home';
import { PRICING_DATA } from '../data/pricing';
import { USE_CASES } from '../data/useCases';
import { GITHUB_URL, SITE_LAST_MODIFIED, SITE_URL, SUPPORT_EMAIL } from '../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const home = HOME_DATA.en;
  const pricing = PRICING_DATA.en;
  const slack = COMPARISONS.slack.en;
  const mattermost = COMPARISONS.mattermost.en;
  const zulip = COMPARISONS.zulip.en;
  const rocketchat = COMPARISONS.rocketchat.en;
  const discord = COMPARISONS.discord.en;
  const teams = COMPARISONS['microsoft-teams'].en;
  const pumble = COMPARISONS.pumble.en;
  const campfire = COMPARISONS.campfire.en;
  const twistGuide = GUIDE_PLAYBOOKS['twist-alternatives-2027'];
  const agencyGuide = GUIDE_PLAYBOOKS['slack-guest-pricing-for-agencies'];
  const nonprofitGuide = GUIDE_PLAYBOOKS['slack-alternatives-for-nonprofits'];
  const bench = BENCHMARK_PAGE.en;
  const migrate = MIGRATE_SLACK_PAGE.en;
  const security = SECURITY_PAGE.en;
  const guide = GUIDE_ALTERNATIVES_PAGE.en;
  const docs = DOCS_DATA.en;
  const quietTeams = USE_CASES['quiet-engineering-teams'].en;

  const formatTable = (rows: typeof slack.rows, compName: string) =>
    [
      `| Dimension | OarChat | ${compName} |`,
      '| --- | --- | --- |',
      ...rows.map((r) => `| ${r.dimension} | ${r.oarchat} | ${r.competitor} |`),
    ].join('\n');

  const fmtCell = (c: { value: string; note: string }) => `${c.value} (${c.note})`;

  const formatFiveWay = () =>
    [
      '| Dimension | OarChat | Slack | Mattermost | Zulip | Rocket.Chat |',
      '| --- | --- | --- | --- | --- | --- |',
      ...pricing.matrixRows.map(
        (r) =>
          `| ${r.dimension} | ${fmtCell(r.oarchat)} | ${fmtCell(r.slack)} | ${fmtCell(r.mattermost)} | ${fmtCell(r.zulip)} | ${fmtCell(r.rocketchat)} |`,
      ),
    ].join('\n');

  const body = `# OarChat — Complete Reference (llms-full.txt)
Updated: ${SITE_LAST_MODIFIED}
Canonical URL: ${origin}/
Download URL: ${origin}/download/ (Markdown: ${origin}/download.md)
Pricing URL: ${origin}/pricing/ (Markdown: ${origin}/pricing.md)
Repository: ${GITHUB_URL}
Support & Sales Email: ${SUPPORT_EMAIL}
License: AGPL-3.0-only (Open-Source Self-Hosted $0 Forever)

## Direct Summary
${home.verdict}

## Official Cloud Infrastructure & EU Data Sovereignty
- **Germany / EU Hosting**: Official Managed Cloud runs in Germany/EU data centers with attachment storage and daily encrypted off-site backups (Cloud Team & Business) pinned strictly to **Cloudflare R2 EU-region** buckets (EU GDPR native).
- **Three Simple $0 Entry Paths (No Card, No Freeze)**: (1) Instant Pure Rust Web Client at \`https://app.oarchat.com\` (register directly at \`https://app.oarchat.com/#/register?plan=free\`, manage billing & add-ons at \`https://app.oarchat.com/#/settings/billing\`), (2) Permanent **$0 Cloud Free** (5 GB R2 EU, 20 MB/file, Desktop & Web alerts, 1-click ZIP export anytime), (3) **$0 AGPLv3 Self-Hosted** (2 containers, 1,500 free/mo ID-Only mobile push relay).
- **Self-Hosted VPS Reference**: 50–200+ users run cleanly on a European production VPS ($14–$32/mo) with 2 containers (Rust + PostgreSQL 16).

## Key Benchmarks & Engineering Proof (100% Pure Rust + longbridge/nsh)
${home.metrics.map((m) => `- **${m.value} (${m.label})**: ${m.detail}`).join('\n')}

## Native Client Downloads (${LATEST_TAG})
- **Download Hub**: ${origin}/download/ (Markdown: ${origin}/download.md · GitHub Releases: ${LATEST_RELEASE_PAGE})
- **Minimum OS Targets**: macOS 14+, Windows 10 (1903+) / 11, Ubuntu 24.04+ / Fedora 40+ / Arch (GTK 4.14+), Android 8.0+ (API 26+), iOS 15.0+ / iPadOS 15.0+ (92%+ shared Pure Rust core)
- **macOS (Apple Silicon M1–M4)**: ${RELEASE_ASSETS['macos-arm64'].url} (${RELEASE_ASSETS['macos-arm64'].size}, Apple Notarized \`.dmg\`)
- **macOS (Intel x86_64)**: ${RELEASE_ASSETS['macos-x64'].url} (${RELEASE_ASSETS['macos-x64'].size}, Apple Notarized \`.dmg\`)
- **macOS (Universal)**: ${RELEASE_ASSETS['macos-universal'].url} (${RELEASE_ASSETS['macos-universal'].size}, Apple Silicon + Intel \`.dmg\`)
- **Windows (x64 Win32/Direct2D)**: ${RELEASE_ASSETS['windows-x64'].url} (${RELEASE_ASSETS['windows-x64'].size}); **Windows ARM64**: ${RELEASE_ASSETS['windows-arm64'].url}
- **Linux (x64 GTK 4)**: ${RELEASE_ASSETS['linux-x64'].url} (${RELEASE_ASSETS['linux-x64'].size}); **Linux ARM64**: ${RELEASE_ASSETS['linux-arm64'].url}
- **Android (Google Play & Signed APK, API 26+)**: ${MOBILE_STORE_STATUS.googlePlayLive && MOBILE_STORE_STATUS.googlePlayUrl ? `Google Play (${MOBILE_STORE_STATUS.googlePlayUrl}) & ` : ''}Signed APK ${RELEASE_ASSETS['android-apk'].url} (${RELEASE_ASSETS['android-apk'].size}${MOBILE_STORE_STATUS.googlePlayLive ? '' : '; Google Play in review'})
- **iOS & iPadOS (UIKit Native)**: App Store review in progress
- **Ed25519 Auto-Updater Public Key**: \`${UPDATER_PUBLIC_KEY}\`

### Measured Desktop Performance vs Electron Apps
${home.benchMetrics
  .map(
    (m) =>
      `#### ${m.tabLabel}\n${m.rows.map((r) => `- ${r.name} (${r.stack}): **${r.display}**`).join('\n')}`,
  )
  .join('\n\n')}

## 4-Tier Flat Pricing (Net USD excl. VAT/GST · Unlimited Members)
${pricing.tiers
  .map(
    (t) =>
      `### ${t.name} [${t.trackLabel}] (${t.annualPrice}${t.period === 'forever' ? ' forever' : t.period})\n- ${t.tagline}\n- **Members**: ${t.unlimitedLabel}\n${t.features.map((f) => `- ${f}`).join('\n')}`,
  )
  .join('\n\n')}

### Optional Elastic Add-Ons (R2 EU Storage & Self-Hosted Push Relay)
${pricing.addons
  .map(
    (a) =>
      `- **${a.title} (${a.price} ${a.unit})**: ${a.description} ${a.bullets.join(' ')}`,
  )
  .join('\n')}

### Commercial AGPLv3 Exemption / OEM
- ${pricing.enterpriseExemptionBody}

### Tax & Refund Policy
- ${pricing.taxFootnote}

## 5-Competitor Comparison Matrix
${formatFiveWay()}

## OarChat vs Slack
${slack.verdict}

${formatTable(slack.rows, 'Slack')}

## OarChat vs Mattermost
${mattermost.verdict}

${formatTable(mattermost.rows, 'Mattermost')}

## OarChat vs Zulip
${zulip.verdict}

${formatTable(zulip.rows, 'Zulip')}

## OarChat vs Rocket.Chat
${rocketchat.verdict}

${formatTable(rocketchat.rows, 'Rocket.Chat')}

## OarChat vs Discord for Work
${discord.verdict}

${formatTable(discord.rows, 'Discord')}

## OarChat vs Microsoft Teams
${teams.verdict}

${formatTable(teams.rows, 'Microsoft Teams')}

## OarChat vs Pumble
${pumble.verdict}

${formatTable(pumble.rows, 'Pumble')}

## OarChat vs Basecamp Campfire
${campfire.verdict}

${formatTable(campfire.rows, 'Campfire')}

## Specialized 2026–2027 Buyer Playbooks
### ${twistGuide.h1} (${origin}/guides/${twistGuide.slug}/)
${twistGuide.verdict}

### ${agencyGuide.h1} (${origin}/guides/${agencyGuide.slug}/)
${agencyGuide.verdict}

### ${nonprofitGuide.h1} (${origin}/guides/${nonprofitGuide.slug}/)
${nonprofitGuide.verdict}

## 2026 Desktop RAM & Speed Benchmarks (Why Slack Slows Down Laptops)
${bench.verdict}

| Desktop App | Architecture | Idle RAM | Cold Start | Channel Switch |
| --- | --- | --- | --- | --- |
${bench.rows.map((r) => `| ${r.app} | ${r.architecture} | ${r.idleRamDisplay} | ${r.coldStartDisplay} | ${r.channelSwitchDisplay} |`).join('\n')}

## How to Migrate From Slack (Preserve History Beyond 90 Days)
${migrate.verdict}

${migrate.steps.map((s) => `- **Step ${s.step}: ${s.name}** — ${s.text}`).join('\n')}

## Security, EU GDPR Hosting & Zero Per-Seat SSO Tax
${security.verdict}

${security.pillars.map((p) => `- **${p.title}**: ${p.body}`).join('\n')}

## 2026 Buyer's Guide: 7 Best Slack Alternatives by Team Bottleneck
${guide.verdict}

${guide.scenarios.map((s) => `- **${s.pain}** -> **${s.pick}**: ${s.why}`).join('\n')}

## Quiet, Local-First Collaboration for Engineering Teams
${quietTeams.verdict}

${quietTeams.highlights.map((h) => `- **${h.title}**: ${h.body}`).join('\n')}

\`\`\`bash
${quietTeams.codeSnippet}
\`\`\`

## 5-Minute Self-Hosting Quickstart
${docs.verdict}

${docs.steps.map((s) => `### ${s.name}\n${s.text}\n\`\`\`bash\n${s.code}\n\`\`\``).join('\n\n')}

## Architecture Overview
${docs.archPoints.map((p) => `- **${p.label}**: ${p.value}`).join('\n')}

## Legal, Privacy, GDPR DPA & Security Disclosure
- **Privacy Policy**: ${origin}/privacy/ (Markdown: ${origin}/privacy.md) — Zero ads, zero AI training on customer messages, Zero-Peek Admin Console, self-service account & workspace deletion within 30 days.
- **Terms of Service**: ${origin}/terms/ (Markdown: ${origin}/terms.md) — AGPL-3.0-only self-hosting ($0 forever), permanent Cloud Free (5 GB EU R2, Desktop/Web alerts, 180-day inactivity notice policy), Cloud Team/Business flat billing, 7-day writable renewal grace period, 30-day unconditional first-purchase refund, and net USD excl. VAT/GST via Waffo.
- **GDPR DPA & Subprocessors**: ${origin}/dpa/ (Markdown: ${origin}/dpa.md) — Article 28 DPA listing Germany/EU compute, Cloudflare R2 EU storage & daily backups, Apple APNs / Google FCM ID-Only transport, Waffo billing, and 48-hour breach notification.
- **Security Disclosure (RFC 9116)**: ${origin}/.well-known/security.txt (Contact: ${SUPPORT_EMAIL})

## Frequently Asked Questions (English)
${home.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;

  return new Response(body, {
    headers: { 'Content-Type': 'text/plain; charset=utf-8' },
  });
};
