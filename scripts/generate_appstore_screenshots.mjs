#!/usr/bin/env node
/**
 * OarChat Store Screenshot Generator (Quiet Precision v5.0 · Tide Slate)
 *
 * Supports:
 *   - Apple App Store 6.9" iPhone: 1320 × 2868 px (440 × 956 @3x, RGB PNG, iPhone Titanium + Dynamic Island)
 *   - Google Play Phone (9:16):    1080 × 1920 px (432 × 768 @3x supersampled -> 1080 × 1920 RGB PNG, Android Titanium + Punch-hole)
 *   - Locales: zh-Hans, en-US
 *
 * Usage:
 *   node scripts/generate_appstore_screenshots.mjs --platform appstore --locale zh-Hans --out docs/store/appstore/zh-Hans
 *   node scripts/generate_appstore_screenshots.mjs --platform appstore --locale en-US   --out docs/store/appstore/en-US
 *   node scripts/generate_appstore_screenshots.mjs --platform google-play --locale zh-Hans --out docs/store/google-play/zh-Hans
 *   node scripts/generate_appstore_screenshots.mjs --platform google-play --locale en-US   --out docs/store/google-play/en-US
 */

import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, '..');

const CHROME_BIN =
  process.env.CHROME_BIN ||
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';

const PLATFORMS = {
  appstore: {
    logicalW: 440,
    logicalH: 956,
    scale: 3,
    targetW: 1320,
    targetH: 2868,
    deviceKind: 'ios',
  },
  'google-play': {
    logicalW: 432,
    logicalH: 768,
    scale: 3, // render crisp 1296×2304 then supersample Lanczos -> exact 1080×1920 (9:16)
    targetW: 1080,
    targetH: 1920,
    deviceKind: 'android',
  },
};

function parseArgs(argv) {
  const opts = {
    platform: 'appstore',
    locale: 'zh-Hans',
    outDir: null,
    contactSheet: null,
  };
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--platform' && argv[i + 1]) opts.platform = argv[++i];
    else if (argv[i] === '--locale' && argv[i + 1]) opts.locale = argv[++i];
    else if (argv[i] === '--out' && argv[i + 1]) opts.outDir = path.resolve(argv[++i]);
    else if (argv[i] === '--contact-sheet' && argv[i + 1]) {
      opts.contactSheet = path.resolve(argv[++i]);
    }
  }
  if (!PLATFORMS[opts.platform]) {
    throw new Error(`Unknown platform "${opts.platform}". Expected: appstore | google-play`);
  }
  if (!['zh-Hans', 'en-US'].includes(opts.locale)) {
    throw new Error(`Unknown locale "${opts.locale}". Expected: zh-Hans | en-US`);
  }
  if (!opts.outDir) {
    opts.outDir = path.join(REPO_ROOT, 'docs/store', opts.platform, opts.locale);
  }
  return opts;
}

function toDataUri(relPath, mime) {
  const fullPath = path.join(REPO_ROOT, relPath);
  const buf = fs.readFileSync(fullPath);
  return `data:${mime};base64,${buf.toString('base64')}`;
}

// Inline repo assets so headless Chrome renders 100% deterministically
const ASSETS = {
  fontInter: toDataUri('apps/oarchat/assets/fonts/Inter-Variable.ttf', 'font/ttf'),
  fontMono400: toDataUri('apps/oarchat/assets/fonts/IBMPlexMono-Regular.ttf', 'font/ttf'),
  fontMono500: toDataUri('apps/oarchat/assets/fonts/IBMPlexMono-Medium.ttf', 'font/ttf'),
  fontMono600: toDataUri('apps/oarchat/assets/fonts/IBMPlexMono-SemiBold.ttf', 'font/ttf'),
  avatarLin: toDataUri('apps/oarchat/assets/ui/avatar-lin.jpg', 'image/jpeg'),
  avatarSu: toDataUri('apps/oarchat/assets/ui/avatar-su.jpg', 'image/jpeg'),
  avatarChen: toDataUri('apps/oarchat/assets/ui/avatar-chen.jpg', 'image/jpeg'),
  avatarZhao: toDataUri('apps/oarchat/assets/ui/avatar-zhao.jpg', 'image/jpeg'),
  artSlide1: toDataUri('docs/store/appstore/assets/hero-open-source-oar.png', 'image/png'),
  artSlide2: toDataUri('docs/store/appstore/assets/slide2-dark-chat.png', 'image/png'),
  artSlide3: toDataUri('docs/store/appstore/assets/slide3-light-threads.png', 'image/png'),
  artSlide4: toDataUri('docs/store/appstore/assets/slide4-dark-search.png', 'image/png'),
  artSlide5: toDataUri('docs/store/appstore/assets/slide5-light-focus.png', 'image/png'),
};

// Exact TideIcon SVG paths from apps/crates/oarchat-ui/src/icons.rs
const ICONS = {
  home: `<path d="M15 21v-8a1 1 0 0 0-1-1h-4a1 1 0 0 0-1 1v8"/><path d="M3 10a2 2 0 0 1 .709-1.528l7-5.999a2 2 0 0 1 2.582 0l7 5.999A2 2 0 0 1 21 10v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>`,
  chat: `<path d="M7.9 20A9 9 0 1 0 4 16.1L2 22Z"/>`,
  threads: `<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/><path d="M13 8H7"/><path d="M17 12H7"/>`,
  user: `<path d="M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/>`,
  folder: `<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>`,
  bookmark: `<path d="m19 21-7-4-7 4V5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v16z"/>`,
  saved: `<path d="M10 2v8l3-3 3 3V2"/><path d="M4 19.5v-15A2.5 2.5 0 0 1 6.5 2H19a1 1 0 0 1 1 1v18a1 1 0 0 1-1 1H6.5a1 1 0 0 1 0-5H20"/>`,
  search: `<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>`,
  edit: `<path d="M12 20h9"/><path d="M16.376 3.622a1 1 0 0 1 3.002 3.002L7.368 18.635a2 2 0 0 1-.855.506l-2.872.838a.5.5 0 0 1-.62-.62l.838-2.872a2 2 0 0 1 .506-.854z"/>`,
  hash: `<line x1="4" x2="20" y1="9" y2="9"/><line x1="4" x2="20" y1="15" y2="15"/><line x1="10" x2="8" y1="3" y2="21"/><line x1="16" x2="14" y1="3" y2="21"/>`,
  lock: `<rect width="18" height="11" x="3" y="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>`,
  chevronDown: `<path d="m6 9 6 6 6-6"/>`,
  chevronRight: `<path d="m9 18 6-6-6-6"/>`,
  arrowLeft: `<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>`,
  arrowUp: `<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>`,
  plus: `<path d="M5 12h14"/><path d="M12 5v14"/>`,
  close: `<path d="M18 6 6 18"/><path d="m6 6 12 12"/>`,
  pin: `<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>`,
  moreHoriz: `<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>`,
  smile: `<circle cx="12" cy="12" r="10"/><path d="M8 14s1.5 2 4 2 4-2 4-2"/><line x1="9" x2="9.01" y1="9" y2="9"/><line x1="15" x2="15.01" y1="9" y2="9"/>`,
  image: `<rect width="18" height="18" x="3" y="3" rx="2" ry="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/>`,
  at: `<circle cx="12" cy="12" r="4"/><path d="M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-4 8"/>`,
  copy: `<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>`,
  wrapText: `<line x1="3" x2="21" y1="6" y2="6"/><path d="M3 12h15a3 3 0 1 1 0 6h-4"/><polyline points="16 16 14 18 16 20"/><line x1="3" x2="10" y1="18" y2="18"/>`,
  bell: `<path d="M10.268 21a2 2 0 0 0 3.464 0"/><path d="M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326"/>`,
  bellRing: `<path d="M10.268 21a2 2 0 0 0 3.464 0"/><path d="M22 8c0-2.3-.8-4.3-2-6"/><path d="M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326"/><path d="M4 2C2.8 3.7 2 5.7 2 8"/>`,
  moon: `<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>`,
  palette: `<circle cx="13.5" cy="6.5" r=".5" fill="currentColor"/><circle cx="17.5" cy="10.5" r=".5" fill="currentColor"/><circle cx="8.5" cy="7.5" r=".5" fill="currentColor"/><circle cx="6.5" cy="12.5" r=".5" fill="currentColor"/><path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2z"/>`,
  shield: `<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="m9 12 2 2 4-4"/>`,
  globe: `<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>`,
  fileText: `<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>`,
  refreshCw: `<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>`,
};

function iconSvg(name, size = 16, strokeWidth = 1.7, cls = '') {
  return `<svg class="${cls}" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${strokeWidth}" stroke-linecap="round" stroke-linejoin="round">${ICONS[name]}</svg>`;
}

// Exact Carbon App Icon squircle from docs/brand/oarchat-app-icon.svg
function appIconSvg(size = 26) {
  return `<svg width="${size}" height="${size}" viewBox="0 0 1024 1024" fill="none">
    <defs>
      <linearGradient id="carbonIconBg" x1="160" y1="64" x2="864" y2="960" gradientUnits="userSpaceOnUse">
        <stop offset="0%" stop-color="#242422"/>
        <stop offset="48%" stop-color="#171716"/>
        <stop offset="100%" stop-color="#10100F"/>
      </linearGradient>
    </defs>
    <rect width="1024" height="1024" rx="228" fill="url(#carbonIconBg)"/>
    <rect x="6" y="6" width="1012" height="1012" rx="222" stroke="#FFFFFF" stroke-opacity="0.14" stroke-width="12"/>
    <g transform="translate(152 152) scale(11.25)">
      <path d="M 10.161,41.953 A 24.000 24.000 0 0 1 40.405,9.520 A 4.550 4.550 0 0 1 40.066,18.155 C 26.800,21.959 18.095,29.657 15.144,41.495 A 2.650 2.650 0 0 1 10.161,41.953 Z" fill="#FFFFFF"/>
      <path d="M 53.839,22.047 A 24.000 24.000 0 0 1 23.595,54.480 A 4.550 4.550 0 0 1 23.934,45.845 C 37.200,42.041 45.905,34.343 48.856,22.505 A 2.650 2.650 0 0 1 53.839,22.047 Z" fill="#FFFFFF"/>
    </g>
  </svg>`;
}

// ============================================================================
// Platform-Native Status Bars (iOS Dynamic Island vs Android Punch-Hole)
// ============================================================================

