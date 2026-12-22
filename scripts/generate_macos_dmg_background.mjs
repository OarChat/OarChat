#!/usr/bin/env node
/**
 * Generate Quiet Precision v5.0 (Tide Slate) + Notion × Anthropic Editorial
 * Retina macOS DMG Finder background assets:
 *   - apps/oarchat/assets/installer/macos/dmg-background.png    (660 × 440, 72 DPI)
 *   - apps/oarchat/assets/installer/macos/dmg-background@2x.png (1320 × 880, 144 DPI)
 *
 * Usage:
 *   node scripts/generate_macos_dmg_background.mjs
 *
 * The generated PNGs are committed so CI (GitHub Actions macOS runners) can
 * build crisp Retina DMGs using only native `tiffutil` + `hdiutil` with zero
 * Chrome/Node dependencies at release time.
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, '..');

const OUT_DIR = path.join(REPO_ROOT, 'apps', 'oarchat', 'assets', 'installer', 'macos');
const ILLUS_PATH = path.join(REPO_ROOT, 'docs', 'store', 'appstore', 'assets', 'hero-open-source-oar.png');
const FONT_INTER_PATH = path.join(REPO_ROOT, 'apps', 'site', 'public', 'fonts', 'inter-latin-var.woff2');

const CHROME_CANDIDATES = [
  process.env.CHROME_BIN,
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/Applications/Chromium.app/Contents/MacOS/Chromium',
  'google-chrome',
  'chromium',
].filter(Boolean);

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

function buildHtml() {
  const illusB64 = fs.readFileSync(ILLUS_PATH).toString('base64');
  const fontInterB64 = fs.existsSync(FONT_INTER_PATH)
    ? fs.readFileSync(FONT_INTER_PATH).toString('base64')
    : '';

  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <style>
    ${
      fontInterB64
        ? `@font-face { font-family: "Inter"; src: url("data:font/woff2;base64,${fontInterB64}") format("woff2"); font-weight: 100 900; }`
        : ''
    }
    * { box-sizing: border-box; margin: 0; padding: 0; }
    html, body {
      width: 660px;
      height: 440px;
      overflow: hidden;
      background: #F4F3EE;
      font-family: "Inter", -apple-system, BlinkMacSystemFont, "PingFang SC", "Helvetica Neue", sans-serif;
      -webkit-font-smoothing: antialiased;
    }
    .dmg-canvas {
      position: relative;
      width: 660px;
      height: 440px;
      background: #F4F3EE;
      overflow: hidden;
    }
    .masthead {
      position: absolute;
      top: 22px;
      left: 0;
      right: 0;
      display: flex;
      align-items: center;
      justify-content: center;
      gap: 8px;
    }
    .brand-mark {
      width: 21px;
      height: 21px;
      border-radius: 6px;
      background: #141413;
      display: inline-flex;
      align-items: center;
      justify-content: center;
    }
    .brand-name {
      font-size: 16px;
      font-weight: 660;
      letter-spacing: -0.025em;
      color: #141413;
    }
    .illus-wrap {
      position: absolute;
      top: 48px;
      left: 0;
      right: 0;
      height: 116px;
      display: flex;
      align-items: center;
      justify-content: center;
    }
    .illus-img {
      height: 112px;
      width: auto;
      display: block;
    }
    .install-cue {
      position: absolute;
      top: 174px;
      left: 0;
      right: 0;
      display: flex;
      align-items: center;
      justify-content: center;
      font-size: 13.5px;
      color: #555552;
      letter-spacing: -0.012em;
    }
    .install-cue strong {
      color: #141413;
      font-weight: 620;
    }
    /* Finder-safe plinths framing BOTH 104pt icon and native Finder label inside */
    .pad {
      position: absolute;
      top: 214px;
      width: 154px;
      height: 162px;
      border-radius: 26px;
    }
    .pad-left {
      left: 108px; /* center x = 185, Finder icon center y = 278 (104pt icon + label centered in 214..376) */
      background: rgba(255, 255, 255, 0.88);
      border: 1px solid #E5E2D9;
      box-shadow: 0 2px 10px rgba(20, 20, 19, 0.035);
    }
    .pad-right {
      left: 398px; /* center x = 475, Finder icon center y = 278 (104pt icon + label centered in 214..376) */
      background: rgba(255, 255, 255, 0.54);
      border: 1.5px dashed rgba(43, 91, 132, 0.36);
    }
    .drag-arrow {
      position: absolute;
      left: 276px;
      top: 281px;
    }
    .footnote {
      position: absolute;
      bottom: 16px;
      left: 0;
      right: 0;
      text-align: center;
      font-size: 10.5px;
      font-weight: 500;
      letter-spacing: 0.03em;
      color: #8A8882;
    }
  </style>
