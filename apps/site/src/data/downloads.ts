import { GITHUB_URL, type Locale } from '../lib/site';
import type { FaqItem } from '../lib/seo';

export const LATEST_VERSION = '1.0.10';
export const LATEST_TAG = `v${LATEST_VERSION}`;
export const LATEST_RELEASE_DATE = '2027-01-01';
export const RELEASES_BASE_URL = `${GITHUB_URL}/releases`;
export const LATEST_RELEASE_PAGE = `${RELEASES_BASE_URL}/latest`;
export const LATEST_DOWNLOAD_BASE = `${RELEASES_BASE_URL}/download/${LATEST_TAG}`;
export const UPDATER_PUBLIC_KEY = 'Bg/waAazy9NHwqmRPPS+1FzWGhjzyh9vie9WnFJdA1Q=';

/**
 * One-line launch toggle for mobile store approval day.
 * Flip `iosAppStoreLive` / `googlePlayLive` to `true` and paste the live store URLs
 * to switch DownloadView, DownloadSection, and machine endpoints in one commit.
 */
export const MOBILE_STORE_STATUS = {
  iosAppStoreLive: false,
  iosAppStoreUrl: '',
  googlePlayLive: true,
  googlePlayUrl: 'https://play.google.com/store/apps/details?id=com.omachat.omachat_app',
} as const;

export type AssetKind =
  | 'macos-arm64'
  | 'macos-x64'
  | 'macos-universal'
  | 'windows-x64'
  | 'windows-arm64'
  | 'linux-x64'
  | 'linux-arm64'
  | 'android-apk';

export interface DownloadAsset {
  id: string;
  label: string;
  sublabel: string;
  url: string;
  filename: string;
  size: string;
  format: string;
  published: boolean;
  tag: string;
  assetKind: AssetKind;
}

export const RELEASE_ASSETS: Record<AssetKind, DownloadAsset> = {
  'macos-arm64': {
    id: 'macos-arm64',
    label: 'Apple Silicon',
    sublabel: 'M1–M4 · arm64',
    url: `${LATEST_DOWNLOAD_BASE}/OarChat-${LATEST_VERSION}-macos-arm64.dmg`,
    filename: `OarChat-${LATEST_VERSION}-macos-arm64.dmg`,
    size: '38.7 MB',
    format: '.dmg',
    published: true,
    tag: LATEST_TAG,
    assetKind: 'macos-arm64',
  },
  'macos-x64': {
    id: 'macos-x64',
    label: 'Intel Mac',
    sublabel: 'x86_64',
    url: `${LATEST_DOWNLOAD_BASE}/OarChat-${LATEST_VERSION}-macos-x86_64.dmg`,
    filename: `OarChat-${LATEST_VERSION}-macos-x86_64.dmg`,
    size: '42.4 MB',
    format: '.dmg',
    published: true,
    tag: LATEST_TAG,
    assetKind: 'macos-x64',
  },
  'macos-universal': {
    id: 'macos-universal',
    label: 'Universal (.dmg)',
    sublabel: 'Apple Silicon + Intel',
    url: `${LATEST_DOWNLOAD_BASE}/OarChat-${LATEST_VERSION}-macos-universal.dmg`,
    filename: `OarChat-${LATEST_VERSION}-macos-universal.dmg`,
    size: '80.5 MB',
    format: '.dmg',
    published: true,
    tag: LATEST_TAG,
    assetKind: 'macos-universal',
  },
  'windows-x64': {
    id: 'windows-x64',
    label: 'Windows x64',
    sublabel: 'Intel / AMD · 64-bit',
    url: `${LATEST_DOWNLOAD_BASE}/OarChat-${LATEST_VERSION}-windows-x86_64-setup.exe`,
    filename: `OarChat-${LATEST_VERSION}-windows-x86_64-setup.exe`,
    size: '39.6 MB',
    format: '.exe',
    published: true,
    tag: LATEST_TAG,
    assetKind: 'windows-x64',
  },
  'windows-arm64': {
    id: 'windows-arm64',
    label: 'Windows ARM64',
    sublabel: 'Snapdragon X · Surface ARM',
    url: `${LATEST_DOWNLOAD_BASE}/OarChat-${LATEST_VERSION}-windows-aarch64-setup.exe`,
    filename: `OarChat-${LATEST_VERSION}-windows-aarch64-setup.exe`,
    size: '36.4 MB',
    format: '.exe',
    published: true,
    tag: LATEST_TAG,
    assetKind: 'windows-arm64',
  },
  'linux-x64': {
    id: 'linux-x64',
    label: 'Linux x64',
    sublabel: 'x86_64 · GTK 4',
    url: `${LATEST_DOWNLOAD_BASE}/OarChat-${LATEST_VERSION}-linux-x86_64.tar.gz`,
    filename: `OarChat-${LATEST_VERSION}-linux-x86_64.tar.gz`,
    size: '42.9 MB',
    format: '.tar.gz',
    published: true,
    tag: LATEST_TAG,
    assetKind: 'linux-x64',
  },
  'linux-arm64': {
    id: 'linux-arm64',
    label: 'Linux ARM64',
    sublabel: 'aarch64 · Pi / ARM Desktop',
    url: `${LATEST_DOWNLOAD_BASE}/OarChat-${LATEST_VERSION}-linux-aarch64.tar.gz`,
    filename: `OarChat-${LATEST_VERSION}-linux-aarch64.tar.gz`,
    size: '40.2 MB',
    format: '.tar.gz',
    published: true,
    tag: LATEST_TAG,
    assetKind: 'linux-arm64',
  },
  'android-apk': {
    id: 'android-apk',
    label: 'Android APK (Signed)',
    sublabel: 'Android 8.0+ · arm64 / x86_64',
    url: `${LATEST_DOWNLOAD_BASE}/OarChat-${LATEST_TAG}-android.apk`,
    filename: `OarChat-${LATEST_TAG}-android.apk`,
    size: '77.3 MB',
    format: '.apk',
    published: true,
    tag: LATEST_TAG,
    assetKind: 'android-apk',
  },
};