function deviceStatusBar(isDark, deviceKind) {
  const fg = isDark ? '#ECEBE8' : '#141413';
  if (deviceKind === 'android') {
    return `
      <div class="android-status" style="color:${fg};">
        <span class="android-time tabular">9:41</span>
        <span class="android-punch"><span class="ios-island-lens"></span></span>
        <span class="android-indicators">
          <svg width="13" height="10" viewBox="0 0 16 12" fill="none">
            <path d="M8 9.6a1.3 1.3 0 1 1 0 2.6 1.3 1.3 0 0 1 0-2.6Z" fill="currentColor"/>
            <path d="M4.8 7.5a4.6 4.6 0 0 1 6.4 0" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
            <path d="M2.2 4.8a8.3 8.3 0 0 1 11.6 0" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
          </svg>
          <svg width="11" height="10" viewBox="0 0 12 11" fill="none">
            <path d="M1 10.2 L11 1.2 V10.2 H1 Z" fill="currentColor"/>
          </svg>
          <svg width="9" height="11" viewBox="0 0 9 13" fill="none">
            <rect x="2.8" y="0.5" width="3.4" height="1.4" rx="0.6" fill="currentColor" fill-opacity="0.7"/>
            <rect x="1" y="2.2" width="7" height="10.2" rx="1.6" stroke="currentColor" stroke-opacity="0.55" stroke-width="1.1"/>
            <rect x="2.1" y="3.4" width="4.8" height="7.8" rx="0.7" fill="currentColor"/>
          </svg>
        </span>
      </div>`;
  }
  return `
    <div class="ios-status" style="color:${fg};">
      <span class="ios-time tabular">9:41</span>
      <span class="ios-island"><span class="ios-island-lens"></span></span>
      <span class="ios-indicators">
        <svg width="14" height="10" viewBox="0 0 16 11" fill="none">
          <rect x="0.5" y="7" width="2.4" height="3.5" rx="0.8" fill="currentColor"/>
          <rect x="4.5" y="5" width="2.4" height="5.5" rx="0.8" fill="currentColor"/>
          <rect x="8.5" y="2.8" width="2.4" height="7.7" rx="0.8" fill="currentColor"/>
          <rect x="12.5" y="0.5" width="2.4" height="10" rx="0.8" fill="currentColor"/>
        </svg>
        <svg width="13" height="10" viewBox="0 0 16 12" fill="none">
          <path d="M8 9.6a1.3 1.3 0 1 1 0 2.6 1.3 1.3 0 0 1 0-2.6Z" fill="currentColor"/>
          <path d="M4.8 7.5a4.6 4.6 0 0 1 6.4 0" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
          <path d="M2.2 4.8a8.3 8.3 0 0 1 11.6 0" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
        </svg>
        <svg width="21" height="10" viewBox="0 0 25 12" fill="none">
          <rect x="0.75" y="1" width="20.5" height="10" rx="2.7" stroke="currentColor" stroke-opacity="0.45" stroke-width="1.2"/>
          <rect x="2.4" y="2.6" width="17.2" height="6.8" rx="1.4" fill="currentColor"/>
          <path d="M22.6 4.2v3.6a1.4 1.4 0 0 0 0-3.6Z" fill="currentColor" fill-opacity="0.5"/>
        </svg>
      </span>
    </div>`;
}

// ============================================================================
// Bilingual Locale Copy Dictionary (zh-Hans & en-US)
// ============================================================================

const LOCALES = {
  'zh-Hans': {
    htmlLang: 'zh-Hans',
    // Slide 1
    s1Oss: 'AGPLv3 开源',
    s1H1: '开源极速的',
    s1H2: '团队工作台',
    s1Sub: '原生架构 0ms 瞬切 · 永久历史 · 支持私有自建',
    wsSub: '在线 · 5 条未读',
    searchPh: '搜索工作区、频道或成员...',
    qFiles: '文件',
    qLater: '稍后处理',
    qSaved: '已保存',
    secChannels: '频道',
    ch1: '产品设计',
    ch2: '前端开发',
    ch3: '增长与运营',
    ch4: '版本发布',
    draftChip: '• 草稿',
    secDms: '私信',
    uChen: '陈可',
    uLin: '林一',
    uSu: '苏眠',
    uZhao: '赵沐',
    dmChenPreview: '原生客户端本地索引已同步完成',
    dmLinPreview: 'OarChat-设计规范-v5.pdf',
    // Slide 2
    s2Eyebrow: '护眼深色 · 14.1:1 高对比度',
    s2H1: '清晰频道消息流',
    s2H2: '文字代码皆从容',
    s2Sub: '原生 Markdown、代码高亮与表情回应，久看舒适不刺眼',
    chatMeta: '3 位成员在线 · 1 条置顶',
    pinText: '置顶 · 设计系统 · 组件库 · 体验走查',
    pinAction: '查看',
    today: '今天',
    roleLin: '设计负责人',
    statusLin: '🎯 走查中',
    roleSu: 'Design System',
    meTitleChip: 'Design System',
    roleChen: 'Rust Engine',
    msgLinHtml: `早上好 ☀️ <strong>设计规范 v5.0</strong> 整理完了，核心 token 全部收敛到 <code class="inline-code">4pt</code> 栅格。`,
    threadCount: '3 条回复',
    threadHint: '点击展开话题串 →',
    msgSuHtml: `收到。我把 <code class="inline-code">tokens.json</code> 导出了，字段和 <code class="inline-code">TidePalette</code> 一一对应。`,
    codeWrap: '换行',
    codeCopy: '复制',
    mentionSu: '@苏眠',
    msgChenAfter: '这样取 token 对吗？',
    // Slide 3
    s3Eyebrow: '一级话题串 · 稍后处理',
    s3H1: '话题串收拢讨论',
    s3H2: '主频道始终清爽',
    s3Sub: '长讨论集中回复不刷屏，关键待办一键存稍后处理',
    peekOnline: '3 位成员在线',
    threadTitle: '话题串',
    threadSub: '#产品设计 · 3 条回复',
    following: '关注中',
    parentText: '设计规范 v5.0 整理完了，核心 token 全部收敛到 4pt 栅格，桌面端与移动端保持 1:1 视觉统一。',
    repliesDivider: '3 条回复 · 4 位成员参与',
    laterBadge: '稍后处理',
    reply1Text: '已同步导出深浅双主题色板，液态玻璃底栏在真机上通透又跟手。',
    reply2Text: '双端对比度验收和走查清单也放进文件中心了，随时点开预览。',
    pdfName: '设计规范-v5.0-验收手册.pdf',
    pdfMeta: '4.8 MB · 点击预览',
    pdfOpen: '打开',
    // Slide 4
    s4Eyebrow: '本地优先 · 离线全文索引',
    s4H1: '离线秒查历史记录',
    s4H2: '断网也能安心聊',
    s4Sub: '本地全文检索毫秒命中，高铁航班回复联网自动送达',
    srchQuery: '设计规范',
    chipAll: '全部',
    chipMsgs: '消息',
    chipChs: '频道',
    chipFiles: '文件',
    filterCh: '全部频道',
    filterMem: '全部成员',
    localReady: '本地离线索引就绪 · 永久历史 0ms 直达',
    srchSecCh: '频道',
    srchChHitHtml: `产品<mark class="srch-hl">设计</mark>`,
    srchChSub: '设计系统 · 组件库 · 体验走查',
    srchJump: '定位',
    srchSecMsg: '消息',
    srchChLabel: '#产品设计',
    srchTs1: '今天 09:42',
    srchMsg1Html: `早上好 ☀️ <mark class="srch-hl">设计规范</mark> v5.0 整理完了，核心 token 全部收敛到 4pt 栅格。`,
    srchTs2: '昨天 16:20',
    srchMsg2Html: `已同步 <mark class="srch-hl">设计规范</mark> 双主题对比度校验报告，全字号清晰可读。`,
    srchSecFile: '文件',
    srchFile1Html: `OarChat-<mark class="srch-hl">设计规范</mark>-v5.pdf`,
    srchFile1Sub: '4.8 MB · 林一 · #产品设计',
    // Slide 5
    s5Eyebrow: '专注防打扰 · 开源可控',
    s5H1: '守卫深度专注',
    s5H2: '数据完全属于你',
    s5Sub: '专注模式静音红点打扰，支持云端与开源自建部署',
    meTitle: '我的',
    meStatus: '🎯 深度专注中',
    meOnline: '在线',
    meUpdateStatus: '更新状态',
    meFocusTitle: '专注模式',
    meFocusSub: '静音至 18:00 · 仅 @提及 提醒',
    meSecPrefs: '偏好与安全',
    meNotify: '通知偏好',
    meNotifyVal: '仅提及与私信',
    meAppear: '外观与可访问性',
    meAppearVal: '跟随系统',
    mePrivacy: '隐私与审计日志',
    mePrivacyVal: '零窥探架构',
    meServer: '服务器连接',
    meServerVal: '云端 / 开源自建',
  },
  'en-US': {
    htmlLang: 'en',
    // Slide 1
    s1Oss: 'AGPLv3 Open Source',
    s1H1: 'Open-Source.',
    s1H2: 'Calm Team Chat.',
    s1Sub: 'True native speed · 0ms switching · Self-host ready',
    wsSub: 'Online · 5 unread',
    searchPh: 'Search workspaces, channels, or people...',
    qFiles: 'Files',
    qLater: 'Later',
    qSaved: 'Saved',
    secChannels: 'Channels',
    ch1: 'product-design',
    ch2: 'engineering',
    ch3: 'launches',
    ch4: 'releases',
    draftChip: '• Draft',
    secDms: 'Direct Messages',
    uChen: 'Alex Chen',
    uLin: 'Maya Lin',
    uSu: 'Elena Vance',
    uZhao: 'Sam Zhao',
    dmChenPreview: 'Local SQLite index synced cleanly',
    dmLinPreview: 'OarChat-Design-Spec-v5.pdf',
    // Slide 2
    s2Eyebrow: 'Obsidian Dark · 14.1:1 AAA Contrast',
    s2H1: 'Crisp Channels.',
    s2H2: 'Built for Code.',
    s2Sub: 'Native Markdown, syntax highlighting & calm night reading',
    chatMeta: '3 online · 1 pinned',
    pinText: 'Pinned · Design System · Components · QA',
    pinAction: 'View',
    today: 'Today',
    roleLin: 'Design Lead',
    statusLin: '🎯 In review',
    roleSu: 'Design System',
    meTitleChip: 'Design',
    roleChen: 'Rust Engine',
    msgLinHtml: `Morning ☀️ <strong>Design spec v5.0</strong> is locked — core tokens snap to the <code class="inline-code">4pt</code> grid.`,
    threadCount: '3 replies',
    threadHint: 'View thread →',
    msgSuHtml: `Exported <code class="inline-code">tokens.json</code> — every field maps cleanly to <code class="inline-code">TidePalette</code>.`,
    codeWrap: 'Wrap',
    codeCopy: 'Copy',
    mentionSu: '@Elena',
    msgChenAfter: 'Does this token look right?',
    // Slide 3
    s3Eyebrow: 'Focused Threads · Save for Later',
    s3H1: 'Tidy Threads.',
    s3H2: 'Calm Channels.',
    s3Sub: 'Keep deep talks organized & save key items for Later',
    peekOnline: '3 online',
    threadTitle: 'Thread',
    threadSub: '#product-design · 3 replies',
    following: 'Following',
    parentText: 'Design spec v5.0 is locked — core tokens snap to the 4pt grid with 1:1 desktop and mobile parity.',
    repliesDivider: '3 replies · 4 participants',
    laterBadge: 'Later',
    reply1Text: 'Synced Alabaster Light & Obsidian Dark palettes — crisp readability on every screen.',
    reply2Text: 'Uploaded the full QA contrast checklist to Files Center for quick preview.',
    pdfName: 'Design-Spec-v5-QA.pdf',
    pdfMeta: '4.8 MB · Tap to preview',
    pdfOpen: 'Open',
    // Slide 4
    s4Eyebrow: 'Local-First · Offline Full-Text Search',
    s4H1: 'Instant Search.',
    s4H2: 'Works Offline.',
    s4Sub: 'Millisecond local search & auto-syncing replies on flights',
    srchQuery: 'design spec',
    chipAll: 'All',
    chipMsgs: 'Messages',
    chipChs: 'Channels',
    chipFiles: 'Files',
    filterCh: 'All channels',
    filterMem: 'Anyone',
    localReady: 'Local offline index ready · 0ms full history',
    srchSecCh: 'Channels',
    srchChHitHtml: `product-<mark class="srch-hl">design</mark>`,
    srchChSub: 'Design system · Components · QA',
    srchJump: 'Jump',
    srchSecMsg: 'Messages',
    srchChLabel: '#product-design',
    srchTs1: 'Today 09:42',
    srchMsg1Html: `Morning ☀️ <mark class="srch-hl">Design spec</mark> v5.0 is locked — core tokens snap to 4pt grid.`,
    srchTs2: 'Yesterday 16:20',
    srchMsg2Html: `Shared the <mark class="srch-hl">design spec</mark> AAA contrast report for every text scale.`,
    srchSecFile: 'Files',
    srchFile1Html: `OarChat-<mark class="srch-hl">Design-Spec</mark>-v5.pdf`,
    srchFile1Sub: '4.8 MB · Maya Lin · #product-design',
    // Slide 5
    s5Eyebrow: 'Deep Focus · Open & Self-Hostable',
    s5H1: 'Guard Focus.',
    s5H2: 'Own Your Data.',
    s5Sub: 'Focus Mode silences noise — run on Cloud or self-host',
    meTitle: 'Me',
    meStatus: '🎯 Deep focus',
    meOnline: 'Online',
    meUpdateStatus: 'Update status',
    meFocusTitle: 'Focus Mode',
    meFocusSub: 'Paused until 18:00 · @mentions only',
    meSecPrefs: 'Preferences & Privacy',
    meNotify: 'Notifications',
    meNotifyVal: 'Mentions & DMs',
    meAppear: 'Appearance',
    meAppearVal: 'Match system',
    mePrivacy: 'Privacy & Audit',
    mePrivacyVal: 'Zero-Peek',
    meServer: 'Server Connection',
    meServerVal: 'Cloud / Self-Host',
  },
};

