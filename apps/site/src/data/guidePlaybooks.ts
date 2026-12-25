import type { FaqItem } from '../lib/seo';

export type GuidePlaybookSlug =
  | 'twist-alternatives-2027'
  | 'slack-guest-pricing-for-agencies'
  | 'slack-alternatives-for-nonprofits';

export interface PlaybookHighlight {
  tag: string;
  title: string;
  body: string;
}

export interface PlaybookTable {
  kicker: string;
  heading: string;
  intro: string;
  headers: string[];
  rows: { cells: string[]; highlight?: boolean }[];
}

export interface PlaybookSection {
  kicker: string;
  heading: string;
  body: string;
  bullets: string[];
}

export interface PlaybookRelatedLink {
  label: string;
  href: string;
  note: string;
}

export interface GuidePlaybookData {
  slug: GuidePlaybookSlug;
  breadcrumbLabel: string;
  title: string;
  description: string;
  eyebrow: string;
  h1: string;
  verdict: string;
  illustrationVariant: 'calm-focus' | 'eu-sovereignty' | 'native-vs-electron' | 'single-binary-deploy';
  highlights: PlaybookHighlight[];
  tables: PlaybookTable[];
  sections: PlaybookSection[];
  codeTitle?: string;
  codeSnippet?: string;
  ctaHeading: string;
  ctaBody: string;
  relatedLinks: PlaybookRelatedLink[];
  faqs: FaqItem[];
}

