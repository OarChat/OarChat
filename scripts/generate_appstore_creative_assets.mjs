#!/usr/bin/env node
/**
 * Generate Apple App Store Connect Creative Assets (Quiet Precision v5.0 + Notion × Anthropic Editorial)
 * in BOTH English (`en-US`) and Simplified Chinese (`zh-Hans`):
 *
 *   - docs/store/appstore/creative-assets/{en-US,zh-Hans}/01-header-3840x1646.png
 *       Product Page Header (标题): 3840 × 1646 px (21:9), 24-bit RGB PNG (zero alpha)
 *       Calibrated to Apple App Store Connect's live iPhone/iPad/Mac viewport rendering
 *       (high-impact illustration + bold 1-line ASO/AEO headline + crisp 3-keyword subline).
 *
 *   - docs/store/appstore/creative-assets/{en-US,zh-Hans}/02-search-results-3840x2560.png
 *       Search Results Card (搜索结果): 3840 × 2560 px (3:2), 24-bit RGB PNG (zero alpha)
 *       High-scannability search card with large editorial illustration, massive 2-line
 *       Ink + Tide Slate ASO/AEO headline, and ultra-clean 3-keyword proof line.
 *
 * Usage:
 *   node scripts/generate_appstore_creative_assets.mjs
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, '..');

const OUT_BASE = path.join(REPO_ROOT, 'docs', 'store', 'appstore', 'creative-assets');
const HEADER_ILLUS_SRC = path.join(REPO_ROOT, 'docs', 'store', 'appstore', 'assets', 'hero-open-source-oar.png');
const SEARCH_ILLUS_SRC = path.join(REPO_ROOT, 'apps', 'site', 'public', 'illustrations', 'chat-code-light.webp');
const FONT_INTER_PATH = path.join(REPO_ROOT, 'apps', 'site', 'public', 'fonts', 'inter-latin-var.woff2');

const CHROME_CANDIDATES = [
  process.env.CHROME_BIN,
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/Applications/Chromium.app/Contents/MacOS/Chromium',
  'google-chrome',
  'chromium',
].filter(Boolean);

const LOCALE_COPY = {
  'en-US': {
    htmlLang: 'en',
    badge: 'AGPLv3 Open Source',
    headerInk: 'Open-Source.',
    headerAccent: 'Calm Team Chat.',
    headerSub: 'Pure Rust Native  ·  0ms Offline Switch  ·  Self-Host or Cloud',
    searchLine1: 'Open-Source.',
    searchLine2: 'Fast, Quiet Team Chat.',
    searchSub: 'Pure Rust Native  ·  Instant Search  ·  Self-Host or Cloud',
  },
  'zh-Hans': {
    htmlLang: 'zh-Hans',
    badge: 'AGPLv3 开源免费自建',
    headerInk: '开源极简 ·',
    headerAccent: '安静团队沟通',
    headerSub: '纯原生秒开  ·  离线毫秒直达  ·  支持开源自建与云端',
    searchLine1: '开源极速',
    searchLine2: '安静团队沟通',
    searchSub: '纯原生秒开  ·  离线毫秒搜索  ·  支持开源自建与云端',
  },
};

function resolveChrome() {
  for (const bin of CHROME_CANDIDATES) {
    if (bin.includes('/') ? fs.existsSync(bin) : true) {
      try {
        execFileSync(bin, ['--version'], { stdio: 'ignore' });
        return bin;
      } catch {
        // continue
      }
    }
  }
  throw new Error('Could not locate Google Chrome / Chromium (set CHROME_BIN to override).');
}

/**
 * Crisp Lanczos upscaling + edge-preserving unsharp sharpening on RGB & alpha
 * separately so monoline ink illustrations stay sharp on 4K (3840px) canvases.
 */
function prepareCrispPngBase64(srcPath, targetWidth, tmpDir, tag) {
  const outPath = path.join(tmpDir, `${tag}.png`);
  execFileSync(
    'python3',
    [
      '-c',
      `
import sys
from PIL import Image, ImageFilter

src, dst, tw = sys.argv[1], sys.argv[2], int(sys.argv[3])
im = Image.open(src).convert("RGBA")
w, h = im.size
th = round(h * (tw / w))
r, g, b, a = im.split()
rgb = Image.merge("RGB", (r, g, b)).resize((tw, th), Image.Resampling.LANCZOS)
rgb = rgb.filter(ImageFilter.UnsharpMask(radius=1.5, percent=135, threshold=3))
a_up = a.resize((tw, th), Image.Resampling.LANCZOS)
a_up = a_up.filter(ImageFilter.UnsharpMask(radius=0.9, percent=95, threshold=2))
out = Image.merge("RGBA", (*rgb.split(), a_up))
out.save(dst, "PNG")
`,
      srcPath,
      outPath,
      String(targetWidth),
    ],
    { stdio: 'inherit' },
  );
  return fs.readFileSync(outPath).toString('base64');
}