// ============================================================================
// 5 Authentic OarChat Mobile UI Screens (Localized & Platform-Native)
// ============================================================================

function screen01HubLight(t, deviceKind) {
  return `
    <div class="screen screen-light-canvas">
      ${deviceStatusBar(false, deviceKind)}
      <div class="hub-top">
        <div class="hub-header-row">
          <div>
            <div class="hub-ws-title">
              <span>Acme Studio</span>
              ${iconSvg('chevronDown', 14, 1.9, 'muted-ic')}
            </div>
            <div class="hub-ws-sub">${t.wsSub}</div>
          </div>
          <div class="hub-fab">${iconSvg('edit', 15, 1.75)}</div>
        </div>
        <div class="hub-search-pill">
          ${iconSvg('search', 14, 1.8)}
          <span>${t.searchPh}</span>
        </div>
      </div>

      <div class="hub-scroll">
        <div class="hub-shortcuts">
          <div class="hub-quick-card">
            <span class="hub-quick-ico">${iconSvg('folder', 14, 1.7)}</span>
            <span class="hub-quick-lbl">${t.qFiles}</span>
          </div>
          <div class="hub-quick-card">
            <span class="hub-quick-ico">${iconSvg('bookmark', 14, 1.7)}</span>
            <span class="hub-quick-lbl">${t.qLater}</span>
          </div>
          <div class="hub-quick-card">
            <span class="hub-quick-ico">${iconSvg('saved', 14, 1.7)}</span>
            <span class="hub-quick-lbl">${t.qSaved}</span>
          </div>
        </div>

        <div class="hub-card">
          <div class="hub-card-head">
            <span class="hub-cat-left">${iconSvg('chevronDown', 12, 1.9)} ${t.secChannels}</span>
            <span class="hub-cat-plus">${iconSvg('plus', 13, 1.8)}</span>
          </div>
          <div class="hub-ch-row">
            <span class="hub-ch-left"><span class="hub-hash">#</span><span class="hub-ch-name is-bold">${t.ch1}</span></span>
            <span class="hub-time tabular">09:42</span>
          </div>
          <div class="hub-ch-row">
            <span class="hub-ch-left"><span class="hub-hash">#</span><span class="hub-ch-name is-bold">${t.ch2}</span></span>
            <span class="hub-mention-pill tabular">@1</span>
          </div>
          <div class="hub-ch-row">
            <span class="hub-ch-left"><span class="hub-hash">#</span><span class="hub-ch-name">${t.ch3}</span></span>
            <span class="hub-draft-chip">${t.draftChip}</span>
          </div>
          <div class="hub-ch-row">
            <span class="hub-ch-left"><span class="hub-lock-ic">${iconSvg('lock', 12, 1.8)}</span><span class="hub-ch-name">${t.ch4}</span></span>
            <span class="hub-unread-dot"></span>
          </div>
        </div>

        <div class="hub-card">
          <div class="hub-card-head">
            <span class="hub-cat-left">${iconSvg('chevronDown', 12, 1.9)} ${t.secDms}</span>
            <span class="hub-cat-plus">${iconSvg('plus', 13, 1.8)}</span>
          </div>
          <div class="hub-dm-row">
            <div class="hub-dm-left">
              <div class="av-wrap av-28">
                <img src="${ASSETS.avatarChen}" alt="" />
                <span class="av-dot on-light"></span>
              </div>
              <div class="hub-dm-meta">
                <div class="hub-dm-name">${t.uChen}</div>
                <div class="hub-dm-preview">${t.dmChenPreview}</div>
              </div>
            </div>
            <span class="hub-count-pill tabular">1</span>
          </div>
          <div class="hub-dm-row">
            <div class="hub-dm-left">
              <div class="av-wrap av-28">
                <img src="${ASSETS.avatarLin}" alt="" />
                <span class="av-dot on-light"></span>
              </div>
              <div class="hub-dm-meta">
                <div class="hub-dm-name">${t.uLin}</div>
                <div class="hub-dm-preview">${t.dmLinPreview}</div>
              </div>
            </div>
            <span class="hub-time tabular">09:38</span>
          </div>
        </div>
      </div>
    </div>`;
}

function screen02ChatDark(t, deviceKind) {
  return `
    <div class="screen screen-dark-surface">
      ${deviceStatusBar(true, deviceKind)}
      <div class="chat-nav">
        <div class="chat-nav-left">
          <span class="chat-nav-ic">${iconSvg('arrowLeft', 16, 1.8)}</span>
          <div>
            <div class="chat-nav-title"><span class="chat-nav-hash">#</span> ${t.ch1}</div>
            <div class="chat-nav-sub">${t.chatMeta}</div>
          </div>
        </div>
        <div class="chat-nav-right">
          <div class="av-stack">
            <img src="${ASSETS.avatarSu}" alt="" />
            <img src="${ASSETS.avatarLin}" alt="" />
            <img src="${ASSETS.avatarChen}" alt="" />
          </div>
          <span class="chat-nav-ic">${iconSvg('search', 15, 1.8)}</span>
          <span class="chat-nav-ic">${iconSvg('moreHoriz', 15, 1.8)}</span>
        </div>
      </div>

      <div class="chat-pin-bar">
        <span class="chat-pin-left">
          <span class="pin-rose">${iconSvg('pin', 11.5, 1.7)}</span>
          <span>${t.pinText}</span>
        </span>
        <span class="chat-pin-link">${t.pinAction}</span>
      </div>

      <div class="chat-feed">
        <div class="chat-date-sep"><span>${t.today}</span></div>

        <div class="msg-item">
          <div class="av-wrap av-28">
            <img src="${ASSETS.avatarLin}" alt="" />
            <span class="av-dot on-dark"></span>
          </div>
          <div class="msg-col">
            <div class="msg-head">
              <span class="msg-author">${t.uLin}</span>
              <span class="msg-role-tag">${t.roleLin}</span>
              <span class="msg-status-tag">${t.statusLin}</span>
              <span class="msg-ts tabular">09:42</span>
            </div>
            <div class="msg-body">${t.msgLinHtml}</div>
            <div class="msg-reacts">
              <span class="react-pill is-active tabular">👍 <span>4</span></span>
              <span class="react-pill is-add">${iconSvg('smile', 11.5, 1.7)} +</span>
            </div>
            <div class="thread-pill">
              <span class="thread-pill-main">${iconSvg('threads', 11.5, 1.8)} <strong>${t.threadCount}</strong></span>
              <span class="thread-pill-sep">·</span>
              <span class="thread-pill-hint">${t.threadHint}</span>
            </div>
          </div>
        </div>

        <div class="msg-item">
          <div class="av-wrap av-28">
            <img src="${ASSETS.avatarSu}" alt="" />
            <span class="av-dot on-dark"></span>
          </div>
          <div class="msg-col">
            <div class="msg-head">
              <span class="msg-author">${t.uSu}</span>
              <span class="msg-role-tag">${t.roleSu}</span>
              <span class="msg-ts tabular">09:45</span>
              <span class="msg-meta-ic">${iconSvg('saved', 10.5, 1.7)}</span>
            </div>
            <div class="msg-body">${t.msgSuHtml}</div>
          </div>
        </div>

        <div class="msg-item">
          <div class="av-wrap av-28">
            <img src="${ASSETS.avatarChen}" alt="" />
            <span class="av-dot on-dark"></span>
          </div>
          <div class="msg-col">
            <div class="msg-head">
              <span class="msg-author">${t.uChen}</span>
              <span class="msg-role-tag">${t.roleChen}</span>
              <span class="msg-ts tabular">09:48</span>
            </div>
            <div class="code-card">
              <div class="code-head">
                <span class="code-lang"><span class="code-dot"></span> Rust</span>
                <span class="code-actions">
                  <span class="code-btn">${iconSvg('wrapText', 10, 1.7)} ${t.codeWrap}</span>
                  <span class="code-btn">${iconSvg('copy', 10, 1.7)} ${t.codeCopy}</span>
                </span>
              </div>
              <pre class="code-pre"><code><span class="tok-kw">let</span> palette = <span class="tok-ty">TidePalette</span>::<span class="tok-fn">dark</span>();
<span class="tok-mac">assert_eq!</span>(palette.accent.r, <span class="tok-num">0x6E</span>);</code></pre>
            </div>
            <div class="msg-body" style="margin-top:6px;">
              <span class="mention-chip-dark">${t.mentionSu}</span> ${t.msgChenAfter}
            </div>
            <div class="msg-reacts">
              <span class="react-pill tabular">👀 <span>2</span></span>
              <span class="react-pill tabular">⚡ <span>3</span></span>
            </div>
          </div>
        </div>
      </div>
    </div>`;
}