export interface SystemRequirementRow {
  platform: string;
  osVersion: string;
  nativeBackend: string;
  idleRam: string;
  packageFormat: string;
}

export interface DownloadPageContent {
  title: string;
  description: string;
  masthead: string;
  heroLine1: string;
  heroLine2: string;
  heroSub: string;
  verdict: string;
  allReleasesCta: string;
  recommendedBadge: string;
  nextReleaseLabel: string;
  desktopHeading: string;
  desktopSub: string;
  mobileHeading: string;
  mobileSub: string;
  macosTitle: string;
  macosMeta: string;
  macosNote: string;
  macosArmLabel: string;
  macosArmSub: string;
  macosIntelLabel: string;
  macosIntelSub: string;
  macosUniversalLink: string;
  macosTipSummary: string;
  macosTipBody: string;
  windowsTitle: string;
  windowsMeta: string;
  windowsNote: string;
  windowsX64Label: string;
  windowsX64Sub: string;
  windowsArmLabel: string;
  windowsArmSub: string;
  windowsPortableLink: string;
  windowsTipSummary: string;
  windowsTipBody: string;
  linuxTitle: string;
  linuxMeta: string;
  linuxNote: string;
  linuxX64Label: string;
  linuxX64Sub: string;
  linuxArmLabel: string;
  linuxArmSub: string;
  linuxTipSummary: string;
  linuxTipBody: string;
  androidTitle: string;
  androidMeta: string;
  androidNote: string;
  androidBtnLabel: string;
  androidBtnSub: string;
  androidStoreNote: string;
  iosTitle: string;
  iosMeta: string;
  iosNote: string;
  iosStatusBadge: string;
  iosSecondaryCta: string;
  serverTitle: string;
  serverMeta: string;
  serverNote: string;
  serverDocsCta: string;
  specsSummary: string;
  specsLead: string;
  requirements: SystemRequirementRow[];
  verifyTitle: string;
  verifyBody: string;
  faqTitle: string;
  faqs: FaqItem[];
  closingTitle: string;
  closingSub: string;
  homeSection: {
    kicker: string;
    heading: string;
    headingMuted: string;
    lead: string;
    allDownloadsLink: string;
    detectedPrefix: string;
    iosStatusShort: string;
    androidDirectShort: string;
  };
}