function flattenTo24BitRgbPng(pngPath) {
  execFileSync(
    'python3',
    [
      '-c',
      `
import sys
from PIL import Image
p = sys.argv[1]
im = Image.open(p)
if im.mode != "RGB":
    bg = Image.new("RGB", im.size, (244, 243, 238))
    if im.mode == "RGBA":
        bg.paste(im, mask=im.split()[3])
    else:
        bg = im.convert("RGB")
    bg.save(p, "PNG", optimize=True)
`,
      pngPath,
    ],
    { stdio: 'inherit' },
  );
}

function renderAsset({ chrome, tmpDir, name, cssW, cssH, scale, html, outPath }) {
  const htmlPath = path.join(tmpDir, `${name}.html`);
  fs.writeFileSync(htmlPath, html, 'utf8');
  execFileSync(
    chrome,
    [
      '--headless=new',
      '--disable-gpu',
      '--hide-scrollbars',
      `--window-size=${cssW},${cssH}`,
      `--force-device-scale-factor=${scale}`,
      `--screenshot=${outPath}`,
      `file://${htmlPath}`,
    ],
    { stdio: 'ignore' },
  );
  flattenTo24BitRgbPng(outPath);
}

function buildHeaderHtml(copy, illusB64, fontB64) {
  // CSS 1920 x 823 @2x = exact 3840 x 1646 px (21:9)
  // Calibrated to Apple's real iPhone Product Page Header viewport (~88% center width visible,
  // top/bottom Alabaster extended seamlessly behind Dynamic Island & App Icon).
  const isZh = copy.htmlLang === 'zh-Hans';
  return `<!doctype html>
<html lang="${copy.htmlLang}">
<head>
  <meta charset="utf-8" />
  <style>
    ${fontB64 ? `@font-face { font-family: "Inter"; src: url("data:font/woff2;base64,${fontB64}") format("woff2"); font-weight: 100 900; }` : ''}
    * { box-sizing: border-box; margin: 0; padding: 0; }
    html, body {
      width: 1920px;
      height: 823px;
      overflow: hidden;
      background: #F4F3EE;
      font-family: "Inter", -apple-system, BlinkMacSystemFont, "PingFang SC", "Helvetica Neue", sans-serif;
      -webkit-font-smoothing: antialiased;
    }
    .canvas {
      position: relative;
      width: 1920px;
      height: 823px;
      background: #F4F3EE;
      display: flex;
      flex-direction: column;
      align-items: center;
      justify-content: center;
      padding: 46px 260px 38px;
    }
    .hero-art {
      height: 466px;
      width: auto;
      display: block;
      margin-bottom: 28px;
    }
    .headline {
      font-size: ${isZh ? '88px' : '84px'};
      font-weight: 760;
      letter-spacing: ${isZh ? '-0.02em' : '-0.036em'};
      line-height: 1.08;
      text-align: center;
      white-space: nowrap;
      margin-bottom: 18px;
    }
    .headline .ink { color: #141413; }
    .headline .accent { color: #2B5B84; }
    .subline {
      font-size: ${isZh ? '34px' : '33px'};
      font-weight: 520;
      letter-spacing: ${isZh ? '0.01em' : '-0.012em'};
      color: #555552;
      text-align: center;
      white-space: nowrap;
    }
  </style>
</head>
<body>
  <div class="canvas">
    <img class="hero-art" src="data:image/png;base64,${illusB64}" alt="" />
    <div class="headline">
      <span class="ink">${copy.headerInk}</span> <span class="accent">${copy.headerAccent}</span>
    </div>
    <div class="subline">${copy.headerSub}</div>
  </div>
</body>
</html>`;
}