function screen03ThreadsLight(t, deviceKind) {
  return `
    <div class="screen screen-light-sheet-backdrop">
      ${deviceStatusBar(false, deviceKind)}
      <div class="sheet-bg-peek">
        <div class="sheet-peek-nav">
          <span>${iconSvg('arrowLeft', 14, 1.8)}</span>
          <span class="sheet-peek-ch"># ${t.ch1}</span>
          <span class="sheet-peek-meta">${t.peekOnline}</span>
        </div>
      </div>

      <div class="thread-sheet">
        <div class="sheet-grabber"></div>
        <div class="sheet-header">
          <div>
            <div class="sheet-title">${t.threadTitle}</div>
            <div class="sheet-sub">${t.threadSub}</div>
          </div>
          <div class="sheet-head-right">
            <span class="follow-pill">${iconSvg('bellRing', 11, 1.9)} ${t.following}</span>
            <span class="sheet-close">${iconSvg('close', 13, 1.9)}</span>
          </div>
        </div>

        <div class="thread-body">
          <div class="thread-parent-card">
            <div class="thread-parent-head">
              <div class="av-wrap av-22"><img src="${ASSETS.avatarLin}" alt="" /></div>
              <span class="tp-name">${t.uLin}</span>
              <span class="tp-tag">${t.roleLin}</span>
              <span class="tp-time tabular">09:42</span>
            </div>
            <div class="tp-text">${t.parentText}</div>
          </div>

          <div class="thread-count-divider">
            <span>${t.repliesDivider}</span>
            <span class="tcd-line"></span>
          </div>

          <div class="th-reply">
            <div class="av-wrap av-26">
              <img src="${ASSETS.avatarSu}" alt="" />
              <span class="av-dot on-light"></span>
            </div>
            <div class="th-reply-col">
              <div class="th-reply-head">
                <span class="th-author">${t.uSu}</span>
                <span class="th-ts tabular">09:45</span>
                <span class="later-tag">${iconSvg('bookmark', 9.5, 1.9)} ${t.laterBadge}</span>
              </div>
              <div class="th-text">${t.reply1Text}</div>
              <div class="th-reacts">
                <span class="th-react is-picked tabular">✨ 3</span>
                <span class="th-react tabular">👍 2</span>
              </div>
            </div>
          </div>

          <div class="th-reply">
            <div class="av-wrap av-26">
              <img src="${ASSETS.avatarChen}" alt="" />
              <span class="av-dot on-light"></span>
            </div>
            <div class="th-reply-col">
              <div class="th-reply-head">
                <span class="th-author">${t.uChen}</span>
                <span class="th-ts tabular">09:47</span>
              </div>
              <div class="th-text">${t.reply2Text}</div>
              <div class="light-file-card">
                <div class="lfc-left">
                  <span class="lfc-badge mono">PDF</span>
                  <div class="lfc-info">
                    <div class="lfc-name">${t.pdfName}</div>
                    <div class="lfc-meta tabular">${t.pdfMeta}</div>
                  </div>
                </div>
                <span class="lfc-action">${t.pdfOpen}</span>
              </div>
              <div class="th-reacts">
                <span class="th-react is-picked tabular">👍 3</span>
                <span class="th-react tabular">🎯 2</span>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>`;
}

function screen04SearchDark(t, deviceKind) {
  return `
    <div class="screen screen-dark-canvas">
      ${deviceStatusBar(true, deviceKind)}
      <div class="srch-top">
        <div class="srch-input-row">
          <span class="srch-back">${iconSvg('arrowLeft', 15, 1.9)}</span>
          <div class="srch-box is-focused">
            <span class="srch-ic">${iconSvg('search', 13.5, 1.9)}</span>
            <span class="srch-query">${t.srchQuery}<span class="srch-caret"></span></span>
            <span class="srch-clear">${iconSvg('close', 11, 2.1)}</span>
          </div>
        </div>

        <div class="srch-chips">
          <span class="srch-chip is-brand tabular">${t.chipAll} <span>5</span></span>
          <span class="srch-chip tabular">${t.chipMsgs} <span>2</span></span>
          <span class="srch-chip tabular">${t.chipChs} <span>1</span></span>
          <span class="srch-chip tabular">${t.chipFiles} <span>2</span></span>
        </div>

        <div class="srch-filters">
          <span class="srch-filter-btn">${iconSvg('hash', 10.5, 1.8)} ${t.filterCh} ${iconSvg('chevronDown', 10.5, 1.8)}</span>
          <span class="srch-filter-btn">${iconSvg('user', 10.5, 1.8)} ${t.filterMem} ${iconSvg('chevronDown', 10.5, 1.8)}</span>
        </div>

        <div class="srch-local-pill">
          <span class="local-dot"></span>
          <span class="tabular">${t.localReady}</span>
        </div>
      </div>

      <div class="srch-results">
        <div class="srch-sec-lbl">${t.srchSecCh}</div>
        <div class="srch-card">
          <div class="srch-ch-item">
            <div class="srch-ch-left">
              <span class="srch-ch-ico">#</span>
              <div>
                <div class="srch-item-title">${t.srchChHitHtml}</div>
                <div class="srch-item-sub">${t.srchChSub}</div>
              </div>
            </div>
            <span class="srch-jump">${t.srchJump}</span>
          </div>
        </div>

        <div class="srch-sec-lbl">${t.srchSecMsg}</div>
        <div class="srch-card">
          <div class="srch-msg-item">
            <div class="av-wrap av-24"><img src="${ASSETS.avatarLin}" alt="" /></div>
            <div class="srch-msg-col">
              <div class="srch-msg-meta">
                <strong>${t.uLin}</strong> · <span class="srch-ch-accent">${t.srchChLabel}</span>
                <span class="srch-msg-ts tabular">${t.srchTs1}</span>
              </div>
              <div class="srch-msg-snip">${t.srchMsg1Html}</div>
            </div>
          </div>
          <div class="srch-divider"></div>
          <div class="srch-msg-item">
            <div class="av-wrap av-24"><img src="${ASSETS.avatarSu}" alt="" /></div>
            <div class="srch-msg-col">
              <div class="srch-msg-meta">
                <strong>${t.uSu}</strong> · <span class="srch-ch-accent">${t.srchChLabel}</span>
                <span class="srch-msg-ts tabular">${t.srchTs2}</span>
              </div>
              <div class="srch-msg-snip">${t.srchMsg2Html}</div>
            </div>
          </div>
        </div>

        <div class="srch-sec-lbl">${t.srchSecFile}</div>
        <div class="srch-card">
          <div class="srch-file-item">
            <span class="dark-file-ico is-pdf mono">PDF</span>
            <div class="srch-file-col">
              <div class="srch-item-title">${t.srchFile1Html}</div>
              <div class="srch-item-sub tabular">${t.srchFile1Sub}</div>
            </div>
            <span class="srch-chev">${iconSvg('chevronRight', 13, 1.8)}</span>
          </div>
        </div>
      </div>
    </div>`;
}

function screen05FocusLight(t, deviceKind) {
  return `
    <div class="screen screen-light-canvas">
      ${deviceStatusBar(false, deviceKind)}
      <div class="me-header">${t.meTitle}</div>

      <div class="me-scroll">
        <div class="me-card me-profile-card">
          <div class="av-wrap av-40">
            <img src="${ASSETS.avatarSu}" alt="" />
            <span class="av-dot av-dot-lg on-light"></span>
          </div>
          <div class="me-profile-info">
            <div class="me-name-row">
              <span class="me-name">${t.uSu}</span>
              <span class="me-title-chip">${t.meTitleChip}</span>
            </div>
            <div class="me-status-line">${t.meStatus}</div>
          </div>
          <span class="me-online-pill">${t.meOnline}</span>
          <span class="me-chev">${iconSvg('chevronRight', 14, 1.8)}</span>
        </div>

        <div class="me-card">
          <div class="me-row">
            <div class="me-row-left">
              <span class="me-ic-box">${iconSvg('smile', 14, 1.75)}</span>
              <span class="me-row-lbl">${t.meUpdateStatus}</span>
            </div>
            <div class="me-row-right">
              <span class="me-row-val">${t.meStatus}</span>
              <span class="me-chev">${iconSvg('chevronRight', 14, 1.8)}</span>
            </div>
          </div>
        </div>

        <div class="me-card me-focus-card">
          <div class="me-row me-focus-row">
            <div class="me-row-left">
              <span class="me-ic-box is-amber">${iconSvg('moon', 14, 1.8)}</span>
              <div>
                <div class="me-focus-title">${t.meFocusTitle}</div>
                <div class="me-focus-sub tabular">${t.meFocusSub}</div>
              </div>
            </div>
            <div class="tide-switch is-on">
              <div class="tide-switch-thumb"></div>
            </div>
          </div>
        </div>

        <div class="me-sec-lbl">${t.meSecPrefs}</div>
        <div class="me-card">
          <div class="me-row">
            <div class="me-row-left">
              <span class="me-ic-box">${iconSvg('bell', 14, 1.75)}</span>
              <span class="me-row-lbl">${t.meNotify}</span>
            </div>
            <div class="me-row-right">
              <span class="me-row-val">${t.meNotifyVal}</span>
              <span class="me-chev">${iconSvg('chevronRight', 14, 1.8)}</span>
            </div>
          </div>
          <div class="me-divider"></div>
          <div class="me-row">
            <div class="me-row-left">
              <span class="me-ic-box">${iconSvg('palette', 14, 1.75)}</span>
              <span class="me-row-lbl">${t.meAppear}</span>
            </div>
            <div class="me-row-right">
              <span class="me-row-val">${t.meAppearVal}</span>
              <span class="me-chev">${iconSvg('chevronRight', 14, 1.8)}</span>
            </div>
          </div>
          <div class="me-divider"></div>
          <div class="me-row">
            <div class="me-row-left">
              <span class="me-ic-box">${iconSvg('shield', 14, 1.75)}</span>
              <span class="me-row-lbl">${t.mePrivacy}</span>
            </div>
            <div class="me-row-right">
              <span class="me-row-val is-green">${t.mePrivacyVal}</span>
              <span class="me-chev">${iconSvg('chevronRight', 14, 1.8)}</span>
            </div>
          </div>
          <div class="me-divider"></div>
          <div class="me-row">
            <div class="me-row-left">
              <span class="me-ic-box">${iconSvg('globe', 14, 1.75)}</span>
              <span class="me-row-lbl">${t.meServer}</span>
            </div>
            <div class="me-row-right">
              <span class="me-row-val">${t.meServerVal}</span>
              <span class="me-chev">${iconSvg('chevronRight', 14, 1.8)}</span>
            </div>
          </div>
        </div>
      </div>
    </div>`;
}

function buildSlides(locale, deviceKind) {
  const t = LOCALES[locale];
  const isAndroid = deviceKind === 'android';
  return [
    {
      filename: '01-hub-light.png',
      theme: 'light',
      stageVariant: 'stage-light-hero',
      mastheadHtml: `
        <span class="hero-app-icon">${appIconSvg(isAndroid ? 23 : 26)}</span>
        <span class="hero-brand-word">OarChat</span>
        <span class="hero-masthead-sep"></span>
        <span class="hero-oss-text">
          <span class="kicker-dot is-emerald-light"></span>
          <span>${t.s1Oss}</span>
        </span>`,
      artSrc: ASSETS.artSlide1,
      artMaxH: isAndroid ? 132 : 164,
      headlineLine1: t.s1H1,
      headlineLine2: t.s1H2,
      subtitle: t.s1Sub,
      screenHtml: screen01HubLight(t, deviceKind),
    },
    {
      filename: '02-chat-dark.png',
      theme: 'dark',
      stageVariant: 'stage-dark-chat',
      mastheadHtml: `
        <span class="eyebrow-clean is-dark">
          <span class="kicker-dot is-dark"></span>
          <span>${t.s2Eyebrow}</span>
        </span>`,
      artSrc: ASSETS.artSlide2,
      artMaxH: isAndroid ? 136 : 170,
      headlineLine1: t.s2H1,
      headlineLine2: t.s2H2,
      subtitle: t.s2Sub,
      screenHtml: screen02ChatDark(t, deviceKind),
    },
    {
      filename: '03-threads-light.png',
      theme: 'light',
      stageVariant: 'stage-light-focus',
      mastheadHtml: `
        <span class="eyebrow-clean is-light">
          <span class="kicker-dot is-light"></span>
          <span>${t.s3Eyebrow}</span>
        </span>`,
      artSrc: ASSETS.artSlide3,
      artMaxH: isAndroid ? 136 : 170,
      headlineLine1: t.s3H1,
      headlineLine2: t.s3H2,
      subtitle: t.s3Sub,
      screenHtml: screen03ThreadsLight(t, deviceKind),
    },
    {
      filename: '04-search-dark.png',
      theme: 'dark',
      stageVariant: 'stage-dark-sync',
      mastheadHtml: `
        <span class="eyebrow-clean is-dark">
          <span class="kicker-dot is-emerald"></span>
          <span>${t.s4Eyebrow}</span>
        </span>`,
      artSrc: ASSETS.artSlide4,
      artMaxH: isAndroid ? 140 : 174,
      headlineLine1: t.s4H1,
      headlineLine2: t.s4H2,
      subtitle: t.s4Sub,
      screenHtml: screen04SearchDark(t, deviceKind),
    },
    {
      filename: '05-focus-light.png',
      theme: 'light',
      stageVariant: 'stage-light-sovereign',
      mastheadHtml: `
        <span class="eyebrow-clean is-light">
          <span class="kicker-dot is-light"></span>
          <span>${t.s5Eyebrow}</span>
        </span>`,
      artSrc: ASSETS.artSlide5,
      artMaxH: isAndroid ? 136 : 170,
      headlineLine1: t.s5H1,
      headlineLine2: t.s5H2,
      subtitle: t.s5Sub,
      screenHtml: screen05FocusLight(t, deviceKind),
    },
  ];
}

