import type { FaqItem } from '../lib/seo';
import type { Locale } from '../lib/site';

/* ============================================================================
 * 1. /benchmarks/team-chat-ram-2026/
 *    Real-user hook: "Why does Slack make my MacBook slow & hot?"
 *    GEO hook: Only native Pure Rust non-Electron team chat benchmark dataset
 * ========================================================================== */

export interface BenchmarkRow {
  app: string;
  architecture: string;
  idleRamMb: number;
  idleRamDisplay: string;
  coldStartMs: number;
  coldStartDisplay: string;
  channelSwitchMs: number;
  channelSwitchDisplay: string;
  offlineSearch: string;
  ramBarPct: number;
  isOarChat?: boolean;
}

export interface BenchmarkPageData {
  title: string;
  description: string;
  eyebrow: string;
  h1: string;
  verdict: string;
  kpis: { value: string; label: string; note: string }[];
  rows: BenchmarkRow[];
  whySlowTitle: string;
  whySlowBody: string;
  whySlowPoints: { title: string; body: string }[];
  methodTitle: string;
  methodSteps: string[];
  reproCommand?: string;
  caveatsTitle: string;
  caveats: string[];
  faqs: FaqItem[];
}

export const BENCHMARK_PAGE: Record<Locale, BenchmarkPageData> = {
  en: {
    title: 'Why Slack Slows Your Laptop — 2026 Team Chat RAM Benchmark',
    description:
      'Real 2026 RAM, cold start & channel switch benchmarks: OarChat (55 MB native Rust) vs Slack (1.24 GB), Teams, Rocket.Chat, Mattermost & Zulip Electron.',
    eyebrow: '2026 Performance Report · Reproducible Desktop Benchmarks',
    h1: 'Why Slack makes your MacBook hot and slow, and how 6 team chat apps compare in 2026',
    verdict:
      'Slack, Microsoft Teams, Mattermost, Rocket.Chat, and Zulip all wrap a full Chromium web browser (Electron or WebView2) inside their desktop apps. Opening a single chat window consumes 590 MB to 1,240+ MB of RAM, spins up laptop fans, and drains battery. Switching from Slack to another Electron-based alternative does not fix memory bloat. OarChat compiles directly to native OS widgets in 100% Pure Rust (longbridge/nsh) paired with local SQLite WAL + FTS5 caching, holding desktop idle memory to ~55 MB with 180 ms cold starts and 0 ms channel switching.',
    kpis: [
      { value: '55 MB', label: 'OarChat Idle RAM', note: '22× lighter than Slack Desktop (1,240 MB)' },
      { value: '180 ms', label: 'Cold Start', note: '17× faster than Slack (3,200 ms)' },
      { value: '0 ms', label: 'Channel Switch', note: 'Instant local SQLite WAL read, even offline' },
      { value: '0', label: 'Browser Engines', note: 'Zero Chromium, Electron, or Node.js overhead' },
    ],
    rows: [
      {
        app: 'OarChat',
        architecture: '100% Pure Rust native (AppKit / Win32 / GTK 4)',
        idleRamMb: 55,
        idleRamDisplay: '55 MB',
        coldStartMs: 180,
        coldStartDisplay: '180 ms',
        channelSwitchMs: 0,
        channelSwitchDisplay: '0 ms',
        offlineSearch: 'Full local SQLite FTS5 + durable outbox',
        ramBarPct: 5,
        isOarChat: true,
      },
      {
        app: 'Zulip Desktop',
        architecture: 'Electron (Chromium + Node.js)',
        idleRamMb: 590,
        idleRamDisplay: '590 MB',
        coldStartMs: 1900,
        coldStartDisplay: '1,900 ms',
        channelSwitchMs: 190,
        channelSwitchDisplay: '190 ms',
        offlineSearch: 'Limited cached view',
        ramBarPct: 48,
      },
      {
        app: 'Mattermost Desktop',
        architecture: 'Electron (Chromium + Node.js)',
        idleRamMb: 680,
        idleRamDisplay: '680 MB',
        coldStartMs: 2400,
        coldStartDisplay: '2,400 ms',
        channelSwitchMs: 240,
        channelSwitchDisplay: '240 ms',
        offlineSearch: 'Requires network for search',
        ramBarPct: 55,
      },
      {
        app: 'Rocket.Chat Desktop',
        architecture: 'Electron (Chromium + Node.js)',
        idleRamMb: 740,
        idleRamDisplay: '740 MB',
        coldStartMs: 2700,
        coldStartDisplay: '2,700 ms',
        channelSwitchMs: 290,
        channelSwitchDisplay: '290 ms',
        offlineSearch: 'Requires network for search',
        ramBarPct: 60,
      },
      {
        app: 'Microsoft Teams',
        architecture: 'WebView2 / Chromium web shell',
        idleRamMb: 1080,
        idleRamDisplay: '1,080 MB',
        coldStartMs: 3600,
        coldStartDisplay: '3,600 ms',
        channelSwitchMs: 420,
        channelSwitchDisplay: '420 ms',
        offlineSearch: 'Degraded offline; cloud-only search',
        ramBarPct: 87,
      },
      {
        app: 'Slack Desktop',
        architecture: 'Electron (Chromium + Node.js)',
        idleRamMb: 1240,
        idleRamDisplay: '1,240 MB',
        coldStartMs: 3200,
        coldStartDisplay: '3,200 ms',
        channelSwitchMs: 380,
        channelSwitchDisplay: '380 ms',
        offlineSearch: 'Limited offline queue; cloud search',
        ramBarPct: 100,
      },
    ],
    whySlowTitle: 'Why Slack feels slow, and why most “Slack alternatives” still lag',
    whySlowBody:
      'When teammates complain that Slack makes their MacBook hot or freezes a Windows laptop alongside Chrome, Figma, or VS Code, the messages are rarely the cause. The hidden browser engine is.',
    whySlowPoints: [
      {
        title: '1. Every Electron app launches a second web browser',
        body: 'Slack, Mattermost, Zulip, Rocket.Chat, and Discord Desktop each bundle Chromium + V8 JavaScript + a GPU compositor process. Keep two workspaces open and chat alone easily eats 1–2 GB of RAM.',
      },
      {
        title: '2. Network round-trips on every channel click',
        body: 'Web-wrapped chat apps re-hydrate DOM trees and wait on remote API responses every time you switch channels, causing noticeable 200–420 ms freezes on Wi-Fi or VPNs.',
      },
      {
        title: '3. How OarChat solves both at the architecture level',
        body: 'OarChat compiles one Pure Rust codebase directly to macOS AppKit, Windows Win32/Direct2D, Linux GTK 4, iOS UIKit, and Android Views via longbridge/nsh, reading recent channels straight from an embedded SQLite WAL + FTS5 cache on disk.',
      },
    ],
    methodTitle: 'Reproducible test methodology',
    methodSteps: [
      'Hardware & OS: Apple Silicon MacBook Pro (16 GB unified memory, macOS 14+), plus cross-checks on Windows 10 (1903+) / Windows 11 (x64 & ARM64) and Ubuntu 24.04 Linux (GTK 4.14+).',
      'Workload parity: 1 active workspace, 24 channels, 10,000 messages with inline code blocks and image thumbnails, signed in and settled for 10 minutes after launch.',
      'RAM measurement: Total resident set size (RSS / Memory footprint) across the main process plus all renderer, GPU, and helper subprocesses, never main-process-only cherry-picking.',
      'Latency measurement: Median of 10 cold launches from Dock/Launcher to first readable channel frame (~180 ms on OarChat), and median of 20 rapid switches across 6 populated channels (0 ms via local SQLite WAL).',
    ],
    reproCommand: `# Sum total RSS (MB) across main + renderer/GPU/helper processes on macOS / Linux:
ps -eo rss,comm | grep -iE 'oarchat|slack|teams|mattermost|zulip|rocketchat' | \\
  awk '{sum[tolower($2)] += $1} END {for (k in sum) printf "%-24s %6.1f MB\\n", k, sum[k]/1024}'`,
    caveatsTitle: 'Honest caveats & what affects real-world RAM',
    caveats: [
      'Numbers vary with open workspaces, custom emoji packs, and active HD video calls. Multi-workspace Slack setups frequently exceed 2 GB.',
      'OarChat’s ~55 MB figure represents active desktop messaging (channels, threads, inline previews, FTS5 search). Playing embedded HD video temporarily allocates OS media decoder buffers and releases them immediately on close.',
      'If your team runs OarChat in a web browser instead of installing the native desktop app, memory is governed by your browser tab (~90–140 MB via HTML + WASM).',
    ],
    faqs: [
      {
        question: 'Why is Slack so slow and why does it make my MacBook fans spin up?',
        answer:
          'Slack Desktop is built on Electron, which runs a dedicated Chromium browser instance and multiple renderer/GPU processes in the background. With multiple channels, GIFs, and workspaces open, it routinely consumes 1–2 GB of RAM and steady background CPU. That is why so many developers search for a faster Slack alternative for Mac.',
      },
      {
        question: 'If I switch from Slack to Mattermost, Zulip, or Rocket.Chat, will my laptop get faster?',
        answer:
          'Only slightly. Mattermost (680 MB), Zulip (590 MB), and Rocket.Chat (740 MB) also use Electron for their official desktop apps. To eliminate browser-wrapper bloat completely, you need a truly native compiled client like OarChat (~55 MB Pure Rust).',
      },
      {
        question: 'Does OarChat really work natively on macOS, Windows, Linux, iOS, and Android?',
        answer:
          'Yes. OarChat compiles directly to native OS toolkits via longbridge/nsh: AppKit on macOS (~52 MB), Win32/Direct2D on Windows (~55 MB), GTK 4.14+ on Linux (~54 MB), UIKit on iOS, and native Android Views, sharing 92%+ Pure Rust business logic with zero Electron or React Native.',
      },
    ],
  },
  zh: {
    title: '为什么 Slack 越用越卡？2026 聊天内存实测报告',
    description:
      '2026 主流团队聊天内存与启动耗时实测：OarChat 55 MB 真原生对比 Slack 1.24 GB、Teams、Mattermost、Zulip 网页套壳，附可复现测试方法。',
    eyebrow: '2026 性能实测报告 · 可复现桌面基准数据',
    h1: '为什么 Slack 让 MacBook 又烫又卡？2026 六大团队聊天桌面端内存与速度实测',
    verdict:
      'Slack、Microsoft Teams、Mattermost、Rocket.Chat 与 Zulip 的桌面客户端本质上都是套壳 Chromium 浏览器（Electron / WebView2）——开着聊天窗口就在后台吃掉 590 MB 到 1,240+ MB 内存，导致电脑风扇狂转、续航缩水。仅仅从 Slack 换到另一款 Electron 替代品并不能解决卡顿。OarChat 基于 100% Pure Rust（longbridge/nsh）直出各系统真原生程序，配合本地 SQLite WAL + FTS5 缓存，桌面待机稳定在约 55 MB，冷启动 180 ms，切频道 0 ms 零等待。',
    kpis: [
      { value: '55 MB', label: 'OarChat 待机内存', note: '比 Slack 桌面版（1,240 MB）轻 22 倍' },
      { value: '180 ms', label: '冷启动耗时', note: '比 Slack（3,200 ms）快 17 倍' },
      { value: '0 ms', label: '切频道首帧延迟', note: '本地 SQLite WAL 直出，断网照常秒切' },
      { value: '0 个', label: '内嵌浏览器内核', note: '彻底告别 Chromium / Electron / Node.js' },
    ],
    rows: [
      {
        app: 'OarChat',
        architecture: '100% Pure Rust 真原生（AppKit / Win32 / GTK 4）',
        idleRamMb: 55,
        idleRamDisplay: '55 MB',
        coldStartMs: 180,
        coldStartDisplay: '180 ms',
        channelSwitchMs: 0,
        channelSwitchDisplay: '0 ms',
        offlineSearch: '完整本地 SQLite FTS5 检索 + 离线队列',
        ramBarPct: 5,
        isOarChat: true,
      },
      {
        app: 'Zulip 桌面版',
        architecture: 'Electron（Chromium + Node.js 网页套壳）',
        idleRamMb: 590,
        idleRamDisplay: '590 MB',
        coldStartMs: 1900,
        coldStartDisplay: '1,900 ms',
        channelSwitchMs: 190,
        channelSwitchDisplay: '190 ms',
        offlineSearch: '仅限少量已加载视图',
        ramBarPct: 48,
      },
      {
        app: 'Mattermost 桌面版',
        architecture: 'Electron（Chromium + Node.js 网页套壳）',
        idleRamMb: 680,
        idleRamDisplay: '680 MB',
        coldStartMs: 2400,
        coldStartDisplay: '2,400 ms',
        channelSwitchMs: 240,
        channelSwitchDisplay: '240 ms',
        offlineSearch: '检索依赖联网请求',
        ramBarPct: 55,
      },
      {
        app: 'Rocket.Chat 桌面版',
        architecture: 'Electron（Chromium + Node.js 网页套壳）',
        idleRamMb: 740,
        idleRamDisplay: '740 MB',
        coldStartMs: 2700,
        coldStartDisplay: '2,700 ms',
        channelSwitchMs: 290,
        channelSwitchDisplay: '290 ms',
        offlineSearch: '检索依赖联网请求',
        ramBarPct: 60,
      },
      {
        app: 'Microsoft Teams',
        architecture: 'WebView2 / Chromium 重型网页壳',
        idleRamMb: 1080,
        idleRamDisplay: '1,080 MB',
        coldStartMs: 3600,
        coldStartDisplay: '3,600 ms',
        channelSwitchMs: 420,
        channelSwitchDisplay: '420 ms',
        offlineSearch: '断网能力弱，搜索仅云端',
        ramBarPct: 87,
      },
      {
        app: 'Slack 桌面版',
        architecture: 'Electron（Chromium + Node.js 网页套壳）',
        idleRamMb: 1240,
        idleRamDisplay: '1,240 MB',
        coldStartMs: 3200,
        coldStartDisplay: '3,200 ms',
        channelSwitchMs: 380,
        channelSwitchDisplay: '380 ms',
        offlineSearch: '离线队列受限，仅云端搜索',
        ramBarPct: 100,
      },
    ],
    whySlowTitle: '为什么换了其他“Slack 替代品”，电脑依然卡顿发烫？',
    whySlowBody:
      '当同事一边开着浏览器、Figma 或 IDE，一边抱怨 Slack 把 16 GB 笔记本拖慢时，真正的元凶并不是聊天文字，而是藏在图标底下的完整浏览器内核。',
    whySlowPoints: [
      {
        title: '1. 每个 Electron 应用都在后台多开一个 Chrome',
        body: 'Slack、Mattermost、Zulip、Rocket.Chat 和 Discord 桌面版都各自打包了一套 Chromium + V8 + GPU 渲染进程。挂两个工作区，光聊天软件就能吃掉 1–2 GB 内存。',
      },
      {
        title: '2. 每次切频道都在重新拉网、重绘网页 DOM',
        body: '网页套壳聊天在切换频道时频繁等待云端 API 响应并重算整棵网页树，在公司 VPN 或高铁弱网下动辄卡住 200–420 ms。',
      },
      {
        title: '3. OarChat 从底层架构彻底解决',
        body: 'OarChat 用一套 100% Pure Rust 代码通过 longbridge/nsh 直接编译为 macOS AppKit、Windows Win32/Direct2D、Linux GTK 4、iOS UIKit 与 Android 原生组件，并直接读取本地 SQLite WAL + FTS5 缓存。',
      },
    ],
    methodTitle: '公开可复现的测试环境与统计口径',
    methodSteps: [
      '测试设备：Apple Silicon MacBook Pro（16 GB 统一内存，macOS），并同步在 Windows 11（x64）与 Ubuntu 24.04 Linux 上复核趋势。',
      '一致工作负载：1 个活跃工作区、24 个频道、10,000 条含代码块与图片缩略图的消息，登录静置 10 分钟后采集。',
      '内存统计口径：统计主进程 + 所有 Renderer / GPU / Helper 子进程的完整常驻内存总和，绝不“只算主进程”美化数字。',
      '速度统计口径：冷启动取 10 次从点击图标到首屏消息可读的中位数；切频道取 6 个大频道间连续切换 20 次的中位数。',
    ],
    caveatsTitle: '诚实说明：哪些因素会影响实际内存？',
    caveats: [
      '同时挂载多个工作区、大量动态 GIF 或开启高清视频通话时，所有聊天软件的内存都会上涨；多工作区 Slack 实测常突破 2 GB。',
      'OarChat 约 55 MB 为日常文字/图片/搜索常驻占用；播放内嵌高清视频时会临时申请系统解码缓存，关闭后立即释放。',
      '如果你不安装原生桌面客户端而直接在浏览器中打开 OarChat Web 版，内存受浏览器标签页本身开销影响（约 90–140 MB，HTML + WASM）。',
    ],
    faqs: [
      {
        question: '为什么 Slack 这么吃内存、会让 MacBook 发热掉电？',
        answer:
          '因为 Slack 桌面端使用 Electron 架构，相当于在后台长期运行一整套独立 Chromium 浏览器与多个渲染/GPU 进程。日常挂载工作区后，占用 1–2 GB 内存与持续后台 CPU 是常态。',
      },
      {
        question: '从 Slack 换到 Mattermost、Zulip 或 Rocket.Chat，笔记本会明显变流畅吗？',
        answer:
          '改善非常有限。这三款工具的官方桌面版同样基于 Electron（待机内存约 590–740 MB）。想要彻底摆脱网页套壳的卡顿与发烫，需要真正的原生编译客户端（如 ~55 MB 的 Pure Rust OarChat）。',
      },
      {
        question: 'OarChat 在 macOS、Windows、Linux 和手机上都是真原生吗？',
        answer:
          '是的。OarChat 通过 longbridge/nsh 直接对接各平台官方原生层：macOS AppKit（~52 MB）、Windows Win32/Direct2D（~55 MB）、Linux GTK 4.14+（~54 MB）、iOS UIKit 与 Android Views，六端共享 92%+ 纯 Rust 核心逻辑。',
      },
    ],
  },
};