export const GUIDE_PLAYBOOKS: Record<GuidePlaybookSlug, GuidePlaybookData> = {
  'twist-alternatives-2027': {
    slug: 'twist-alternatives-2027',
    breadcrumbLabel: 'Todoist Comms & Twist Alternatives',
    title: 'Todoist Comms & Twist App Alternatives (2026–2027 Guide)',
    description:
      'Twist shuts down March 1, 2027 (data deleted May 1, 2027). Compare Todoist Comms ($8/seat), Zulip & OarChat flat-rate calm async team chat.',
    eyebrow: 'Async Migration Guide · Doist Twist Sunset & Todoist Comms Comparison',
    h1: 'Todoist Comms & Twist App Alternatives (2026–2027): Calm async chat without per-seat tax',
    verdict:
      'Doist is shutting down Twist on March 1, 2027, with remaining workspace data permanently deleted on May 1, 2027, and moving users toward Todoist Comms ($8/user/month). Teams that liked Twist’s calm async rhythm do not have to accept $2,400–$9,600/year per-seat bills or retrain staff on Zulip’s mandatory topic headers. OarChat pairs docked 1-level threads, mention-only defaults, timed Focus Mode, Quiet Hours, a Later queue, and ~55 MB Pure Rust native apps with flat pricing: $0 AGPLv3 self-hosted, permanent $0 Cloud Free (5 GB), or $288/yr Cloud Team ($0/seat).',
    illustrationVariant: 'calm-focus',
    highlights: [
      {
        tag: 'OFFICIAL TIMELINE',
        title: 'March 1, 2027 shutdown · May 1, 2027 data wipe',
        body: 'Twist stays open until March 1, 2027. Any unexported workspace data left on Doist servers is scheduled for permanent deletion on May 1, 2027, so moving early avoids a rushed Q1 migration.',
      },
      {
        tag: 'CALM BY DEFAULT',
        title: 'Docked 1-level threads, Later queue & Quiet Hours',
        body: 'Main channels stay readable because notifications default to @mentions and followed threads only. Longer discussions sit in a right-hand thread drawer, action items park in Later, and Quiet Hours silence off-hours badges.',
      },
      {
        tag: 'NO PER-SEAT RENT',
        title: '$288/yr flat vs $8/user/mo on Todoist Comms',
        body: 'Todoist Comms bills per seat ($2,400/yr for 25 people; $4,800/yr for 50). OarChat bills per workspace with unlimited seats: $0 self-hosted, $0 Cloud Free, or $288/yr Cloud Team (first 100 Founding teams lock $199/yr).',
      },
      {
        tag: 'PURE RUST NATIVE',
        title: '~55 MB idle RAM & 0ms offline SQLite search',
        body: 'Built in Pure Rust (92%+ shared core) for notarized macOS 14+, Windows 10 1903+/11, Linux GTK 4.14+, Web, and Android 8.0+ (Google Play live + signed APK; iOS App Store in review) with local offline history.',
      },
    ],
    tables: [
      {
        kicker: 'SIDE-BY-SIDE POST-TWIST COMPARISON',
        heading: 'OarChat vs Todoist Comms vs Zulip vs Slack (2026–2027)',
        intro:
          'How the four main options for teams leaving Twist compare across async workflow, 50-person cost, desktop memory, and self-hosting.',
        headers: ['Platform', 'Async & Calm Model', '50-Person Annual Cost', 'Desktop Client RAM', 'Open Source / Self-Host'],
        rows: [
          {
            cells: [
              'OarChat (AGPLv3 / EU Cloud)',
              'Familiar channels, docked 1-level threads, Later queue, Focus Mode & Quiet Hours',
              '$0 Self-Hosted · $0 Cloud Free · $288/yr Team · $948/yr Business (SSO)',
              '~55 MB Pure Rust native (~180 ms cold start, 0ms offline switch)',
              'Yes: AGPL-3.0-only (2 containers: Rust + PG 16)',
            ],
            highlight: true,
          },
          {
            cells: [
              'Todoist Comms (Doist)',
              'Twist successor bundled inside the Todoist workspace',
              '~$4,800/yr ($8/user/mo per seat)',
              'Electron / Web wrapper (~450–600 MB)',
              'No (closed-source SaaS only)',
            ],
          },
          {
            cells: [
              'Zulip',
              'Mandatory email-style stream + topic header on every message',
              '$0 Self-Hosted (6-service stack) · $4,000–$4,800/yr Cloud',
              '~590 MB Electron (~1,900 ms cold start)',
              'Yes: Apache 2.0 (Django, RabbitMQ, Redis, Memcached, Tornado, PG)',
            ],
          },
          {
            cells: [
              'Slack',
              'Real-time stream-first (high red-dot volume unless manually muted)',
              '$4,350–$5,250/yr Pro · $7,500–$9,000/yr Business+ (SSO)',
              '~1,240 MB Electron (~3,200 ms cold start)',
              'No (closed SaaS; 90d hide & 1yr delete on Free)',
            ],
          },
        ],
      },
      {
        kicker: '3-YEAR BUDGET IMPACT',
        heading: 'What Todoist Comms ($8/seat) vs OarChat costs over 3 years',
        intro:
          'OarChat USD prices are net excluding VAT/GST (EU B2B reverse charge 0% VAT) with unlimited employees, contractors, and searchable history.',
        headers: ['Team Size', 'Todoist Comms (3-Yr @ $8/seat)', 'OarChat Cloud Team (3-Yr Flat)', 'OarChat AGPLv3 Self-Hosted', '3-Year Savings vs Todoist Comms'],
        rows: [
          { cells: ['15 people', '$4,320', '$864 ($597 Founding 100)', '$0 (+ small VPS)', '$3,456 – $4,320 saved'], highlight: true },
          { cells: ['25 people', '$7,200', '$864 ($597 Founding 100)', '$0 (+ $14–$32/mo VPS)', '$6,336 – $7,200 saved'], highlight: true },
          { cells: ['50 people', '$14,400', '$864 (or $2,844 Business SSO)', '$0 (+ $14–$32/mo VPS)', '$11,556 – $14,400 saved'], highlight: true },
          { cells: ['100 people', '$28,800', '$864 (or $2,844 Business SSO)', '$0 (+ $32/mo VPS)', '$25,956 – $28,800 saved'], highlight: true },
        ],
      },
    ],
    sections: [
      {
        kicker: 'WHY NOT JUST MOVE TO TODOIST COMMS?',
        heading: 'When Todoist Comms fits, and when OarChat makes more sense',
        body: 'Todoist Comms is Doist’s built-in successor to Twist. Before moving by default, weigh three practical trade-offs:',
        bullets: [
          'Per-seat cost creeps up fast: At $8/user/mo, inviting contractors, part-time staff, or client stakeholders immediately increases your recurring bill.',
          'Avoiding another product sunset: Twist’s retirement is a reminder that closed SaaS chat apps shut down on a vendor’s timetable. OarChat runs identical AGPL-3.0-only open-source code on Official EU Cloud and Self-Hosted servers, with Zero-Peek Slack-compatible ZIP exports available on every tier.',
          'Honest trade-off: Pick Todoist Comms if your whole company already runs inside Todoist every day and wants tasks and chat on one vendor bill. Pick OarChat if you want independent, lightweight (~55 MB), flat-rate async chat that you control long term.',
        ],
      },
      {
        kicker: 'ZERO-TRAINING CALM ERGONOMICS',
        heading: 'Async calm without Zulip’s mandatory topic headers',
        body: 'Many teams leaving Twist try Zulip first, then run into pushback from design, marketing, ops, and clients who dislike picking an email-style subject line for every short reply:',
        bullets: [
          'Mention-only defaults: New channels stay quiet out of the box, alerting only on direct @mentions and threads you follow.',
          'Docked 1-level threads and Later queue: Longer debates stay inside a clean side drawer while follow-ups go into your synced Later queue.',
          'Quiet Hours and timed Focus Mode: Distributed teams across Europe, North America, and Asia mute non-urgent badges during deep work and local evenings.',
          'Offline-first SQLite WAL + FTS5: Read history and draft replies on flights or weak train Wi-Fi. Outgoing messages queue locally and send on reconnect.',
        ],
      },
    ],
    codeTitle: 'Optional: Self-host OarChat AGPLv3 ($0 forever) in 60 seconds with 2 containers',
    codeSnippet: `# Interactive 1-line installer (Caddy Auto-HTTPS or zero-port Cloudflare Tunnel):
curl -fsSL https://oarchat.com/install.sh | sh
# Also available as 1-click Railway (railway.toml) & Coolify (/deploy/coolify/docker-compose.yml)
# Prefer zero ops? Start permanent $0 Cloud Free (5 GB EU R2) at https://app.oarchat.com/#/register?plan=free`,
    ctaHeading: 'Move off Twist calmly before the March 1, 2027 deadline',
    ctaBody:
      'Try OarChat’s mention-only defaults, docked 1-level threads, Later queue, and ~55 MB Pure Rust desktop client today for $0.',
    relatedLinks: [
      { label: 'OarChat vs Zulip', href: '/compare/zulip/', note: 'Familiar channels & 2 containers vs Zulip mandatory topics & 6-app stack' },
      { label: 'Quiet Engineering Teams', href: '/use-cases/quiet-engineering-teams/', note: 'Focus Mode, Quiet Hours & 0ms offline SQLite in detail' },
      { label: '7 Best Open-Source Slack Alternatives', href: '/guides/open-source-slack-alternatives-2026/', note: 'Full 2026 comparison across 7 open-source & team chat tools' },
    ],
    faqs: [
      {
        question: 'When is Twist by Doist shutting down and deleting workspace data?',
        answer:
          'Doist is shutting down Twist on March 1, 2027. Any remaining workspace data left on Twist servers is scheduled to be permanently deleted on May 1, 2027, so teams should export archives and migrate ahead of Q1 2027.',
      },
      {
        question: 'What is Todoist Comms and how much does it cost compared to OarChat?',
        answer:
          'Todoist Comms is Doist’s replacement team chat inside the Todoist suite at roughly $8/user/month ($2,400/yr for 25 seats; $4,800/yr for 50 seats). OarChat charges $0 per seat: $0 forever AGPLv3 self-hosted, permanent $0 Cloud Free (5 GB), $288/yr flat Cloud Team, or $948/yr flat Cloud Business with SAML/OIDC SSO.',
      },
      {
        question: 'How does OarChat stay as calm as Twist without forcing Zulip-style topic headers?',
        answer:
          'OarChat combines familiar channels with docked 1-level thread drawers, mention-only notification defaults, a synced Later queue, timed Focus Mode, and scheduled Quiet Hours. Non-technical teammates get Twist-style calm without learning topic syntax.',
      },
      {
        question: 'Could OarChat ever shut down and trap our team history like Twist?',
        answer:
          'No. OarChat is AGPL-3.0-only with identical Pure Rust and PostgreSQL 16 code on Official Cloud and Self-Hosted servers. Even on Cloud Free, you can export a Slack-compatible ZIP anytime (public and workspace channels, plus DMs with unanimous export_dm_consent) and self-host forever for $0.',
      },
      {
        question: 'Does OarChat also import history if part of our company uses Slack, Mattermost, or Zulip?',
        answer:
          'Yes. OarChat includes native archive importers for 6 platforms (Slack, Mattermost, Zulip, Rocket.Chat, DiscordChatExporter, and OarChat) via Workspace Settings UI or CLI.',
      },
    ],
  },

  'slack-guest-pricing-for-agencies': {
    slug: 'slack-guest-pricing-for-agencies',
    breadcrumbLabel: 'Slack Single-Channel Guest Pricing',
    title: 'Slack Single-Channel Guest Pricing for Agencies (2026)',
    description:
      'Compare Slack Single-Channel Guest, Multi-Channel Guest & Slack Connect costs for agencies. Host 10 staff + 30 clients at $288/yr flat on OarChat.',
    eyebrow: 'Agency & Client Communication Guide · Slack Guest Tax Breakdown',
    h1: 'Slack Single-Channel Guest pricing for agencies (2026): Stop paying full seats for clients',
    verdict:
      'Slack disables external guests on Slack Free. On Slack Pro ($7.25–$8.75/user/mo) and Business+ ($12.50–$15/user/mo), each paid seat includes up to 5 free Single-Channel Guests. The catch is that adding a client to a second channel (like #design and #billing) converts them into a Multi-Channel Guest billed at the full employee seat rate. For a 10-person agency working with 30 clients, Slack reaches $3,480–$7,200/year. OarChat removes per-guest fees with unlimited passwordless Magic Link Single-Channel Guests on flat $288/yr Cloud Team (first 100 Founding teams lock $199/yr), unlimited Multi-Channel Unbranded Guests on flat $948/yr Cloud Business, or $0 self-hosted under AGPLv3.',
    illustrationVariant: 'eu-sovereignty',
    highlights: [
      {
        tag: 'SINGLE-CHANNEL GUESTS',
        title: 'Unlimited Magic Link client channels on Cloud Team ($288/yr)',
        body: 'Invite 30 or 300 clients, stakeholders, and freelancers into dedicated project channels with passwordless Magic Links. No per-guest charges and no ratio caps.',
      },
      {
        tag: 'MULTI-CHANNEL & UNBRANDED',
        title: 'Unlimited Multi-Channel Guests on Cloud Business ($948/yr)',
        body: 'When retainer clients or fractional leads need access to several channels, Cloud Business adds unlimited multi-channel guests, unbranded client portals, SAML/OIDC SSO, and 1-click offboarding.',
      },
      {
        tag: 'CLEAR TIER BOUNDARIES',
        title: 'Straightforward Free, Team, and Business tiers',
        body: 'Permanent $0 Cloud Free (5 GB EU R2) covers unlimited internal staff with Desktop and Web alerts. External Magic Link guest invitations start on Cloud Team, Cloud Business, or $0 AGPLv3 Self-Hosted.',
      },
      {
        tag: 'CLIENT-READY SPEED',
        title: 'Zero downloads for clients + 55 MB native app for staff',
        body: 'Clients click a Magic Link and join directly in the browser via the Pure Rust Web Client. Your staff runs ~55 MB native desktop apps (macOS 14+, Win10 1903+/11, Linux GTK 4) and Android (Google Play live + signed APK; iOS App Store in review).',
      },
    ],
    tables: [
      {
        kicker: 'GOOGLE PAA CORE COMPARISON',
        heading: 'Slack Single-Channel Guest vs Multi-Channel Guest vs Slack Connect vs OarChat',
        intro:
          'How Slack’s guest rules bill digital agencies, design studios, and dev shops compared with OarChat’s flat workspace model.',
        headers: ['Guest Type / Option', 'Channel Access', 'Billing Impact', 'Client Friction & Limits'],
        rows: [
          {
            cells: [
              'Slack Single-Channel Guest',
              'Strictly 1 channel only (Pro & Business+)',
              'Up to 5 free per paid member seat (unavailable on Slack Free)',
              'Adding a 2nd channel triggers immediate upgrade to full-price Multi-Channel Guest',
            ],
          },
          {
            cells: [
              'Slack Multi-Channel Guest',
              '2+ selected channels (Pro & Business+)',
              'Billed at 100% full member price ($7.25–$15/user/mo each)',
              '30 retainer clients on Pro/Business+ add $2,610–$5,400/yr in extra seat invoices',
            ],
          },
          {
            cells: [
              'Slack Connect',
              'Shared channel between two Slack workspaces',
              'Requires both your agency and the client to pay for Slack (limited on Free)',
              'Stalls whenever clients use Microsoft Teams, Gmail, or refuse to buy Slack',
            ],
          },
          {
            cells: [
              'OarChat Cloud Team ($288/yr flat)',
              'Unlimited Single-Channel Magic Link Guests',
              '$0 per guest, $0 per staff member (Founding 100 lock $199/yr)',
              'Passwordless browser join in 1 click; 100 GB EU R2 (250 MB/file); permanent history',
            ],
            highlight: true,
          },
          {
            cells: [
              'OarChat Cloud Business ($948/yr flat)',
              'Unlimited Multi-Channel + Unbranded Guest Portal',
              '$0 per guest, $0 per staff member + SAML/OIDC SSO & SCIM included',
              '500 GB EU R2 (500 MB/file), 1-click offboarding kill-switch, SIEM audit logs',
            ],
            highlight: true,
          },
        ],
      },
      {
        kicker: 'REAL AGENCY BILL CALCULATOR',
        heading: 'Annual cost for real agency + client headcounts (2026)',
        intro:
          'Assumes retainer clients collaborating across 2+ channels (such as #design-review and #dev-updates) alongside internal agency staff.',
        headers: ['Agency Scenario', 'Slack Pro ($7.25–$8.75/seat)', 'Slack Business+ ($12.50–$15/seat)', 'OarChat Cloud Team / Business', 'Annual Agency Savings'],
        rows: [
          {
            cells: ['10 staff + 15 single-channel clients', '$870 – $1,050/yr (if strictly 1 ch)', '$1,500 – $1,800/yr', '$288/yr Team ($199 Founding)', '$582 – $1,512/yr saved'],
            highlight: true,
          },
          {
            cells: ['10 staff + 30 multi-channel clients', '$3,480 – $4,200/yr', '$6,000 – $7,200/yr', '$948/yr Business ($0 AGPLv3)', '$2,532 – $6,252/yr saved'],
            highlight: true,
          },
          {
            cells: ['25 staff + 50 multi-channel clients', '$6,525 – $7,875/yr', '$11,250 – $13,500/yr', '$948/yr Business ($0 AGPLv3)', '$5,577 – $12,552/yr saved'],
            highlight: true,
          },
          {
            cells: ['50 staff + 100 client stakeholders', '$13,050 – $15,750/yr', '$22,500 – $27,000/yr', '$948/yr Business ($0 AGPLv3)', '$12,102 – $26,052/yr saved'],
            highlight: true,
          },
        ],
      },
    ],
    sections: [
      {
        kicker: 'PAA ANSWER 01',
        heading: 'What does single-channel guest mean on Slack?',
        body: 'A Slack Single-Channel Guest is an external user restricted to one channel in a paid Slack workspace (not available on Slack Free). Slack grants up to 5 free Single-Channel Guests per paid active member seat:',
        bullets: [
          'The two-channel trap: Agencies rarely fit a whole client project into one channel. Spinning up a separate #billing, #design-assets, or #qa channel for the same client forces an upgrade to paid Multi-Channel Guest billing.',
          'The 5:1 ratio cap: A 4-person boutique studio serving 25 client contacts exceeds 20 free guests and pays seat fees even for single-channel access.',
          'How OarChat handles it: Cloud Team ($288/yr flat) includes unlimited Single-Channel Magic Link guests with no ratio caps, while Cloud Business ($948/yr flat) covers unlimited Multi-Channel Unbranded Guests.',
        ],
      },
      {
        kicker: 'PAA ANSWER 02',
        heading: 'What are the differences between a multi-channel guest and a member in Slack?',
        body: 'A Slack Multi-Channel Guest can only enter the channels you assign and cannot browse public workspace channels or install apps. Even with those restrictions, Slack bills them at the exact same monthly per-seat rate ($7.25–$15/user/mo) as a full employee:',
        bullets: [
          'Same invoice, fewer rights: Every client executive, freelance designer, or external engineer added to two channels costs the same as a full-time employee.',
          'Forgotten accounts keep billing: Finished client projects continue triggering recurring charges until an admin manually tracks down and deactivates old guests.',
          'Flat workspace billing on OarChat: Keeping archived client channels ready for future retainers costs $0 extra, and 1-click offboarding revokes access when a contract ends.',
        ],
      },
      {
        kicker: 'PAA ANSWER 03',
        heading: 'What is the difference between Slack Connect and Slack Guest?',
        body: 'Slack Guests join your agency’s workspace as restricted external accounts. Slack Connect links a shared channel between your paid Slack workspace and a client’s own Slack workspace:',
        bullets: [
          'Why Slack Connect stalls with non-tech clients: Many clients run Microsoft Teams, Google Workspace, or email and will not create a paid Slack workspace just to talk to a vendor.',
          'One-click Magic Links on OarChat: Send a passwordless link and clients open a fast browser channel in seconds, with 250–500 MB file uploads, permanent history, and EU GDPR hosting.',
          'Keep prior project history: Import Slack ZIP exports (plus Mattermost, Zulip, Rocket.Chat, or DiscordChatExporter archives) in Workspace Settings so active client channels start with full context.',
        ],
      },
    ],
    ctaHeading: 'Host every agency project and client channel for one flat annual price',
    ctaBody:
      'Start permanent $0 Cloud Free for internal staff, or choose flat $288/yr Cloud Team for unlimited Single-Channel Magic Link client guests.',
    relatedLinks: [
      { label: '2026 Slack Pricing & Cost Calculator', href: '/tools/slack-cost-calculator/', note: 'Calculate 1-year and 3-year savings for your staff + guests' },
      { label: 'OarChat vs Slack', href: '/compare/slack/', note: 'Technical & pricing breakdown against Slack Pro and Business+' },
      { label: 'Migrate From Slack Guide', href: '/migrate/from-slack/', note: 'Import channels, threads & files before Slack’s 1-year free deletion' },
    ],
    faqs: [
      {
        question: 'Does Slack Free allow Single-Channel or Multi-Channel Guests?',
        answer:
          'No. Slack disables both guest types on Slack Free. Any external client must be invited as a full member (with access to public channels), and messages older than 90 days are hidden and permanently deleted after 1 year.',
      },
      {
        question: 'How much do external client guests cost on OarChat?',
        answer:
          '$0 per guest. Unlimited Single-Channel Magic Link guests are included on Cloud Team ($288/yr flat; Founding 100 lock $199/yr). Unlimited Multi-Channel Unbranded Guests are included on Cloud Business ($948/yr flat) and AGPLv3 Self-Hosted ($0 forever). Permanent $0 Cloud Free covers unlimited internal members.',
      },
      {
        question: 'Do our agency clients have to install a desktop app or create a password?',
        answer:
          'No. Clients open a single passwordless Magic Link in their browser using OarChat’s Pure Rust Web Client, with no downloads or password resets required.',
      },
      {
        question: 'Can clients see our internal agency channels or private DMs?',
        answer:
          'Never. Guest permissions restrict each client strictly to assigned channels. Under OarChat’s Zero-Peek architecture, private DMs cannot be exposed unilaterally even during workspace exports (unanimous export_dm_consent is required).',
      },
      {
        question: 'What file size limits apply when agencies share Figma exports, PDFs, and videos?',
        answer:
          'Cloud Team includes 100 GB Cloudflare R2 EU storage with 250 MB per-file uploads and zero egress fees. Cloud Business includes 500 GB with 500 MB/file uploads, and Self-Hosted AGPLv3 supports unlimited local disk, S3, R2, or MinIO storage.',
      },
    ],
  },

  'slack-alternatives-for-nonprofits': {
    slug: 'slack-alternatives-for-nonprofits',
    breadcrumbLabel: 'Slack Alternatives for Nonprofits',
    title: 'Slack for Nonprofits Alternative (2026) — $0 Forever Chat',
    description:
      'Compare Slack for Nonprofits (85% discount caps & renewal shocks) vs OarChat: $0 AGPLv3 self-hosting, permanent $0 Cloud Free (5 GB) & $288/yr flat Team.',
    eyebrow: 'Nonprofit, Education & Volunteer Guide · Zero Per-Seat Anxiety',
    h1: 'Slack for Nonprofits alternative (2026): Unlimited volunteers & permanent history for $0',
    verdict:
      'Slack for Nonprofits stays free only while a registered 501(c)(3) stays under 250 seats on Slack Pro. Once a volunteer network crosses 250 people, needs Business+ SSO, or falls outside strict charity eligibility (student clubs, civic groups, international NGOs), even an 85% discount turns 400–1,000 members into $5,000–$27,000/year. Dropping to Slack Free hides messages after 90 days and deletes them after 1 year. OarChat removes per-seat billing altogether: self-host uncapped AGPL-3.0-only for $0 forever, run permanent $0 Cloud Free (5 GB EU R2, no card, never freezes), or pick flat $288/yr Cloud Team / $948/yr Cloud Business with unlimited volunteers and permanent history.',
    illustrationVariant: 'single-binary-deploy',
    highlights: [
      {
        tag: 'PERMANENT $0 OPTIONS',
        title: '$0 AGPLv3 Self-Hosted & Permanent $0 Cloud Free (5 GB)',
        body: 'No charity paperwork, no 250-seat cutoff, no credit card required, and no 90-day hide or 1-year deletion. Keep grant history and volunteer playbooks searchable permanently.',
      },
      {
        tag: 'VOLUNTEER-PROOF PRICING',
        title: 'Flat $288/yr Team · $948/yr Business SSO ($0/seat)',
        body: 'Whether your organization has 20 staff and 400 seasonal volunteers or 1,500 open-source contributors, your flat annual workspace price stays fixed when headcount spikes.',
      },
      {
        tag: 'LIGHTWEIGHT ON OLD HARDWARE',
        title: '~55 MB Pure Rust app runs smoothly on older laptops',
        body: 'Many NGOs, schools, and community labs run 8 GB laptops where 1.24 GB Slack Electron lags badly. OarChat runs natively at ~55 MB RAM on macOS 14+, Windows 10 1903+/11, Linux GTK 4, Web, and Android (Google Play live + signed APK; iOS App Store in review).',
      },
      {
        tag: '60-SECOND SELF-HOSTING',
        title: '2 Docker containers on a $14/mo VPS + 1,500 free/mo mobile push',
        body: 'Deploy uncapped AGPLv3 OarChat via 1-line install.sh (Caddy Auto-HTTPS or zero-port Cloudflare Tunnel), Railway, or Coolify, with 1,500 free monthly ID-Only mobile push alerts included.',
      },
    ],
    tables: [
      {
        kicker: 'NONPROFIT & VOLUNTEER COST REALITY (2026)',
        heading: 'Slack for Nonprofits vs OarChat across 30 to 1,000 members & volunteers',
        intro:
          'Even after Slack’s 85% nonprofit discount for qualifying charities, per-seat math outgrows nonprofit budgets whenever volunteers, alumni, or students join.',
        headers: ['Organization Size (Staff + Volunteers)', 'Slack Free', 'Slack Nonprofit Pro (85% off above 250)', 'Slack Nonprofit Business+ (85% off)', 'OarChat (AGPLv3 / EU Cloud)'],
        rows: [
          {
            cells: ['30 people (small NGO / lab)', '$0 (90d hide · 1yr delete)', '$0 (if 501c3 approved)', '~$675 – $810/yr', '$0 AGPLv3 · $0 Cloud Free · $288/yr Team'],
            highlight: true,
          },
          {
            cells: ['150 people (regional nonprofit)', '$0 (90d hide · 1yr delete)', '$0 (if 501c3 approved)', '~$3,375 – $4,050/yr', '$0 AGPLv3 · $0 Cloud Free · $288/yr Team'],
            highlight: true,
          },
          {
            cells: ['400 people (civic / student org)', '$0 (90d hide · 1yr delete)', '~$5,220 – $6,300/yr (150+ seats billed)', '~$9,000 – $10,800/yr', '$0 AGPLv3 · $288/yr Team · $948/yr Business SSO'],
            highlight: true,
          },
          {
            cells: ['1,000 volunteers / contributors', '$0 (90d hide · 1yr delete)', '~$13,050 – $15,750/yr', '~$22,500 – $27,000/yr', '$0 AGPLv3 · $288/yr Team · $948/yr Business SSO'],
            highlight: true,
          },
        ],
      },
      {
        kicker: 'NONPROFIT ALTERNATIVE SHORTLIST',
        heading: 'Comparing nonprofit-friendly Slack alternatives in 2026',
        intro:
          'How OarChat compares against Discord, Mattermost, Zulip, and Pumble for charities, foundations, student clubs, and research groups.',
        headers: ['Tool', 'Volunteer Seat Cost', 'History Retention', 'Client Weight & Governance', 'Open Source / Data Ownership'],
        rows: [
          {
            cells: ['OarChat', '$0 forever (AGPLv3 / Cloud Free) or $288–$948/yr flat', 'Permanent forever', '~55 MB Pure Rust · Zero-Peek privacy · EU GDPR · SAML/OIDC SSO', 'Yes: AGPL-3.0-only (2 containers)'],
            highlight: true,
          },
          {
            cells: ['Discord', '$0 free core (Nitro upsells for >10 MB uploads)', 'Permanent (US consumer cloud)', '~620 MB Electron · personal gaming accounts · no B2B GDPR DPA or SSO', 'No (proprietary consumer platform)'],
          },
          {
            cells: ['Mattermost v11', 'Free Team capped at 250 active users; Entry capped at 10k msgs', '10k msg cap on free Entry', '~680 MB Electron · SAML/OIDC SSO behind per-seat paywall', 'Source-available / open core'],
          },
          {
            cells: ['Zulip', '$0 OSS self-hosted (6 services); nonprofit cloud discount', 'Permanent', '~590 MB Electron · mandatory topic headers steep for casual volunteers', 'Yes: Apache 2.0 (6 backend services)'],
          },
          {
            cells: ['Pumble', 'Free closed SaaS (10 GB); paid $2.49–$7.99/seat/mo', 'Permanent (closed cloud)', '~520 MB Electron · SSO gated to $6.99–$7.99/seat Enterprise', 'No (closed-source SaaS only)'],
          },
        ],
      },
    ],
    sections: [
      {
        kicker: 'WHY NONPROFITS HIT RENEWAL SHOCKS ON SLACK',
        heading: 'Three traps pushing nonprofits, student clubs & foundations off Slack',
        body: 'Volunteer-heavy organizations (youth coding clubs, open-source foundations, advocacy NGOs) repeatedly run into the same three limits on Slack:',
        bullets: [
          'The 250-member cliff: Slack’s 100%-free Pro grant stops at 250 members. Crossing 250 active volunteers or students forces a move to 85%-discounted per-seat billing across the workspace, turning a free tool into a multi-thousand-dollar renewal.',
          'Strict eligibility gaps: Grassroots projects, university labs, fiscal-sponsorship teams, and international groups outside TechSoup’s registry often fail verification and face full commercial pricing ($8.75–$15/user/mo).',
          '1-year permanent deletion on Slack Free: Dropping back to Slack Free hides grant notes and onboarding docs after 90 days and permanently deletes them after 1 year. OarChat keeps full history searchable forever on every tier.',
        ],
      },
      {
        kicker: 'SIMPLE MIGRATION & VOLUNTEER PRIVACY',
        heading: 'Keep years of institutional memory and protect volunteer privacy',
        body: 'Moving a nonprofit workspace off Slack or Discord does not require a dedicated IT team:',
        bullets: [
          '6-platform lossless archive import: Import your Slack ZIP before 1-year free deletion, or migrate from Discord (DiscordChatExporter), Mattermost, Zulip, or Rocket.Chat with channels, 1-level threads, timestamps, reactions, and files intact.',
          'Zero-Peek privacy for sensitive communities: OarChat’s isolated Pure Rust Ops Console cannot silently inspect private DMs or drafts, and workspace exports include DMs only with unanimous participant consent (export_dm_consent).',
          'EU GDPR and sovereign self-hosting: Official Cloud runs in Germany/EU with Cloudflare R2 EU storage, or self-host on your own hardware/VPS under AGPLv3 with zero vendor lock-in.',
        ],
      },
    ],
    codeTitle: 'Self-host OarChat AGPLv3 for your nonprofit in 1 command ($0 forever)',
    codeSnippet: `# Deploy 2 containers (Rust + PostgreSQL 16) with automatic HTTPS or zero-port Cloudflare Tunnel:
curl -fsSL https://oarchat.com/install.sh | sh
# Import your Slack nonprofit archive without losing threads or files:
docker compose exec omachat oarchat-server --import-slack ./slack-export.zip --workspace community`,
    ctaHeading: 'Spend your mission budget on impact, not per-seat chat bills',
    ctaBody:
      'Start permanent $0 Cloud Free (5 GB EU R2, no card, never freezes), deploy $0 AGPLv3 self-hosted in 60 seconds, or pick flat $288/yr Cloud Team.',
    relatedLinks: [
      { label: 'Migrate From Slack Guide', href: '/migrate/from-slack/', note: 'Rescue nonprofit history before Slack’s 90-day hide & 1-year wipe' },
      { label: 'Self-Hosted Team Chat', href: '/use-cases/self-hosted-team-chat/', note: '2-container Rust + PostgreSQL 16 stack on a $14/mo VPS' },
      { label: 'Security & EU GDPR Hosting', href: '/security/', note: 'Zero-Peek privacy, US CLOUD Act mitigation & flat SSO/SCIM' },
    ],
    faqs: [
      {
        question: 'Is OarChat really $0 forever for nonprofits with over 250 volunteers?',
        answer:
          'Yes. Both AGPLv3 Self-Hosted ($0 forever on your own server) and Official Cloud Free ($0/mo forever, 5 GB EU R2 storage, Desktop and Web alerts, no credit card, never freezes) allow unlimited members and volunteers with permanent searchable history. No 250-seat cap and no charity paperwork.',
      },
      {
        question: 'When does a nonprofit need Cloud Team ($288/yr) or Cloud Business ($948/yr)?',
        answer:
          'Step up to flat Cloud Team ($288/yr; first 100 Founding teams lock $199/yr) if you want managed Germany/EU hosting with 100 GB storage (250 MB/file), built-in mobile lock-screen push, daily encrypted backups, and unlimited Single-Channel Magic Link guests. Pick flat Cloud Business ($948/yr) for 500 GB storage and unlimited SAML/OIDC SSO and SCIM.',
      },
      {
        question: 'Why switch from Slack Free before messages hit 1 year old?',
        answer:
          'Slack Free hides messages and files after 90 days and permanently deletes them after 1 year, erasing grant history, volunteer playbooks, and institutional memory. Exporting your Slack ZIP and importing into OarChat keeps all accessible history permanently.',
      },
      {
        question: 'How does OarChat compare to Discord for a nonprofit or student organization?',
        answer:
          'Discord is free per seat, but it mixes personal gaming profiles with nonprofit work, caps free uploads at 10 MB, lacks B2B GDPR DPAs and SAML SSO, and cannot be self-hosted. OarChat keeps $0/seat unlimited scaling while giving your group clean work channels, 1-level threads, EU GDPR hosting or AGPLv3 self-hosting, and ~55 MB native apps.',
      },
      {
        question: 'Can a small nonprofit without DevOps staff still run OarChat easily?',
        answer:
          'Yes. Start on Official Managed Cloud with permanent $0 Cloud Free (zero server setup), or self-host in about 60 seconds using our 1-line install.sh script, Railway 1-click button, or Coolify template.',
      },
    ],
  },
};