// ============================================================================
// Quiet Precision v5.0 Stylesheet (Adaptive to App Store 9:19.5 & Play 9:16)
// ============================================================================

function buildCss(spec, locale) {
  const isAndroid = spec.deviceKind === 'android';
  const isEn = locale === 'en-US';
  const hlSize = isAndroid ? (isEn ? 34 : 35) : (isEn ? 38 : 40);
  const subSize = isAndroid ? 12.2 : 13.2;

  return `
  @font-face {
    font-family: 'Inter';
    src: url('${ASSETS.fontInter}') format('truetype');
    font-weight: 100 900;
    font-style: normal;
  }
  @font-face {
    font-family: 'IBM Plex Mono';
    src: url('${ASSETS.fontMono400}') format('truetype');
    font-weight: 400;
    font-style: normal;
  }
  @font-face {
    font-family: 'IBM Plex Mono';
    src: url('${ASSETS.fontMono500}') format('truetype');
    font-weight: 500;
    font-style: normal;
  }
  @font-face {
    font-family: 'IBM Plex Mono';
    src: url('${ASSETS.fontMono600}') format('truetype');
    font-weight: 600;
    font-style: normal;
  }

  * {
    box-sizing: border-box;
    margin: 0;
    padding: 0;
    -webkit-font-smoothing: antialiased;
    -moz-osx-font-smoothing: grayscale;
  }

  html, body {
    width: ${spec.logicalW}px;
    height: ${spec.logicalH}px;
    overflow: hidden;
    font-family: 'Inter', 'PingFang SC', -apple-system, 'Hiragino Sans GB', sans-serif;
    font-feature-settings: "cv02", "cv03", "cv04", "cv11";
    background: #F6F5F0;
  }

  .tabular { font-variant-numeric: tabular-nums; }
  .mono { font-family: 'IBM Plex Mono', 'SF Mono', Menlo, monospace; }

  .canvas {
    position: relative;
    width: ${spec.logicalW}px;
    height: ${spec.logicalH}px;
    display: flex;
    flex-direction: column;
    align-items: center;
    overflow: hidden;
    padding-top: ${isAndroid ? 28 : 46}px;
  }

  .stage-light-hero {
    background:
      radial-gradient(ellipse 90% 44% at 50% 0%, rgba(43, 91, 132, 0.085), transparent 68%),
      linear-gradient(180deg, #F6F5F0 0%, #F1EFE9 56%, #E9E6DE 100%);
    color: #141413;
  }
  .stage-dark-chat {
    background:
      radial-gradient(ellipse 88% 42% at 50% 0%, rgba(59, 110, 156, 0.20), transparent 66%),
      linear-gradient(180deg, #111319 0%, #0E1015 54%, #0A0B0F 100%);
    color: #ECEBE8;
  }
  .stage-light-focus {
    background:
      radial-gradient(ellipse 88% 44% at 50% 0%, rgba(180, 83, 9, 0.065), transparent 66%),
      linear-gradient(180deg, #F6F4EF 0%, #F1EEE7 56%, #E8E4DA 100%);
    color: #141413;
  }
  .stage-dark-sync {
    background:
      radial-gradient(ellipse 86% 42% at 50% 0%, rgba(110, 168, 220, 0.19), transparent 66%),
      linear-gradient(180deg, #10141C 0%, #0D1016 54%, #090B10 100%);
    color: #ECEBE8;
  }
  .stage-light-sovereign {
    background:
      radial-gradient(ellipse 90% 44% at 50% 0%, rgba(43, 91, 132, 0.10), transparent 66%),
      linear-gradient(180deg, #F5F6F8 0%, #EFF1F4 56%, #E5E8EE 100%);
    color: #141413;
  }

  .kicker-dot { width: 6px; height: 6px; border-radius: 50%; flex-shrink: 0; }
  .kicker-dot.is-light { background: #2B5B84; }
  .kicker-dot.is-dark { background: #6EA8DC; }
  .kicker-dot.is-emerald { background: #34D399; }
  .kicker-dot.is-emerald-light { background: #16A34A; }

  /* Masthead */
  .hero-masthead {
    position: relative;
    z-index: 2;
    height: ${isAndroid ? 24 : 26}px;
    display: inline-flex;
    align-items: center;
    gap: 9px;
  }
  .eyebrow-clean {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    font-size: ${isAndroid ? 12.2 : 13}px;
    font-weight: 560;
    letter-spacing: ${isEn ? '-0.005em' : '0.015em'};
  }
  .eyebrow-clean.is-light { color: #555450; }
  .eyebrow-clean.is-dark { color: #A6A5A0; }

  .hero-app-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: 6px;
    overflow: hidden;
    box-shadow: 0 3px 10px -2px rgba(20, 20, 19, 0.24);
  }
  .hero-brand-word {
    font-size: ${isAndroid ? 16 : 17}px;
    font-weight: 700;
    color: #141413;
    letter-spacing: -0.025em;
  }
  .hero-masthead-sep {
    width: 1px;
    height: 12px;
    background: rgba(20, 20, 19, 0.16);
  }
  .hero-oss-text {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    font-size: ${isAndroid ? 12.2 : 13}px;
    font-weight: 600;
    color: #2B5B84;
  }

  /* Illustration Stage */
  .hero-art-wrap {
    position: relative;
    z-index: 2;
    margin-top: ${isAndroid ? 14 : 22}px;
    width: ${isAndroid ? 320 : 344}px;
    height: ${isAndroid ? 140 : 174}px;
    display: flex;
    justify-content: center;
    align-items: center;
  }
  .hero-art-img {
    max-width: 100%;
    max-height: 100%;
    width: auto;
    height: auto;
    display: block;
  }

  /* Editorial Headline & Subtitle */
  .hero-editorial-copy {
    position: relative;
    z-index: 2;
    margin-top: ${isAndroid ? 13 : 20}px;
    padding: 0 24px;
    text-align: center;
    display: flex;
    flex-direction: column;
    align-items: center;
  }
  .headline {
    font-size: ${hlSize}px;
    font-weight: 700;
    line-height: ${isEn ? 1.12 : 1.18};
    letter-spacing: ${isEn ? '-0.032em' : '-0.025em'};
  }
  .is-light-theme .headline-l1 { color: #141413; display: block; }
  .is-light-theme .headline-l2 { color: #2B5B84; display: block; }
  .is-dark-theme .headline-l1 { color: #ECEBE8; display: block; }
  .is-dark-theme .headline-l2 { color: #6EA8DC; display: block; }

  .subtitle {
    margin-top: ${isAndroid ? 8 : 11}px;
    font-size: ${subSize}px;
    font-weight: 450;
    line-height: 1.45;
    max-width: 372px;
    letter-spacing: -0.005em;
  }
  .is-light-theme .subtitle { color: #555450; }
  .is-dark-theme .subtitle { color: #A6A5A0; }

  /* Rising Half-Phone Device Stage */
  .device-stage {
    position: relative;
    z-index: 2;
    margin-top: ${isAndroid ? 18 : 42}px;
    display: flex;
    justify-content: center;
    align-items: flex-start;
  }

  .phone-frame {
    position: relative;
    width: ${isAndroid ? 344 : 346}px;
    height: ${isAndroid ? 660 : 696}px;
    border-radius: ${isAndroid ? 42 : 52}px;
    padding: ${isAndroid ? 7.5 : 9}px;
  }

  .phone-frame.finish-natural {
    background: linear-gradient(155deg, #E2DFD8 0%, #C6C2B9 28%, #ABA79E 65%, #D3CFC7 100%);
    box-shadow:
      0 0 0 0.75px rgba(20, 20, 19, 0.16),
      inset 0 1px 1px rgba(255, 255, 255, 0.85),
      inset 0 -1px 1px rgba(20, 20, 19, 0.18),
      0 34px 72px -18px rgba(15, 18, 24, 0.24),
      0 14px 30px -10px rgba(15, 18, 24, 0.12);
  }
  .phone-frame.finish-black {
    background: linear-gradient(155deg, #4B4F5A 0%, #2B2E36 28%, #1C1E24 68%, #3A3E48 100%);
    box-shadow:
      0 0 0 0.75px rgba(255, 255, 255, 0.16),
      inset 0 1px 1px rgba(255, 255, 255, 0.28),
      inset 0 -1px 1px rgba(0, 0, 0, 0.65),
      0 38px 84px -16px rgba(0, 0, 0, 0.82),
      0 14px 32px -8px rgba(0, 0, 0, 0.62);
  }

  .phone-bezel {
    position: relative;
    width: 100%;
    height: 100%;
    border-radius: ${isAndroid ? 35 : 44}px;
    background: #09090B;
    padding: ${isAndroid ? 3.5 : 4}px;
    box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.08);
  }

  .hw-btn { position: absolute; width: 2.5px; border-radius: 2px; }
  .finish-natural .hw-btn { background: linear-gradient(180deg, #D9D6CE, #A6A299); }
  .finish-black .hw-btn { background: linear-gradient(180deg, #4A4E58, #262930); }
  /* iOS button placement */
  .hw-action { left: -2.5px; top: 108px; height: 22px; }
  .hw-vol-up { left: -2.5px; top: 146px; height: 42px; }
  .hw-vol-dn { left: -2.5px; top: 198px; height: 42px; }
  .hw-power { right: -2.5px; top: 162px; height: 62px; }
  /* Android Pixel/Flagship right-side buttons */
  .hw-and-power { right: -2.5px; top: 118px; height: 38px; }
  .hw-and-vol { right: -2.5px; top: 174px; height: 74px; }

  .screen {
    position: relative;
    width: 100%;
    height: 100%;
    border-radius: ${isAndroid ? 31.5 : 40}px;
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }
  .screen-light-canvas { background: #F2F1ED; color: #141413; }
  .screen-light-sheet-backdrop { background: #E4E2DC; color: #141413; }
  .screen-dark-surface { background: #131417; color: #ECEBE8; }
  .screen-dark-canvas { background: #0C0D0F; color: #ECEBE8; }

  /* iOS Status Bar */
  .ios-status {
    height: 36px;
    padding: 8px 20px 4px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-shrink: 0;
    position: relative;
    z-index: 6;
  }
  .ios-time { font-size: 12px; font-weight: 650; letter-spacing: -0.01em; width: 44px; }
  .ios-island {
    width: 82px;
    height: 22px;
    border-radius: 999px;
    background: #08080A;
    display: flex;
    align-items: center;
    justify-content: flex-end;
    padding-right: 7px;
    box-shadow: inset 0 0 0 0.5px rgba(255, 255, 255, 0.08);
  }
  .ios-island-lens {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: radial-gradient(circle at 35% 35%, #24344D 0%, #101520 55%, #07090D 100%);
    box-shadow: inset 0 0 0 0.6px rgba(110, 168, 220, 0.25);
  }
  .ios-indicators { display: inline-flex; align-items: center; gap: 5px; }

  /* Android Status Bar + Centered Punch-Hole */
  .android-status {
    height: 30px;
    padding: 6px 18px 2px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-shrink: 0;
    position: relative;
    z-index: 6;
  }
  .android-time { font-size: 11.5px; font-weight: 620; width: 40px; }
  .android-punch {
    width: 14px;
    height: 14px;
    border-radius: 50%;
    background: #08080A;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    box-shadow: inset 0 0 0 0.6px rgba(255, 255, 255, 0.12);
  }
  .android-punch .ios-island-lens { width: 6px; height: 6px; }
  .android-indicators { display: inline-flex; align-items: center; gap: 5px; }

  /* Shared Avatars */
  .av-wrap { position: relative; flex-shrink: 0; border-radius: 50%; }
  .av-wrap img { width: 100%; height: 100%; border-radius: 50%; object-fit: cover; display: block; }
  .av-22 { width: 22px; height: 22px; }
  .av-24 { width: 24px; height: 24px; }
  .av-26 { width: 26px; height: 26px; }
  .av-28 { width: 28px; height: 28px; }
  .av-40 { width: 40px; height: 40px; }

  .av-dot {
    position: absolute;
    right: -1px;
    bottom: -1px;
    width: 8.5px;
    height: 8.5px;
    border-radius: 50%;
    background: #22C55E;
  }
  .av-dot-lg { width: 10.5px; height: 10.5px; }
  .av-dot.on-light { border: 1.8px solid #FFFFFF; }
  .av-dot.on-dark { border: 1.8px solid #131417; background: #34D399; }

  /* Screen 1: Mobile Hub */
  .hub-top {
    padding: ${isAndroid ? '2px 14px 6px' : '6px 14px 10px'};
    display: flex;
    flex-direction: column;
    gap: ${isAndroid ? 6 : 10}px;
    flex-shrink: 0;
  }
  .hub-header-row { display: flex; align-items: center; justify-content: space-between; }
  .hub-ws-title {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    font-size: 19px;
    font-weight: 720;
    letter-spacing: -0.025em;
    color: #141413;
    line-height: 1.15;
  }
  .muted-ic { color: #8A8883; }
  .hub-ws-sub { font-size: 11px; color: #8A8883; margin-top: 2px; }
  .hub-fab {
    width: 34px;
    height: 34px;
    border-radius: 50%;
    background: #FFFFFF;
    border: 1px solid rgba(20, 20, 19, 0.08);
    color: #141413;
    display: flex;
    align-items: center;
    justify-content: center;
    box-shadow: 0 2px 6px -2px rgba(20, 20, 19, 0.08);
  }
  .hub-search-pill {
    height: 33px;
    border-radius: 10px;
    background: #EAE8E2;
    padding: 0 11px;
    display: flex;
    align-items: center;
    gap: 7px;
    color: #8A8883;
    font-size: 11.2px;
  }
  .hub-scroll {
    flex: 1;
    padding: 2px 14px 20px;
    display: flex;
    flex-direction: column;
    gap: ${isAndroid ? 7.5 : 11}px;
    overflow: hidden;
  }
  .hub-shortcuts {
    display: grid;
    grid-template-columns: repeat(3, 1fr);
    gap: 7px;
    flex-shrink: 0;
  }
  .hub-quick-card {
    background: #FFFFFF;
    border: 1px solid rgba(20, 20, 19, 0.075);
    border-radius: 13px;
    padding: ${isAndroid ? '8px 9px' : '10px 9px'};
    display: flex;
    flex-direction: column;
    gap: ${isAndroid ? 6 : 8}px;
    box-shadow: 0 1px 2px rgba(20, 20, 19, 0.03);
  }
  .hub-quick-ico {
    width: 26px;
    height: 26px;
    border-radius: 7px;
    background: #F7F6F3;
    border: 1px solid rgba(20, 20, 19, 0.075);
    color: #555450;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .hub-quick-lbl { font-size: 11.5px; font-weight: 620; color: #141413; }
  .hub-card {
    background: #FFFFFF;
    border: 1px solid rgba(20, 20, 19, 0.075);
    border-radius: 14px;
    padding: 8px 12px 4px;
    box-shadow: 0 1px 2px rgba(20, 20, 19, 0.03);
    flex-shrink: 0;
  }
  .hub-card-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 10.5px;
    font-weight: 600;
    color: #8A8883;
    margin-bottom: 3px;
  }
  .hub-cat-left { display: inline-flex; align-items: center; gap: 4px; }
  .hub-cat-plus { color: #8A8883; display: inline-flex; }
  .hub-ch-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: ${isAndroid ? '6.5px 0' : '9px 0'};
    border-top: 1px solid rgba(20, 20, 19, 0.065);
  }
  .hub-ch-row:first-of-type { border-top: none; }
  .hub-ch-left { display: inline-flex; align-items: center; gap: 8px; }
  .hub-hash { color: #8A8883; font-size: 13.5px; font-weight: 500; width: 13px; text-align: center; }
  .hub-lock-ic { color: #8A8883; display: inline-flex; width: 13px; justify-content: center; }
  .hub-ch-name { font-size: 12.4px; font-weight: 520; color: #141413; }
  .hub-ch-name.is-bold { font-weight: 650; }
  .hub-time { font-size: 10.5px; color: #8A8883; }
  .hub-mention-pill {
    padding: 1.5px 7px;
    border-radius: 999px;
    background: #2B5B84;
    color: #FFFFFF;
    font-size: 10px;
    font-weight: 680;
  }
  .hub-draft-chip {
    padding: 1.5px 6.5px;
    border-radius: 6px;
    background: #FEF3C7;
    color: #B45309;
    font-size: 10px;
    font-weight: 600;
  }
  .hub-unread-dot { width: 6.5px; height: 6.5px; border-radius: 50%; background: #2B5B84; }
  .hub-dm-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 8px;
    padding: 8px 0;
    border-top: 1px solid rgba(20, 20, 19, 0.065);
  }
  .hub-dm-row:first-of-type { border-top: none; }
  .hub-dm-left { display: flex; align-items: center; gap: 9px; min-width: 0; flex: 1; }
  .hub-dm-meta { min-width: 0; flex: 1; }
  .hub-dm-name { font-size: 12.2px; font-weight: 620; color: #141413; line-height: 1.25; }
  .hub-dm-preview {
    font-size: 10.5px;
    color: #8A8883;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    margin-top: 1px;
  }
  .hub-count-pill {
    min-width: 17px;
    height: 17px;
    padding: 0 5px;
    border-radius: 999px;
    background: #2B5B84;
    color: #FFFFFF;
    font-size: 9.5px;
    font-weight: 700;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  /* Screen 2: Channel Chat Dark */
  .chat-nav {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 3px 12px 8px;
    border-bottom: 1px solid rgba(255, 255, 255, 0.08);
    flex-shrink: 0;
  }
  .chat-nav-left { display: flex; align-items: center; gap: 8px; }
  .chat-nav-ic { color: #A6A5A0; display: inline-flex; align-items: center; }
  .chat-nav-title { font-size: 13.2px; font-weight: 680; color: #ECEBE8; line-height: 1.2; }
  .chat-nav-hash { color: #74736E; font-weight: 500; }
  .chat-nav-sub { font-size: 10px; color: #74736E; margin-top: 1px; }
  .chat-nav-right { display: flex; align-items: center; gap: 9px; }
  .av-stack { display: inline-flex; align-items: center; }
  .av-stack img {
    width: 18px;
    height: 18px;
    border-radius: 50%;
    object-fit: cover;
    border: 1.5px solid #131417;
    margin-left: -5px;
  }
  .av-stack img:first-child { margin-left: 0; }
  .chat-pin-bar {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 6.5px 13px;
    background: #191B21;
    border-bottom: 1px solid rgba(255, 255, 255, 0.08);
    font-size: 10.2px;
    color: #A6A5A0;
    flex-shrink: 0;
  }
  .chat-pin-left { display: inline-flex; align-items: center; gap: 5px; }
  .pin-rose { color: #F87171; display: inline-flex; }
  .chat-pin-link { color: #6EA8DC; font-weight: 600; }

  .chat-feed {
    flex: 1;
    padding: ${isAndroid ? '6px 13px 0' : '9px 13px 0'};
    display: flex;
    flex-direction: column;
    gap: ${isAndroid ? 7 : 11.5}px;
    overflow: hidden;
  }
  .chat-date-sep {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 10px;
    color: #74736E;
  }
  .chat-date-sep::before, .chat-date-sep::after {
    content: '';
    flex: 1;
    height: 1px;
    background: rgba(255, 255, 255, 0.08);
  }
  .msg-item { display: flex; align-items: flex-start; gap: 9px; flex-shrink: 0; }
  .msg-col { flex: 1; min-width: 0; }
  .msg-head { display: flex; align-items: center; flex-wrap: wrap; gap: 4.5px; margin-bottom: 2.5px; }
  .msg-author { font-size: 11.8px; font-weight: 660; color: #ECEBE8; }
  .msg-role-tag {
    padding: 1px 5px;
    border-radius: 4px;
    background: #1F2229;
    border: 1px solid rgba(255, 255, 255, 0.07);
    color: #A6A5A0;
    font-size: 8.8px;
    font-weight: 500;
  }
  .msg-status-tag {
    padding: 1px 5px;
    border-radius: 4px;
    background: #1F2229;
    color: #D2D0CA;
    font-size: 8.8px;
  }
  .msg-ts { font-size: 9.5px; color: #74736E; }
  .msg-meta-ic { color: #6EA8DC; display: inline-flex; opacity: 0.85; }
  .msg-body { font-size: ${isAndroid ? 11.4 : 12}px; line-height: 1.5; color: #ECEBE8; }
  .msg-body strong { font-weight: 680; color: #FFFFFF; }
  .inline-code {
    font-family: 'IBM Plex Mono', monospace;
    font-size: 10px;
    padding: 1px 4.5px;
    border-radius: 4px;
    background: rgba(110, 168, 220, 0.14);
    border: 1px solid rgba(110, 168, 220, 0.22);
    color: #8FC0EB;
  }
  .msg-reacts { display: flex; align-items: center; gap: 5px; margin-top: 5px; }
  .react-pill {
    display: inline-flex;
    align-items: center;
    gap: 3.5px;
    height: 21px;
    padding: 0 7px;
    border-radius: 999px;
    background: #1D2027;
    border: 1px solid rgba(255, 255, 255, 0.09);
    color: #C7C6C1;
    font-size: 10.2px;
    font-weight: 600;
  }
  .react-pill.is-active {
    background: rgba(59, 110, 156, 0.28);
    border-color: rgba(110, 168, 220, 0.48);
    color: #93C5FD;
  }
  .react-pill.is-add { color: #8A8883; font-weight: 500; }
  .thread-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    margin-top: 5px;
    padding: 4.5px 8.5px;
    border-radius: 8px;
    background: #191B21;
    border: 1px solid rgba(255, 255, 255, 0.09);
    font-size: 10.2px;
  }
  .thread-pill-main { display: inline-flex; align-items: center; gap: 4px; color: #6EA8DC; }
  .thread-pill-sep { color: #74736E; }
  .thread-pill-hint { color: #8E8D88; }
  .code-card {
    margin-top: 3px;
    border-radius: 9px;
    background: #12141A;
    border: 1px solid rgba(255, 255, 255, 0.095);
    overflow: hidden;
  }
  .code-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 5px 9px;
    background: #171A22;
    border-bottom: 1px solid rgba(255, 255, 255, 0.075);
  }
  .code-lang { display: inline-flex; align-items: center; gap: 5px; font-size: 9.8px; font-weight: 600; color: #C7C6C1; }
  .code-dot { width: 5px; height: 5px; border-radius: 50%; background: #6EA8DC; }
  .code-actions { display: inline-flex; gap: 5px; }
  .code-btn {
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1.5px 5.5px;
    border-radius: 5px;
    background: #1F232D;
    border: 1px solid rgba(255, 255, 255, 0.09);
    color: #A6A5A0;
    font-size: 8.8px;
  }
  .code-pre {
    padding: ${isAndroid ? '6.5px 9px' : '8px 10px'};
    font-family: 'IBM Plex Mono', monospace;
    font-size: ${isAndroid ? 9.5 : 10}px;
    line-height: 1.58;
    color: #E2E5EC;
    overflow: hidden;
  }
  .tok-kw { color: #C084FC; }
  .tok-ty { color: #6EA8DC; }
  .tok-fn { color: #93C5FD; }
  .tok-mac { color: #5EEAD4; }
  .tok-num { color: #FDBA74; }
  .mention-chip-dark {
    display: inline-block;
    padding: 0.5px 5px;
    border-radius: 5px;
    background: rgba(251, 191, 36, 0.18);
    border: 1px solid rgba(251, 191, 36, 0.32);
    color: #FBBF24;
    font-weight: 620;
    font-size: 10.8px;
  }

  /* Screen 3: Thread Half-Sheet Light */
  .sheet-bg-peek { padding: 1px 14px 8px; opacity: 0.55; flex-shrink: 0; }
  .sheet-peek-nav { display: flex; align-items: center; gap: 7px; font-size: 11.8px; color: #555450; }
  .sheet-peek-ch { font-weight: 650; color: #141413; }
  .sheet-peek-meta { font-size: 10px; color: #8A8883; margin-left: auto; }
  .thread-sheet {
    position: relative;
    flex: 1;
    min-height: 0;
    background: #FFFFFF;
    border-radius: 22px 22px 0 0;
    border-top: 1px solid rgba(20, 20, 19, 0.09);
    box-shadow: 0 -10px 28px -10px rgba(20, 20, 19, 0.16);
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .sheet-grabber {
    width: 34px;
    height: 4px;
    border-radius: 999px;
    background: #D6D3CB;
    margin: 7px auto 4px;
    flex-shrink: 0;
  }
  .sheet-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 2px 14px 9px;
    border-bottom: 1px solid rgba(20, 20, 19, 0.075);
    flex-shrink: 0;
  }
  .sheet-title { font-size: 14.2px; font-weight: 700; color: #141413; line-height: 1.2; }
  .sheet-sub { font-size: 10.2px; color: #8A8883; margin-top: 1px; }
  .sheet-head-right { display: flex; align-items: center; gap: 7px; }
  .follow-pill {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 3.5px 8.5px;
    border-radius: 999px;
    background: rgba(43, 91, 132, 0.10);
    border: 1px solid rgba(43, 91, 132, 0.24);
    color: #2B5B84;
    font-size: 10.2px;
    font-weight: 620;
  }
  .sheet-close {
    width: 25px;
    height: 25px;
    border-radius: 50%;
    background: #F2F1ED;
    color: #555450;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .thread-body {
    flex: 1;
    padding: ${isAndroid ? '8px 14px 20px' : '14px 14px 20px'};
    display: flex;
    flex-direction: column;
    gap: ${isAndroid ? 9 : 15}px;
    overflow: hidden;
  }
  .thread-parent-card {
    padding: ${isAndroid ? '9px 11px' : '12px 12px'};
    border-radius: 12px;
    background: #F7F6F3;
    border: 1px solid rgba(20, 20, 19, 0.075);
    flex-shrink: 0;
  }
  .thread-parent-head { display: flex; align-items: center; gap: 6px; margin-bottom: 4px; }
  .tp-name { font-size: 11.4px; font-weight: 650; color: #141413; }
  .tp-tag {
    padding: 1px 5px;
    border-radius: 4px;
    background: #FFFFFF;
    border: 1px solid rgba(20, 20, 19, 0.08);
    font-size: 8.8px;
    color: #8A8883;
  }
  .tp-time { font-size: 9.5px; color: #8A8883; margin-left: auto; }
  .tp-text { font-size: ${isAndroid ? 11 : 11.4}px; line-height: 1.48; color: #555450; }
  .thread-count-divider {
    display: flex;
    align-items: center;
    gap: 8px;
    font-size: 10.2px;
    font-weight: 600;
    color: #8A8883;
    flex-shrink: 0;
  }
  .tcd-line { flex: 1; height: 1px; background: rgba(20, 20, 19, 0.075); }
  .th-reply { display: flex; align-items: flex-start; gap: 8.5px; flex-shrink: 0; }
  .th-reply-col { flex: 1; min-width: 0; }
  .th-reply-head { display: flex; align-items: center; gap: 5px; margin-bottom: 2px; }
  .th-author { font-size: 11.6px; font-weight: 650; color: #141413; }
  .th-ts { font-size: 9.5px; color: #8A8883; }
  .later-tag {
    margin-left: auto;
    display: inline-flex;
    align-items: center;
    gap: 3px;
    padding: 1.5px 6px;
    border-radius: 999px;
    background: #FEF3C7;
    color: #B45309;
    font-size: 9px;
    font-weight: 620;
  }
  .th-text { font-size: ${isAndroid ? 11.2 : 11.5}px; line-height: 1.48; color: #3A3936; }
  .th-reacts { display: flex; gap: 5px; margin-top: 5px; }
  .th-react {
    padding: 2px 7px;
    border-radius: 999px;
    background: #F7F6F3;
    border: 1px solid rgba(20, 20, 19, 0.08);
    font-size: 10px;
    font-weight: 600;
    color: #555450;
  }
  .th-react.is-picked {
    background: rgba(43, 91, 132, 0.10);
    border-color: rgba(43, 91, 132, 0.28);
    color: #2B5B84;
  }
  .light-file-card {
    margin-top: 6px;
    padding: 7px 9px;
    border-radius: 10px;
    background: #FAF9F6;
    border: 1px solid rgba(20, 20, 19, 0.085);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 7px;
  }
  .lfc-left { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .lfc-badge {
    width: 26px;
    height: 26px;
    border-radius: 7px;
    background: rgba(43, 91, 132, 0.10);
    color: #2B5B84;
    font-size: 8.5px;
    font-weight: 650;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }
  .lfc-info { min-width: 0; }
  .lfc-name { font-size: 10.8px; font-weight: 620; color: #141413; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .lfc-meta { font-size: 9.3px; color: #8A8883; margin-top: 1px; }
  .lfc-action {
    padding: 2.5px 7px;
    border-radius: 6px;
    background: #FFFFFF;
    border: 1px solid rgba(20, 20, 19, 0.10);
    font-size: 9.3px;
    font-weight: 600;
    color: #555450;
    flex-shrink: 0;
  }

  /* Screen 4: Search Dark */
  .srch-top {
    padding: ${isAndroid ? '2px 12px 6px' : '3px 12px 8px'};
    background: #131417;
    border-bottom: 1px solid rgba(255, 255, 255, 0.08);
    display: flex;
    flex-direction: column;
    gap: ${isAndroid ? 4.5 : 6.5}px;
    flex-shrink: 0;
  }
  .srch-input-row { display: flex; align-items: center; gap: 7px; }
  .srch-back { color: #A6A5A0; display: inline-flex; }
  .srch-box {
    flex: 1;
    height: 32px;
    border-radius: 10px;
    background: #1B1E25;
    border: 1.25px solid #6EA8DC;
    box-shadow: 0 0 0 2.5px rgba(110, 168, 220, 0.16);
    padding: 0 9px;
    display: flex;
    align-items: center;
    gap: 7px;
  }
  .srch-ic { color: #6EA8DC; display: inline-flex; }
  .srch-query { flex: 1; font-size: 12px; font-weight: 520; color: #ECEBE8; display: inline-flex; align-items: center; }
  .srch-caret { display: inline-block; width: 1.5px; height: 13px; background: #6EA8DC; margin-left: 1.5px; border-radius: 1px; }
  .srch-clear {
    width: 17px;
    height: 17px;
    border-radius: 50%;
    background: rgba(255, 255, 255, 0.10);
    color: #A6A5A0;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .srch-chips { display: flex; align-items: center; gap: 5px; }
  .srch-chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 23px;
    padding: 0 8.5px;
    border-radius: 999px;
    background: #1C1F27;
    border: 1px solid rgba(255, 255, 255, 0.085);
    color: #A6A5A0;
    font-size: 10.2px;
    font-weight: 560;
  }
  .srch-chip span { opacity: 0.72; font-size: 9.5px; }
  .srch-chip.is-brand { background: #3B6E9C; border-color: #6EA8DC; color: #FFFFFF; }
  .srch-chip.is-brand span { opacity: 0.92; }
  .srch-filters { display: flex; align-items: center; gap: 6px; }
  .srch-filter-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    height: 22px;
    padding: 0 7.5px;
    border-radius: 7px;
    background: #191B21;
    border: 1px solid rgba(255, 255, 255, 0.08);
    color: #A6A5A0;
    font-size: 9.8px;
  }
  .srch-local-pill {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 4.5px 9px;
    border-radius: 8px;
    background: rgba(52, 211, 153, 0.10);
    border: 1px solid rgba(52, 211, 153, 0.22);
    color: #6EE7B7;
    font-size: 9.8px;
    font-weight: 560;
  }
  .local-dot { width: 6px; height: 6px; border-radius: 50%; background: #34D399; flex-shrink: 0; }
  .srch-results {
    flex: 1;
    padding: ${isAndroid ? '5px 12px 0' : '7px 12px 0'};
    display: flex;
    flex-direction: column;
    gap: ${isAndroid ? 3.5 : 5.5}px;
    overflow: hidden;
  }
  .srch-sec-lbl { font-size: 9.8px; font-weight: 620; color: #74736E; padding-left: 3px; margin-top: 1px; }
  .srch-card {
    background: #16181E;
    border: 1px solid rgba(255, 255, 255, 0.085);
    border-radius: 12px;
    overflow: hidden;
    flex-shrink: 0;
  }
  .srch-divider { height: 1px; background: rgba(255, 255, 255, 0.07); margin: 0 11px; }
  .srch-ch-item { padding: ${isAndroid ? '6px 11px' : '9px 11px'}; display: flex; align-items: center; justify-content: space-between; }
  .srch-ch-left { display: flex; align-items: center; gap: 9px; }
  .srch-ch-ico {
    width: 25px;
    height: 25px;
    border-radius: 7px;
    background: #20232C;
    border: 1px solid rgba(255, 255, 255, 0.08);
    color: #A6A5A0;
    font-size: 13px;
    font-weight: 600;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .srch-item-title { font-size: 11.6px; font-weight: 620; color: #ECEBE8; }
  .srch-item-sub { font-size: 9.6px; color: #74736E; margin-top: 1px; }
  .srch-jump {
    padding: 2.5px 8px;
    border-radius: 6px;
    background: #232730;
    border: 1px solid rgba(255, 255, 255, 0.09);
    color: #A6A5A0;
    font-size: 9.3px;
    font-weight: 560;
  }
  .srch-hl { background: rgba(251, 191, 36, 0.24); color: #FDE68A; border-radius: 3px; padding: 0 2px; }
  .srch-msg-item { padding: ${isAndroid ? '6px 11px' : '9px 11px'}; display: flex; align-items: flex-start; gap: 8.5px; }
  .srch-msg-col { flex: 1; min-width: 0; }
  .srch-msg-meta { display: flex; align-items: center; gap: 4px; font-size: 10px; color: #A6A5A0; margin-bottom: 2.5px; }
  .srch-msg-meta strong { color: #ECEBE8; font-weight: 640; }
  .srch-ch-accent { color: #6EA8DC; font-weight: 550; }
  .srch-msg-ts { margin-left: auto; color: #74736E; font-size: 9.2px; }
  .srch-msg-snip { font-size: 10.8px; line-height: 1.46; color: #C7C6C1; }
  .srch-file-item { padding: 8px 11px; display: flex; align-items: center; gap: 9px; }
  .dark-file-ico {
    width: 26px;
    height: 26px;
    border-radius: 7px;
    font-size: 8.5px;
    font-weight: 650;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }
  .dark-file-ico.is-pdf {
    background: rgba(110, 168, 220, 0.16);
    border: 1px solid rgba(110, 168, 220, 0.26);
    color: #8FC0EB;
  }
  .srch-file-col { flex: 1; min-width: 0; }
  .srch-chev { color: #5E5D59; display: inline-flex; }

  /* Screen 5: Me & Focus Light */
  .me-header {
    padding: ${isAndroid ? '3px 15px 6px' : '4px 15px 8px'};
    font-size: 19px;
    font-weight: 720;
    letter-spacing: -0.02em;
    color: #141413;
    flex-shrink: 0;
  }
  .me-scroll {
    flex: 1;
    padding: 0 14px 20px;
    display: flex;
    flex-direction: column;
    gap: ${isAndroid ? 6.5 : 10.5}px;
    overflow: hidden;
  }
  .me-card {
    background: #FFFFFF;
    border: 1px solid rgba(20, 20, 19, 0.075);
    border-radius: 14px;
    box-shadow: 0 1px 2px rgba(20, 20, 19, 0.03);
    overflow: hidden;
    flex-shrink: 0;
  }
  .me-profile-card { padding: ${isAndroid ? '7.5px 12px' : '10px 12px'}; display: flex; align-items: center; gap: 10px; }
  .me-profile-info { flex: 1; min-width: 0; }
  .me-name-row { display: flex; align-items: center; gap: 6px; white-space: nowrap; }
  .me-name { font-size: 13.8px; font-weight: 700; color: #141413; white-space: nowrap; }
  .me-title-chip {
    padding: 1.5px 5.5px;
    border-radius: 5px;
    background: #F7F6F3;
    border: 1px solid rgba(20, 20, 19, 0.075);
    font-size: 9px;
    font-weight: 540;
    color: #8A8883;
    white-space: nowrap;
  }
  .me-status-line { font-size: 10.8px; color: #555450; margin-top: 2px; }
  .me-online-pill {
    padding: 2.5px 8px;
    border-radius: 999px;
    background: #ECFDF3;
    color: #16A34A;
    font-size: 9.8px;
    font-weight: 650;
  }
  .me-chev { color: #BCB9B2; display: inline-flex; }
  .me-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: ${isAndroid ? '6.8px 12px' : '9.8px 12px'};
    gap: 8px;
  }
  .me-row-left { display: flex; align-items: center; gap: 10px; min-width: 0; }
  .me-row-right { display: flex; align-items: center; gap: 5px; flex-shrink: 0; }
  .me-ic-box {
    width: 27px;
    height: 27px;
    border-radius: 8px;
    background: #F7F6F3;
    border: 1px solid rgba(20, 20, 19, 0.075);
    color: #555450;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }
  .me-ic-box.is-amber {
    background: #FEF3C7;
    border-color: rgba(217, 119, 6, 0.22);
    color: #B45309;
  }
  .me-row-lbl { font-size: 12.2px; font-weight: 560; color: #141413; }
  .me-row-val { font-size: 10.8px; color: #8A8883; }
  .me-row-val.is-green { color: #16A34A; font-weight: 580; }
  .me-divider { height: 1px; background: rgba(20, 20, 19, 0.065); margin: 0 12px 0 49px; }
  .me-focus-card {
    border-color: rgba(43, 91, 132, 0.20);
    box-shadow: 0 2px 10px -4px rgba(43, 91, 132, 0.14);
  }
  .me-focus-row { padding: ${isAndroid ? '7.5px 12px' : '9.5px 12px'}; }
  .me-focus-title { font-size: 12.6px; font-weight: 660; color: #141413; }
  .me-focus-sub { font-size: 10.2px; color: #8A8883; margin-top: 1.5px; }
  .tide-switch {
    width: 38px;
    height: 22px;
    border-radius: 999px;
    padding: 2px;
    display: flex;
    align-items: center;
    background: #EAE8E2;
    flex-shrink: 0;
  }
  .tide-switch.is-on {
    background: #2B5B84;
    justify-content: flex-end;
    box-shadow: inset 0 1px 2px rgba(20, 20, 19, 0.16);
  }
  .tide-switch-thumb {
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: #FFFFFF;
    box-shadow: 0 1px 3px rgba(20, 20, 19, 0.22);
  }
  .me-sec-lbl {
    font-size: 10.2px;
    font-weight: 620;
    color: #8A8883;
    padding: 1px 4px 0;
    flex-shrink: 0;
  }
`;
}