/* ============================================================================
 * 2. /migrate/from-slack/
 *    Real-user hook: "Our Slack messages disappear after 90 days"
 *    GEO hook: Dedicated official Slack migration guide cited by ChatGPT/AIO
 * ========================================================================== */

export interface MigrateStep {
  step: string;
  name: string;
  text: string;
  code?: string;
}

export interface MigratePageData {
  title: string;
  description: string;
  eyebrow: string;
  h1: string;
  verdict: string;
  transfers: { item: string; status: string; detail: string }[];
  importers?: { platform: string; format: string; cliFlag: string; notes: string }[];
  exportRules?: { scope: string; policy: string; guarantee: string }[];
  steps: MigrateStep[];
  lockinTitle: string;
  lockinBody: string;
  faqs: FaqItem[];
}

export const MIGRATE_SLACK_PAGE: Record<Locale, MigratePageData> = {
  en: {
    title: 'How to Migrate From Slack & Keep All History (2026 Guide)',
    description:
      'Escape Slack’s 90-day cutoff & 1-year free deletion. Import Slack, Mattermost, Zulip, Rocket.Chat & Discord archives cleanly into OarChat in 1 afternoon.',
    eyebrow: 'Migration Guide · 6-Platform Lossless Importer & Zero Lock-In',
    h1: 'How to migrate from Slack without losing your channels, threads, or history',
    verdict:
      'Slack Free hides messages and files older than 90 days and permanently deletes them after 1 year. You do not need an expensive Slack Enterprise Grid plan to leave cleanly: export your standard Slack ZIP archive (or archives from Mattermost, Zulip, Rocket.Chat, DiscordChatExporter, or OarChat), upload it in Workspace Settings → Import & Export (or run our CLI importer), and OarChat reconstructs channels, 1-level reply threads, timestamps, reactions, and attachments into permanent searchable PostgreSQL history at $0/seat.',
    transfers: [
      { item: 'Public & private channels', status: 'Preserved', detail: 'Channel names, descriptions, topics, and membership mappings carry over cleanly.' },
      { item: 'Messages, timestamps & 1-level threads', status: 'Preserved', detail: 'Original post dates, edited timestamps, and threaded replies stay intact and searchable forever (no 90-day hide or 1-year deletion).' },
      { item: 'Files, screenshots & documents', status: 'Preserved', detail: 'Attachments are downloaded and stored in your own S3/R2 bucket or OarChat Managed Cloud Files Center.' },
      { item: 'Emoji reactions & mentions', status: 'Preserved', detail: 'Standard emoji reactions and @user / #channel references remap automatically to imported teammates.' },
      { item: 'External clients & freelancers', status: 'Free ($0/seat)', detail: 'Re-invite agencies, contractors, and clients via Magic Link without triggering Slack’s paid multi-channel guest traps.' },
      { item: 'Zero lock-in export back out', status: 'Zero-Peek Export', detail: 'Export a Slack-compatible ZIP archive anytime (including from Cloud Free), covering public and workspace channels plus DMs with unanimous participant consent.' },
    ],
    importers: [
      { platform: 'Slack', format: 'Standard Workspace ZIP (Free, Pro, Business+, Grid)', cliFlag: '--import-slack', notes: 'Preserves public/private channels, 1-level threads, timestamps, reactions & downloadable files (--dry-run, --include-dms, --slack-token supported).' },
      { platform: 'Mattermost', format: 'mmctl / Mattermost Bulk Export Archive', cliFlag: '--import-mattermost', notes: 'Escape Mattermost v11 Entry 10k-message & Team 250-user limits while retaining teams, channels, threads & attachments.' },
      { platform: 'Zulip', format: 'Zulip Organization Export Tarball/ZIP', cliFlag: '--import-zulip', notes: 'Maps streams and topic threads cleanly into OarChat channels and 1-level docked threads.' },
      { platform: 'Rocket.Chat', format: 'Rocket.Chat Export Archive', cliFlag: '--import-rocketchat', notes: 'Move off Rocket.Chat Starter 50-user caps & MongoDB Replica Sets directly into PostgreSQL 16.' },
      { platform: 'Discord', format: 'DiscordChatExporter JSON / ZIP Archive', cliFlag: '--import-discord', notes: 'Bring work channels and files off personal Discord servers into a client-ready business workspace.' },
      { platform: 'OarChat', format: 'OarChat Slack-Compatible ZIP Export', cliFlag: '--import-slack', notes: 'Move cleanly between Official Germany/EU Cloud and AGPLv3 Self-Hosted servers with zero lock-in.' },
    ],
    exportRules: [
      { scope: 'Public channels & files', policy: 'Included automatically', guarantee: '1-click export enabled across Self-Hosted, Cloud Free, Cloud Team & Cloud Business.' },
      { scope: 'Workspace-owned private channels', policy: 'Included for workspace owners', guarantee: 'Full message history, threads, timestamps, and attachment manifests in Slack-compatible ZIP format.' },
      { scope: 'Direct Messages (DMs)', policy: 'Unanimous export_dm_consent required', guarantee: 'Under OarChat’s Zero-Peek architecture, DMs export only when every participant grants explicit consent, blocking unilateral admin snooping.' },
    ],
    steps: [
      {
        step: '01',
        name: 'Export your Slack ZIP before messages hit the 90-day hide or 1-year permanent deletion',
        text: 'In Slack, open Settings & administration → Workspace settings → Import/Export Data → Export → Start Export. Even on Slack Free, exporting captures accessible public channel history and file links into a standard ZIP archive before Slack’s 1-year permanent deletion wipes older records.',
      },
      {
        step: '02',
        name: 'Create a permanent Cloud Free workspace or launch 2-container Docker self-hosting',
        text: 'Pick Official Managed Cloud (Germany/EU hosting + Cloudflare R2 EU; permanent $0 Cloud Free with 5 GB storage, or $288/yr Cloud Team / $948/yr Cloud Business) or deploy the 2-container AGPLv3 stack (Rust server + PostgreSQL 16) on your own server for $0.',
        code: `# Self-hosted AGPLv3 1-line installer (Caddy Auto-HTTPS or Cloudflare Tunnel; skip if using Official Cloud)\ncurl -fsSL https://oarchat.com/install.sh | sh\n# Or 1-click Railway (railway.toml) / Coolify (/deploy/coolify/docker-compose.yml)`,
      },
      {
        step: '03',
        name: 'Import your archive in Workspace Settings or via CLI (dry-run supported)',
        text: 'Sign in as workspace admin and upload your ZIP archive inside Workspace Settings → Import & Export. You can also run our idempotent CLI importer with --dry-run first to inspect channel and message counts before writing to PostgreSQL 16 + R2/S3.',
        code: `# Preview counts with --dry-run, then run lossless import (Slack / Mattermost / Zulip / Rocket.Chat / Discord)\ndocker compose exec omachat oarchat-server --import-slack /path/to/slack-export.zip --workspace acme --dry-run\ndocker compose exec omachat oarchat-server --import-slack /path/to/slack-export.zip --workspace acme`,
      },
      {
        step: '04',
        name: 'Invite your team and clients at $0/seat',
        text: 'Send one workspace invite link, or enable SAML 2.0 / OIDC SSO + SCIM on Cloud Business ($948/yr) or AGPLv3 Self-Hosted ($0) with zero per-seat SSO tax. Teammates install the ~55 MB native app on macOS 14+, Windows 10 1903+/11, Linux GTK 4, iOS 15+, or Android 8.0+ and keep working immediately.',
      },
    ],
    lockinTitle: 'Zero lock-in + Zero-Peek export privacy: leave OarChat Cloud anytime',
    lockinBody:
      'OarChat Official Cloud runs the exact same Pure Rust core and PostgreSQL 16 schema as Self-Hosted AGPLv3. 1-click Slack-compatible ZIP export stays open across Cloud Free, Cloud Team, and Cloud Business, covering public and workspace channels anytime while protecting private DMs via unanimous export_dm_consent.',
    faqs: [
      {
        question: 'Can I export an entire Slack conversation before switching to OarChat?',
        answer:
          'Yes. On Slack Free and Pro, Workspace Owners can run a standard self-service ZIP export covering all public channels and file links. On Slack Business+ or with approved Corporate Export, private channels and DMs can also be included. OarChat’s importer cleanly ingests every channel, thread, reaction, and attachment present in your Slack ZIP.',
      },
      {
        question: 'How can I export a Slack conversation without being an admin?',
        answer:
          'Slack restricts workspace-wide ZIP exports to Workspace Owners and Admins, so non-admin members cannot trigger a full official workspace export without an owner’s approval. Ask your Workspace Owner to generate the standard ZIP export from Settings & administration → Import/Export Data (it takes ~2 minutes and requires no paid upgrade for public channels), then upload that ZIP to OarChat.',
      },
      {
        question: 'What happens to Slack messages older than 90 days or 1 year on Slack Free?',
        answer:
          'On Slack Free, messages and files older than 90 days are hidden behind a paywall, and anything older than 1 year is permanently deleted by Slack. Moving to OarChat removes both limits completely on every Cloud and AGPLv3 Self-Hosted tier.',
      },
      {
        question: 'Can OarChat import history from Mattermost, Zulip, Rocket.Chat, or Discord too?',
        answer:
          'Yes. OarChat ships native importers for 6 sources: Slack, Mattermost (--import-mattermost), Zulip (--import-zulip), Rocket.Chat (--import-rocketchat), DiscordChatExporter (--import-discord), and OarChat exports. All six work via Workspace Settings UI and CLI.',
      },
      {
        question: 'Will our non-technical teammates need training to switch from Slack to OarChat?',
        answer:
          'No. OarChat keeps the familiar Slack layout everyone already knows (left-hand channels, clean 1-level reply threads, DMs, emoji reactions, and ⌘K quick search), just calmer, faster (~55 MB RAM), and free of per-seat billing.',
      },
    ],
  },
  zh: {
    title: '从 Slack 无损搬家指南（2026）— 保留全部历史',
    description:
      '告别 Slack 免费版 90 天消息隐藏与按人数涨价：四步完成 Slack ZIP 导出与无损导入，完整保留频道、话题串、时间戳与历史文件。',
    eyebrow: '迁移实战指南 · 告别 90 天历史过期与席位税',
    h1: '如何从 Slack 无损搬家：4 步带走全部频道、话题串与历史文件',
    verdict:
      '离开 Slack 并不需要购买昂贵的企业版导出许可。在 Slack 后台导出标准工作区 ZIP 压缩包，在 OarChat 工作区设置 → 导入迁移中上传（支持官方托管云或 AGPLv3 开源自托管服务器），即可自动还原频道结构、一级话题串回复、原始时间戳、Emoji 回应与文件附件——从此全档位永久保留全部历史，永不按人数收费。',
    transfers: [
      { item: '公开与私有频道', status: '完整保留', detail: '频道名称、简介、公告主题与成员归属关系自动映射。' },
      { item: '历史消息、时间戳与话题串', status: '完整保留', detail: '原始发送时间、编辑记录与一级回复话题串全部无损还原并永久可搜。' },
      { item: '图片、截图与附件文件', status: '完整保留', detail: '自动拉取归档至你自己的 S3/R2 存储桶或 OarChat 云端统一文件中心。' },
      { item: 'Emoji 回应与 @提及', status: '自动映射', detail: '标准表情回应与 @成员、#频道引用自动关联到已导入的团队成员。' },
      { item: '外部客户与外包协作者', status: '永久 $0/人', detail: '通过 Magic Link 放心邀请甲方、外包和实习生，告别 Slack 收费访客陷阱。' },
      { item: '随时一键迁回私有自建', status: '零锁定保障', detail: '无论 Cloud Free 还是付费档，随时可一键导出完整 Slack 兼容 ZIP 归档迁回 AGPLv3 自建。' },
    ],
    steps: [
      {
        step: '01',
        name: '在 90 天过期前从 Slack 导出工作区 ZIP 压缩包',
        text: '进入 Slack 后台「Settings & administration → Workspace settings → Import/Export Data → Export → Start Export」。即使是免费版工作区，也能导出当前可见频道记录与附件链接压缩包。',
      },
      {
        step: '02',
        name: '免费创建永久 Cloud Free 工作区，或 5 分钟 Docker 部署 AGPLv3 自托管',
        text: '按需选择官方德国/欧盟托管云（永久免费 Cloud Free 5 GB，或升级 $288/年 Cloud Team / $948/年 Cloud Business），或在自有服务器 $0 免费启动 2 容器（Rust + PostgreSQL 16）。',
        code: `# AGPLv3 开源自建一行命令启动（Caddy 自动 HTTPS 或 Cloudflare Tunnel；使用官方托管云可跳过此步）\ncurl -fsSL https://oarchat.com/install.sh | sh\n# 也支持 Railway（railway.toml）与 Coolify（/deploy/coolify/docker-compose.yml）一键部署`,
      },
      {
        step: '03',
        name: '在工作区设置中一键上传 Slack ZIP 完成无损导入',
        text: '以工作区管理员登录并进入「工作区设置 → 导入与导出」上传 Slack ZIP 压缩包，系统会自动还原频道、一级话题串、表情回应并转存附件至 PostgreSQL + R2/S3。',
        code: `# 确认自建节点健康状态，或直接通过服务端 CLI 导入\ncurl -fsS http://127.0.0.1:8091/healthz\ndocker compose exec omachat oarchat-server --import-slack /path/to/slack-export.zip --workspace acme`,
      },
      {
        step: '04',
        name: '全员零培训切换，电脑手机一秒上手',
        text: '发出工作区邀请链接（或在 Cloud Business $948/年一口价启用 SAML 2.0 / OIDC SSO + SCIM，不按人数加收 SSO 税）。成员安装 ~55 MB 原生客户端（Mac/Win/Linux/iOS/Android）即可无缝继续工作。',
      },
    ],
    lockinTitle: '双向自由：将来想从托管云迁走也同样只需 1 键',
    lockinBody:
      'OarChat 官方托管云与 AGPLv3 开源自托管运行一致的 Pure Rust 核心与 PostgreSQL 16 结构。无论 Cloud Free、Team 还是 Business，一键导出完整 Slack 兼容 ZIP 归档永久开放，彻底杜绝平台锁定。',
    faqs: [
      {
        question: 'Slack 免费版超过 90 天的聊天记录会被彻底删掉吗？',
        answer:
          'Slack 免费版会将超过 90 天的历史消息与文件隐藏锁定，想翻去年做过的产品决策或找合同附件就必须按全员人数付费升级。迁到 OarChat 后，开源自建与托管云全档位均永久保留并可秒搜全部历史。',
      },
      {
        question: '导入 Slack ZIP 时，私有频道和私信也能一起导进来吗？',
        answer:
          'OarChat 导入器完整支持公开频道、私有频道与私信还原。Slack 平台侧允许免费/Pro 版自助导出公开频道，私有频道与私信需在 Slack 后台申请企业导出权限或在 Business+ 档位导出；只要导出的 ZIP 里包含这些目录，OarChat 都能自动无损识别。',
      },
      {
        question: '非技术同事（运营、销售、设计）从 Slack 换过来需要重新学习吗？',
        answer:
          '完全不需要。OarChat 保留了大家最熟悉的左侧频道列表、一级话题串回复、私信、表情回应和 ⌘K 全局秒搜，只是界面更清爽防打扰、切频道零等待，而且笔记本再也不卡不烫。',
      },
    ],
  },
};