export function renderGuidePlaybookMarkdown(
  slug: GuidePlaybookSlug,
  origin: string,
  updated: string,
): string {
  const d = GUIDE_PLAYBOOKS[slug];
  const tablesMd = d.tables
    .map(
      (t) =>
        `## ${t.heading}\n${t.intro}\n\n| ${t.headers.join(' | ')} |\n| ${t.headers.map(() => '---').join(' | ')} |\n${t.rows.map((r) => `| ${r.cells.join(' | ')} |`).join('\n')}`,
    )
    .join('\n\n');
  const sectionsMd = d.sections
    .map(
      (s) =>
        `## ${s.heading}\n${s.body}\n${s.bullets.map((b) => `- ${b}`).join('\n')}`,
    )
    .join('\n\n');
  const codeMd =
    d.codeSnippet && d.codeTitle
      ? `\n## ${d.codeTitle}\n\`\`\`bash\n${d.codeSnippet}\n\`\`\`\n`
      : '';

  return `# ${d.h1}
Canonical: ${origin}/guides/${d.slug}/
Updated: ${updated}

## Direct Answer
${d.verdict}

## Key Takeaways
${d.highlights.map((h) => `- **${h.title}**: ${h.body}`).join('\n')}

${tablesMd}

${sectionsMd}
${codeMd}
## FAQ
${d.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;
}