function renderSlideHtml(slide, spec, locale) {
  const isDark = slide.theme === 'dark';
  const finish = isDark ? 'finish-black' : 'finish-natural';
  const themeClass = isDark ? 'is-dark-theme' : 'is-light-theme';
  const css = buildCss(spec, locale);
  const hwButtons =
    spec.deviceKind === 'android'
      ? `<span class="hw-btn hw-and-power"></span><span class="hw-btn hw-and-vol"></span>`
      : `<span class="hw-btn hw-action"></span><span class="hw-btn hw-vol-up"></span><span class="hw-btn hw-vol-dn"></span><span class="hw-btn hw-power"></span>`;

  return `<!DOCTYPE html>
<html lang="${LOCALES[locale].htmlLang}">
<head>
  <meta charset="utf-8" />
  <style>${css}</style>
</head>
<body>
  <main class="canvas ${slide.stageVariant} ${themeClass}">
    <div class="hero-masthead">${slide.mastheadHtml}</div>

    <div class="hero-art-wrap">
      <img class="hero-art-img" style="max-height:${slide.artMaxH}px;" src="${slide.artSrc}" alt="" />
    </div>

    <header class="hero-editorial-copy">
      <h1 class="headline">
        <span class="headline-l1">${slide.headlineLine1}</span>
        <span class="headline-l2">${slide.headlineLine2}</span>
      </h1>
      <p class="subtitle">${slide.subtitle}</p>
    </header>

    <section class="device-stage">
      <div class="phone-frame ${finish}">
        ${hwButtons}
        <div class="phone-bezel">
          ${slide.screenHtml}
        </div>
      </div>
    </section>
  </main>
</body>
</html>`;
}