</head>
<body>
  <div class="dmg-canvas">
    <div class="masthead">
      <span class="brand-mark">
        <svg width="13" height="13" viewBox="0 0 64 64" fill="none">
          <path d="M 10.161,41.953 A 24.000 24.000 0 0 1 40.405,9.520 A 4.550 4.550 0 0 1 40.066,18.155 C 26.800,21.959 18.095,29.657 15.144,41.495 A 2.650 2.650 0 0 1 10.161,41.953 Z" fill="#FFFFFF"/>
          <path d="M 53.839,22.047 A 24.000 24.000 0 0 1 23.595,54.480 A 4.550 4.550 0 0 1 23.934,45.845 C 37.200,42.041 45.905,34.343 48.856,22.505 A 2.650 2.650 0 0 1 53.839,22.047 Z" fill="#FFFFFF"/>
        </svg>
      </span>
      <span class="brand-name">OarChat</span>
    </div>

    <div class="illus-wrap">
      <img class="illus-img" src="data:image/png;base64,${illusB64}" alt="" />
    </div>

    <div class="install-cue">
      <span>Drag <strong>OarChat</strong> to <strong>Applications</strong></span>
    </div>

    <div class="pad pad-left"></div>
    <div class="pad pad-right"></div>

    <svg class="drag-arrow" width="108" height="28" viewBox="0 0 108 28" fill="none">
      <line x1="8" y1="14" x2="92" y2="14" stroke="#2B5B84" stroke-width="2" stroke-linecap="round"/>
      <path d="M84 6.5 L94 14 L84 21.5" stroke="#2B5B84" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>
    </svg>

    <div class="footnote">100% Pure Rust  ·  AGPLv3 Open Source  ·  Quiet Precision</div>
  </div>
</body>
</html>`;
}

function setPngDpi(pngPath, dpi) {
  if (process.platform === 'darwin') {
    execFileSync('sips', ['-s', 'dpiWidth', String(dpi), '-s', 'dpiHeight', String(dpi), pngPath], {
      stdio: 'ignore',
    });
  }
}

function main() {
  if (!fs.existsSync(ILLUS_PATH)) {
    throw new Error(`Missing source illustration: ${ILLUS_PATH}`);
  }
  fs.mkdirSync(OUT_DIR, { recursive: true });
  const chrome = resolveChrome();
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'oarchat-dmg-bg-'));
  const htmlPath = path.join(tmpDir, 'dmg-background.html');
  fs.writeFileSync(htmlPath, buildHtml(), 'utf8');

  const out1x = path.join(OUT_DIR, 'dmg-background.png');
  const out2x = path.join(OUT_DIR, 'dmg-background@2x.png');

  try {
    execFileSync(
      chrome,
      [
        '--headless=new',
        '--disable-gpu',
        '--hide-scrollbars',
        '--window-size=660,440',
        '--force-device-scale-factor=1',
        `--screenshot=${out1x}`,
        `file://${htmlPath}`,
      ],
      { stdio: 'ignore' },
    );
    execFileSync(
      chrome,
      [
        '--headless=new',
        '--disable-gpu',
        '--hide-scrollbars',
        '--window-size=660,440',
        '--force-device-scale-factor=2',
        `--screenshot=${out2x}`,
        `file://${htmlPath}`,
      ],
      { stdio: 'ignore' },
    );
    setPngDpi(out1x, 72);
    setPngDpi(out2x, 144);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }

  console.log(`Generated ${path.relative(REPO_ROOT, out1x)} (660x440 @72dpi)`);
  console.log(`Generated ${path.relative(REPO_ROOT, out2x)} (1320x880 @144dpi)`);
}

main();