export const DOWNLOAD_DATA: Record<Locale, DownloadPageContent> = {
  en: {
    title: 'Download OarChat — Native macOS, Windows, Linux & Mobile',
    description:
      'Download OarChat native Pure Rust apps (~55 MB RAM) for macOS, Windows (x64 & ARM64), Linux (x64 & ARM64), Android, and iOS. Signed, notarized, AGPLv3.',
    masthead: `v${LATEST_VERSION} · 100% Pure Rust Native · ~55 MB Desktop RAM`,
    heroLine1: 'Native on every device.',
    heroLine2: 'Zero Electron bloat.',
    heroSub:
      'Download signed native OarChat clients for macOS, Windows (x64 & ARM64), Linux (x64 & ARM64), Android, and iOS. Built in 100% Pure Rust with 0ms local-first SQLite channel switching.',
    verdict:
      'OarChat ships 100% Pure Rust native desktop and mobile apps (AppKit on macOS, Win32/Direct2D on Windows x64 & ARM64, GTK 4 on Linux x64 & ARM64, UIKit on iOS, Android Views on Android) using ~55 MB idle RAM, 22× lighter than Electron chat apps. Every client works with both Official Cloud and AGPLv3 Self-Hosted servers.',
    allReleasesCta: 'All GitHub Releases',
    recommendedBadge: 'This device',
    nextReleaseLabel: 'Not yet published ↗',
    desktopHeading: 'Desktop clients',
    desktopSub:
      '~180 ms cold start, ~55 MB idle RAM, local SQLite FTS5 offline search, and Ed25519-verified auto-updates across x64 & ARM64.',
    mobileHeading: 'Mobile apps & self-hosted server',
    mobileSub:
      'Touch-native Android and iOS clients sharing the same Rust core (92%+ shared code), plus 1-command AGPLv3 server installation.',
    macosTitle: 'macOS',
    macosMeta: 'macOS 14+ · Apple Notarized',
    macosNote: 'AppKit native with Keychain and auto-updates.',
    macosArmLabel: 'Apple Silicon (M1–M4)',
    macosArmSub: '',
    macosIntelLabel: 'Intel',
    macosIntelSub: '',
    macosUniversalLink: 'Universal build (Apple Silicon + Intel)',
    macosTipSummary: 'Install notes',
    macosTipBody:
      'Open the downloaded package and move OarChat into Applications. Built-in Ed25519-signed updates keep the app current automatically.',
    windowsTitle: 'Windows',
    windowsMeta: 'Windows 10 & 11 · Direct2D',
    windowsNote: 'Win32 & Direct2D native with zero-UAC installer.',
    windowsX64Label: 'Windows (x64)',
    windowsX64Sub: '',
    windowsArmLabel: 'Windows (ARM64)',
    windowsArmSub: '',
    windowsPortableLink: 'Portable archive (.zip · x64)',
    windowsTipSummary: 'Install notes & silent CLI',
    windowsTipBody:
      'Run the .exe installer to install per-user with zero admin prompt, register oarchat:// links & Start Menu shortcuts, and enable automatic 8 MB delta updates (IT silent flag: /VERYSILENT /NORESTART). If Windows SmartScreen appears before Authenticode reputation builds, choose “More info” → “Run anyway”.',
    linuxTitle: 'Linux',
    linuxMeta: 'GTK 4 · Wayland & X11',
    linuxNote: 'GTK 4 native for Wayland, X11, and libsecret.',
    linuxX64Label: 'Linux (x64)',
    linuxX64Sub: '',
    linuxArmLabel: 'Linux (ARM64)',
    linuxArmSub: '',
    linuxTipSummary: 'Runtime libraries',
    linuxTipBody:
      'Requires GTK 4.14+, libsecret-1, and libmpv (pre-installed on Ubuntu 24.04+, Fedora 40+, and Arch). Extract and run ./oarchat.',
    androidTitle: 'Android',
    androidMeta: 'Android 8.0+ · Native Views',
    androidNote: 'Offline SQLite cache with UnifiedPush & FCM.',
    androidBtnLabel: 'Download for Android',
    androidBtnSub: '',
    androidStoreNote: 'Google Play live · Official signed APK also available',
    iosTitle: 'iOS & iPadOS',
    iosMeta: 'iOS 15+ · Native UIKit',
    iosNote: 'Native UIKit gestures, APNs push, and offline sync.',
    iosStatusBadge: 'App Store Review In Progress',
    iosSecondaryCta: 'Start Cloud Free',
    serverTitle: 'Self-Hosted Server',
    serverMeta: 'AGPLv3 · Rust + PostgreSQL',
    serverNote: 'Deploy in 5 minutes. $0 forever for unlimited seats.',
    serverDocsCta: 'Self-Hosting Docs',
    specsSummary: 'System requirements, Ed25519 update verification & checksums',
    specsLead:
      'Every official desktop release ships a signed latest.json manifest verified against OarChat’s embedded Ed25519 public key before applying any update.',
    requirements: [
      {
        platform: 'macOS',
        osVersion: 'macOS 14+ (Apple Silicon arm64, Intel x86_64, Universal)',
        nativeBackend: 'AppKit + Metal (longbridge/nsh)',
        idleRam: '~55 MB',
        packageFormat: '.dmg / .tar.gz',
      },
      {
        platform: 'Windows',
        osVersion: 'Windows 10 (1903+) / Windows 11 (x86_64 & ARM64)',
        nativeBackend: 'Win32 + Direct2D',
        idleRam: '~58 MB',
        packageFormat: '.exe setup / .zip portable',
      },
      {
        platform: 'Linux',
        osVersion: 'Ubuntu 24.04+, Fedora 40+, Arch (x86_64 & ARM64)',
        nativeBackend: 'GTK 4.14+ (Wayland & X11)',
        idleRam: '~52 MB',
        packageFormat: '.tar.gz',
      },
      {
        platform: 'Android',
        osVersion: 'Android 8.0 Oreo+ (API 26+)',
        nativeBackend: 'Android Views + Rust Core',
        idleRam: '~45 MB',
        packageFormat: 'Google Play / Signed .apk',
      },
      {
        platform: 'iOS & iPadOS',
        osVersion: 'iOS 15.0+ / iPadOS 15.0+',
        nativeBackend: 'UIKit + Rust Core',
        idleRam: '~42 MB',
        packageFormat: 'App Store (in review)',
      },
    ],
    verifyTitle: 'Cryptographic release & update verification',
    verifyBody: `Desktop auto-updates verify latest.json against Ed25519 public key ${UPDATER_PUBLIC_KEY}. macOS builds are signed with Apple Developer ID and notarized via notarytool. All binaries are built transparently from public GitHub Actions workflows in OarChat/OarChat.`,
    faqTitle: 'Download & installation FAQ',
    faqs: [
      {
        question: 'Does OarChat run natively on Apple Silicon, Windows ARM64, and Linux ARM64?',
        answer:
          'Yes. OarChat compiles native aarch64/arm64 Rust binaries alongside x86_64 builds across macOS (M1–M4 + Universal), Windows (Snapdragon X / Surface ARM), and Linux (ARM desktops, Raspberry Pi, and Apple Silicon Linux VMs) with zero emulation.',
      },
      {
        question: 'Why is OarChat ~55 MB RAM instead of 1 GB+ like Electron chat apps?',
        answer:
          'OarChat does not bundle Chromium, Node.js, or Electron. Both the UI and sync engine compile to native machine code in 100% Pure Rust via longbridge/nsh, talking directly to AppKit, Win32/Direct2D, GTK 4, UIKit, and Android Views.',
      },
      {
        question: 'Can the official desktop and mobile apps connect to my self-hosted server?',
        answer:
          'Yes. On the sign-in screen, enter your self-hosted domain (for example chat.yourcompany.com) to switch server endpoints immediately. The same official apps work directly with OarChat Cloud and AGPLv3 self-hosted instances.',
      },
      {
        question: 'How do automatic desktop updates verify security?',
        answer:
          'OarChat’s updater downloads latest.json and latest.json.sig from GitHub Releases and verifies the Ed25519 signature locally against the pinned public key before applying zstd binary patches or archive updates.',
      },
      {
        question: 'When will OarChat be available on the Apple App Store and Google Play?',
        answer:
          'OarChat is live on Google Play today (with the official signed APK also available on this page and GitHub Releases). The iOS App Store listing is currently in store review, and the App Store link will appear here immediately upon approval.',
      },
      {
        question: 'Does the official client work offline?',
        answer:
          'Yes. Every native client persists messages, drafts, and full-text search indexes in an embedded local SQLite WAL + FTS5 database, giving you 0ms channel switching and offline queuing when connectivity drops.',
      },
    ],
    closingTitle: 'Need a workspace before installing?',
    closingSub:
      'Create a permanent $0 Cloud Free workspace (5 GB EU storage, unlimited members) in 60 seconds, or self-host in 5 minutes with AGPLv3.',
    homeSection: {
      kicker: 'NATIVE CLIENTS · 6 PLATFORMS',
      heading: 'Download OarChat for every device.',
      headingMuted: 'True native speed, ~55 MB RAM.',
      lead: '100% Pure Rust native builds for x64 & ARM64 across macOS, Windows, Linux, Android, and iOS. Works with Cloud or your self-hosted server.',
      allDownloadsLink: 'All platforms & ARM64 downloads',
      detectedPrefix: 'This device',
      iosStatusShort: 'App Store in review',
      androidDirectShort: 'Download Android',
    },
  },
  zh: {
    title: '下载 OarChat — macOS、Win、Linux 与移动端',
    description:
      '下载 OarChat 六端纯原生 Rust 客户端（约 55 MB 内存），支持 macOS、Windows/Linux (x64/ARM64)、Android 与 iOS。',
    masthead: `v${LATEST_VERSION} · 六端纯原生 Rust · 全面支持 x64 & ARM64`,
    heroLine1: '全平台纯原生客户端，',
    heroLine2: '彻底告别卡顿与高内存。',
    heroSub:
      '下载官方签名与公证的 OarChat 原生客户端，覆盖 macOS、Windows（x64 / ARM64）、Linux（x64 / ARM64）、Android 与 iOS——本地 SQLite 0ms 切频道，安全自动更新。',
    verdict:
      'OarChat 提供 100% Pure Rust 编译的六端纯原生客户端（macOS AppKit、Windows x64/ARM64 Win32/Direct2D、Linux x64/ARM64 GTK 4、iOS UIKit、Android Views），桌面待机仅占约 55 MB 内存，同一套官方客户端可直连官方托管云或任意 AGPLv3 私有部署服务器。',
    allReleasesCta: '查看 GitHub 全部版本',
    recommendedBadge: '当前设备',
    nextReleaseLabel: '尚未发布 ↗',
    desktopHeading: '桌面端原生应用',
    desktopSub: '约 180 ms 冷启动、55 MB 待机内存、内置 SQLite FTS5 离线全文搜索，完整覆盖 x64 与 ARM64 架构。',
    mobileHeading: '移动端与开源服务端',
    mobileSub: '原生触控体验的 Android 与 iOS 客户端，以及 1 行命令完成部署的 AGPLv3 开源服务端。',
    macosTitle: 'macOS',
    macosMeta: 'macOS 14+ · Apple 官方公证',
    macosNote: '原生 AppKit 与钥匙串托管，自动安全更新。',
    macosArmLabel: 'Apple Silicon (M1–M4)',
    macosArmSub: '',
    macosIntelLabel: 'Intel 芯片',
    macosIntelSub: '',
    macosUniversalLink: '通用版（兼容 Apple Silicon 与 Intel）',
    macosTipSummary: '安装说明',
    macosTipBody:
      '打开下载的安装包并将 OarChat 移入「应用程序」即可使用，后续版本会在应用内自动验证签名更新。',
    windowsTitle: 'Windows',
    windowsMeta: 'Windows 10 / 11 · Direct2D',
    windowsNote: '原生 Win32 与 Direct2D 渲染，免管理员一键安装。',
    windowsX64Label: 'Windows (x64)',
    windowsX64Sub: '',
    windowsArmLabel: 'Windows (ARM64)',
    windowsArmSub: '',
    windowsPortableLink: '绿色便携版（.zip · x64）',
    windowsTipSummary: '安装说明与静默部署',
    windowsTipBody:
      '双击 .exe 安装程序即可免管理员弹窗安装至当前用户目录，自动创建开始菜单、注册 oarchat:// 协议与 8 MB 增量静默更新（企业 IT 静默参数：/VERYSILENT /NORESTART）。若首次运行出现 SmartScreen 提示，点击「更多信息 → 仍要运行」即可。',
    linuxTitle: 'Linux',
    linuxMeta: 'GTK 4 · Wayland & X11',
    linuxNote: '原生 GTK 4 集成，支持 Wayland 与 X11。',
    linuxX64Label: 'Linux (x64)',
    linuxX64Sub: '',
    linuxArmLabel: 'Linux (ARM64)',
    linuxArmSub: '',
    linuxTipSummary: '运行依赖',
    linuxTipBody:
      '需要 GTK 4.14+、libsecret-1 与 libmpv（Ubuntu 24.04+、Fedora 40+、Arch 默认提供）。解压后运行 ./oarchat。',
    androidTitle: 'Android',
    androidMeta: 'Android 8.0+ · 原生客户端',
    androidNote: '原生离线 SQLite 缓存，支持实时推送通知。',
    androidBtnLabel: '下载 Android 客户端',
    androidBtnSub: '',
    androidStoreNote: 'Google Play 已上线 · 同时提供官方签名安装包',
    iosTitle: 'iOS & iPadOS',
    iosMeta: 'iOS 15+ · 原生 UIKit',
    iosNote: '原生 UIKit 触控手势、锁屏推送与离线队列。',
    iosStatusBadge: 'App Store 审核上架中',
    iosSecondaryCta: '先免费创建云端工作区',
    serverTitle: '私有化服务端（自建）',
    serverMeta: 'AGPLv3 · Rust + PostgreSQL',
    serverNote: '一行命令 5 分钟部署，无限成员永久 $0。',
    serverDocsCta: '查看部署文档',
    specsSummary: '系统要求、Ed25519 更新验签公钥与安全校验',
    specsLead:
      '每个官方桌面版本都附带经 Ed25519 签名的 latest.json 清单，客户端会在应用更新前于本地严格验证签名。',
    requirements: [
      {
        platform: 'macOS',
        osVersion: 'macOS 14+（Apple Silicon arm64 / Intel x86_64 / Universal）',
        nativeBackend: 'AppKit + Metal (longbridge/nsh)',
        idleRam: '~55 MB',
        packageFormat: '.dmg / .tar.gz',
      },
      {
        platform: 'Windows',
        osVersion: 'Windows 10 (1903+) / Windows 11（x86_64 & ARM64）',
        nativeBackend: 'Win32 + Direct2D',
        idleRam: '~58 MB',
        packageFormat: '.exe 安装程序 / .zip 便携版',
      },
      {
        platform: 'Linux',
        osVersion: 'Ubuntu 24.04+、Fedora 40+、Arch（x86_64 & ARM64）',
        nativeBackend: 'GTK 4.14+（Wayland & X11）',
        idleRam: '~52 MB',
        packageFormat: '.tar.gz',
      },
      {
        platform: 'Android',
        osVersion: 'Android 8.0+ (API 26+)',
        nativeBackend: 'Android Views + Rust 核心',
        idleRam: '~45 MB',
        packageFormat: 'Google Play / 官方签名 .apk',
      },
      {
        platform: 'iOS & iPadOS',
        osVersion: 'iOS 15.0+ / iPadOS 15.0+',
        nativeBackend: 'UIKit + Rust 核心',
        idleRam: '~42 MB',
        packageFormat: 'App Store（审核上架中）',
      },
    ],
    verifyTitle: '开源构建与加密签名校验',
    verifyBody: `桌面端自动更新会使用内置 Ed25519 公钥 ${UPDATER_PUBLIC_KEY} 校验 latest.json.sig；macOS 版本均经 Apple Developer ID 签名与 notarytool 公证；全部安装包由 OarChat/OarChat 公开 GitHub Actions 工作流透明构建。`,
    faqTitle: '下载与安装常见问题',
    faqs: [
      {
        question: 'macOS、Windows 和 Linux 都提供原生 ARM64 版本吗？',
        answer:
          '是的。OarChat 在 macOS（Apple Silicon M1–M4 + 通用包）、Windows（骁龙 X / Surface ARM64）和 Linux（ARM 桌面 / 树莓派 / Apple Silicon 虚拟机）三大桌面平台均原生编译 aarch64/arm64 二进制，无需任何转译层。',
      },
      {
        question: '为什么 OarChat 仅占约 55 MB 内存，而不是像 Electron 软件那样吃掉 1 GB+？',
        answer:
          'OarChat 不内置 Chromium 浏览器与 Node.js。界面与同步引擎全部使用 100% Pure Rust（longbridge/nsh）直接调用 macOS AppKit、Windows Win32/Direct2D、Linux GTK 4、iOS UIKit 与 Android Views 原生控件。',
      },
      {
        question: '官方客户端可以连接我自己私有化部署的 OarChat 服务器吗？',
        answer:
          '可以。在客户端登录页直接输入你自建的服务器域名（如 chat.yourcompany.com）即可一键切换，不需要自己重新编译客户端。',
      },
      {
        question: '桌面端自动更新如何保证安全、不被篡改？',
        answer:
          '客户端内置固定的 Ed25519 公钥，每次检测更新都会下载 GitHub Releases 上的 latest.json 与 latest.json.sig 并完成本地密码学验签，验签通过后才执行 zstd 增量补丁或整包更新。',
      },
      {
        question: 'Apple App Store 和 Google Play 什么时候上架？',
        answer:
          'Google Play 商店现已正式上线（同时提供官方签名 APK 直接下载）；iOS App Store 仍在官方审核中，过审后本页会第一时间同步直达链接。',
      },
      {
        question: '断网或飞机上也能查看和搜索历史消息吗？',
        answer:
          '可以。每个原生客户端都在本地维护 SQLite WAL + FTS5 数据库，切换频道 0ms 响应、离线秒搜历史消息，断网时发出的消息会自动进入本地发件箱并在恢复网络后可靠续传。',
      },
    ],
    closingTitle: '还没有团队工作区？',
    closingSub: '60 秒免费创建永久 Cloud Free 工作区（5 GB 欧盟空间、无限成员），或 5 分钟 AGPLv3 开源自建。',
    homeSection: {
      kicker: '六端纯原生客户端 · 立即下载',
      heading: '覆盖全平台的原生客户端，',
      headingMuted: '仅占约 55 MB 内存。',
      lead: '100% Pure Rust 编译，全面支持 macOS、Windows（x64 / ARM64）、Linux（x64 / ARM64）、Android 与 iOS，一套客户端直连官方云或私有部署。',
      allDownloadsLink: '查看全部平台与 ARM64 下载',
      detectedPrefix: '当前设备',
      iosStatusShort: 'App Store 审核中',
      androidDirectShort: '下载 Android 版',
    },
  },
};