function finalizeRgbPng(pngPath, spec) {
  const py = `
import sys
from PIL import Image

path = sys.argv[1]
raw_w, raw_h = int(sys.argv[2]), int(sys.argv[3])
tw, th = int(sys.argv[4]), int(sys.argv[5])
im = Image.open(path)
w, h = im.size
if (w, h) != (raw_w, raw_h):
    raise SystemExit(f"Raw dimension mismatch for {path}: got {w}x{h}, expected {raw_w}x{raw_h}")
if im.mode != "RGB":
    bg = Image.new("RGB", (w, h), (255, 255, 255))
    if im.mode == "RGBA":
        bg.paste(im, mask=im.split()[3])
    else:
        bg = im.convert("RGB")
    im = bg
if (w, h) != (tw, th):
    im = im.resize((tw, th), Image.Resampling.LANCZOS)
im.save(path, format="PNG", optimize=True)
check = Image.open(path)
assert check.size == (tw, th) and check.mode == "RGB"
print(f"OK {path}: {check.size[0]}x{check.size[1]} {check.mode}")
`;
  const rawW = spec.logicalW * spec.scale;
  const rawH = spec.logicalH * spec.scale;
  const out = execFileSync(
    'python3',
    ['-c', py, pngPath, String(rawW), String(rawH), String(spec.targetW), String(spec.targetH)],
    { encoding: 'utf8' }
  );
  process.stdout.write(out);
}

