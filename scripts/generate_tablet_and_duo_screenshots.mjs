#!/usr/bin/env node
/**
 * OarChat Tablet & iPhone Duo Store Screenshot Generator (Quiet Precision v5.0 · Tide Slate)
 *
 * Official 2026 App Store Connect & Google Play Console Large-Screen / Foldable Specs:
 *   - ipad               : Apple App Store 13" iPad Landscape          -> 2752 × 2064 px (4:3, 24-bit RGB PNG)
 *   - google-play-tablet : Google Play 7" & 10" Tablet Landscape       -> 1920 × 1080 px (16:9, 24-bit RGB PNG)
 *   - iphone-duo-inner   : Apple App Store iPhone Duo Inner Landscape  -> 2853 × 2007 px (~7:5, 24-bit RGB PNG)
 *   - iphone-duo-outer   : Apple App Store iPhone Duo Outer Portrait   -> 1398 × 2034 px (~2:3, 24-bit RGB PNG)
 *
 * Locales: zh-Hans, en-US
 *
 * Usage:
 *   node scripts/generate_tablet_and_duo_screenshots.mjs --platform all
 *   node scripts/generate_tablet_and_duo_screenshots.mjs --platform ipad --locale zh-Hans
 *   node scripts/generate_tablet_and_duo_screenshots.mjs --platform google-play-tablet --locale en-US
 *   node scripts/generate_tablet_and_duo_screenshots.mjs --platform iphone-duo-inner --locale zh-Hans
 *   node scripts/generate_tablet_and_duo_screenshots.mjs --platform iphone-duo-outer --locale zh-Hans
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
  ipad: {
    logicalW: 1376,
    logicalH: 1032,
    scale: 2, // 2752 × 2064 native @2x
    targetW: 2752,
    targetH: 2064,
    layout: 'landscape-top',
    deviceKind: 'ipad',
    label: 'Apple App Store 13" iPad (Landscape)',
  },
  'google-play-tablet': {
    logicalW: 1440,
    logicalH: 810,
    scale: 2, // 2880 × 1620 supersampled Lanczos -> exact 1920 × 1080 (16:9)
    targetW: 1920,
    targetH: 1080,
    layout: 'landscape-split',
    deviceKind: 'android-tablet',
    label: 'Google Play 7" & 10" Tablet (16:9 Landscape)',
  },
  'iphone-duo-inner': {
    logicalW: 1376,
    logicalH: 968,
    scale: 3, // 4128 × 2904 supersampled Lanczos -> exact 2853 × 2007
    targetW: 2853,
    targetH: 2007,
    layout: 'landscape-top',
    deviceKind: 'duo-inner',
    label: 'Apple App Store iPhone Duo Inner Display (Landscape)',
  },
  'iphone-duo-outer': {
    logicalW: 466,
    logicalH: 678,
    scale: 3, // 1398 × 2034 native @3x
    targetW: 1398,
    targetH: 2034,
    layout: 'portrait-cover',
    deviceKind: 'duo-outer',
    label: 'Apple App Store iPhone Duo Outer Cover Display (Portrait)',
  },
};

function parseArgs(argv) {
  const opts = {
    platform: 'all',
    locale: 'all',
    outDir: null,
    contactSheetDir: null,
  };
  const requireValue = (flag, idx) => {
    const val = argv[idx + 1];
    if (!val || val.startsWith('--')) {
      throw new Error(`Missing value for ${flag}`);
    }
    return val;
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--platform') {
      opts.platform = requireValue(arg, i);
      i += 1;
    } else if (arg === '--locale') {
      opts.locale = requireValue(arg, i);
      i += 1;
    } else if (arg === '--out') {
      opts.outDir = path.resolve(requireValue(arg, i));
      i += 1;
    } else if (arg === '--contact-sheets') {
      opts.contactSheetDir = path.resolve(requireValue(arg, i));
      i += 1;
    } else {
      throw new Error(`Unknown option "${arg}"`);
    }
  }
  const validPlatforms = ['all', ...Object.keys(PLATFORMS)];
  if (!validPlatforms.includes(opts.platform)) {
    throw new Error(`Unknown platform "${opts.platform}". Expected: ${validPlatforms.join(' | ')}`);
  }
  if (!['all', 'zh-Hans', 'en-US'].includes(opts.locale)) {
    throw new Error(`Unknown locale "${opts.locale}". Expected: all | zh-Hans | en-US`);
  }
  return opts;
}

function resolveOutputDir(outDir, platformKey, locale, isSingleTarget) {
  if (!outDir) {
    return path.join(REPO_ROOT, 'docs/store', platformKey, locale);
  }
  return isSingleTarget ? outDir : path.join(outDir, platformKey, locale);
}

function toDataUri(relPath, mime) {
  const fullPath = path.join(REPO_ROOT, relPath);
  const buf = fs.readFileSync(fullPath);
  return `data:${mime};base64,${buf.toString('base64')}`;
}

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
  moon: `<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>`,
  palette: `<circle cx="13.5" cy="6.5" r=".5" fill="currentColor"/><circle cx="17.5" cy="10.5" r=".5" fill="currentColor"/><circle cx="8.5" cy="7.5" r=".5" fill="currentColor"/><circle cx="6.5" cy="12.5" r=".5" fill="currentColor"/><path d="M12 2C6.5 2 2 6.5 2 12s4.5 10 10 10c.926 0 1.648-.746 1.648-1.688 0-.437-.18-.835-.437-1.125-.29-.289-.438-.652-.438-1.125a1.64 1.64 0 0 1 1.668-1.668h1.996c3.051 0 5.555-2.503 5.555-5.554C21.965 6.012 17.461 2 12 2z"/>`,
  shield: `<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="m9 12 2 2 4-4"/>`,
  globe: `<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>`,
  fileText: `<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>`,
  settings: `<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>`,
  send: `<path d="M14.536 21.686a.5.5 0 0 0 .937-.024l6.5-19a.496.496 0 0 0-.635-.635l-19 6.5a.5.5 0 0 0-.024.937l7.93 3.18a2 2 0 0 1 1.112 1.11z"/><path d="m21.854 2.147-10.94 10.939"/>`,
};

function iconSvg(name, size = 16, strokeWidth = 1.7, cls = '') {
  return `<svg class="${cls}" width="${size}" height="${size}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="${strokeWidth}" stroke-linecap="round" stroke-linejoin="round">${ICONS[name]}</svg>`;
}

function appIconSvg(size = 28) {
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
// Bilingual Locale Copy Dictionary (1:1 aligned with phone store series)
// ============================================================================

const LOCALES = {
  'zh-Hans': {
    htmlLang: 'zh-Hans',
    dateShort: '12月22日 周二',
    s1Oss: 'AGPLv3 开源',
    s1H1: '开源极速的',
    s1H2: '团队工作台',
    s1Sub: '原生架构 0ms 瞬切 · 永久历史 · 支持私有自建',
    wsSub: '在线 · 5 条未读',
    searchPh: '搜索工作区、频道或成员...',
    searchShort: '搜索工作区...',
    qFiles: '文件',
    qLater: '稍后处理',
    qSaved: '已保存',
    navHome: '工作区',
    navMentions: '提及与动态',
    navThreads: '话题串',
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
    composerPh: '在 #产品设计 中发消息...',
    composerThreadPh: '回复话题串...',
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
    roleZhao: '客户端工程师',
    msgLinHtml: `早上好 ☀️ <strong>设计规范 v5.0</strong> 整理完了，核心 token 全部收敛到 <code class="inline-code">4pt</code> 栅格，大屏与折叠屏保持 1:1 统一。`,
    msgLinCompactHtml: `早上好 ☀️ <strong>设计规范 v5.0</strong> 整理完了，核心 token 收敛到 <code class="inline-code">4pt</code> 栅格。`,
    threadCount: '3 条回复',
    threadHint: '展开话题串 →',
    msgSuHtml: `收到。我把 <code class="inline-code">tokens.json</code> 导出了，字段和 <code class="inline-code">TidePalette</code> 一一对应。`,
    msgZhaoIpadHtml: `iPad 与大屏分栏视图的对比度实测完成，深色正文达到 14.1:1 AAA 级别。`,
    msgZhaoAndroidHtml: `平板与大屏分栏视图的对比度实测完成，深色正文达到 14.1:1 AAA 级别。`,
    msgZhaoDuoHtml: `折叠屏展开双栏的对比度实测完成，深色正文达到 14.1:1 AAA 级别。`,
    codeWrap: '换行',
    codeCopy: '复制',
    mentionSu: '@苏眠',
    msgChenAfter: '这样取 token 对吗？',
    // Slide 3
    s3Eyebrow: '一级话题串 · 稍后处理',
    s3H1: '话题串收拢讨论',
    s3H2: '主频道始终清爽',
    s3Sub: '长讨论分栏并行展开不刷屏，关键待办一键存稍后处理',
    peekOnline: '3 位成员在线',
    threadTitle: '话题串',
    threadSub: '#产品设计 · 3 条回复',
    following: '关注中',
    parentText: '设计规范 v5.0 整理完了，核心 token 全部收敛到 4pt 栅格，桌面端、平板与移动端保持 1:1 视觉统一。',
    repliesDivider: '3 条回复 · 4 位成员参与',
    laterBadge: '稍后处理',
    reply1Text: '已同步导出深浅双主题色板，大屏悬浮岛与双栏分屏都清晰克制。',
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
    meTitle: '偏好与隐私',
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
    meStorage: '离线缓存与本地索引',
    meStorageVal: 'SQLite · 18.4 MB',
    setGroupPersonal: '个人设置',
    setGroupWorkspace: '工作区与安全',
    setAccount: '账号与状态',
    setFocus: '专注与通知',
    setAppear: '外观与排版',
    setPrivacy: '隐私与导出',
    setAudit: '合规审计日志',
    setServer: '服务器与自托管',
  },
  'en-US': {
    htmlLang: 'en',
    dateShort: 'Tue Dec 22',
    s1Oss: 'AGPLv3 Open Source',
    s1H1: 'Open-Source.',
    s1H2: 'Calm Team Chat.',
    s1Sub: 'True native speed · 0ms switching · Self-host ready',
    wsSub: 'Online · 5 unread',
    searchPh: 'Search workspaces, channels, or people...',
    searchShort: 'Search workspace...',
    qFiles: 'Files',
    qLater: 'Later',
    qSaved: 'Saved',
    navHome: 'Workspace',
    navMentions: 'Activity',
    navThreads: 'Threads',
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
    composerPh: 'Message #product-design...',
    composerThreadPh: 'Reply in thread...',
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
    roleZhao: 'Client Eng',
    msgLinHtml: `Morning ☀️ <strong>Design spec v5.0</strong> is locked — core tokens snap to the <code class="inline-code">4pt</code> grid across every screen.`,
    msgLinCompactHtml: `Morning ☀️ <strong>Design spec v5.0</strong> is locked — core tokens snap to the <code class="inline-code">4pt</code> grid.`,
    threadCount: '3 replies',
    threadHint: 'View thread →',
    msgSuHtml: `Exported <code class="inline-code">tokens.json</code> — every field maps cleanly to <code class="inline-code">TidePalette</code>.`,
    msgZhaoIpadHtml: `Verified iPad & split-view contrast — Obsidian Dark body text hits 14.1:1 AAA.`,
    msgZhaoAndroidHtml: `Verified tablet & split-screen contrast — Obsidian Dark body text hits 14.1:1 AAA.`,
    msgZhaoDuoHtml: `Verified unfolded dual-pane contrast — Obsidian Dark body text hits 14.1:1 AAA.`,
    codeWrap: 'Wrap',
    codeCopy: 'Copy',
    mentionSu: '@Elena',
    msgChenAfter: 'Does this token look right?',
    // Slide 3
    s3Eyebrow: 'Focused Threads · Save for Later',
    s3H1: 'Tidy Threads.',
    s3H2: 'Calm Channels.',
    s3Sub: 'Open threads side by side & save key items for Later',
    peekOnline: '3 online',
    threadTitle: 'Thread',
    threadSub: '#product-design · 3 replies',
    following: 'Following',
    parentText: 'Design spec v5.0 is locked — core tokens snap to the 4pt grid with 1:1 tablet, desktop, and mobile parity.',
    repliesDivider: '3 replies · 4 participants',
    laterBadge: 'Later',
    reply1Text: 'Synced Alabaster Light & Obsidian Dark palettes — crisp readability on large screens.',
    reply2Text: 'Uploaded the full QA contrast checklist to Files Center for instant preview.',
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
    meTitle: 'Preferences',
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
    meStorage: 'Offline Cache & Index',
    meStorageVal: 'SQLite · 18.4 MB',
    setGroupPersonal: 'Personal',
    setGroupWorkspace: 'Workspace & Privacy',
    setAccount: 'Account & Status',
    setFocus: 'Focus & Alerts',
    setAppear: 'Appearance',
    setPrivacy: 'Privacy & Export',
    setAudit: 'Audit Logs',
    setServer: 'Server & Self-Host',
  },
};

// ============================================================================
// Platform-Native Status Bars (iPadOS / Android Tablet / Duo Inner / Duo Outer)
// ============================================================================

function tabletStatusBar(isDark, deviceKind, t) {
  const fg = isDark ? '#ECEBE8' : '#141413';
  if (deviceKind === 'android-tablet') {
    return `
      <div class="tab-status" style="color:${fg};">
        <span class="tab-status-left">
          <span class="tabular" style="font-weight:620;">9:41</span>
          <span class="tab-status-date">${t.dateShort}</span>
        </span>
        <span class="tab-status-right">
          <svg width="13" height="10" viewBox="0 0 16 12" fill="none">
            <path d="M8 9.6a1.3 1.3 0 1 1 0 2.6 1.3 1.3 0 0 1 0-2.6Z" fill="currentColor"/>
            <path d="M4.8 7.5a4.6 4.6 0 0 1 6.4 0" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
            <path d="M2.2 4.8a8.3 8.3 0 0 1 11.6 0" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
          </svg>
          <span class="tabular" style="font-size:11px;font-weight:600;">100%</span>
          <svg width="9" height="11" viewBox="0 0 9 13" fill="none">
            <rect x="2.8" y="0.5" width="3.4" height="1.4" rx="0.6" fill="currentColor" fill-opacity="0.7"/>
            <rect x="1" y="2.2" width="7" height="10.2" rx="1.6" stroke="currentColor" stroke-opacity="0.55" stroke-width="1.1"/>
            <rect x="2.1" y="3.4" width="4.8" height="7.8" rx="0.7" fill="currentColor"/>
          </svg>
        </span>
      </div>`;
  }
  return `
    <div class="tab-status" style="color:${fg};">
      <span class="tab-status-left">
        <span class="tabular" style="font-weight:640;">9:41</span>
        <span class="tab-status-date">${t.dateShort}</span>
      </span>
      <span class="tab-status-right">
        <svg width="13" height="10" viewBox="0 0 16 12" fill="none">
          <path d="M8 9.6a1.3 1.3 0 1 1 0 2.6 1.3 1.3 0 0 1 0-2.6Z" fill="currentColor"/>
          <path d="M4.8 7.5a4.6 4.6 0 0 1 6.4 0" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
          <path d="M2.2 4.8a8.3 8.3 0 0 1 11.6 0" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/>
        </svg>
        <span class="tabular" style="font-size:11px;font-weight:600;">100%</span>
        <svg width="21" height="10" viewBox="0 0 25 12" fill="none">
          <rect x="0.75" y="1" width="20.5" height="10" rx="2.7" stroke="currentColor" stroke-opacity="0.45" stroke-width="1.2"/>
          <rect x="2.4" y="2.6" width="17.2" height="6.8" rx="1.4" fill="currentColor"/>
          <path d="M22.6 4.2v3.6a1.4 1.4 0 0 0 0-3.6Z" fill="currentColor" fill-opacity="0.5"/>
        </svg>
      </span>
    </div>`;
}

function coverStatusBar(isDark) {
  const fg = isDark ? '#ECEBE8' : '#141413';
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
// Multi-Pane Large-Screen UI Builders (iPad 13", Google Play Tablet, iPhone Duo Inner)
// ============================================================================

function wsRail(activeKey, isDark) {
  const cls = isDark ? 'is-dark' : 'is-light';
  const item = (key, icon, badge = '') => `
    <div class="rail-btn ${activeKey === key ? 'is-active' : ''}">
      ${iconSvg(icon, 16, 1.75)}
      ${badge ? `<span class="rail-badge tabular">${badge}</span>` : ''}
    </div>`;
  return `
    <aside class="ws-rail ${cls}">
      <div class="rail-ws-mark">A</div>
      <div class="rail-nav">
        ${item('home', 'home')}
        ${item('mentions', 'at', '3')}
        ${item('threads', 'threads')}
        ${item('files', 'folder')}
        ${item('later', 'bookmark')}
        ${item('saved', 'saved')}
      </div>
      <div class="rail-foot">
        <div class="rail-btn ${activeKey === 'settings' ? 'is-active' : ''}">${iconSvg('settings', 16, 1.75)}</div>
        <div class="av-wrap av-28">
          <img src="${ASSETS.avatarSu}" alt="" />
          <span class="av-dot ${isDark ? 'on-dark' : 'on-light'}"></span>
        </div>
      </div>
    </aside>`;
}

function deviceMsgZhao(t, deviceKind) {
  if (deviceKind === 'android-tablet') return t.msgZhaoAndroidHtml;
  if (deviceKind === 'duo-inner') return t.msgZhaoDuoHtml;
  return t.msgZhaoIpadHtml;
}

function wsSidebar(t, isDark, activeChannel = 'ch1', compact = false, deviceKind = 'ipad') {
  const cls = isDark ? 'is-dark' : 'is-light';
  const kbdShortcut = deviceKind === 'android-tablet' ? 'Ctrl K' : '⌘K';
  return `
    <aside class="ws-sidebar ${cls} ${compact ? 'is-compact' : ''}">
      <div class="sb-ws-head">
        <div class="sb-ws-name">
          <span>Acme Studio</span>
          ${iconSvg('chevronDown', 13, 1.9, 'muted-ic')}
        </div>
        <div class="sb-compose">${iconSvg('edit', 13, 1.8)}</div>
      </div>
      <div class="sb-search">
        ${iconSvg('search', 13, 1.8)}
        <span class="sb-search-ph">${t.searchShort}</span>
        <span class="sb-kbd mono">${kbdShortcut}</span>
      </div>
      <div class="sb-quick-links">
        <div class="sb-q-item">${iconSvg('at', 13, 1.75)}<span>${t.navMentions}</span><span class="sb-count tabular">3</span></div>
        <div class="sb-q-item">${iconSvg('bookmark', 13, 1.75)}<span>${t.qLater}</span><span class="sb-count tabular">2</span></div>
      </div>
      <div class="sb-sec-head"><span>${t.secChannels}</span>${iconSvg('plus', 12, 1.9)}</div>
      <div class="sb-list">
        <div class="sb-row ${activeChannel === 'ch1' ? 'is-active' : ''}">
          <span class="sb-row-l"><span class="sb-hash">#</span><span class="sb-lbl is-bold">${t.ch1}</span></span>
          <span class="sb-time tabular">09:42</span>
        </div>
        <div class="sb-row ${activeChannel === 'ch2' ? 'is-active' : ''}">
          <span class="sb-row-l"><span class="sb-hash">#</span><span class="sb-lbl is-bold">${t.ch2}</span></span>
          <span class="sb-mention tabular">@1</span>
        </div>
        <div class="sb-row">
          <span class="sb-row-l"><span class="sb-hash">#</span><span class="sb-lbl">${t.ch3}</span></span>
          <span class="sb-draft">${t.draftChip}</span>
        </div>
        <div class="sb-row">
          <span class="sb-row-l"><span class="sb-lock">${iconSvg('lock', 11.5, 1.8)}</span><span class="sb-lbl">${t.ch4}</span></span>
          <span class="sb-dot"></span>
        </div>
      </div>
      <div class="sb-sec-head" style="margin-top:10px;"><span>${t.secDms}</span>${iconSvg('plus', 12, 1.9)}</div>
      <div class="sb-list">
        <div class="sb-dm">
          <div class="av-wrap av-22"><img src="${ASSETS.avatarChen}" alt="" /><span class="av-dot-sm ${isDark ? 'on-dark' : 'on-light'}"></span></div>
          <span class="sb-lbl is-bold">${t.uChen}</span>
          <span class="sb-badge tabular">1</span>
        </div>
        <div class="sb-dm">
          <div class="av-wrap av-22"><img src="${ASSETS.avatarLin}" alt="" /><span class="av-dot-sm ${isDark ? 'on-dark' : 'on-light'}"></span></div>
          <span class="sb-lbl">${t.uLin}</span>
        </div>
        <div class="sb-dm">
          <div class="av-wrap av-22"><img src="${ASSETS.avatarZhao}" alt="" /><span class="av-dot-sm ${isDark ? 'on-dark' : 'on-light'}"></span></div>
          <span class="sb-lbl">${t.uZhao}</span>
        </div>
      </div>
    </aside>`;
}

function tabletSlide01Light(t, deviceKind, compact) {
  return `
    <div class="tab-screen is-light">
      ${tabletStatusBar(false, deviceKind, t)}
      <div class="ws-shell is-light">
        ${wsRail('home', false)}
        ${wsSidebar(t, false, 'ch1', compact, deviceKind)}
        <section class="ws-island is-light">
          <div class="isl-head">
            <div class="isl-head-l">
              <div class="isl-ch-title"><span class="isl-hash">#</span><span>${t.ch1}</span></div>
              <div class="isl-ch-meta">${t.chatMeta}</div>
            </div>
            <div class="isl-head-r">
              <div class="av-stack">
                <img class="av-stack-img on-light" src="${ASSETS.avatarLin}" alt="" />
                <img class="av-stack-img on-light" src="${ASSETS.avatarSu}" alt="" />
                <img class="av-stack-img on-light" src="${ASSETS.avatarChen}" alt="" />
              </div>
              <span class="isl-pill-btn">${iconSvg('threads', 14, 1.75)}</span>
              <span class="isl-pill-btn">${iconSvg('search', 14, 1.75)}</span>
            </div>
          </div>

          <div class="isl-pin">
            <span class="isl-pin-l">${iconSvg('pin', 12, 1.8)}<span>${t.pinText}</span></span>
            <span class="isl-pin-btn">${t.pinAction}</span>
          </div>

          <div class="isl-stream">
            <div class="isl-date-row"><span>${t.today}</span></div>

            <div class="isl-msg">
              <div class="av-wrap av-34"><img src="${ASSETS.avatarLin}" alt="" /><span class="av-dot on-light"></span></div>
              <div class="isl-msg-body">
                <div class="isl-msg-meta">
                  <span class="isl-author">${t.uLin}</span>
                  <span class="isl-role">${t.roleLin}</span>
                  <span class="isl-status-chip">${t.statusLin}</span>
                  <span class="isl-ts tabular">09:42</span>
                </div>
                <div class="isl-text">${t.msgLinHtml}</div>
                <div class="isl-reacts">
                  <span class="isl-react is-sel">👍 <span class="tabular">4</span></span>
                  <span class="isl-react">✨ <span class="tabular">2</span></span>
                  <span class="isl-thread-pill">${iconSvg('threads', 12, 1.8)}<strong>${t.threadCount}</strong><span class="isl-thread-sep">·</span><span>${t.threadHint}</span></span>
                </div>
              </div>
            </div>

            <div class="isl-msg">
              <div class="av-wrap av-34"><img src="${ASSETS.avatarSu}" alt="" /><span class="av-dot on-light"></span></div>
              <div class="isl-msg-body">
                <div class="isl-msg-meta">
                  <span class="isl-author">${t.uSu}</span>
                  <span class="isl-role">${t.roleSu}</span>
                  <span class="isl-ts tabular">09:45</span>
                </div>
                <div class="isl-text">${t.msgSuHtml}</div>
                <div class="isl-file-card">
                  <span class="isl-file-ic">${iconSvg('fileText', 15, 1.75)}</span>
                  <div class="isl-file-meta">
                    <div class="isl-file-name">${t.pdfName}</div>
                    <div class="isl-file-sub">${t.pdfMeta}</div>
                  </div>
                  <span class="isl-file-open">${t.pdfOpen}</span>
                </div>
              </div>
            </div>

            <div class="isl-msg">
              <div class="av-wrap av-34"><img src="${ASSETS.avatarZhao}" alt="" /><span class="av-dot on-light"></span></div>
              <div class="isl-msg-body">
                <div class="isl-msg-meta">
                  <span class="isl-author">${t.uZhao}</span>
                  <span class="isl-role">${t.roleZhao}</span>
                  <span class="isl-ts tabular">09:49</span>
                </div>
                <div class="isl-text">${deviceMsgZhao(t, deviceKind)}</div>
              </div>
            </div>
          </div>

          <div class="isl-composer">
            <span class="comp-plus">${iconSvg('plus', 14, 1.9)}</span>
            <span class="comp-ph">${t.composerPh}</span>
            <div class="comp-tools">
              <span>${iconSvg('smile', 15, 1.7)}</span>
              <span>${iconSvg('image', 15, 1.7)}</span>
              <span class="comp-send">${iconSvg('arrowUp', 14, 2.2)}</span>
            </div>
          </div>
        </section>
      </div>
    </div>`;
}

function tabletSlide02Dark(t, deviceKind, compact) {
  return `
    <div class="tab-screen is-dark">
      ${tabletStatusBar(true, deviceKind, t)}
      <div class="ws-shell is-dark">
        ${wsRail('home', true)}
        ${wsSidebar(t, true, 'ch1', compact, deviceKind)}
        <section class="ws-island is-dark">
          <div class="isl-head">
            <div class="isl-head-l">
              <div class="isl-ch-title"><span class="isl-hash">#</span><span>${t.ch1}</span></div>
              <div class="isl-ch-meta">${t.chatMeta}</div>
            </div>
            <div class="isl-head-r">
              <div class="av-stack">
                <img class="av-stack-img on-dark" src="${ASSETS.avatarLin}" alt="" />
                <img class="av-stack-img on-dark" src="${ASSETS.avatarSu}" alt="" />
                <img class="av-stack-img on-dark" src="${ASSETS.avatarChen}" alt="" />
              </div>
              <span class="isl-pill-btn">${iconSvg('search', 14, 1.75)}</span>
              <span class="isl-pill-btn">${iconSvg('moreHoriz', 14, 1.75)}</span>
            </div>
          </div>

          <div class="isl-pin">
            <span class="isl-pin-l">${iconSvg('pin', 12, 1.8)}<span>${t.pinText}</span></span>
            <span class="isl-pin-btn">${t.pinAction}</span>
          </div>

          <div class="isl-stream">
            <div class="isl-date-row"><span>${t.today}</span></div>

            <div class="isl-msg">
              <div class="av-wrap av-34"><img src="${ASSETS.avatarLin}" alt="" /><span class="av-dot on-dark"></span></div>
              <div class="isl-msg-body">
                <div class="isl-msg-meta">
                  <span class="isl-author">${t.uLin}</span>
                  <span class="isl-role">${t.roleLin}</span>
                  <span class="isl-status-chip">${t.statusLin}</span>
                  <span class="isl-ts tabular">09:42</span>
                </div>
                <div class="isl-text">${t.msgLinCompactHtml}</div>
                <div class="isl-reacts">
                  <span class="isl-react is-sel">👍 <span class="tabular">4</span></span>
                  <span class="isl-thread-pill">${iconSvg('threads', 12, 1.8)}<strong>${t.threadCount}</strong><span class="isl-thread-sep">·</span><span>${t.threadHint}</span></span>
                </div>
              </div>
            </div>

            <div class="isl-msg">
              <div class="av-wrap av-34"><img src="${ASSETS.avatarSu}" alt="" /><span class="av-dot on-dark"></span></div>
              <div class="isl-msg-body">
                <div class="isl-msg-meta">
                  <span class="isl-author">${t.uSu}</span>
                  <span class="isl-role">${t.roleSu}</span>
                  <span class="isl-ts tabular">09:45</span>
                </div>
                <div class="isl-text">${t.msgSuHtml}</div>
              </div>
            </div>

            <div class="isl-msg">
              <div class="av-wrap av-34"><img src="${ASSETS.avatarChen}" alt="" /><span class="av-dot on-dark"></span></div>
              <div class="isl-msg-body">
                <div class="isl-msg-meta">
                  <span class="isl-author">${t.uChen}</span>
                  <span class="isl-role">${t.roleChen}</span>
                  <span class="isl-ts tabular">09:48</span>
                </div>
                <div class="code-card">
                  <div class="code-bar">
                    <span class="code-lang"><span class="code-dot"></span>Rust</span>
                    <span class="code-acts">
                      <span class="code-btn">${iconSvg('wrapText', 10.5, 1.7)} ${t.codeWrap}</span>
                      <span class="code-btn">${iconSvg('copy', 10.5, 1.7)} ${t.codeCopy}</span>
                    </span>
                  </div>
                  <pre class="code-pre mono"><span class="tok-kw">let</span> palette = <span class="tok-ty">TidePalette</span>::<span class="tok-fn">dark</span>();
<span class="tok-fn">assert_eq!</span>(palette.accent.r, <span class="tok-num">0x6E</span>);</pre>
                </div>
                <div class="isl-text" style="margin-top:6px;"><span class="mention-chip">${t.mentionSu}</span> ${t.msgChenAfter}</div>
                <div class="isl-reacts">
                  <span class="isl-react">👀 <span class="tabular">2</span></span>
                  <span class="isl-react">⚡ <span class="tabular">3</span></span>
                </div>
              </div>
            </div>
          </div>

          <div class="isl-composer">
            <span class="comp-plus">${iconSvg('plus', 14, 1.9)}</span>
            <span class="comp-ph">${t.composerPh}</span>
            <div class="comp-tools">
              <span>${iconSvg('smile', 15, 1.7)}</span>
              <span>${iconSvg('image', 15, 1.7)}</span>
              <span class="comp-send">${iconSvg('arrowUp', 14, 2.2)}</span>
            </div>
          </div>
        </section>
      </div>
    </div>`;
}

function tabletSlide03ThreadsLight(t, deviceKind, compact) {
  const hideSidebar = compact || deviceKind === 'duo-inner';
  const duoFoldSplit = deviceKind === 'duo-inner';
  return `
    <div class="tab-screen is-light">
      ${tabletStatusBar(false, deviceKind, t)}
      <div class="ws-shell is-light ${duoFoldSplit ? 'is-duo-fold-split' : ''}">
        ${wsRail('threads', false)}
        ${hideSidebar ? '' : wsSidebar(t, false, 'ch1', true, deviceKind)}
        <section class="ws-island is-light is-split-main">
          <div class="isl-head">
            <div class="isl-head-l">
              <div class="isl-ch-title"><span class="isl-hash">#</span><span>${t.ch1}</span></div>
              <div class="isl-ch-meta">${t.chatMeta}</div>
            </div>
          </div>
          <div class="isl-stream">
            <div class="isl-date-row"><span>${t.today}</span></div>
            <div class="isl-msg is-highlighted">
              <div class="av-wrap av-32"><img src="${ASSETS.avatarLin}" alt="" /><span class="av-dot on-light"></span></div>
              <div class="isl-msg-body">
                <div class="isl-msg-meta">
                  <span class="isl-author">${t.uLin}</span>
                  <span class="isl-ts tabular">09:42</span>
                </div>
                <div class="isl-text">${t.msgLinCompactHtml}</div>
                <div class="isl-reacts">
                  <span class="isl-thread-pill is-active">${iconSvg('threads', 12, 1.8)}<strong>${t.threadCount}</strong></span>
                </div>
              </div>
            </div>
            <div class="isl-msg">
              <div class="av-wrap av-32"><img src="${ASSETS.avatarSu}" alt="" /><span class="av-dot on-light"></span></div>
              <div class="isl-msg-body">
                <div class="isl-msg-meta">
                  <span class="isl-author">${t.uSu}</span>
                  <span class="isl-ts tabular">09:45</span>
                </div>
                <div class="isl-text">${t.msgSuHtml}</div>
              </div>
            </div>
            <div class="isl-msg">
              <div class="av-wrap av-32"><img src="${ASSETS.avatarZhao}" alt="" /><span class="av-dot on-light"></span></div>
              <div class="isl-msg-body">
                <div class="isl-msg-meta">
                  <span class="isl-author">${t.uZhao}</span>
                  <span class="isl-ts tabular">09:49</span>
                </div>
                <div class="isl-text">${deviceMsgZhao(t, deviceKind)}</div>
              </div>
            </div>
          </div>
          <div class="isl-composer">
            <span class="comp-plus">${iconSvg('plus', 14, 1.9)}</span>
            <span class="comp-ph">${t.composerPh}</span>
          </div>
        </section>

        <section class="ws-inspector is-light">
          <div class="insp-head">
            <div>
              <div class="insp-title">${t.threadTitle}</div>
              <div class="insp-sub">${t.threadSub}</div>
            </div>
            <div class="insp-head-r">
              <span class="insp-follow">${t.following}</span>
              <span class="insp-close">${iconSvg('close', 13, 1.9)}</span>
            </div>
          </div>
          <div class="insp-body">
            <div class="th-parent-card">
              <div class="th-parent-top">
                <div class="av-wrap av-28"><img src="${ASSETS.avatarLin}" alt="" /></div>
                <div>
                  <div class="isl-author">${t.uLin} <span class="isl-ts tabular" style="margin-left:4px;">09:42</span></div>
                  <div class="th-parent-txt">${t.parentText}</div>
                </div>
              </div>
            </div>

            <div class="th-div-row">
              <span>${t.repliesDivider}</span>
              <span class="th-later-chip">${iconSvg('bookmark', 10.5, 2)} ${t.laterBadge}</span>
            </div>

            <div class="th-reply-card">
              <div class="av-wrap av-26"><img src="${ASSETS.avatarSu}" alt="" /></div>
              <div class="isl-msg-body">
                <div class="isl-msg-meta"><span class="isl-author">${t.uSu}</span><span class="isl-ts tabular">09:45</span></div>
                <div class="isl-text">${t.reply1Text}</div>
              </div>
            </div>

            <div class="th-reply-card">
              <div class="av-wrap av-26"><img src="${ASSETS.avatarChen}" alt="" /></div>
              <div class="isl-msg-body">
                <div class="isl-msg-meta"><span class="isl-author">${t.uChen}</span><span class="isl-ts tabular">09:48</span></div>
                <div class="isl-text">${t.reply2Text}</div>
                <div class="isl-file-card is-compact">
                  <span class="isl-file-ic">${iconSvg('fileText', 14, 1.75)}</span>
                  <div class="isl-file-meta">
                    <div class="isl-file-name">${t.pdfName}</div>
                    <div class="isl-file-sub">${t.pdfMeta}</div>
                  </div>
                  <span class="isl-file-open">${t.pdfOpen}</span>
                </div>
              </div>
            </div>
          </div>
          <div class="isl-composer is-compact">
            <span class="comp-ph">${t.composerThreadPh}</span>
            <span class="comp-send">${iconSvg('arrowUp', 13, 2.2)}</span>
          </div>
        </section>
      </div>
    </div>`;
}

function tabletSlide04SearchDark(t, deviceKind, compact) {
  return `
    <div class="tab-screen is-dark">
      ${tabletStatusBar(true, deviceKind, t)}
      <div class="ws-shell is-dark is-dimmed-shell">
        ${wsRail('home', true)}
        ${wsSidebar(t, true, 'ch1', compact, deviceKind)}
        <section class="ws-island is-dark" style="opacity:0.35;pointer-events:none;">
          <div class="isl-head">
            <div class="isl-head-l">
              <div class="isl-ch-title"><span class="isl-hash">#</span><span>${t.ch1}</span></div>
              <div class="isl-ch-meta">${t.chatMeta}</div>
            </div>
          </div>
        </section>

        <div class="cmdk-backdrop">
          <div class="cmdk-modal">
            <div class="cmdk-input-row">
              <span class="cmdk-search-ic">${iconSvg('search', 16, 1.9)}</span>
              <span class="cmdk-query">${t.srchQuery}<span class="srch-caret"></span></span>
              <span class="cmdk-esc mono">ESC</span>
            </div>
            <div class="cmdk-chips-row">
              <span class="srch-chip is-active">${t.chipAll}</span>
              <span class="srch-chip">${t.chipMsgs}</span>
              <span class="srch-chip">${t.chipChs}</span>
              <span class="srch-chip">${t.chipFiles}</span>
              <span class="cmdk-status-pill"><span class="srch-emerald-dot"></span>${t.localReady}</span>
            </div>
            <div class="cmdk-results">
              <div class="cmdk-sec">${t.srchSecCh}</div>
              <div class="cmdk-row is-selected">
                <div class="cmdk-row-l">
                  <span class="srch-hash-box">#</span>
                  <div>
                    <div class="cmdk-title">${t.srchChHitHtml}</div>
                    <div class="cmdk-sub">${t.srchChSub}</div>
                  </div>
                </div>
                <span class="cmdk-jump">${t.srchJump} ↵</span>
              </div>

              <div class="cmdk-sec">${t.srchSecMsg}</div>
              <div class="cmdk-row">
                <div class="cmdk-row-l">
                  <div class="av-wrap av-28"><img src="${ASSETS.avatarLin}" alt="" /></div>
                  <div>
                    <div class="cmdk-msg-meta"><strong>${t.uLin}</strong><span>${t.srchChLabel}</span><span class="tabular">${t.srchTs1}</span></div>
                    <div class="cmdk-sub">${t.srchMsg1Html}</div>
                  </div>
                </div>
              </div>
              <div class="cmdk-row">
                <div class="cmdk-row-l">
                  <div class="av-wrap av-28"><img src="${ASSETS.avatarSu}" alt="" /></div>
                  <div>
                    <div class="cmdk-msg-meta"><strong>${t.uSu}</strong><span>${t.srchChLabel}</span><span class="tabular">${t.srchTs2}</span></div>
                    <div class="cmdk-sub">${t.srchMsg2Html}</div>
                  </div>
                </div>
              </div>

              <div class="cmdk-sec">${t.srchSecFile}</div>
              <div class="cmdk-row">
                <div class="cmdk-row-l">
                  <span class="srch-file-box">${iconSvg('fileText', 14, 1.8)}</span>
                  <div>
                    <div class="cmdk-title">${t.srchFile1Html}</div>
                    <div class="cmdk-sub">${t.srchFile1Sub}</div>
                  </div>
                </div>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>`;
}

function tabletSlide05FocusLight(t, deviceKind, compact) {
  return `
    <div class="tab-screen is-light">
      ${tabletStatusBar(false, deviceKind, t)}
      <div class="ws-shell is-light">
        ${wsRail('settings', false)}
        <aside class="set-sidebar ${compact ? 'is-compact' : ''}">
          <div class="set-sb-title">${t.meTitle}</div>
          <div class="set-sb-group">${t.setGroupPersonal}</div>
          <div class="set-sb-item">${iconSvg('user', 14, 1.75)}<span>${t.setAccount}</span></div>
          <div class="set-sb-item is-active">${iconSvg('moon', 14, 1.75)}<span>${t.setFocus}</span></div>
          <div class="set-sb-item">${iconSvg('palette', 14, 1.75)}<span>${t.setAppear}</span></div>
          <div class="set-sb-group" style="margin-top:12px;">${t.setGroupWorkspace}</div>
          <div class="set-sb-item">${iconSvg('shield', 14, 1.75)}<span>${t.setPrivacy}</span></div>
          <div class="set-sb-item">${iconSvg('fileText', 14, 1.75)}<span>${t.setAudit}</span></div>
          <div class="set-sb-item">${iconSvg('globe', 14, 1.75)}<span>${t.setServer}</span></div>
        </aside>

        <section class="ws-island is-light set-detail">
          <div class="set-detail-inner">
            <div class="set-profile-card">
              <div class="av-wrap av-44"><img src="${ASSETS.avatarSu}" alt="" /><span class="av-dot on-light"></span></div>
              <div class="set-profile-meta">
                <div class="me-name-row">
                  <span class="me-name">${t.uSu}</span>
                  <span class="me-title-chip">${t.meTitleChip}</span>
                  <span class="me-online-pill">${t.meOnline}</span>
                </div>
                <div class="me-status-line">${t.meStatus} · Acme Studio</div>
              </div>
              <span class="set-soft-btn">${t.meUpdateStatus}</span>
            </div>

            <div class="set-focus-card">
              <div class="set-focus-l">
                <span class="me-ic-box is-amber">${iconSvg('moon', 15, 1.8)}</span>
                <div>
                  <div class="me-focus-title">${t.meFocusTitle}</div>
                  <div class="me-focus-sub">${t.meFocusSub}</div>
                </div>
              </div>
              <div class="tide-switch is-on"><span class="tide-switch-thumb"></span></div>
            </div>

            <div class="set-sec-lbl">${t.meSecPrefs}</div>
            <div class="set-group-card">
              <div class="set-row">
                <div class="set-row-l"><span class="me-ic-box">${iconSvg('bell', 14, 1.75)}</span><span class="me-row-lbl">${t.meNotify}</span></div>
                <div class="set-row-r"><span class="me-row-val">${t.meNotifyVal}</span><span class="me-chev">${iconSvg('chevronRight', 13, 1.9)}</span></div>
              </div>
              <div class="set-div"></div>
              <div class="set-row">
                <div class="set-row-l"><span class="me-ic-box">${iconSvg('palette', 14, 1.75)}</span><span class="me-row-lbl">${t.meAppear}</span></div>
                <div class="set-row-r"><span class="me-row-val">${t.meAppearVal}</span><span class="me-chev">${iconSvg('chevronRight', 13, 1.9)}</span></div>
              </div>
              <div class="set-div"></div>
              <div class="set-row">
                <div class="set-row-l"><span class="me-ic-box">${iconSvg('shield', 14, 1.75)}</span><span class="me-row-lbl">${t.mePrivacy}</span></div>
                <div class="set-row-r"><span class="me-row-val is-green">${t.mePrivacyVal}</span><span class="me-chev">${iconSvg('chevronRight', 13, 1.9)}</span></div>
              </div>
              <div class="set-div"></div>
              <div class="set-row">
                <div class="set-row-l"><span class="me-ic-box">${iconSvg('globe', 14, 1.75)}</span><span class="me-row-lbl">${t.meServer}</span></div>
                <div class="set-row-r"><span class="me-row-val">${t.meServerVal}</span><span class="me-chev">${iconSvg('chevronRight', 13, 1.9)}</span></div>
              </div>
              <div class="set-div"></div>
              <div class="set-row">
                <div class="set-row-l"><span class="me-ic-box">${iconSvg('folder', 14, 1.75)}</span><span class="me-row-lbl">${t.meStorage}</span></div>
                <div class="set-row-r"><span class="me-row-val tabular">${t.meStorageVal}</span><span class="me-chev">${iconSvg('chevronRight', 13, 1.9)}</span></div>
              </div>
            </div>
          </div>
        </section>
      </div>
    </div>`;
}

// ============================================================================
// iPhone Duo Outer Cover Display UI Screens (Compact Portrait 1398 × 2034)
// ============================================================================

function coverSlide01HubLight(t) {
  return `
    <div class="cover-screen screen-light-canvas">
      ${coverStatusBar(false)}
      <div class="hub-top">
        <div class="hub-header-row">
          <div>
            <div class="hub-ws-title"><span>Acme Studio</span>${iconSvg('chevronDown', 13, 1.9, 'muted-ic')}</div>
            <div class="hub-ws-sub">${t.wsSub}</div>
          </div>
          <div class="hub-fab">${iconSvg('edit', 14, 1.75)}</div>
        </div>
        <div class="hub-search-pill">${iconSvg('search', 13, 1.8)}<span>${t.searchPh}</span></div>
      </div>
      <div class="hub-scroll">
        <div class="hub-shortcuts">
          <div class="hub-quick-card"><span class="hub-quick-ico">${iconSvg('folder', 13, 1.7)}</span><span class="hub-quick-lbl">${t.qFiles}</span></div>
          <div class="hub-quick-card"><span class="hub-quick-ico">${iconSvg('bookmark', 13, 1.7)}</span><span class="hub-quick-lbl">${t.qLater}</span></div>
          <div class="hub-quick-card"><span class="hub-quick-ico">${iconSvg('saved', 13, 1.7)}</span><span class="hub-quick-lbl">${t.qSaved}</span></div>
        </div>
        <div class="hub-card">
          <div class="hub-card-head"><span class="hub-cat-left">${iconSvg('chevronDown', 11, 1.9)} ${t.secChannels}</span><span class="hub-cat-plus">${iconSvg('plus', 12, 1.8)}</span></div>
          <div class="hub-ch-row"><span class="hub-ch-left"><span class="hub-hash">#</span><span class="hub-ch-name is-bold">${t.ch1}</span></span><span class="hub-time tabular">09:42</span></div>
          <div class="hub-ch-row"><span class="hub-ch-left"><span class="hub-hash">#</span><span class="hub-ch-name is-bold">${t.ch2}</span></span><span class="hub-mention-pill tabular">@1</span></div>
          <div class="hub-ch-row"><span class="hub-ch-left"><span class="hub-hash">#</span><span class="hub-ch-name">${t.ch3}</span></span><span class="hub-draft-chip">${t.draftChip}</span></div>
          <div class="hub-ch-row"><span class="hub-ch-left"><span class="hub-lock-ic">${iconSvg('lock', 11, 1.8)}</span><span class="hub-ch-name">${t.ch4}</span></span><span class="hub-unread-dot"></span></div>
        </div>
      </div>
    </div>`;
}

function coverSlide02ChatDark(t) {
  return `
    <div class="cover-screen screen-dark-surface">
      ${coverStatusBar(true)}
      <div class="chat-nav">
        <span class="chat-back">${iconSvg('arrowLeft', 15, 1.9)}</span>
        <div class="chat-title-wrap">
          <div class="chat-title"><span class="chat-hash">#</span>${t.ch1}</div>
          <div class="chat-meta">${t.chatMeta}</div>
        </div>
        <div class="chat-right-acts">
          <div class="av-stack">
            <img class="av-stack-img on-dark" src="${ASSETS.avatarLin}" alt="" />
            <img class="av-stack-img on-dark" src="${ASSETS.avatarSu}" alt="" />
          </div>
          <span class="chat-act-ic">${iconSvg('search', 14, 1.8)}</span>
        </div>
      </div>
      <div class="pin-banner">
        <span class="pin-left">${iconSvg('pin', 11, 1.8)}<span>${t.pinText}</span></span>
        <span class="pin-act">${t.pinAction}</span>
      </div>
      <div class="chat-body">
        <div class="msg-row">
          <div class="av-wrap av-28"><img src="${ASSETS.avatarLin}" alt="" /><span class="av-dot on-dark"></span></div>
          <div class="msg-content">
            <div class="msg-meta"><span class="msg-author">${t.uLin}</span><span class="msg-role">${t.roleLin}</span><span class="msg-ts tabular">09:42</span></div>
            <div class="msg-text">${t.msgLinCompactHtml}</div>
            <div class="msg-reacts">
              <span class="react-pill is-sel">👍 <span class="tabular">4</span></span>
              <span class="thread-chip">${iconSvg('threads', 11, 1.8)}<strong>${t.threadCount}</strong></span>
            </div>
          </div>
        </div>
        <div class="msg-row">
          <div class="av-wrap av-28"><img src="${ASSETS.avatarChen}" alt="" /><span class="av-dot on-dark"></span></div>
          <div class="msg-content">
            <div class="msg-meta"><span class="msg-author">${t.uChen}</span><span class="msg-role">${t.roleChen}</span><span class="msg-ts tabular">09:48</span></div>
            <div class="code-card is-cover">
              <div class="code-bar">
                <span class="code-lang"><span class="code-dot"></span>Rust</span>
                <span class="code-acts"><span class="code-btn">${t.codeCopy}</span></span>
              </div>
              <pre class="code-pre mono"><span class="tok-kw">let</span> p = <span class="tok-ty">TidePalette</span>::<span class="tok-fn">dark</span>();
<span class="tok-fn">assert_eq!</span>(p.accent.r, <span class="tok-num">0x6E</span>);</pre>
            </div>
          </div>
        </div>
      </div>
    </div>`;
}

function coverSlide03ThreadsLight(t) {
  return `
    <div class="cover-screen screen-light-canvas">
      ${coverStatusBar(false)}
      <div class="cov-th-head">
        <div>
          <div class="cov-th-title">${t.threadTitle}</div>
          <div class="cov-th-sub">${t.threadSub}</div>
        </div>
        <span class="insp-follow">${t.following}</span>
      </div>
      <div class="cov-th-body">
        <div class="th-parent-card">
          <div class="th-parent-top">
            <div class="av-wrap av-26"><img src="${ASSETS.avatarLin}" alt="" /></div>
            <div>
              <div class="isl-author">${t.uLin} <span class="isl-ts tabular">09:42</span></div>
              <div class="th-parent-txt">${t.parentText}</div>
            </div>
          </div>
        </div>
        <div class="th-div-row">
          <span>${t.repliesDivider}</span>
          <span class="th-later-chip">${iconSvg('bookmark', 10, 2)} ${t.laterBadge}</span>
        </div>
        <div class="th-reply-card">
          <div class="av-wrap av-24"><img src="${ASSETS.avatarSu}" alt="" /></div>
          <div class="isl-msg-body">
            <div class="isl-msg-meta"><span class="isl-author">${t.uSu}</span><span class="isl-ts tabular">09:45</span></div>
            <div class="isl-text">${t.reply1Text}</div>
          </div>
        </div>
        <div class="th-reply-card">
          <div class="av-wrap av-24"><img src="${ASSETS.avatarChen}" alt="" /></div>
          <div class="isl-msg-body">
            <div class="isl-msg-meta"><span class="isl-author">${t.uChen}</span><span class="isl-ts tabular">09:48</span></div>
            <div class="isl-file-card is-compact" style="margin-top:4px;">
              <span class="isl-file-ic">${iconSvg('fileText', 13, 1.75)}</span>
              <div class="isl-file-meta">
                <div class="isl-file-name">${t.pdfName}</div>
                <div class="isl-file-sub">${t.pdfMeta}</div>
              </div>
              <span class="isl-file-open">${t.pdfOpen}</span>
            </div>
          </div>
        </div>
      </div>
    </div>`;
}

function coverSlide04SearchDark(t) {
  return `
    <div class="cover-screen screen-dark-surface">
      ${coverStatusBar(true)}
      <div class="cov-srch-top">
        <div class="cov-srch-bar">
          <span class="cmdk-search-ic">${iconSvg('search', 14, 1.9)}</span>
          <span class="cmdk-query" style="font-size:13px;">${t.srchQuery}<span class="srch-caret"></span></span>
        </div>
        <div class="cov-srch-chips">
          <span class="srch-chip is-active">${t.chipAll}</span>
          <span class="srch-chip">${t.chipMsgs}</span>
          <span class="srch-chip">${t.chipChs}</span>
          <span class="srch-chip">${t.chipFiles}</span>
        </div>
        <div class="cov-local-pill"><span class="srch-emerald-dot"></span><span>${t.localReady}</span></div>
      </div>
      <div class="cov-srch-body">
        <div class="cmdk-sec">${t.srchSecCh}</div>
        <div class="cmdk-row is-selected">
          <div class="cmdk-row-l">
            <span class="srch-hash-box">#</span>
            <div>
              <div class="cmdk-title">${t.srchChHitHtml}</div>
              <div class="cmdk-sub">${t.srchChSub}</div>
            </div>
          </div>
          <span class="cmdk-jump">${t.srchJump}</span>
        </div>
        <div class="cmdk-sec">${t.srchSecMsg}</div>
        <div class="cmdk-row">
          <div class="cmdk-row-l">
            <div class="av-wrap av-26"><img src="${ASSETS.avatarLin}" alt="" /></div>
            <div>
              <div class="cmdk-msg-meta"><strong>${t.uLin}</strong><span>${t.srchChLabel}</span></div>
              <div class="cmdk-sub">${t.srchMsg1Html}</div>
            </div>
          </div>
        </div>
        <div class="cmdk-sec">${t.srchSecFile}</div>
        <div class="cmdk-row">
          <div class="cmdk-row-l">
            <span class="srch-file-box">${iconSvg('fileText', 13, 1.8)}</span>
            <div>
              <div class="cmdk-title">${t.srchFile1Html}</div>
              <div class="cmdk-sub">${t.srchFile1Sub}</div>
            </div>
          </div>
        </div>
      </div>
    </div>`;
}

function coverSlide05FocusLight(t) {
  return `
    <div class="cover-screen screen-light-canvas">
      ${coverStatusBar(false)}
      <div class="cov-me-body">
        <div class="set-profile-card is-cover">
          <div class="av-wrap av-34"><img src="${ASSETS.avatarSu}" alt="" /><span class="av-dot on-light"></span></div>
          <div class="set-profile-meta">
            <div class="me-name-row"><span class="me-name">${t.uSu}</span><span class="me-online-pill">${t.meOnline}</span></div>
            <div class="me-status-line">${t.meStatus}</div>
          </div>
        </div>
        <div class="set-focus-card is-cover">
          <div class="set-focus-l">
            <span class="me-ic-box is-amber">${iconSvg('moon', 14, 1.8)}</span>
            <div>
              <div class="me-focus-title">${t.meFocusTitle}</div>
              <div class="me-focus-sub">${t.meFocusSub}</div>
            </div>
          </div>
          <div class="tide-switch is-on"><span class="tide-switch-thumb"></span></div>
        </div>
        <div class="set-group-card">
          <div class="set-row is-cover">
            <div class="set-row-l"><span class="me-ic-box">${iconSvg('bell', 13, 1.75)}</span><span class="me-row-lbl">${t.meNotify}</span></div>
            <div class="set-row-r"><span class="me-row-val">${t.meNotifyVal}</span><span class="me-chev">${iconSvg('chevronRight', 12, 1.9)}</span></div>
          </div>
          <div class="set-div"></div>
          <div class="set-row is-cover">
            <div class="set-row-l"><span class="me-ic-box">${iconSvg('palette', 13, 1.75)}</span><span class="me-row-lbl">${t.meAppear}</span></div>
            <div class="set-row-r"><span class="me-row-val">${t.meAppearVal}</span><span class="me-chev">${iconSvg('chevronRight', 12, 1.9)}</span></div>
          </div>
          <div class="set-div"></div>
          <div class="set-row is-cover">
            <div class="set-row-l"><span class="me-ic-box">${iconSvg('shield', 13, 1.75)}</span><span class="me-row-lbl">${t.mePrivacy}</span></div>
            <div class="set-row-r"><span class="me-row-val is-green">${t.mePrivacyVal}</span><span class="me-chev">${iconSvg('chevronRight', 12, 1.9)}</span></div>
          </div>
          <div class="set-div"></div>
          <div class="set-row is-cover">
            <div class="set-row-l"><span class="me-ic-box">${iconSvg('globe', 13, 1.75)}</span><span class="me-row-lbl">${t.meServer}</span></div>
            <div class="set-row-r"><span class="me-row-val">${t.meServerVal}</span><span class="me-chev">${iconSvg('chevronRight', 12, 1.9)}</span></div>
          </div>
        </div>
      </div>
    </div>`;
}

// ============================================================================
// Slide Definitions
// ============================================================================

function buildSlides(locale, spec) {
  const t = LOCALES[locale];
  const isCover = spec.layout === 'portrait-cover';
  const isCompactTablet = spec.layout === 'landscape-split';

  return [
    {
      filename: '01-hub-light.png',
      theme: 'light',
      stageVariant: 'stage-light-hero',
      mastheadHtml: `
        <span class="hero-app-icon">${appIconSvg(isCover ? 22 : 28)}</span>
        <span class="hero-brand-word">OarChat</span>
        <span class="hero-masthead-sep"></span>
        <span class="hero-oss-text"><span class="kicker-dot is-emerald-light"></span><span>${t.s1Oss}</span></span>`,
      artSrc: ASSETS.artSlide1,
      headlineLine1: t.s1H1,
      headlineLine2: t.s1H2,
      subtitle: t.s1Sub,
      screenHtml: isCover
        ? coverSlide01HubLight(t)
        : tabletSlide01Light(t, spec.deviceKind, isCompactTablet),
    },
    {
      filename: '02-chat-dark.png',
      theme: 'dark',
      stageVariant: 'stage-dark-chat',
      mastheadHtml: `
        <span class="eyebrow-clean is-dark"><span class="kicker-dot is-dark"></span><span>${t.s2Eyebrow}</span></span>`,
      artSrc: ASSETS.artSlide2,
      headlineLine1: t.s2H1,
      headlineLine2: t.s2H2,
      subtitle: t.s2Sub,
      screenHtml: isCover
        ? coverSlide02ChatDark(t)
        : tabletSlide02Dark(t, spec.deviceKind, isCompactTablet),
    },
    {
      filename: '03-threads-light.png',
      theme: 'light',
      stageVariant: 'stage-light-focus',
      mastheadHtml: `
        <span class="eyebrow-clean is-light"><span class="kicker-dot is-light"></span><span>${t.s3Eyebrow}</span></span>`,
      artSrc: ASSETS.artSlide3,
      headlineLine1: t.s3H1,
      headlineLine2: t.s3H2,
      subtitle: t.s3Sub,
      screenHtml: isCover
        ? coverSlide03ThreadsLight(t)
        : tabletSlide03ThreadsLight(t, spec.deviceKind, isCompactTablet),
    },
    {
      filename: '04-search-dark.png',
      theme: 'dark',
      stageVariant: 'stage-dark-sync',
      mastheadHtml: `
        <span class="eyebrow-clean is-dark"><span class="kicker-dot is-emerald"></span><span>${t.s4Eyebrow}</span></span>`,
      artSrc: ASSETS.artSlide4,
      headlineLine1: t.s4H1,
      headlineLine2: t.s4H2,
      subtitle: t.s4Sub,
      screenHtml: isCover
        ? coverSlide04SearchDark(t)
        : tabletSlide04SearchDark(t, spec.deviceKind, isCompactTablet),
    },
    {
      filename: '05-focus-light.png',
      theme: 'light',
      stageVariant: 'stage-light-sovereign',
      mastheadHtml: `
        <span class="eyebrow-clean is-light"><span class="kicker-dot is-light"></span><span>${t.s5Eyebrow}</span></span>`,
      artSrc: ASSETS.artSlide5,
      headlineLine1: t.s5H1,
      headlineLine2: t.s5H2,
      subtitle: t.s5Sub,
      screenHtml: isCover
        ? coverSlide05FocusLight(t)
        : tabletSlide05FocusLight(t, spec.deviceKind, isCompactTablet),
    },
  ];
}

// ============================================================================
// Quiet Precision v5.0 Stylesheet (Landscape Top / Landscape Split / Cover Portrait)
// ============================================================================

function buildCss(spec, locale) {
  const isEn = locale === 'en-US';
  const isTop = spec.layout === 'landscape-top';
  const isSplit = spec.layout === 'landscape-split';
  const isCover = spec.layout === 'portrait-cover';
  const isDuoInner = spec.deviceKind === 'duo-inner';

  return `
  @font-face { font-family: 'Inter'; src: url('${ASSETS.fontInter}') format('truetype'); font-weight: 100 900; font-style: normal; }
  @font-face { font-family: 'IBM Plex Mono'; src: url('${ASSETS.fontMono400}') format('truetype'); font-weight: 400; font-style: normal; }
  @font-face { font-family: 'IBM Plex Mono'; src: url('${ASSETS.fontMono500}') format('truetype'); font-weight: 500; font-style: normal; }
  @font-face { font-family: 'IBM Plex Mono'; src: url('${ASSETS.fontMono600}') format('truetype'); font-weight: 600; font-style: normal; }

  * { box-sizing: border-box; margin: 0; padding: 0; -webkit-font-smoothing: antialiased; -moz-osx-font-smoothing: grayscale; }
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

  /* Theme Backgrounds */
  .stage-light-hero {
    background: radial-gradient(ellipse 85% 48% at 50% 0%, rgba(43, 91, 132, 0.08), transparent 68%),
      linear-gradient(180deg, #F6F5F0 0%, #F1EFE9 58%, #E9E6DE 100%);
    color: #141413;
  }
  .stage-dark-chat {
    background: radial-gradient(ellipse 85% 46% at 50% 0%, rgba(59, 110, 156, 0.20), transparent 66%),
      linear-gradient(180deg, #111319 0%, #0E1015 56%, #0A0B0F 100%);
    color: #ECEBE8;
  }
  .stage-light-focus {
    background: radial-gradient(ellipse 85% 48% at 50% 0%, rgba(180, 83, 9, 0.06), transparent 66%),
      linear-gradient(180deg, #F6F4EF 0%, #F1EEE7 58%, #E8E4DA 100%);
    color: #141413;
  }
  .stage-dark-sync {
    background: radial-gradient(ellipse 84% 46% at 50% 0%, rgba(110, 168, 220, 0.19), transparent 66%),
      linear-gradient(180deg, #10141C 0%, #0D1016 56%, #090B10 100%);
    color: #ECEBE8;
  }
  .stage-light-sovereign {
    background: radial-gradient(ellipse 85% 48% at 50% 0%, rgba(43, 91, 132, 0.095), transparent 66%),
      linear-gradient(180deg, #F5F6F8 0%, #EFF1F4 58%, #E5E8EE 100%);
    color: #141413;
  }

  .kicker-dot { width: 7px; height: 7px; border-radius: 50%; flex-shrink: 0; }
  .kicker-dot.is-light { background: #2B5B84; }
  .kicker-dot.is-dark { background: #6EA8DC; }
  .kicker-dot.is-emerald { background: #34D399; }
  .kicker-dot.is-emerald-light { background: #16A34A; }

  .hero-masthead { display: inline-flex; align-items: center; gap: 10px; }
  .eyebrow-clean { display: inline-flex; align-items: center; gap: 8px; font-size: ${isCover ? 12.2 : 15}px; font-weight: 580; letter-spacing: ${isEn ? '-0.005em' : '0.015em'}; }
  .eyebrow-clean.is-light { color: #555450; }
  .eyebrow-clean.is-dark { color: #A6A5A0; }
  .hero-app-icon { display: inline-flex; align-items: center; justify-content: center; border-radius: 7px; overflow: hidden; box-shadow: 0 3px 10px -2px rgba(20, 20, 19, 0.24); }
  .hero-brand-word { font-size: ${isCover ? 16 : 20}px; font-weight: 700; color: #141413; letter-spacing: -0.025em; }
  .hero-masthead-sep { width: 1px; height: ${isCover ? 12 : 14}px; background: rgba(20, 20, 19, 0.16); }
  .hero-oss-text { display: inline-flex; align-items: center; gap: 6px; font-size: ${isCover ? 12.2 : 15}px; font-weight: 600; color: #2B5B84; }

  .is-light-theme .headline-l1 { color: #141413; display: block; }
  .is-light-theme .headline-l2 { color: #2B5B84; display: block; }
  .is-dark-theme .headline-l1 { color: #ECEBE8; display: block; }
  .is-dark-theme .headline-l2 { color: #6EA8DC; display: block; }
  .is-light-theme .subtitle { color: #555450; }
  .is-dark-theme .subtitle { color: #A6A5A0; }

  /* =====================================================================
     LAYOUT 1: Landscape Top (iPad 13" 2752×2064 & iPhone Duo Inner 2853×2007)
     ===================================================================== */
  .canvas-landscape-top {
    width: ${spec.logicalW}px;
    height: ${spec.logicalH}px;
    display: flex;
    flex-direction: column;
    align-items: center;
    padding: ${isDuoInner ? '38px 72px 0' : '44px 72px 0'};
    overflow: hidden;
  }
  .top-editorial-band {
    width: 100%;
    max-width: 1232px;
    height: ${isDuoInner ? 236 : 254}px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 44px;
    flex-shrink: 0;
  }
  .top-editorial-copy {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 14px;
    max-width: 720px;
  }
  .canvas-landscape-top .headline {
    font-size: ${isEn ? (isDuoInner ? 50 : 54) : (isDuoInner ? 52 : 56)}px;
    font-weight: 700;
    line-height: ${isEn ? 1.08 : 1.15};
    letter-spacing: ${isEn ? '-0.035em' : '-0.025em'};
  }
  .canvas-landscape-top .subtitle {
    font-size: ${isDuoInner ? 16.5 : 17.5}px;
    font-weight: 450;
    line-height: 1.45;
  }
  .top-art-wrap {
    width: 410px;
    height: ${isDuoInner ? 216 : 234}px;
    display: flex;
    align-items: center;
    justify-content: flex-end;
    flex-shrink: 0;
  }
  .top-art-wrap img {
    max-width: 100%;
    max-height: 100%;
    width: auto;
    height: auto;
    display: block;
  }

  .top-device-stage {
    width: 100%;
    max-width: 1232px;
    margin-top: ${isDuoInner ? 24 : 28}px;
    display: flex;
    justify-content: center;
    align-items: stretch;
    flex: 1;
    min-height: 0;
  }

  /* =====================================================================
     LAYOUT 2: Landscape Split (Google Play Tablet 1920×1080, 16:9)
     ===================================================================== */
  .canvas-landscape-split {
    width: ${spec.logicalW}px;
    height: ${spec.logicalH}px;
    display: flex;
    align-items: stretch;
    padding: 44px 44px 0 60px;
    gap: 44px;
    overflow: hidden;
  }
  .split-editorial-col {
    width: 452px;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    justify-content: center;
    align-items: flex-start;
    padding-bottom: 42px;
  }
  .split-art-wrap {
    margin-top: 26px;
    width: 344px;
    height: 168px;
    display: flex;
    align-items: center;
    justify-content: flex-start;
  }
  .split-art-wrap img {
    max-width: 100%;
    max-height: 100%;
    width: auto;
    height: auto;
    display: block;
  }
  .split-copy-block { margin-top: 24px; }
  .canvas-landscape-split .headline {
    font-size: ${isEn ? 46 : 48}px;
    font-weight: 700;
    line-height: ${isEn ? 1.09 : 1.16};
    letter-spacing: ${isEn ? '-0.034em' : '-0.025em'};
  }
  .canvas-landscape-split .subtitle {
    margin-top: 14px;
    font-size: 15.5px;
    font-weight: 450;
    line-height: 1.5;
    max-width: 420px;
  }
  .split-device-col {
    flex: 1;
    min-width: 0;
    display: flex;
    align-items: flex-end;
    justify-content: center;
  }

  /* =====================================================================
     Hardware Frames (iPad Pro Titanium / Android Flagship Tablet / iPhone Duo Inner)
     ===================================================================== */
  .tablet-frame {
    position: relative;
    width: 100%;
    height: ${isSplit ? '730px' : '100%'};
    border-radius: ${isDuoInner ? '32px 32px 0 0' : '34px 34px 0 0'};
    padding: ${isSplit ? '10px 10px 0' : '11px 11px 0'};
  }
  .tablet-frame.finish-natural {
    background: linear-gradient(160deg, #E2DFD8 0%, #C6C2B9 32%, #ADA9A0 70%, #D5D1C9 100%);
    box-shadow:
      0 0 0 1px rgba(20, 20, 19, 0.16),
      inset 0 1px 1px rgba(255, 255, 255, 0.85),
      0 32px 76px -18px rgba(15, 18, 24, 0.24),
      0 14px 30px -10px rgba(15, 18, 24, 0.12);
  }
  .tablet-frame.finish-black {
    background: linear-gradient(160deg, #4B4F5A 0%, #2B2E36 30%, #1C1E24 72%, #3A3E48 100%);
    box-shadow:
      0 0 0 1px rgba(255, 255, 255, 0.16),
      inset 0 1px 1px rgba(255, 255, 255, 0.26),
      0 38px 86px -16px rgba(0, 0, 0, 0.82),
      0 14px 32px -8px rgba(0, 0, 0, 0.62);
  }
  .tablet-bezel {
    position: relative;
    width: 100%;
    height: 100%;
    border-radius: ${isDuoInner ? '23px 23px 0 0' : '24px 24px 0 0'};
    background: #0A0B0E;
    padding: ${isDuoInner ? '10px 10px 0' : '14px 14px 0'};
    box-shadow: inset 0 0 0 1px rgba(255, 255, 255, 0.08);
    overflow: hidden;
  }
  .tablet-cam {
    position: absolute;
    top: ${isDuoInner ? 3 : 4}px;
    left: 50%;
    transform: translateX(-50%);
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: radial-gradient(circle at 35% 35%, #2A3548 0%, #10141C 72%, #050608 100%);
    box-shadow: inset 0 0 1px rgba(255, 255, 255, 0.25);
    z-index: 20;
  }
  /* Subtle book-fold spine cue on Apple iPhone Duo Inner Display */
  .duo-fold-crease {
    position: absolute;
    top: 0;
    bottom: 0;
    left: 50%;
    width: 12px;
    transform: translateX(-50%);
    pointer-events: none;
    z-index: 30;
    background: linear-gradient(90deg, rgba(0,0,0,0) 0%, rgba(20,20,19,0.026) 45%, rgba(255,255,255,0.045) 53%, rgba(0,0,0,0) 100%);
  }
  .is-dark-theme .duo-fold-crease {
    background: linear-gradient(90deg, rgba(0,0,0,0) 0%, rgba(0,0,0,0.20) 45%, rgba(255,255,255,0.045) 53%, rgba(0,0,0,0) 100%);
  }
  .duo-hinge-cap {
    position: absolute;
    top: -1px;
    left: 50%;
    transform: translateX(-50%);
    width: 34px;
    height: 5px;
    border-radius: 0 0 4px 4px;
    z-index: 35;
  }
  .finish-natural .duo-hinge-cap { background: #A5A198; }
  .finish-black .duo-hinge-cap { background: #2D3039; }

  /* =====================================================================
     Multi-Pane OarChat App UI (Tablet / iPad / iPhone Duo Inner)
     ===================================================================== */
  .tab-screen {
    position: relative;
    width: 100%;
    height: 100%;
    border-radius: ${isDuoInner ? '15px 15px 0 0' : '14px 14px 0 0'};
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }
  .tab-screen.is-light { background: #F2F1ED; color: #141413; }
  .tab-screen.is-dark { background: #0C0D10; color: #ECEBE8; }

  .tab-status {
    height: 26px;
    padding: 0 18px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11.5px;
    flex-shrink: 0;
  }
  .tab-status-left, .tab-status-right { display: inline-flex; align-items: center; gap: 7px; }
  .tab-status-date { opacity: 0.72; font-weight: 500; }

  .ws-shell {
    position: relative;
    flex: 1;
    display: flex;
    gap: 8px;
    padding: 0 10px 0 8px;
    min-height: 0;
    overflow: hidden;
  }

  /* Icon Rail */
  .ws-rail {
    width: 48px;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    align-items: center;
    padding: 4px 0 18px;
    gap: 10px;
  }
  .rail-ws-mark {
    width: 34px;
    height: 34px;
    border-radius: 10px;
    background: #141413;
    color: #FFFFFF;
    font-size: 14px;
    font-weight: 700;
    display: flex;
    align-items: center;
    justify-content: center;
    box-shadow: 0 2px 6px rgba(20, 20, 19, 0.18);
  }
  .ws-rail.is-dark .rail-ws-mark { background: #ECEBE8; color: #0C0D10; }
  .rail-nav { display: flex; flex-direction: column; gap: 6px; flex: 1; margin-top: 4px; }
  .rail-foot { display: flex; flex-direction: column; align-items: center; gap: 10px; }
  .rail-btn {
    position: relative;
    width: 34px;
    height: 34px;
    border-radius: 10px;
    display: flex;
    align-items: center;
    justify-content: center;
    color: #6B6A65;
  }
  .ws-rail.is-dark .rail-btn { color: #8D8C87; }
  .rail-btn.is-active { background: #FFFFFF; color: #141413; box-shadow: 0 1px 3px rgba(20,20,19,0.08); }
  .ws-rail.is-dark .rail-btn.is-active { background: #1B1D24; color: #ECEBE8; box-shadow: inset 0 0 0 1px rgba(255,255,255,0.08); }
  .rail-badge {
    position: absolute;
    top: 1px;
    right: 1px;
    min-width: 15px;
    height: 15px;
    padding: 0 4px;
    border-radius: 999px;
    background: #2B5B84;
    color: #FFFFFF;
    font-size: 9px;
    font-weight: 700;
    display: flex;
    align-items: center;
    justify-content: center;
  }

  /* Channel Sidebar */
  .ws-sidebar {
    width: ${isSplit ? 214 : 238}px;
    flex-shrink: 0;
    display: flex;
    flex-direction: column;
    padding: 4px 6px 16px;
    overflow: hidden;
  }
  .ws-sidebar.is-compact { width: 204px; }
  .sb-ws-head { display: flex; align-items: center; justify-content: space-between; padding: 2px 4px 10px; }
  .sb-ws-name { display: inline-flex; align-items: center; gap: 4px; font-size: 15.5px; font-weight: 700; letter-spacing: -0.02em; }
  .sb-compose {
    width: 28px;
    height: 28px;
    border-radius: 8px;
    background: #FFFFFF;
    border: 1px solid rgba(20, 20, 19, 0.08);
    display: flex;
    align-items: center;
    justify-content: center;
    color: #141413;
  }
  .ws-sidebar.is-dark .sb-compose { background: #181A20; border-color: rgba(255,255,255,0.09); color: #ECEBE8; }
  .sb-search {
    height: 32px;
    border-radius: 9px;
    background: rgba(20, 20, 19, 0.048);
    padding: 0 9px;
    display: flex;
    align-items: center;
    gap: 6px;
    color: #7D7B76;
    font-size: 11.8px;
    margin-bottom: 10px;
  }
  .ws-sidebar.is-dark .sb-search { background: #16181F; border: 1px solid rgba(255,255,255,0.06); color: #8B8A85; }
  .sb-search-ph { flex: 1; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .sb-kbd { font-size: 10px; padding: 1px 5px; border-radius: 4px; background: rgba(20,20,19,0.06); color: #6B6A65; }
  .ws-sidebar.is-dark .sb-kbd { background: rgba(255,255,255,0.07); color: #9A9994; }

  .sb-quick-links { display: flex; flex-direction: column; gap: 2px; margin-bottom: 12px; }
  .sb-q-item { display: flex; align-items: center; gap: 8px; padding: 6px 8px; border-radius: 8px; font-size: 12.2px; font-weight: 520; color: #555450; }
  .ws-sidebar.is-dark .sb-q-item { color: #B4B3AE; }
  .sb-count { margin-left: auto; font-size: 10.5px; font-weight: 600; color: #8A8883; }

  .sb-sec-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 4px 8px 5px;
    font-size: 11px;
    font-weight: 620;
    color: #8A8883;
    letter-spacing: 0.02em;
  }
  .sb-list { display: flex; flex-direction: column; gap: 2px; }
  .sb-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 6.5px 8px;
    border-radius: 8px;
    font-size: 12.8px;
    color: #4A4945;
  }
  .ws-sidebar.is-dark .sb-row { color: #A6A5A0; }
  .sb-row.is-active { background: #FFFFFF; color: #141413; box-shadow: 0 1px 3px rgba(20,20,19,0.06); }
  .ws-sidebar.is-dark .sb-row.is-active { background: #1A1D24; color: #ECEBE8; box-shadow: inset 0 0 0 1px rgba(255,255,255,0.07); }
  .sb-row-l { display: inline-flex; align-items: center; gap: 7px; min-width: 0; }
  .sb-hash { color: #8A8883; font-weight: 600; width: 12px; text-align: center; }
  .sb-row.is-active .sb-hash { color: #2B5B84; }
  .ws-sidebar.is-dark .sb-row.is-active .sb-hash { color: #6EA8DC; }
  .sb-lock { color: #8A8883; display: inline-flex; width: 12px; justify-content: center; }
  .sb-lbl { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .sb-lbl.is-bold { font-weight: 620; }
  .sb-time { font-size: 10.5px; color: #8A8883; }
  .sb-mention { padding: 1.5px 6px; border-radius: 999px; background: #2B5B84; color: #FFF; font-size: 10px; font-weight: 700; }
  .ws-sidebar.is-dark .sb-mention { background: #3B6E9C; }
  .sb-draft { padding: 1.5px 6px; border-radius: 6px; background: #FEF3C7; color: #B45309; font-size: 10px; font-weight: 620; }
  .ws-sidebar.is-dark .sb-draft { background: rgba(217,119,6,0.18); color: #F59E0B; }
  .sb-dot { width: 6px; height: 6px; border-radius: 50%; background: #2B5B84; }
  .ws-sidebar.is-dark .sb-dot { background: #6EA8DC; }

  .sb-dm { display: flex; align-items: center; gap: 8px; padding: 5.5px 8px; border-radius: 8px; font-size: 12.5px; color: #4A4945; }
  .ws-sidebar.is-dark .sb-dm { color: #A6A5A0; }
  .sb-badge { margin-left: auto; min-width: 17px; height: 17px; padding: 0 5px; border-radius: 999px; background: #2B5B84; color: #FFF; font-size: 10px; font-weight: 700; display: inline-flex; align-items: center; justify-content: center; }

  /* Floating Ceramic Island */
  .ws-island {
    flex: 1;
    min-width: 0;
    border-radius: 16px 16px 0 0;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .ws-island.is-light {
    background: #FFFFFF;
    border: 1px solid rgba(20, 20, 19, 0.08);
    border-bottom: none;
    box-shadow: 0 2px 12px -4px rgba(20, 20, 19, 0.06);
  }
  .ws-island.is-dark {
    background: #13151B;
    border: 1px solid rgba(255, 255, 255, 0.075);
    border-bottom: none;
    box-shadow: 0 4px 16px -4px rgba(0, 0, 0, 0.45);
  }
  .ws-island.is-split-main { flex: 1.08; }
  .is-duo-fold-split .ws-island.is-split-main { flex: 0.955; }
  .is-duo-fold-split .ws-inspector { flex: 1.045; }

  .isl-head {
    height: 54px;
    padding: 0 18px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    border-bottom: 1px solid rgba(20, 20, 19, 0.07);
    flex-shrink: 0;
  }
  .ws-island.is-dark .isl-head { border-bottom-color: rgba(255, 255, 255, 0.07); }
  .isl-ch-title { display: flex; align-items: center; gap: 4px; font-size: 15.5px; font-weight: 700; letter-spacing: -0.02em; }
  .isl-hash { color: #2B5B84; }
  .ws-island.is-dark .isl-hash { color: #6EA8DC; }
  .isl-ch-meta { font-size: 11px; color: #8A8883; margin-top: 1px; }
  .isl-head-r { display: flex; align-items: center; gap: 8px; }
  .isl-pill-btn {
    width: 30px;
    height: 30px;
    border-radius: 8px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: #555450;
    background: #F7F6F3;
    border: 1px solid rgba(20, 20, 19, 0.07);
  }
  .ws-island.is-dark .isl-pill-btn { color: #A6A5A0; background: #1B1E26; border-color: rgba(255,255,255,0.07); }

  .isl-pin {
    height: 34px;
    padding: 0 18px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 11.8px;
    background: #F8F7F4;
    border-bottom: 1px solid rgba(20, 20, 19, 0.06);
    color: #555450;
    flex-shrink: 0;
  }
  .ws-island.is-dark .isl-pin { background: #171A22; border-bottom-color: rgba(255,255,255,0.06); color: #A6A5A0; }
  .isl-pin-l { display: inline-flex; align-items: center; gap: 6px; }
  .isl-pin-btn { color: #2B5B84; font-weight: 620; }
  .ws-island.is-dark .isl-pin-btn { color: #6EA8DC; }

  .isl-stream {
    flex: 1;
    padding: 14px 20px 10px;
    display: flex;
    flex-direction: column;
    gap: ${isSplit ? 13 : 16}px;
    overflow: hidden;
  }
  .isl-date-row { display: flex; justify-content: center; margin-bottom: -4px; }
  .isl-date-row span {
    font-size: 10.8px;
    font-weight: 600;
    padding: 2.5px 10px;
    border-radius: 999px;
    background: #F4F3EE;
    color: #7D7B76;
    border: 1px solid rgba(20, 20, 19, 0.06);
  }
  .ws-island.is-dark .isl-date-row span { background: #1A1D25; color: #9A9994; border-color: rgba(255,255,255,0.07); }

  .isl-msg { display: flex; align-items: flex-start; gap: 11px; padding: 4px 6px; border-radius: 10px; }
  .isl-msg.is-highlighted { background: rgba(43, 91, 132, 0.065); box-shadow: inset 2.5px 0 0 #2B5B84; }
  .isl-msg-body { flex: 1; min-width: 0; }
  .isl-msg-meta { display: flex; align-items: center; gap: 6px; flex-wrap: wrap; margin-bottom: 3px; }
  .isl-author { font-size: 13.4px; font-weight: 680; }
  .isl-role {
    font-size: 10px;
    font-weight: 560;
    padding: 1.5px 6px;
    border-radius: 5px;
    background: #F4F3EE;
    color: #7D7B76;
    border: 1px solid rgba(20,20,19,0.07);
  }
  .ws-island.is-dark .isl-role { background: #1C1F28; color: #9A9994; border-color: rgba(255,255,255,0.07); }
  .isl-status-chip {
    font-size: 10px;
    font-weight: 580;
    padding: 1.5px 6px;
    border-radius: 5px;
    background: #EDF3F8;
    color: #2B5B84;
  }
  .ws-island.is-dark .isl-status-chip { background: rgba(110, 168, 220, 0.14); color: #8AC0EE; }
  .isl-ts { font-size: 10.8px; color: #8A8883; }
  .isl-text { font-size: 13.4px; line-height: 1.55; color: #262624; }
  .ws-island.is-dark .isl-text { color: #E2E1DD; }
  .inline-code {
    font-family: 'IBM Plex Mono', monospace;
    font-size: 11.8px;
    padding: 1px 5px;
    border-radius: 5px;
    background: #F4F3EE;
    color: #2B5B84;
    border: 1px solid rgba(20,20,19,0.08);
  }
  .ws-island.is-dark .inline-code,
  .screen-dark-surface .inline-code { background: #1C212B; color: #8AC0EE; border-color: rgba(110,168,220,0.22); }

  .isl-reacts { display: flex; align-items: center; gap: 7px; margin-top: 7px; flex-wrap: wrap; }
  .isl-react {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 2.5px 8px;
    border-radius: 999px;
    font-size: 11.5px;
    font-weight: 600;
    background: #F7F6F3;
    border: 1px solid rgba(20, 20, 19, 0.08);
    color: #555450;
  }
  .isl-react.is-sel { background: #EDF3F8; border-color: rgba(43, 91, 132, 0.35); color: #2B5B84; }
  .ws-island.is-dark .isl-react { background: #1B1E26; border-color: rgba(255,255,255,0.08); color: #A6A5A0; }
  .ws-island.is-dark .isl-react.is-sel { background: rgba(59,110,156,0.24); border-color: rgba(110,168,220,0.45); color: #9CC9F0; }

  .isl-thread-pill {
    display: inline-flex;
    align-items: center;
    gap: 5px;
    padding: 3px 9px;
    border-radius: 8px;
    font-size: 11.5px;
    background: #F7F6F3;
    border: 1px solid rgba(20, 20, 19, 0.08);
    color: #2B5B84;
  }
  .isl-thread-pill.is-active { background: #EDF3F8; border-color: rgba(43, 91, 132, 0.35); }
  .ws-island.is-dark .isl-thread-pill { background: #191E28; border-color: rgba(110,168,220,0.22); color: #8AC0EE; }
  .isl-thread-sep { opacity: 0.45; }

  .isl-file-card {
    margin-top: 8px;
    padding: 8px 11px;
    border-radius: 10px;
    background: #F8F7F4;
    border: 1px solid rgba(20, 20, 19, 0.08);
    display: flex;
    align-items: center;
    gap: 10px;
    max-width: 390px;
  }
  .isl-file-card.is-compact { padding: 7px 9px; max-width: 100%; }
  .isl-file-ic {
    width: 30px;
    height: 30px;
    border-radius: 8px;
    background: #EDF3F8;
    color: #2B5B84;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    flex-shrink: 0;
  }
  .isl-file-meta { flex: 1; min-width: 0; }
  .isl-file-name { font-size: 12px; font-weight: 620; color: #141413; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
  .isl-file-sub { font-size: 10.5px; color: #8A8883; }
  .isl-file-open {
    font-size: 11px;
    font-weight: 620;
    color: #2B5B84;
    padding: 3px 9px;
    border-radius: 7px;
    background: #FFFFFF;
    border: 1px solid rgba(43, 91, 132, 0.22);
  }

  .code-card {
    margin-top: 5px;
    border-radius: 10px;
    background: #0E1117;
    border: 1px solid rgba(255, 255, 255, 0.09);
    overflow: hidden;
    max-width: 560px;
  }
  .code-card.is-cover { max-width: 100%; }
  .code-bar {
    height: 28px;
    padding: 0 10px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    background: rgba(255, 255, 255, 0.03);
    border-bottom: 1px solid rgba(255, 255, 255, 0.06);
    font-size: 10.5px;
    color: #9A9994;
  }
  .code-lang { display: inline-flex; align-items: center; gap: 6px; font-weight: 600; color: #D4D3CE; }
  .code-dot { width: 6px; height: 6px; border-radius: 50%; background: #6EA8DC; }
  .code-acts { display: inline-flex; gap: 6px; }
  .code-btn {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 2px 7px;
    border-radius: 5px;
    background: rgba(255, 255, 255, 0.05);
    color: #C4C3BE;
  }
  .code-pre { padding: 10px 12px; font-size: 11.8px; line-height: 1.55; color: #E2E1DD; white-space: pre; }
  .tok-kw { color: #C084FC; }
  .tok-ty { color: #6EA8DC; }
  .tok-fn { color: #60A5FA; }
  .tok-num { color: #F59E0B; }

  .mention-chip {
    display: inline-block;
    padding: 0.5px 6px;
    border-radius: 5px;
    background: rgba(217, 119, 6, 0.18);
    color: #F59E0B;
    font-weight: 620;
    font-size: 12.2px;
  }

  .isl-composer {
    margin: 0 16px 14px;
    height: 42px;
    padding: 0 10px 0 12px;
    border-radius: 12px;
    background: #F8F7F4;
    border: 1px solid rgba(20, 20, 19, 0.09);
    display: flex;
    align-items: center;
    gap: 10px;
    flex-shrink: 0;
  }
  .isl-composer.is-compact { margin: 0 12px 14px; height: 42px; }
  .ws-island.is-dark .isl-composer { background: #181B22; border-color: rgba(255,255,255,0.09); }
  .comp-plus {
    width: 24px;
    height: 24px;
    border-radius: 7px;
    background: #FFFFFF;
    border: 1px solid rgba(20,20,19,0.09);
    display: inline-flex;
    align-items: center;
    justify-content: center;
    color: #555450;
  }
  .ws-island.is-dark .comp-plus { background: #222630; border-color: rgba(255,255,255,0.09); color: #A6A5A0; }
  .comp-ph { flex: 1; font-size: 12.4px; color: #8A8883; }
  .comp-tools { display: inline-flex; align-items: center; gap: 10px; color: #8A8883; }
  .comp-send {
    width: 26px;
    height: 26px;
    border-radius: 8px;
    background: #2B5B84;
    color: #FFFFFF;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }

  /* Thread Inspector Pane (Slide 3) */
  .ws-inspector {
    flex: 0.96;
    min-width: 0;
    border-radius: 16px 16px 0 0;
    background: #FFFFFF;
    border: 1px solid rgba(20, 20, 19, 0.08);
    border-bottom: none;
    display: flex;
    flex-direction: column;
    overflow: hidden;
  }
  .insp-head {
    height: 54px;
    padding: 0 14px;
    border-bottom: 1px solid rgba(20, 20, 19, 0.07);
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex-shrink: 0;
  }
  .insp-title { font-size: 14.5px; font-weight: 700; color: #141413; }
  .insp-sub { font-size: 11px; color: #8A8883; }
  .insp-head-r { display: inline-flex; align-items: center; gap: 8px; }
  .insp-follow {
    padding: 3px 9px;
    border-radius: 999px;
    background: #EDF3F8;
    border: 1px solid rgba(43, 91, 132, 0.25);
    color: #2B5B84;
    font-size: 11px;
    font-weight: 620;
  }
  .insp-close {
    width: 26px;
    height: 26px;
    border-radius: 7px;
    background: #F7F6F3;
    color: #6B6A65;
    display: inline-flex;
    align-items: center;
    justify-content: center;
  }
  .insp-body {
    flex: 1;
    padding: 12px 14px;
    display: flex;
    flex-direction: column;
    gap: 10px;
    overflow: hidden;
  }
  .th-parent-card {
    padding: 11px 12px;
    border-radius: 12px;
    background: #F8F7F4;
    border: 1px solid rgba(20, 20, 19, 0.075);
  }
  .th-parent-top { display: flex; gap: 9px; align-items: flex-start; }
  .th-parent-txt { font-size: 12.2px; line-height: 1.5; color: #3D3C38; margin-top: 2px; }
  .th-div-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    font-size: 10.8px;
    font-weight: 600;
    color: #8A8883;
    padding: 0 2px;
  }
  .th-later-chip {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    padding: 2px 8px;
    border-radius: 999px;
    background: #FEF3C7;
    color: #B45309;
    font-size: 10.5px;
    font-weight: 620;
  }
  .th-reply-card {
    display: flex;
    align-items: flex-start;
    gap: 9px;
    padding: 9px 11px;
    border-radius: 11px;
    background: #FFFFFF;
    border: 1px solid rgba(20, 20, 19, 0.07);
  }

  /* Command Palette Overlay (Slide 4) */
  .cmdk-backdrop {
    position: absolute;
    inset: 0;
    background: rgba(8, 10, 14, 0.56);
    display: flex;
    align-items: flex-start;
    justify-content: center;
    padding-top: ${isSplit ? 28 : 42}px;
    z-index: 15;
  }
  .cmdk-modal {
    width: ${isSplit ? 660 : 760}px;
    border-radius: 16px;
    background: #141720;
    border: 1px solid rgba(255, 255, 255, 0.12);
    box-shadow: 0 28px 64px -12px rgba(0, 0, 0, 0.78);
    overflow: hidden;
  }
  .cmdk-input-row {
    height: 52px;
    padding: 0 16px;
    display: flex;
    align-items: center;
    gap: 10px;
    border-bottom: 1px solid rgba(255, 255, 255, 0.08);
  }
  .cmdk-search-ic { color: #6EA8DC; display: inline-flex; }
  .cmdk-query { flex: 1; font-size: 15px; font-weight: 560; color: #ECEBE8; display: inline-flex; align-items: center; }
  .srch-caret { display: inline-block; width: 2px; height: 16px; background: #6EA8DC; margin-left: 2px; border-radius: 1px; }
  .cmdk-esc { font-size: 10.5px; padding: 3px 7px; border-radius: 6px; background: rgba(255,255,255,0.07); color: #9A9994; }

  .cmdk-chips-row {
    padding: 10px 16px;
    display: flex;
    align-items: center;
    gap: 7px;
    border-bottom: 1px solid rgba(255, 255, 255, 0.06);
  }
  .srch-chip {
    padding: 3.5px 10px;
    border-radius: 999px;
    font-size: 11.2px;
    font-weight: 580;
    color: #A6A5A0;
    background: rgba(255, 255, 255, 0.05);
    border: 1px solid rgba(255, 255, 255, 0.07);
  }
  .srch-chip.is-active { background: rgba(59, 110, 156, 0.28); border-color: rgba(110, 168, 220, 0.45); color: #9CC9F0; }
  .cmdk-status-pill {
    margin-left: auto;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 11px;
    font-weight: 580;
    color: #34D399;
    padding: 3px 10px;
    border-radius: 999px;
    background: rgba(52, 211, 153, 0.11);
    border: 1px solid rgba(52, 211, 153, 0.22);
  }
  .srch-emerald-dot { width: 6px; height: 6px; border-radius: 50%; background: #34D399; flex-shrink: 0; }

  .cmdk-results { padding: 10px 14px 16px; display: flex; flex-direction: column; gap: 6px; }
  .cmdk-sec { font-size: 10.5px; font-weight: 640; color: #7C7E86; padding: 6px 6px 2px; letter-spacing: 0.04em; text-transform: uppercase; }
  .cmdk-row {
    padding: 9px 11px;
    border-radius: 10px;
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
    border: 1px solid transparent;
  }
  .cmdk-row.is-selected { background: rgba(59, 110, 156, 0.18); border-color: rgba(110, 168, 220, 0.30); }
  .cmdk-row-l { display: flex; align-items: center; gap: 10px; min-width: 0; flex: 1; }
  .srch-hash-box, .srch-file-box {
    width: 28px;
    height: 28px;
    border-radius: 8px;
    background: rgba(110, 168, 220, 0.14);
    color: #8AC0EE;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    font-weight: 700;
    flex-shrink: 0;
  }
  .cmdk-title { font-size: 13px; font-weight: 620; color: #ECEBE8; }
  .cmdk-msg-meta { display: flex; align-items: center; gap: 7px; font-size: 11.5px; color: #9A9994; margin-bottom: 2px; }
  .cmdk-msg-meta strong { color: #ECEBE8; font-weight: 640; }
  .cmdk-sub { font-size: 11.8px; color: #A6A5A0; line-height: 1.45; }
  .srch-hl { background: rgba(110, 168, 220, 0.28); color: #E8F3FC; border-radius: 3px; padding: 0 2px; }
  .cmdk-jump { font-size: 11px; font-weight: 620; color: #8AC0EE; padding: 3px 9px; border-radius: 7px; background: rgba(110,168,220,0.14); flex-shrink: 0; }

  /* Settings Split View (Slide 5) */
  .set-sidebar { width: 224px; flex-shrink: 0; padding: 8px 6px; display: flex; flex-direction: column; gap: 3px; }
  .set-sidebar.is-compact { width: 192px; }
  .set-sb-title { font-size: 16px; font-weight: 700; color: #141413; padding: 2px 10px 10px; letter-spacing: -0.02em; }
  .set-sb-group { font-size: 10.5px; font-weight: 640; color: #8A8883; padding: 4px 10px; }
  .set-sb-item { display: flex; align-items: center; gap: 9px; padding: 8px 10px; border-radius: 9px; font-size: 12.8px; font-weight: 540; color: #555450; }
  .set-sb-item.is-active { background: #FFFFFF; color: #2B5B84; font-weight: 640; box-shadow: 0 1px 3px rgba(20,20,19,0.06); }
  .set-detail { padding: ${isSplit ? '18px 26px' : '24px 36px'}; background: #FFFFFF; }
  .set-detail-inner { max-width: ${isSplit ? 680 : 760}px; width: 100%; margin: 0 auto; display: flex; flex-direction: column; gap: ${isSplit ? 11 : 14}px; }

  .set-profile-card {
    padding: 14px 16px;
    border-radius: 14px;
    background: #F8F7F4;
    border: 1px solid rgba(20, 20, 19, 0.08);
    display: flex;
    align-items: center;
    gap: 13px;
  }
  .set-profile-card.is-cover { padding: 10px 12px; gap: 10px; background: #FFFFFF; }
  .set-profile-meta { flex: 1; min-width: 0; }
  .set-soft-btn {
    padding: 6px 12px;
    border-radius: 8px;
    background: #FFFFFF;
    border: 1px solid rgba(20, 20, 19, 0.11);
    font-size: 11.8px;
    font-weight: 600;
    color: #141413;
  }
  .set-focus-card {
    padding: 14px 16px;
    border-radius: 14px;
    background: #FFFFFF;
    border: 1.5px solid rgba(43, 91, 132, 0.26);
    box-shadow: 0 4px 16px -6px rgba(43, 91, 132, 0.16);
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }
  .set-focus-card.is-cover { padding: 10px 12px; }
  .set-focus-l { display: flex; align-items: center; gap: 11px; }
  .set-sec-lbl { font-size: 11px; font-weight: 640; color: #8A8883; padding: 2px 4px 0; }
  .set-group-card { border-radius: 14px; background: #FFFFFF; border: 1px solid rgba(20, 20, 19, 0.085); overflow: hidden; }
  .set-row { padding: 11.5px 15px; display: flex; align-items: center; justify-content: space-between; gap: 10px; }
  .set-row.is-cover { padding: 9.5px 12px; }
  .set-row-l { display: flex; align-items: center; gap: 10px; }
  .set-row-r { display: flex; align-items: center; gap: 6px; }
  .set-div { height: 1px; background: rgba(20, 20, 19, 0.065); margin: 0 15px 0 52px; }

  .me-name-row { display: flex; align-items: center; gap: 6px; }
  .me-name { font-size: 14.5px; font-weight: 700; color: #141413; }
  .me-title-chip { padding: 1.5px 6px; border-radius: 5px; background: #FFFFFF; border: 1px solid rgba(20,20,19,0.08); font-size: 10px; font-weight: 560; color: #8A8883; }
  .me-status-line { font-size: 11.8px; color: #555450; margin-top: 2px; }
  .me-online-pill { padding: 2px 8px; border-radius: 999px; background: #ECFDF3; color: #16A34A; font-size: 10.5px; font-weight: 650; }
  .me-ic-box { width: 28px; height: 28px; border-radius: 8px; background: #F7F6F3; border: 1px solid rgba(20,20,19,0.075); color: #555450; display: inline-flex; align-items: center; justify-content: center; flex-shrink: 0; }
  .me-ic-box.is-amber { background: #FEF3C7; border-color: rgba(217,119,6,0.22); color: #B45309; }
  .me-focus-title { font-size: 13.5px; font-weight: 680; color: #141413; }
  .me-focus-sub { font-size: 11.2px; color: #7D7B76; margin-top: 1.5px; }
  .me-row-lbl { font-size: 13px; font-weight: 580; color: #141413; }
  .me-row-val { font-size: 11.8px; color: #8A8883; }
  .me-row-val.is-green { color: #16A34A; font-weight: 600; }
  .me-chev { color: #BCB9B2; display: inline-flex; }
  .tide-switch { width: 40px; height: 23px; border-radius: 999px; padding: 2px; display: flex; align-items: center; background: #2B5B84; justify-content: flex-end; flex-shrink: 0; }
  .tide-switch-thumb { width: 19px; height: 19px; border-radius: 50%; background: #FFFFFF; box-shadow: 0 1px 3px rgba(20,20,19,0.22); }

  /* Avatars */
  .av-wrap { position: relative; flex-shrink: 0; border-radius: 50%; }
  .av-wrap img { width: 100%; height: 100%; border-radius: 50%; object-fit: cover; display: block; }
  .av-22 { width: 22px; height: 22px; }
  .av-24 { width: 24px; height: 24px; }
  .av-26 { width: 26px; height: 26px; }
  .av-28 { width: 28px; height: 28px; }
  .av-32 { width: 32px; height: 32px; }
  .av-34 { width: 34px; height: 34px; }
  .av-44 { width: 44px; height: 44px; }
  .av-dot { position: absolute; right: -1px; bottom: -1px; width: 9px; height: 9px; border-radius: 50%; background: #22C55E; border: 2px solid #FFFFFF; }
  .av-dot.on-dark { border-color: #13151B; }
  .av-dot-sm { position: absolute; right: -1px; bottom: -1px; width: 7px; height: 7px; border-radius: 50%; background: #22C55E; border: 1.5px solid #F2F1ED; }
  .av-dot-sm.on-dark { border-color: #0C0D10; }
  .av-stack { display: inline-flex; align-items: center; }
  .av-stack-img { width: 24px; height: 24px; border-radius: 50%; object-fit: cover; margin-left: -7px; border: 2px solid #FFFFFF; }
  .av-stack-img:first-child { margin-left: 0; }
  .av-stack-img.on-dark { border-color: #13151B; }

  /* =====================================================================
     LAYOUT 3: Portrait Cover Display (Apple iPhone Duo Outer 1398 × 2034)
     ===================================================================== */
  .canvas-portrait-cover {
    width: ${spec.logicalW}px;
    height: ${spec.logicalH}px;
    display: flex;
    flex-direction: column;
    align-items: center;
    padding-top: 22px;
    overflow: hidden;
  }
  .cover-art-wrap {
    margin-top: 10px;
    width: 316px;
    height: 114px;
    display: flex;
    align-items: center;
    justify-content: center;
  }
  .cover-art-wrap img { max-width: 100%; max-height: 100%; width: auto; height: auto; display: block; }
  .cover-editorial-copy {
    margin-top: 10px;
    padding: 0 24px;
    text-align: center;
    display: flex;
    flex-direction: column;
    align-items: center;
  }
  .canvas-portrait-cover .headline {
    font-size: ${isEn ? 32 : 34}px;
    font-weight: 700;
    line-height: ${isEn ? 1.1 : 1.16};
    letter-spacing: ${isEn ? '-0.032em' : '-0.025em'};
  }
  .canvas-portrait-cover .subtitle {
    margin-top: 6px;
    font-size: 12.2px;
    font-weight: 450;
    line-height: 1.4;
    max-width: 396px;
  }
  .cover-device-stage {
    margin-top: 16px;
    display: flex;
    justify-content: center;
    align-items: flex-start;
  }
  /* iPhone Duo Outer Cover Frame: wider 2:3 Titanium shell with subtle left hinge spine */
  .cover-frame {
    position: relative;
    width: 388px;
    height: 460px;
    border-radius: 34px 44px 0 0;
    padding: 8px 8px 0 11px;
  }
  .cover-frame.finish-natural {
    background: linear-gradient(155deg, #E2DFD8 0%, #C6C2B9 30%, #A9A59C 70%, #D3CFC7 100%);
    box-shadow:
      0 0 0 0.75px rgba(20,20,19,0.16),
      inset 3px 0 0 rgba(20,20,19,0.09),
      inset 0 1px 1px rgba(255,255,255,0.85),
      0 26px 60px -16px rgba(15,18,24,0.25);
  }
  .cover-frame.finish-black {
    background: linear-gradient(155deg, #4B4F5A 0%, #2B2E36 30%, #1C1E24 70%, #3A3E48 100%);
    box-shadow:
      0 0 0 0.75px rgba(255,255,255,0.16),
      inset 3px 0 0 rgba(255,255,255,0.08),
      inset 0 1px 1px rgba(255,255,255,0.26),
      0 30px 68px -14px rgba(0,0,0,0.82);
  }
  .cover-bezel {
    width: 100%;
    height: 100%;
    border-radius: 26px 36px 0 0;
    background: #09090B;
    padding: 4px 4px 0;
    overflow: hidden;
  }
  .cover-screen {
    width: 100%;
    height: 100%;
    border-radius: 22px 32px 0 0;
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }
  .screen-light-canvas { background: #F2F1ED; color: #141413; }
  .screen-dark-surface { background: #111319; color: #ECEBE8; }

  .ios-status { height: 34px; padding: 8px 18px 0; display: flex; align-items: center; justify-content: space-between; flex-shrink: 0; }
  .ios-time { font-size: 12.5px; font-weight: 660; }
  .ios-island { width: 82px; height: 22px; border-radius: 999px; background: #070709; display: inline-flex; align-items: center; justify-content: flex-end; padding-right: 7px; }
  .ios-island-lens { width: 8px; height: 8px; border-radius: 50%; background: radial-gradient(circle at 35% 35%, #2A3548 0%, #10141C 72%, #050608 100%); }
  .ios-indicators { display: inline-flex; align-items: center; gap: 5px; }

  /* Cover Screen Inner Components */
  .hub-top { padding: 8px 14px 8px; display: flex; flex-direction: column; gap: 8px; }
  .hub-header-row { display: flex; align-items: center; justify-content: space-between; }
  .hub-ws-title { display: inline-flex; align-items: center; gap: 4px; font-size: 17px; font-weight: 700; letter-spacing: -0.025em; color: #141413; }
  .hub-ws-sub { font-size: 10.5px; color: #7D7B76; }
  .hub-fab { width: 30px; height: 30px; border-radius: 50%; background: #FFFFFF; border: 1px solid rgba(20,20,19,0.08); display: flex; align-items: center; justify-content: center; color: #141413; }
  .hub-search-pill { height: 32px; border-radius: 10px; background: #E7E5DF; padding: 0 11px; display: flex; align-items: center; gap: 7px; font-size: 11.5px; color: #7D7B76; }
  .hub-scroll { padding: 2px 14px 12px; display: flex; flex-direction: column; gap: 9px; }
  .hub-shortcuts { display: grid; grid-template-columns: repeat(3, 1fr); gap: 8px; }
  .hub-quick-card { background: #FFFFFF; border: 1px solid rgba(20,20,19,0.075); border-radius: 12px; padding: 8px 10px; display: flex; flex-direction: column; gap: 5px; }
  .hub-quick-ico { width: 24px; height: 24px; border-radius: 7px; background: #F7F6F3; color: #555450; display: inline-flex; align-items: center; justify-content: center; }
  .hub-quick-lbl { font-size: 11.2px; font-weight: 600; color: #141413; }
  .hub-card { background: #FFFFFF; border: 1px solid rgba(20,20,19,0.075); border-radius: 13px; overflow: hidden; }
  .hub-card-head { padding: 7px 12px; border-bottom: 1px solid rgba(20,20,19,0.06); display: flex; justify-content: space-between; font-size: 10.5px; font-weight: 620; color: #8A8883; }
  .hub-cat-left { display: inline-flex; align-items: center; gap: 4px; }
  .hub-cat-plus { display: inline-flex; }
  .hub-ch-row { padding: 8px 12px; display: flex; align-items: center; justify-content: space-between; border-bottom: 1px solid rgba(20,20,19,0.045); }
  .hub-ch-row:last-child { border-bottom: none; }
  .hub-ch-left { display: inline-flex; align-items: center; gap: 7px; font-size: 12.2px; }
  .hub-hash { color: #8A8883; font-weight: 600; }
  .hub-ch-name.is-bold { font-weight: 640; color: #141413; }
  .hub-time { font-size: 10.5px; color: #8A8883; }
  .hub-mention-pill { padding: 1.5px 6px; border-radius: 999px; background: #2B5B84; color: #FFF; font-size: 9.8px; font-weight: 700; }
  .hub-draft-chip { padding: 1.5px 6px; border-radius: 6px; background: #FEF3C7; color: #B45309; font-size: 9.8px; font-weight: 620; }
  .hub-lock-ic { color: #8A8883; display: inline-flex; }
  .hub-unread-dot { width: 6px; height: 6px; border-radius: 50%; background: #2B5B84; }

  .chat-nav { padding: 6px 14px 8px; display: flex; align-items: center; gap: 8px; border-bottom: 1px solid rgba(255,255,255,0.07); }
  .chat-back { color: #A6A5A0; display: inline-flex; }
  .chat-title-wrap { flex: 1; }
  .chat-title { font-size: 14px; font-weight: 700; color: #ECEBE8; }
  .chat-hash { color: #6EA8DC; margin-right: 2px; }
  .chat-meta { font-size: 10px; color: #8B8A85; }
  .chat-right-acts { display: inline-flex; align-items: center; gap: 8px; }
  .chat-act-ic { color: #A6A5A0; display: inline-flex; }
  .pin-banner { padding: 6px 14px; background: #161922; border-bottom: 1px solid rgba(255,255,255,0.06); display: flex; justify-content: space-between; font-size: 10.5px; color: #A6A5A0; }
  .pin-left { display: inline-flex; align-items: center; gap: 5px; }
  .pin-act { color: #6EA8DC; font-weight: 620; }
  .chat-body { padding: 10px 14px; display: flex; flex-direction: column; gap: 11px; }
  .msg-row { display: flex; gap: 9px; align-items: flex-start; }
  .msg-content { flex: 1; min-width: 0; }
  .msg-meta { display: flex; align-items: center; gap: 5px; margin-bottom: 2px; }
  .msg-author { font-size: 12.2px; font-weight: 680; color: #ECEBE8; }
  .msg-role { font-size: 9.2px; padding: 1px 5px; border-radius: 4px; background: #1E212B; color: #9A9994; }
  .msg-ts { font-size: 9.8px; color: #7C7E86; }
  .msg-text { font-size: 12px; line-height: 1.48; color: #E2E1DD; }
  .msg-reacts { display: flex; align-items: center; gap: 6px; margin-top: 5px; }
  .react-pill { padding: 2px 7px; border-radius: 999px; font-size: 10.5px; font-weight: 600; background: rgba(59,110,156,0.24); border: 1px solid rgba(110,168,220,0.42); color: #9CC9F0; }
  .thread-chip { display: inline-flex; align-items: center; gap: 4px; padding: 2px 7px; border-radius: 7px; font-size: 10.5px; background: #191E28; border: 1px solid rgba(110,168,220,0.22); color: #8AC0EE; }

  .cov-th-head { padding: 7px 14px; border-bottom: 1px solid rgba(20,20,19,0.07); display: flex; align-items: center; justify-content: space-between; background: #FFFFFF; }
  .cov-th-title { font-size: 14px; font-weight: 700; color: #141413; }
  .cov-th-sub { font-size: 10.2px; color: #8A8883; }
  .cov-th-body { padding: 8px 13px; display: flex; flex-direction: column; gap: 7px; }
  .cov-th-body .th-parent-card { padding: 8px 10px; }
  .cov-th-body .th-parent-txt { font-size: 11.2px; line-height: 1.42; }
  .cov-th-body .th-reply-card { padding: 7px 10px; }
  .cov-th-body .isl-author { font-size: 12px; }
  .cov-th-body .isl-text { font-size: 11.4px; line-height: 1.42; }
  .cov-th-body .isl-file-card.is-compact { padding: 5px 8px; }
  .cov-th-body .isl-file-ic { width: 26px; height: 26px; }
  .cov-th-body .isl-file-name { font-size: 11.2px; }

  .cov-srch-top { padding: 7px 14px 8px; display: flex; flex-direction: column; gap: 6px; border-bottom: 1px solid rgba(255,255,255,0.07); }
  .cov-srch-bar { height: 32px; border-radius: 10px; background: #191D26; border: 1px solid rgba(110,168,220,0.3); padding: 0 10px; display: flex; align-items: center; gap: 7px; }
  .cov-srch-chips { display: flex; gap: 6px; }
  .cov-srch-chips .srch-chip { padding: 2.5px 9px; font-size: 10.6px; }
  .cov-local-pill { display: inline-flex; align-items: center; gap: 6px; font-size: 10px; font-weight: 580; color: #34D399; }
  .cov-srch-body { padding: 6px 12px; display: flex; flex-direction: column; gap: 3px; }
  .cov-srch-body .cmdk-sec { padding: 4px 5px 1px; font-size: 9.8px; }
  .cov-srch-body .cmdk-row { padding: 6.5px 9px; }
  .cov-srch-body .cmdk-title { font-size: 12px; }
  .cov-srch-body .cmdk-sub { font-size: 11px; line-height: 1.38; }
  .cov-srch-body .srch-hash-box, .cov-srch-body .srch-file-box { width: 25px; height: 25px; }

  .cov-me-body { padding: 9px 14px; display: flex; flex-direction: column; gap: 8px; }
  .cov-me-body .set-row.is-cover { padding: 8.5px 12px; }
  .muted-ic { color: #8A8883; }
`;
}

function renderSlideHtml(slide, spec, locale) {
  const isDark = slide.theme === 'dark';
  const finish = isDark ? 'finish-black' : 'finish-natural';
  const themeClass = isDark ? 'is-dark-theme' : 'is-light-theme';
  const css = buildCss(spec, locale);

  let bodyHtml = '';
  if (spec.layout === 'landscape-top') {
    const foldCue =
      spec.deviceKind === 'duo-inner'
        ? `<span class="duo-hinge-cap"></span><div class="duo-fold-crease"></div>`
        : '';
    bodyHtml = `
      <main class="canvas-landscape-top ${slide.stageVariant} ${themeClass}">
        <section class="top-editorial-band">
          <div class="top-editorial-copy">
            <div class="hero-masthead">${slide.mastheadHtml}</div>
            <h1 class="headline">
              <span class="headline-l1">${slide.headlineLine1}</span>
              <span class="headline-l2">${slide.headlineLine2}</span>
            </h1>
            <p class="subtitle">${slide.subtitle}</p>
          </div>
          <div class="top-art-wrap">
            <img src="${slide.artSrc}" alt="" />
          </div>
        </section>
        <section class="top-device-stage">
          <div class="tablet-frame ${finish}">
            ${foldCue}
            <div class="tablet-bezel">
              <span class="tablet-cam"></span>
              ${slide.screenHtml}
            </div>
          </div>
        </section>
      </main>`;
  } else if (spec.layout === 'landscape-split') {
    bodyHtml = `
      <main class="canvas-landscape-split ${slide.stageVariant} ${themeClass}">
        <section class="split-editorial-col">
          <div class="hero-masthead">${slide.mastheadHtml}</div>
          <div class="split-art-wrap">
            <img src="${slide.artSrc}" alt="" />
          </div>
          <div class="split-copy-block">
            <h1 class="headline">
              <span class="headline-l1">${slide.headlineLine1}</span>
              <span class="headline-l2">${slide.headlineLine2}</span>
            </h1>
            <p class="subtitle">${slide.subtitle}</p>
          </div>
        </section>
        <section class="split-device-col">
          <div class="tablet-frame ${finish}">
            <div class="tablet-bezel">
              <span class="tablet-cam"></span>
              ${slide.screenHtml}
            </div>
          </div>
        </section>
      </main>`;
  } else {
    bodyHtml = `
      <main class="canvas-portrait-cover ${slide.stageVariant} ${themeClass}">
        <div class="hero-masthead">${slide.mastheadHtml}</div>
        <div class="cover-art-wrap">
          <img src="${slide.artSrc}" alt="" />
        </div>
        <header class="cover-editorial-copy">
          <h1 class="headline">
            <span class="headline-l1">${slide.headlineLine1}</span>
            <span class="headline-l2">${slide.headlineLine2}</span>
          </h1>
          <p class="subtitle">${slide.subtitle}</p>
        </header>
        <section class="cover-device-stage">
          <div class="cover-frame ${finish}">
            <div class="cover-bezel">
              ${slide.screenHtml}
            </div>
          </div>
        </section>
      </main>`;
  }

  return `<!DOCTYPE html>
<html lang="${LOCALES[locale].htmlLang}">
<head>
  <meta charset="utf-8" />
  <style>${css}</style>
</head>
<body>${bodyHtml}</body>
</html>`;
}

function finalizeRgbPng(pngPath, spec) {
  const py = `
import os, sys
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
sz = os.path.getsize(path)
assert check.size == (tw, th) and check.mode == "RGB"
assert sz <= 8 * 1024 * 1024, f"File exceeds 8 MB Play limit: {sz}"
print(f"OK {path}: {check.size[0]}x{check.size[1]} {check.mode} ({sz // 1024} KB)")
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
is_landscape = tw > th
if is_landscape:
    cols = 3
    rows = 2
    thumb_w = 640
else:
    cols = 5
    rows = 1
    thumb_w = 380
thumb_h = int(round(thumb_w * th / tw))
gap = 24
pad = 32
total_w = pad * 2 + thumb_w * cols + gap * (cols - 1)
total_h = pad * 2 + thumb_h * rows + gap * (rows - 1)
sheet = Image.new("RGB", (total_w, total_h), (24, 26, 31))
for idx, im in enumerate(imgs):
    r = idx // cols
    c = idx % cols
    resized = im.resize((thumb_w, thumb_h), Image.Resampling.LANCZOS)
    x = pad + c * (thumb_w + gap)
    y = pad + r * (thumb_h + gap)
    sheet.paste(resized, (x, y))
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

function renderSet(platformKey, locale, outDirOverride, contactSheetDir) {
  const spec = PLATFORMS[platformKey];
  const outDir = outDirOverride || path.join(REPO_ROOT, 'docs/store', platformKey, locale);
  fs.mkdirSync(outDir, { recursive: true });
  const slides = buildSlides(locale, spec);
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), `oarchat-${platformKey}-`));
  const outputs = [];
  console.log(`\n==> [${platformKey}] ${spec.label} (${locale})`);

  try {
    for (const slide of slides) {
      const htmlPath = path.join(tmpDir, slide.filename.replace(/\.png$/, '.html'));
      const outPath = path.join(outDir, slide.filename);
      fs.writeFileSync(htmlPath, renderSlideHtml(slide, spec, locale), 'utf8');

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

    if (contactSheetDir) {
      fs.mkdirSync(contactSheetDir, { recursive: true });
      const sheetPath = path.join(contactSheetDir, `${platformKey}-${locale}.png`);
      buildContactSheet(outputs, sheetPath, spec);
    }
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (!fs.existsSync(CHROME_BIN)) {
    throw new Error(`Google Chrome not found at ${CHROME_BIN}`);
  }
  const platforms = opts.platform === 'all' ? Object.keys(PLATFORMS) : [opts.platform];
  const locales = opts.locale === 'all' ? ['zh-Hans', 'en-US'] : [opts.locale];
  const isSingleTarget = platforms.length === 1 && locales.length === 1;

  for (const p of platforms) {
    for (const loc of locales) {
      const targetOut = resolveOutputDir(opts.outDir, p, loc, isSingleTarget);
      renderSet(p, loc, targetOut, opts.contactSheetDir);
    }
  }
}

main();