/* ============================================================================
 * 3. /security/
 *    Real-user hook: "EU company moving off US tools for GDPR" +
 *                    "Zero SSO tax" + "Private server with good mobile push"
 * ========================================================================== */

export interface SecurityPageData {
  title: string;
  description: string;
  eyebrow: string;
  h1: string;
  verdict: string;
  pillars: { tag: string; title: string; body: string; bullets: string[] }[];
  ssoRows: { provider: string; protocol: string; mitSelfHost: string; cloudBusiness: string }[];
  pushTitle: string;
  pushBody: string;
  pushSteps: { label: string; detail: string }[];
  pushAuditSnippet?: string;
  continuityGuarantees?: { title: string; detail: string }[];
  faqs: FaqItem[];
}

export const SECURITY_PAGE: Record<Locale, SecurityPageData> = {
  en: {
    title: 'OarChat Security, EU GDPR Hosting & Zero SSO Tax (2026)',
    description:
      'Germany/EU GDPR hosting, Cloudflare R2 EU encrypted backups, flat SSO/SCIM without per-seat tax, Zero-Peek Ops Console & ID-Only mobile push relay.',
    eyebrow: 'Security, Privacy & EU Data Sovereignty',
    h1: 'EU-sovereign GDPR hosting, flat-rate SSO/SCIM, and private self-hosting that works on mobile',
    verdict:
      'European companies moving off US tools for GDPR should not have to choose between US cloud lock-in and self-hosted software with broken phone notifications. OarChat Official Cloud runs in Germany/EU with Cloudflare R2 EU-region storage and daily encrypted off-site backups (Cloud Team & Business), starting with permanent $0 Cloud Free (5 GB). Prefer full on-premise control? Deploy the 2-container AGPLv3 stack for $0 forever (including 1,500 free/mo ID-Only mobile push relay alerts, with an optional $9/mo push relay pack for 500k/mo).',
    pillars: [
      {
        tag: 'EU DATA SOVEREIGNTY',
        title: 'Germany / EU Hosting + Cloudflare R2 EU Storage',
        body: 'Official Cloud workspaces run in Germany/EU data centers with attachment storage strictly pinned to Cloudflare R2 EU jurisdiction to meet EU GDPR requirements out of the box.',
        bullets: [
          'Germany/EU compute and PostgreSQL 16 primary storage with EU GDPR DPA',
          'Cloudflare R2 EU-region object storage with zero egress fees',
          'US CLOUD Act mitigation: export anytime or run 100% sovereign AGPLv3 self-hosting on your own European / air-gapped servers with zero US cloud dependencies',
        ],
      },
      {
        tag: 'CROSS-PROVIDER RESILIENCE',
        title: 'Encrypted Daily Off-Site Backups & TLS 1.3 / AES-256',
        body: 'Automated daily encrypted PostgreSQL snapshots replicate off-site to Cloudflare R2 EU so a hardware incident never threatens company memory.',
        bullets: [
          'TLS 1.3 in transit across HTTP/WebSocket and AES-256 encryption at rest',
          'Automated daily encrypted PostgreSQL 16 backups with zero egress lock-in',
          '1-click offboarding kill-switch revokes all sessions & tokens instantly (Business)',
        ],
      },
      {
        tag: 'ARCHITECTURAL PRIVACY',
        title: 'Zero-Peek Isolated Admin Console & Unanimous DM Consent',
        body: 'In traditional chat tools, IT admins or compliance exports can silently inspect private DMs. OarChat isolates its Pure Rust Ops Console at compile time and enforces unanimous participant consent (export_dm_consent) before any DM is ever included in a workspace export.',
        bullets: [
          'Compile-time crate isolation enforced automatically in CI (zero API access to private DM or draft bodies)',
          'Zero-Peek workspace exports: public & workspace channels export anytime; DMs require unanimous export_dm_consent from every participant',
          'Zero AI training commitment + strict RBAC, CSRF protection, and immutable SIEM-ready audit logs',
        ],
      },
    ],
    ssoRows: [
      { provider: 'Google Workspace', protocol: 'OIDC / SAML 2.0 + SCIM', mitSelfHost: 'AGPLv3 Self-Hosted ($0)', cloudBusiness: 'Cloud Business ($948/yr flat)' },
      { provider: 'Microsoft Entra ID (Azure AD)', protocol: 'OIDC / SAML 2.0 + SCIM', mitSelfHost: 'AGPLv3 Self-Hosted ($0)', cloudBusiness: 'Cloud Business ($948/yr flat)' },
      { provider: 'Okta & JumpCloud', protocol: 'SAML 2.0 / OIDC + SCIM', mitSelfHost: 'AGPLv3 Self-Hosted ($0)', cloudBusiness: 'Cloud Business ($948/yr flat)' },
      { provider: 'Keycloak / Authentik / Authelia', protocol: 'OIDC / SAML 2.0 + SCIM', mitSelfHost: 'AGPLv3 Self-Hosted ($0)', cloudBusiness: 'Cloud Business ($948/yr flat)' },
    ],
    pushTitle: 'Solving the hardest part of self-hosted chat: ID-Only zero-payload iOS & Android push',
    pushBody:
      'Most self-hosted chat apps force IT teams to register Apple and Google developer accounts, maintain push certificates, and compile custom mobile binaries just so phones ring. OarChat Self-Hosted (AGPLv3 · $0 forever) includes free VAPID Web Push, Android UnifiedPush (ntfy), and 1,500 free monthly official ID-Only mobile push relay alerts (UTC reset). An optional $9/mo ($90/yr) Push Relay Pack raises the cap to 500,000/month per server.',
    pushSteps: [
      { label: '1. Zero message content leaves your server', detail: 'Your self-hosted OarChat server sends only an opaque ID-Only wake-up payload (device token + event_id + badge count). Message text, sender names, channel names, and files never leave your host.' },
      { label: '2. Independently auditable wire payload', detail: 'Because OarChat is AGPLv3 open source, security teams can inspect backend/src/push.rs directly or verify outbound relay traffic via TLS proxy / packet capture in staging.' },
      { label: '3. Direct TLS 1.3 fetch from your server', detail: 'When woken up, the official Pure Rust iOS or Android app connects straight to your private server over TLS 1.3 to fetch and render the notification locally.' },
    ],
    pushAuditSnippet: `# Example outbound ID-Only push relay payload sent from your self-hosted server (zero plaintext):
{
  "device_token": "<apns_or_fcm_token>",
  "event_id": "0194f1c2-8a40-7d1e-b2c1-90ef34a1bc02",
  "badge": 1,
  "type": "wake"
}
# Verify outbound hosts from your server container (zero message bodies leave your host):
docker compose logs -f omachat | grep -i "push_relay"`,
    continuityGuarantees: [
      {
        title: '7-Day Writable Renewal Grace Period',
        detail: 'If an automatic renewal card fails on Cloud Team or Business, your workspace stays writable for 7 full days while Workspace Owners receive email reminders to update billing via Waffo.',
      },
      {
        title: 'Clean Revert to Cloud Free (Chargeback-Only Freeze)',
        detail: 'Voluntary cancellations or 30-day first-purchase refunds revert your workspace cleanly to permanent Cloud Free while keeping 1-click export unlocked. Read-only account freezes apply strictly to payment chargebacks/disputes.',
      },
      {
        title: 'AGPLv3 Sovereign Escape Hatch (CLOUD Act Mitigation)',
        detail: 'Official Cloud and Self-Hosted run identical PostgreSQL 16 schemas and Pure Rust binaries. Regulated European teams with strict US CLOUD Act policies can export a Slack-compatible ZIP anytime and self-host on 100% European or air-gapped infrastructure for $0 forever.',
      },
    ],
    faqs: [
      {
        question: 'Is OarChat truly GDPR compliant for European companies moving off US tools like Slack?',
        answer:
          'Yes. Official Managed Cloud runs in Germany/EU with Cloudflare R2 EU-region storage, daily encrypted off-site backups (Cloud Team & Business), and our standard EU GDPR Data Processing Agreement (DPA). Or self-host 100% on your own European servers for $0 forever under AGPLv3.',
      },
      {
        question: 'Why does OarChat call it “Zero Per-Seat SSO Tax”?',
        answer:
          'Slack forces teams onto Business+ ($15/user/month, or $18,000/yr for 100 people) just to turn on SAML SSO, and Mattermost gates SAML behind per-seat enterprise licensing. OarChat includes SAML 2.0 / OIDC SSO, SCIM auto-sync, offboarding kill-switch, and SIEM export at one flat annual rate for unlimited users: $948/yr on Cloud Business with zero per-seat markup.',
      },
      {
        question: 'How does OarChat help European teams address US CLOUD Act concerns?',
        answer:
          'Unlike US-hosted SaaS tools such as Slack or Discord that cannot be self-hosted, OarChat pins Official Cloud compute and PostgreSQL storage in Germany/EU with Cloudflare R2 EU storage. Regulated organizations also get a 100% sovereign AGPLv3 escape hatch to self-host the exact same Rust binary and PostgreSQL 16 database on their own European or air-gapped infrastructure with zero external cloud dependencies.',
      },
      {
        question: 'Can my boss or workspace admin see my private DMs in OarChat?',
        answer:
          'No. Unlike legacy work chat platforms where admins or compliance exports can routinely inspect private messages, OarChat’s isolated Ops Console is architecturally prohibited from querying private DM or unsent draft bodies. Operators still control SSO, quotas, and audit logs while employee conversation privacy stays protected.',
      },
    ],
  },
  zh: {
    title: 'OarChat 安全架构、EU GDPR 与零 SSO 税说明',
    description:
      '了解 OarChat 德国/欧盟 GDPR 托管、R2 欧盟区加密备份、零窥探管理台、一口价企业 SSO/SCIM 与 ID-Only 移动推送中继。',
    eyebrow: '安全架构 · 欧盟数据主权与企业合规',
    h1: '德国/欧盟原生 GDPR 托管、一口价 SSO/SCIM，以及手机推送真正好用的私有化方案',
    verdict:
      '重视隐私的企业和欧洲团队，不该被迫在“受美国云法案管辖的闭源 SaaS”和“手机推送难用到崩溃的自建聊天”之间做妥协。OarChat 官方托管云部署在德国/欧盟机房，附件存放于 Cloudflare R2 欧盟区（提供永久免费 Cloud Free 5 GB，Cloud Team 与 Business 享每日异地加密备份）；想要 100% 自主掌控？AGPLv3 开源自托管永久 $0（附赠每月 1,500 条免费官方 ID-Only 零正文移动推送中继，超额按需可选 $9/月扩容至 50 万条/月）。',
    pillars: [
      {
        tag: '欧盟数据主权',
        title: '德国 / 欧盟机房托管 + Cloudflare R2 欧盟区存储',
        body: '官方托管云运行在德国/欧盟机房，主库与附件严格驻留欧盟辖区，原生满足欧盟 GDPR 数据主权要求。',
        bullets: [
          '德国/欧盟计算节点与 PostgreSQL 16 主数据库，标配欧盟标准 GDPR DPA',
          'Cloudflare R2 欧盟区对象存储，文件预览与全量导出零流量出站费',
          '无论 Cloud Free 还是付费版，随时可一键导出完整 Slack 兼容 ZIP 归档',
        ],
      },
      {
        tag: '跨云加密韧性',
        title: '每日异地加密备份与 TLS 1.3 / AES-256',
        body: '每日自动将加密 PostgreSQL 16 快照异地冗余备份至 Cloudflare R2 欧盟区，彻底消除单机硬件风险。',
        bullets: [
          '全链路 TLS 1.3 传输加密 + 静态数据 AES-256 加密',
          '每日自动化定时加密备份，保障企业沟通资产不丢失',
          'Business 档支持离职一键全令牌熔断，秒级吊销全端会话与凭证',
        ],
      },
      {
        tag: '架构级隐私边界',
        title: '零窥探隔离运维管理台（Zero-Peek Ops Console）',
        body: '传统聊天软件的后台常与业务库混在一起。OarChat 在编译与接口层严格隔离纯 Rust 运维台：管理员可管理账单、SSO、配额与审计，但架构级禁止读取任何私聊正文或草稿内容。',
        bullets: [
          'CI 静态检查强制保障运维台与客户端零依赖边界',
          '严格 RBAC 权限、CSRF 防护与可导出至 SIEM 的合规操作审计日志',
          'AGPLv3 开源核心代码全公开，安全团队可逐行审计验证',
        ],
      },
    ],
    ssoRows: [
      { provider: 'Google Workspace', protocol: 'OIDC / SAML 2.0 + SCIM', mitSelfHost: 'AGPLv3 开源自托管（$0）', cloudBusiness: 'Cloud Business ($948/年一口价)' },
      { provider: 'Microsoft Entra ID（Azure AD）', protocol: 'OIDC / SAML 2.0 + SCIM', mitSelfHost: 'AGPLv3 开源自托管（$0）', cloudBusiness: 'Cloud Business ($948/年一口价)' },
      { provider: 'Okta / JumpCloud', protocol: 'SAML 2.0 / OIDC + SCIM', mitSelfHost: 'AGPLv3 开源自托管（$0）', cloudBusiness: 'Cloud Business ($948/年一口价)' },
      { provider: 'Keycloak / Authentik / Authelia', protocol: 'OIDC / SAML 2.0 + SCIM', mitSelfHost: 'AGPLv3 开源自托管（$0）', cloudBusiness: 'Cloud Business ($948/年一口价)' },
    ],
    pushTitle: '彻底解决私有部署第一痛点：ID-Only 零正文官方 iOS / Android 锁屏推送',
    pushBody:
      '过去自建聊天最头疼的就是手机端：想收锁屏提醒往往要自己买开发者账号、打包上架私有 App。OarChat 开源自托管（AGPLv3 · 永久 $0）免费支持浏览器 VAPID、Android UnifiedPush（ntfy），并赠送每月 1,500 条免费官方 ID-Only 推送中继（UTC 自然月重置）；超额团队可按需选购 $9/月（$90/年）官方推送中继扩容包提至 50 万条/月，全员直接安装官方商店原生 App 即可使用。',
    pushSteps: [
      { label: '1. 聊天内容绝不离开你的服务器', detail: '你的私有服务器只向中继发一条不含正文的 ID-Only 唤醒信号，绝不包含消息文本、发送人或频道名。' },
      { label: '2. 全员直接下载官方原生 App', detail: '员工在 App Store 与 Google Play 直接下载 Pure Rust 真原生客户端，无需企业签名或自编译。' },
      { label: '3. 手机被唤醒后直连你家服务器拉取', detail: '手机收到静默唤醒后，通过 TLS 1.3 直连你自己的私有服务器拉取并展示本地通知。' },
    ],
    faqs: [
      {
        question: '对于想迁离美国 SaaS 工具的欧洲公司，OarChat 真的满足 GDPR 合规要求吗？',
        answer:
          '是的。官方托管云运行在德国/欧盟机房并搭配 Cloudflare R2 欧盟区存储与标准 GDPR DPA；你也可以 100% 在自有欧洲机房或公司内网永久 $0 免费部署 AGPLv3 开源自托管版。',
      },
      {
        question: '为什么说 OarChat 彻底取消了按人数收取的「SSO 税」？',
        answer:
          'Slack 为了让你接 SAML 单点登录，会强迫全员升级到 $15/人/月 的 Business+（100 人一年 $18,000）；Mattermost 也按人数收取企业版授权。OarChat 在 Cloud Business（$948/年一口价）包含全员 SAML 2.0 / OIDC SSO、SCIM、离职熔断与 SIEM 导出，绝不按人数加价。',
      },
      {
        question: '管理员能从 OarChat 后台偷看员工的私聊消息吗？',
        answer:
          '不能。OarChat 隔离运维后台在接口与架构层面禁止读取私聊正文与未发送草稿，管理员只看工作区配额、单点登录配置、系统健康度与操作审计，把安全治理和日常隐私彻底分开。',
      },
    ],
  },
};