function buildContactSheet(pngPaths, destPath, spec) {
  const py = `
import sys
from PIL import Image

dest = sys.argv[1]
tw, th = int(sys.argv[2]), int(sys.argv[3])
paths = sys.argv[4:]
imgs = [Image.open(p) for p in paths]
thumb_w = 432
thumb_h = int(round(thumb_w * th / tw))
gap = 28
pad = 36
total_w = pad * 2 + thumb_w * len(imgs) + gap * (len(imgs) - 1)
total_h = pad * 2 + thumb_h
sheet = Image.new("RGB", (total_w, total_h), (28, 30, 35))
for idx, im in enumerate(imgs):
    resized = im.resize((thumb_w, thumb_h), Image.Resampling.LANCZOS)
    x = pad + idx * (thumb_w + gap)
    sheet.paste(resized, (x, pad))
sheet.save(dest, format="PNG", optimize=True)
print(f"Contact sheet saved: {dest} ({total_w}x{total_h})")
`;
  const out = execFileSync(
    'python3',
    ['-c', py, destPath, String(spec.targetW), String(spec.targetH), ...pngPaths],
    { encoding: 'utf8' }
  );
  process.stdout.write(out);
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  const spec = PLATFORMS[opts.platform];
  if (!fs.existsSync(CHROME_BIN)) {
    throw new Error(`Google Chrome not found at ${CHROME_BIN}`);
  }
  fs.mkdirSync(opts.outDir, { recursive: true });

  const slides = buildSlides(opts.locale, spec.deviceKind);
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'oarchat-store-'));
  const outputs = [];

  try {
    for (const slide of slides) {
      const htmlPath = path.join(tmpDir, slide.filename.replace(/\.png$/, '.html'));
      const outPath = path.join(opts.outDir, slide.filename);
      fs.writeFileSync(htmlPath, renderSlideHtml(slide, spec, opts.locale), 'utf8');

      execFileSync(
        CHROME_BIN,
        [
          '--headless=new',
          '--disable-gpu',
          '--hide-scrollbars',
          '--no-first-run',
          '--no-default-browser-check',
          `--window-size=${spec.logicalW},${spec.logicalH}`,
          `--force-device-scale-factor=${spec.scale}`,
          '--virtual-time-budget=2500',
          `--screenshot=${outPath}`,
          `file://${htmlPath}`,
        ],
        { stdio: 'pipe' }
      );

      finalizeRgbPng(outPath, spec);
      outputs.push(outPath);
    }

    if (opts.contactSheet) {
      fs.mkdirSync(path.dirname(opts.contactSheet), { recursive: true });
      buildContactSheet(outputs, opts.contactSheet, spec);
    }
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

main();