function buildSearchHtml(copy, illusB64, fontB64) {
  // CSS 1920 x 1280 @2x = exact 3840 x 2560 px (3:2)
  // Designed for 0.5-second scannability at iPhone App Store Search Results card scale (~350pt wide),
  // with generous bottom breathing zone (215px CSS / 430px @2x) so Apple's bottom metadata scrim
  // never touches typography.
  const isZh = copy.htmlLang === 'zh-Hans';
  return `<!doctype html>
<html lang="${copy.htmlLang}">
<head>
  <meta charset="utf-8" />
  <style>
    ${fontB64 ? `@font-face { font-family: "Inter"; src: url("data:font/woff2;base64,${fontB64}") format("woff2"); font-weight: 100 900; }` : ''}
    * { box-sizing: border-box; margin: 0; padding: 0; }
    html, body {
      width: 1920px;
      height: 1280px;
      overflow: hidden;
      background: #F4F3EE;
      font-family: "Inter", -apple-system, BlinkMacSystemFont, "PingFang SC", "Helvetica Neue", sans-serif;
      -webkit-font-smoothing: antialiased;
    }
    .canvas {
      position: relative;
      width: 1920px;
      height: 1280px;
      background: #F4F3EE;
      display: flex;
      flex-direction: column;
      align-items: center;
      justify-content: flex-start;
      padding: 86px 140px 180px;
    }
    .masthead {
      display: inline-flex;
      align-items: center;
      gap: 14px;
      margin-bottom: 30px;
    }
    .brand-mark {
      width: 44px;
      height: 44px;
      border-radius: 11px;
      background: #141413;
      display: inline-flex;
      align-items: center;
      justify-content: center;
    }
    .brand-name {
      font-size: 36px;
      font-weight: 680;
      letter-spacing: -0.026em;
      color: #141413;
      line-height: 1;
    }
    .sep {
      font-size: 30px;
      color: #B4B2AA;
      line-height: 1;
    }
    .badge {
      font-size: 31px;
      font-weight: 600;
      letter-spacing: -0.01em;
      color: #2B5B84;
      line-height: 1;
    }
    .search-art {
      height: 492px;
      width: auto;
      display: block;
      margin-bottom: 36px;
    }
    .headline {
      display: flex;
      flex-direction: column;
      align-items: center;
      gap: ${isZh ? '10px' : '4px'};
      text-align: center;
      margin-bottom: 26px;
    }
    .h-line1 {
      font-size: ${isZh ? '118px' : '112px'};
      font-weight: 780;
      letter-spacing: ${isZh ? '-0.02em' : '-0.04em'};
      line-height: 1.06;
      color: #141413;
      white-space: nowrap;
    }
    .h-line2 {
      font-size: ${isZh ? '118px' : '112px'};
      font-weight: 780;
      letter-spacing: ${isZh ? '-0.02em' : '-0.04em'};
      line-height: 1.06;
      color: #2B5B84;
      white-space: nowrap;
    }
    .subline {
      font-size: ${isZh ? '40px' : '38px'};
      font-weight: 540;
      letter-spacing: ${isZh ? '0.01em' : '-0.014em'};
      color: #555552;
      text-align: center;
      white-space: nowrap;
    }
  </style>
</head>
<body>
  <div class="canvas">
    <div class="masthead">
      <span class="brand-mark">
        <svg width="28" height="28" viewBox="0 0 64 64" fill="none">
          <path d="M 10.161,41.953 A 24.000 24.000 0 0 1 40.405,9.520 A 4.550 4.550 0 0 1 40.066,18.155 C 26.800,21.959 18.095,29.657 15.144,41.495 A 2.650 2.650 0 0 1 10.161,41.953 Z" fill="#FFFFFF"/>
          <path d="M 53.839,22.047 A 24.000 24.000 0 0 1 23.595,54.480 A 4.550 4.550 0 0 1 23.934,45.845 C 37.200,42.041 45.905,34.343 48.856,22.505 A 2.650 2.650 0 0 1 53.839,22.047 Z" fill="#FFFFFF"/>
        </svg>
      </span>
      <span class="brand-name">OarChat</span>
      <span class="sep">·</span>
      <span class="badge">${copy.badge}</span>
    </div>

    <img class="search-art" src="data:image/png;base64,${illusB64}" alt="" />

    <div class="headline">
      <div class="h-line1">${copy.searchLine1}</div>
      <div class="h-line2">${copy.searchLine2}</div>
    </div>

    <div class="subline">${copy.searchSub}</div>
  </div>
</body>
</html>`;
}

function main() {
  for (const p of [HEADER_ILLUS_SRC, SEARCH_ILLUS_SRC]) {
    if (!fs.existsSync(p)) throw new Error(`Missing illustration source: ${p}`);
  }
  const chrome = resolveChrome();
  const fontB64 = fs.existsSync(FONT_INTER_PATH) ? fs.readFileSync(FONT_INTER_PATH).toString('base64') : '';
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'oarchat-appstore-creative-'));

  try {
    // High-res upscaled crisp monoline assets for 3840px canvases
    const headerIllusB64 = prepareCrispPngBase64(HEADER_ILLUS_SRC, 2000, tmpDir, 'header-illus');
    const searchIllusB64 = prepareCrispPngBase64(SEARCH_ILLUS_SRC, 1520, tmpDir, 'search-illus');

    // Clean stale root files from v1 if present
    for (const stale of ['01-header-3840x1646.png', '02-search-results-3840x2560.png']) {
      const sp = path.join(OUT_BASE, stale);
      if (fs.existsSync(sp)) fs.unlinkSync(sp);
    }

    for (const [locale, copy] of Object.entries(LOCALE_COPY)) {
      const localeDir = path.join(OUT_BASE, locale);
      fs.mkdirSync(localeDir, { recursive: true });

      const headerOut = path.join(localeDir, '01-header-3840x1646.png');
      const searchOut = path.join(localeDir, '02-search-results-3840x2560.png');

      renderAsset({
        chrome,
        tmpDir,
        name: `header-${locale}`,
        cssW: 1920,
        cssH: 823,
        scale: 2,
        html: buildHeaderHtml(copy, headerIllusB64, fontB64),
        outPath: headerOut,
      });

      renderAsset({
        chrome,
        tmpDir,
        name: `search-${locale}`,
        cssW: 1920,
        cssH: 1280,
        scale: 2,
        html: buildSearchHtml(copy, searchIllusB64, fontB64),
        outPath: searchOut,
      });

      console.log(`Generated ${path.relative(REPO_ROOT, headerOut)}`);
      console.log(`Generated ${path.relative(REPO_ROOT, searchOut)}`);
    }
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

main();