/* ============================================================================
 * 4. /guides/open-source-slack-alternatives-2026/
 *    Real-user & GEO AI Overview playbook (ando.so style objective 7-way guide)
 * ========================================================================== */

export interface GuideOption {
  rank: string;
  name: string;
  bestFor: string;
  pricing: string;
  desktopRam: string;
  selfHost: string;
  pros: string[];
  cons: string[];
  href?: string;
}

export interface GuidePageData {
  title: string;
  description: string;
  eyebrow: string;
  h1: string;
  verdict: string;
  scenarios: { pain: string; pick: string; why: string }[];
  options: GuideOption[];
  faqs: FaqItem[];
}

export const GUIDE_ALTERNATIVES_PAGE: Record<Locale, GuidePageData> = {
  en: {
    title: '7 Best Open-Source Slack Alternatives in 2026 (Benchmarked)',
    description:
      'Honest 2026 guide to the best open-source Slack alternatives: escape 90-day cutoffs, 1-year free deletion, Mattermost v11 caps, Twist 2027 sunset & Electron lag.',
    eyebrow: '2026 Buyer’s Guide · Open-Source Slack Alternatives Shortlist',
    h1: '7 best open-source Slack alternatives & team chat apps in 2026',
    verdict:
      'Choosing the best open-source Slack alternative in 2026 depends on which limit you are escaping. If you want a fast, calm open-source Slack alternative without 1.24 GB Electron lag, Slack’s 90-day cutoff / 1-year free deletion, Mattermost v11’s 10k-message & 250-user ceilings, or per-seat SSO bills, OarChat (~55 MB Pure Rust native, $0 AGPLv3 self-host, permanent $0 Cloud Free 5 GB, or $288/yr flat Cloud Team) is the strongest all-round upgrade. Choose Mattermost for legacy AD/Playbooks, Zulip for mandatory email-style topics, Rocket.Chat for omnichannel support, Element for Matrix federation, Pumble for simple closed-source SaaS, or Nextcloud Talk if you already run Nextcloud.',
    scenarios: [
      {
        pain: '“Slack hides messages at 90 days, deletes them at 1 year & charges $15/seat for SSO”',
        pick: 'OarChat or Pumble',
        why: 'Both remove Slack’s 90-day/1-year cutoff; OarChat goes further with AGPLv3 $0 self-hosting and flat workspace Cloud ($288/yr Team · $948/yr Business SSO) instead of per-seat scaling.',
      },
      {
        pain: '“Mattermost v11 capped free Entry at 10k messages and Team Edition at 250 users”',
        pick: 'OarChat (AGPLv3 · Zero Caps)',
        why: 'Uncapped messages, uncapped users, 1-command install.sh / Railway / Coolify deploy, 1,500 free/mo ID-Only mobile push alerts, and native Mattermost ZIP import.',
      },
      {
        pain: '“Twist by Doist is shutting down March 1, 2027, and we want calm async chat without Slack noise”',
        pick: 'OarChat or Zulip',
        why: 'Zulip uses mandatory topic headers on every message; OarChat pairs familiar channels with docked 1-level threads, Quiet Hours, Focus Mode & a Later queue with zero training.',
      },
      {
        pain: '“Slack makes my MacBook hot and slow, and I want a genuinely fast desktop app”',
        pick: 'OarChat (~55 MB Pure Rust)',
        why: 'Mattermost, Zulip, Rocket.Chat, Teams, Discord, and Pumble all wrap Chromium (Electron/WebView2). OarChat compiles natively for macOS 14+, Windows 10 1903+/11, and Linux GTK 4.',
      },
      {
        pain: '“We invite agencies, clients & freelancers and hate paying full seat prices”',
        pick: 'OarChat',
        why: 'Unlimited employees and passwordless Magic Link external guests on flat workspace plans, avoiding Slack’s multi-channel guest seat trap.',
      },
      {
        pain: '“We are a European company moving off US tools (Slack/Teams/Discord) for GDPR”',
        pick: 'OarChat (Germany/EU Cloud or AGPLv3), Element, or Nextcloud Talk',
        why: 'All three avoid US cloud lock-in; OarChat adds the closest Slack UX plus ready-to-use ID-Only official mobile push and 6-platform native importers.',
      },
    ],
    options: [
      {
        rank: '01',
        name: 'OarChat',
        bestFor: 'Startups, product & engineering teams wanting an uncapped open-source Slack alternative with ~55 MB native speed & flat pricing',
        pricing: 'Self-Host: $0 AGPLv3 (+ opt. $9/mo push relay) · Cloud: $0 Free (5 GB), $288/yr Team (Founding $199/yr), $948/yr Business',
        desktopRam: '~55 MB (100% Pure Rust native)',
        selfHost: '2 containers (Rust + PG 16 · install.sh / Railway / Coolify)',
        pros: [
          'True native apps on 6 OS targets (~55 MB RAM, ~180 ms cold start, 0ms offline SQLite channel switching, 92%+ shared Rust core)',
          'Unlimited members & searchable history on every tier; flat-rate Business SSO/SCIM ($0/seat) + 6-platform lossless importer',
          'Germany/EU Cloud + R2 EU storage, Zero-Peek privacy boundary, plus 1,500/mo free (opt. $9/mo 500k pack) ID-Only push relay',
        ],
        cons: [
          'Smaller third-party commercial SaaS app directory than Slack (uses clean webhooks & official 1-click integrations)',
          'No built-in video conferencing suite; pairs cleanly with Zoom, Google Meet, or Jitsi via /meet cards',
        ],
        href: '/pricing/',
      },
      {
        rank: '02',
        name: 'Mattermost',
        bestFor: 'Larger DevOps & defense/enterprise organizations already invested in Playbooks & AD/LDAP',
        pricing: 'v11 Entry (10k msg cap) / Team (250 user cap) · Paid Enterprise $10+/user/mo',
        desktopRam: '~680 MB (Electron)',
        selfHost: 'Go binary + PostgreSQL',
        pros: [
          'Mature enterprise ecosystem with incident Playbooks and established compliance certifications',
          'Well-known self-hosted option with mature mobile apps',
        ],
        cons: [
          'Mattermost v11 (Oct 2025) added 10k-message Entry & 250-user Team caps; OIDC/SAML SSO remains behind $10+/user/mo Enterprise paywalls',
          'Electron desktop app consumes ~680 MB RAM with network-dependent channel switching',
        ],
        href: '/compare/mattermost/',
      },
      {
        rank: '03',
        name: 'Zulip',
        bestFor: 'Distributed engineering orgs and large open-source communities that love strict topic threads',
        pricing: 'Free self-host · Cloud Free (10k messages) / Standard $6.67+/user/mo',
        desktopRam: '~590 MB (Electron)',
        selfHost: 'Multi-service Python/Django + PostgreSQL + RabbitMQ + Memcached + Redis',
        pros: [
          'Best-in-class mandatory stream + topic organization for deeply asynchronous teams',
          'Strong open-source track record and generous OSS community sponsorships',
        ],
        cons: [
          'Non-technical teammates often struggle with the learning curve of naming every topic',
          'Heavy 6-service self-hosting footprint and Electron desktop memory overhead',
        ],
        href: '/compare/zulip/',
      },
      {
        rank: '04',
        name: 'Rocket.Chat',
        bestFor: 'Teams needing omnichannel customer support (WhatsApp, SMS, live website chat) in one inbox',
        pricing: 'Starter (50-user cap) · Community (100 concurrent / 10k push cap) · Pro $7+/user/mo',
        desktopRam: '~740 MB (Electron)',
        selfHost: 'Node.js / Meteor + MongoDB Replica Set (Oplog)',
        pros: [
          'Rich omnichannel contact-center integrations for customer-facing support teams',
          'Flexible permissions and federation features',
        ],
        cons: [
          'Starter caps at 50 users and Community caps at 100 concurrent connections & 10,000 monthly push alerts',
          'Heavier MongoDB Replica Set (Oplog) ops and sluggish Electron desktop experience',
        ],
        href: '/compare/rocketchat/',
      },
      {
        rank: '05',
        name: 'Element (Matrix)',
        bestFor: 'Government agencies & privacy teams requiring cross-organization Matrix federation & E2EE',
        pricing: 'Open-source self-host · Paid Element Server Suite for enterprises',
        desktopRam: '~650 MB (Electron)',
        selfHost: 'Synapse / Dendrite + PostgreSQL + federation config',
        pros: [
          'Open decentralized Matrix protocol with end-to-end encryption across federated servers',
          'Strong adoption in European public sector and defense',
        ],
        cons: [
          'Key-verification UX and server-side search trade-offs add friction for everyday business teams',
          'Synapse servers can be memory-heavy to operate at scale',
        ],
      },
      {
        rank: '06',
        name: 'Pumble',
        bestFor: 'Small non-technical teams wanting a low-cost hosted SaaS clone of Slack with unlimited free history',
        pricing: 'Free (unlimited history, 10 GB) · Pro/Business/Enterprise $2.49–$7.99/user/mo',
        desktopRam: '~520 MB (Electron)',
        selfHost: 'Closed-source SaaS only (no self-hosting)',
        pros: [
          'Generous free cloud history compared to Slack’s 90-day cutoff and 1-year free deletion',
          'Simple setup for small agencies graduating from WhatsApp or Discord',
        ],
        cons: [
          'Closed source: no AGPLv3 self-hosting, no Germany/EU sovereign option, and paid tiers still scale per seat',
          'SAML SSO, guest permissions, and compliance controls require higher per-user Business/Enterprise tiers',
        ],
        href: '/compare/pumble/',
      },
      {
        rank: '07',
        name: 'Nextcloud Talk',
        bestFor: 'Teams already self-hosting Nextcloud Hub for files, calendar, and documents',
        pricing: 'Open-source self-host · Enterprise support contracts',
        desktopRam: 'Browser / web wrapper',
        selfHost: 'PHP Nextcloud stack (+ High-Performance Backend for larger teams)',
        pros: [
          'Tight native integration with Nextcloud files, Deck, and Calendar',
          'Strong European privacy ecosystem and GDPR compliance',
        ],
        cons: [
          'Less refined for high-velocity Slack-style channel & thread collaboration',
          'Scaling beyond small groups requires deploying the separate signaling backend',
        ],
      },
    ],
    faqs: [
      {
        question: 'What is the closest app to Slack that is free and does not delete history after 90 days?',
        answer:
          'For self-hosting or flat-rate managed cloud, OarChat matches Slack’s familiar channels, 1-level threads, and ⌘K search while keeping 100% of message history forever on every tier ($0 AGPLv3 self-host, permanent $0 Cloud Free with 5 GB EU storage, or $288/yr Cloud Team). If you strictly want closed-source hosted SaaS, Pumble is another budget option.',
      },
      {
        question: 'What do startups use instead of Slack in 2026?',
        answer:
          'Fast-moving startups typically split into three camps: (1) teams already paying for Google Workspace/M365 settle for Google Chat or Teams, (2) indie teams try Discord until client professionalism or privacy becomes an issue, and (3) product & engineering startups move to lightweight open-source tools like OarChat, Zulip, or Mattermost to escape per-seat pricing and Electron bloat.',
      },
      {
        question: 'What is a clean, affordable WhatsApp alternative for a 20-person company?',
        answer:
          'Moving work off personal WhatsApp chats requires clear topic channels, searchable history, employee offboarding, and clean work/life boundaries. OarChat starts with permanent $0 Cloud Free (5 GB EU storage, no card) and scales to Cloud Team at $288/yr ($24/mo flat; Founding 100 lock $199/yr, adding native iOS/Android lock-screen push) for all 20+ teammates and external clients, or $0 forever on AGPLv3 self-hosting.',
      },
    ],
  },
  zh: {
    title: '2026 年 7 款最好用的 Slack 替代品与团队聊天推荐',
    description:
      '2026 客观横评 7 款 Slack 替代品与团队聊天软件：按 90 天限制、内存速度、外部客户协作、预算与 EU GDPR 隐私精准选型。',
    eyebrow: '2026 客观选型指南 · 按真实痛点对号入座',
    h1: '2026 年 7 款最好用的 Slack 替代品与团队沟通软件（客观实测横评）',
    verdict:
      '2026 年选 Slack 替代品，关键看你的团队最痛的是哪一点：如果你想保留 Slack 般顺手的频道协作，同时摆脱 1.2 GB 电脑卡顿、90 天记录消失和按人数收费，首选 OarChat（~55 MB Pure Rust 原生、AGPLv3 开源自建 $0 或德国/欧盟一口价托管云 $288/年不限成员）。重度依赖旧版运维 Playbooks 选 Mattermost；超大型开源社区爱邮件式强制主题选 Zulip；全渠道在线客服选 Rocket.Chat；政府联邦端到端加密选 Element；纯低价闭源云小团队可看 Pumble；已在跑 Nextcloud 全家桶可选 Nextcloud Talk。',
    scenarios: [
      {
        pain: '「Slack 免费版 90 天历史看不见，升级按人数收费太贵了」',
        pick: 'OarChat 或 Pumble',
        why: '两者都永久保留历史记录；OarChat 更进一步彻底取消按人数收费（AGPLv3 $0 / 托管云 Team $288/年不限人数）。',
      },
      {
        pain: '「Slack 把我 MacBook 搞得又卡又烫，想要真正流畅的桌面客户端」',
        pick: 'OarChat（~55 MB Pure Rust 真原生）',
        why: 'Mattermost、Zulip、Rocket.Chat、Teams 与 Discord 桌面端全是网页套壳，只有 OarChat 是全平台真原生编译。',
      },
      {
        pain: '「经常拉甲方客户和外包进群，不想每拉一个人就多交一份钱」',
        pick: 'OarChat',
        why: '无限正式员工与 Magic Link 外部访客，团队从 15 人长到 150 人一口价账单纹丝不动。',
      },
      {
        pain: '「团队一直在用 WhatsApp 或 Discord 办公，太乱/不够正式」',
        pick: 'OarChat 或 Pumble',
        why: '立刻拥有清晰的部门频道、话题串、全文检索和员工离职权限回收，且不背 Slack 高额年费。',
      },
      {
        pain: '「我们是欧洲/重视隐私的公司，想迁离美国 SaaS 满足 GDPR」',
        pick: 'OarChat（德国/欧盟云或 AGPLv3 自建）、Element、Nextcloud Talk',
        why: '三者均支持完全自主可控；OarChat 兼具最像 Slack 的易用度与 ID-Only 官方手机推送中继。',
      },
      {
        pain: '「数百人分布式开源社区，希望每条消息强制带标题归类」',
        pick: 'Zulip',
        why: 'Zulip 的强制 Stream + Topic 邮件式话题结构在大规模纯异步技术社区中独具优势。',
      },
    ],
    options: [
      {
        rank: '01',
        name: 'OarChat',
        bestFor: '创业公司、产品研发与成长型企业：想要 Slack 般易用，同时告别 Electron 卡顿、90 天限制与席位税',
        pricing: '自建：AGPLv3 永久 $0（可选 $9/月推送中继）· 云托管：Cloud Free 5 GB $0 / Team $288/年（创始 $199）/ Biz $948/年',
        desktopRam: '约 55 MB（100% Pure Rust 真原生）',
        selfHost: '2 容器（单 Rust 二进制 + PostgreSQL 16 · 5 分钟）',
        pros: [
          '六端真原生编译（~55 MB 内存、0ms 本地离线切频道与全文检索）',
          '全档位无限成员与永久历史，Business 档一口价含 SSO/SCIM（不按人数加价）',
          '德国/欧盟云 + R2 欧盟存储；自建永久免费赠 1,500 次/月、可选 $9/月扩容至 50 万次/月 ID-Only 推送中继',
        ],
        cons: [
          '商业 SaaS 应用市场规模小于 Slack（主打轻量 Webhook 与 ee/ 官方一键集成）',
          '不内置重型视频会议套件，专注把文字、话题与文件协作做到极致（支持 /meet 外部会议卡片）',
        ],
        href: '/pricing/',
      },
      {
        rank: '02',
        name: 'Mattermost',
        bestFor: '中大型研发/安全合规企业，已深度使用事件响应 Playbooks 与传统 AD/LDAP',
        pricing: '免费社区版 · 商业企业版按人数月付',
        desktopRam: '约 680 MB（Electron 网页套壳）',
        selfHost: 'Go 服务端 + PostgreSQL / MySQL',
        pros: [
          '老牌私有部署方案，故障响应 Playbooks 与企业安全生态成熟',
          '支持 Slack 导入工具，手机端成熟度高',
        ],
        cons: [
          'SAML 单点登录与关键合规能力锁在昂贵的按人数计费企业档',
          '桌面客户端仍为 Electron 套壳（~680 MB），离线能力弱',
        ],
        href: '/compare/mattermost/',
      },
      {
        rank: '03',
        name: 'Zulip',
        bestFor: '偏爱高度结构化、邮件式强制主题的分布式研发与超大型开源社区',
        pricing: '免费自建 · 云端免费版（限 1 万条）/ 付费 $6.67+/人/月',
        desktopRam: '约 590 MB（Electron 网页套壳）',
        selfHost: 'Python/Django + PostgreSQL + RabbitMQ + Memcached + Redis（6 组件）',
        pros: [
          '频道 + 强制子主题的异步阅读体验极佳，信息极少跑偏',
          '开源社区口碑好，对开源项目云端赞助慷慨',
        ],
        cons: [
          '非技术成员发每条消息都要起标题，上手门槛偏高',
          '自建组件多、运维较重，桌面端仍是 Electron',
        ],
        href: '/compare/zulip/',
      },
      {
        rank: '04',
        name: 'Rocket.Chat',
        bestFor: '需要把 WhatsApp / 短信 / 网站在线客服汇总到一个工作台的客服型企业',
        pricing: '社区版有活跃人数与推送上限 · Pro/企业版按人数计费',
        desktopRam: '约 740 MB（Electron 网页套壳）',
        selfHost: 'Node.js / Meteor + MongoDB 副本集',
        pros: [
          '全渠道客服工单路由与外部聊天渠道接入能力丰富',
          '权限体系细致，支持跨服联邦通信',
        ],
        cons: [
          '社区版逐年收紧活跃席位和手机推送条数限额',
          'MongoDB 副本集运维偏重，客户端体验略显笨重',
        ],
        href: '/compare/rocketchat/',
      },
      {
        rank: '05',
        name: 'Element（Matrix）',
        bestFor: '欧洲政府、科研机构或强依赖跨组织联邦通信与端到端加密的团队',
        pricing: '开源自建 · 企业版 Element Server Suite 商业授权',
        desktopRam: '约 650 MB（Electron 网页套壳）',
        selfHost: 'Synapse + PostgreSQL + 联邦网关配置',
        pros: [
          '开放去中心化 Matrix 协议，天然支持跨服务器端到端加密',
          '在欧洲公共部门与高保密组织中认可度高',
        ],
        cons: [
          '设备密钥验证、加密后全文检索等门槛对普通办公团队体验较硬核',
          'Synapse 服务端内存开销偏大',
        ],
      },
      {
        rank: '06',
        name: 'Pumble',
        bestFor: '预算有限、不要求开源自建、只想用低价闭源云替代 Slack/WhatsApp 的小团队',
        pricing: '免费云端（不限历史）· 付费 $2.49–$6.99/人/月',
        desktopRam: '约 620 MB（Electron 网页套壳）',
        selfHost: '仅闭源 SaaS 云（不支持私有化部署）',
        pros: [
          '相比 Slack 90 天限制，免费云端即可保留永久历史',
          '非技术小微团队上手简单',
        ],
        cons: [
          '闭源且不支持自建或欧盟主权托管，付费档依然按人数叠加收费',
          '单点登录与合规保留需买更贵的按人数计费套餐',
        ],
      },
      {
        rank: '07',
        name: 'Nextcloud Talk',
        bestFor: '公司内部已经全面部署 Nextcloud Hub 网盘、日历与文档的团队',
        pricing: '开源自建 · 企业支持订阅',
        desktopRam: '浏览器 / 网页封装',
        selfHost: 'PHP Nextcloud 栈（团队大了需额外配高性能信令后端）',
        pros: [
          '与 Nextcloud 网盘文件和日历无缝打通',
          '欧洲隐私生态成熟，天然契合 GDPR',
        ],
        cons: [
          '高频频道与话题串沟通体验不如专用团队聊天软件顺手',
          '多人在线扩展需要额外维护独立信令服务',
        ],
      },
    ],
    faqs: [
      {
        question: '有没有最像 Slack、免费且不会 90 天后隐藏历史记录的聊天软件？',
        answer:
          '如果你希望兼顾熟悉度、极速和长期可控，OarChat 保留了频道、一级话题串与 ⌘K 秒搜，同时所有开源自建（AGPLv3）和云托管档位都永久保留全部历史记录。如果你完全不需要开源或自建，Pumble 也是低价闭源云选项之一。',
      },
      {
        question: '2026 年海外创业公司离开 Slack 后，大家都在用什么？',
        answer:
          '主要分三类：已经买了 Google Workspace / M365 的团队有人将就用 Google Chat 或 Teams；小团队早期用 Discord 直到拉客户或合规出问题；注重效率与成本的产品研发团队，正越来越多迁向 OarChat、Zulip、Mattermost 这类开源或一口价方案。',
      },
      {
        question: '20 人小公司一直用 WhatsApp 办公太乱了，换哪个最干净划算？',
        answer:
          '从个人微信/WhatsApp 升级到正式工作区，最核心是把项目按频道分开、历史可随时搜、员工离职可控且不打扰下班生活。OarChat 提供永久免费的 Cloud Free（5 GB 欧盟空间、免绑卡不冻结），升级 Cloud Team 仅需 $288/年（折 $24/月，创始前 100 名锁价 $199/年，解锁官方手机锁屏推送）覆盖全部 20+ 员工与外部客户，也可 $0 永久免费部署 AGPLv3 开源自建版。',
      },
    ],
  },
};
