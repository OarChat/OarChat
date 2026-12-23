#!/usr/bin/env node
/**
 * Generate Quiet Precision v5.0 (Tide Slate) + Notion × Anthropic Editorial
 * Retina Windows Inno Setup 6.7+ installer brand artwork:
 *   - apps/oarchat/assets/installer/windows/wizard-side-light.png  (328 × 628, 2× of 164×314, Alabaster #F4F3EE)
 *   - apps/oarchat/assets/installer/windows/wizard-side-dark.png   (328 × 628, 2× of 164×314, Obsidian  #0D0F14)
 *   - apps/oarchat/assets/installer/windows/wizard-small-light.png (110 × 110, 2× of 55×55,   Light header mark)
 *   - apps/oarchat/assets/installer/windows/wizard-small-dark.png  (110 × 110, 2× of 55×55,   Dark header mark)
 *
 * Usage:
 *   node scripts/generate_windows_installer_assets.mjs
 *
 * The generated PNGs are committed so GitHub Actions Windows runners (x64 & ARM64)
 * compile Inno Setup `.exe` installers deterministically with zero Chrome/Node
 * dependencies at release time.
 */

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { execFileSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const REPO_ROOT = path.resolve(__dirname, '..');

const OUT_DIR = path.join(REPO_ROOT, 'apps', 'oarchat', 'assets', 'installer', 'windows');
const ILLUS_LIGHT = path.join(REPO_ROOT, 'apps', 'site', 'public', 'illustrations', 'oar-team-light.webp');
const ILLUS_DARK = path.join(REPO_ROOT, 'apps', 'site', 'public', 'illustrations', 'oar-team-dark.webp');
const APP_ICON_SVG = path.join(REPO_ROOT, 'docs', 'brand', 'oarchat-app-icon.svg');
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

function buildSideHtml(mode) {
  const isDark = mode === 'dark';
  const bg = isDark ? '#0D0F14' : '#F4F3EE';
  const ink = isDark ? '#ECEBE8' : '#141413';
  const ink3 = isDark ? '#74736E' : '#8A8883';
  const line = isDark ? 'rgba(255, 255, 255, 0.08)' : 'rgba(20, 20, 19, 0.08)';
  const illusPath = isDark ? ILLUS_DARK : ILLUS_LIGHT;
  const illusB64 = fs.readFileSync(illusPath).toString('base64');
  const iconB64 = fs.readFileSync(APP_ICON_SVG).toString('base64');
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
      width: 164px;
      height: 314px;
      overflow: hidden;
      background: ${bg};
      font-family: "Inter", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif;
      -webkit-font-smoothing: antialiased;
    }
    .panel {
      width: 164px;
      height: 314px;
      background: ${bg};
      padding: 22px 12px 18px;
      display: flex;
      flex-direction: column;
      align-items: center;
      justify-content: space-between;
      text-align: center;
      position: relative;
    }
    .masthead {
      display: flex;
      align-items: center;
      justify-content: center;
      gap: 6px;
    }
    .masthead img {
      width: 19px;
      height: 19px;
      border-radius: 5px;
      display: block;
      ${isDark ? 'box-shadow: 0 0 0 0.75px rgba(255,255,255,0.16);' : ''}
    }
    .brand-name {
      font-size: 13.5px;
      font-weight: 660;
      letter-spacing: -0.025em;
      color: ${ink};
    }
    .illus-stage {
      width: 142px;
      height: 152px;
      display: flex;
      align-items: center;
      justify-content: center;
    }
    .illus-stage img {
      max-width: 140px;
      max-height: 148px;
      width: auto;
      height: auto;
      display: block;
    }
    .footer {
      width: 100%;
      padding-top: 11px;
      border-top: 1px solid ${line};
      font-size: 9px;
      font-weight: 520;
      letter-spacing: 0.02em;
      line-height: 1.55;
      color: ${ink3};
    }
  </style>
</head>
<body>
  <div class="panel">
    <div class="masthead">
      <img src="data:image/svg+xml;base64,${iconB64}" alt="" />
      <span class="brand-name">OarChat</span>
    </div>
    <div class="illus-stage">
      <img src="data:image/webp;base64,${illusB64}" alt="" />
    </div>
    <div class="footer">
      Pure Rust Native<br />
      AGPLv3 · Quiet Precision
    </div>
  </div>
</body>
</html>`;
}

function buildSmallHtml(mode) {
  const isDark = mode === 'dark';
  const bg = isDark ? '#131417' : '#FFFFFF';
  const iconB64 = fs.readFileSync(APP_ICON_SVG).toString('base64');

  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <style>
    * { box-sizing: border-box; margin: 0; padding: 0; }
    html, body {
      width: 55px;
      height: 55px;
      overflow: hidden;
      background: ${bg};
      display: flex;
      align-items: center;
      justify-content: center;
    }
    .tile {
      width: 45px;
      height: 45px;
      border-radius: 10.5px;
      overflow: hidden;
      ${isDark ? 'box-shadow: 0 0 0 1px rgba(255,255,255,0.14);' : 'box-shadow: 0 1px 3px rgba(20,20,19,0.12);'}
    }
    .tile img {
      width: 100%;
      height: 100%;
      display: block;
    }
  </style>
</head>
<body>
  <div class="tile">
    <img src="data:image/svg+xml;base64,${iconB64}" alt="" />
  </div>
</body>
</html>`;
}

function renderPng(chrome, html, width, height, outPath) {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'oarchat-win-art-'));
  const htmlPath = path.join(tmpDir, 'art.html');
  fs.writeFileSync(htmlPath, html, 'utf8');
  try {
    execFileSync(
      chrome,
      [
        '--headless=new',
        '--disable-gpu',
        '--hide-scrollbars',
        `--window-size=${width},${height}`,
        '--force-device-scale-factor=2',
        `--screenshot=${outPath}`,
        `file://${htmlPath}`,
      ],
      { stdio: 'ignore' },
    );
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

function main() {
  for (const req of [ILLUS_LIGHT, ILLUS_DARK, APP_ICON_SVG]) {
    if (!fs.existsSync(req)) {
      throw new Error(`Missing required brand asset: ${req}`);
    }
  }
  fs.mkdirSync(OUT_DIR, { recursive: true });
  const chrome = resolveChrome();

  const jobs = [
    { file: 'wizard-side-light.png', html: buildSideHtml('light'), w: 164, h: 314 },
    { file: 'wizard-side-dark.png', html: buildSideHtml('dark'), w: 164, h: 314 },
    { file: 'wizard-small-light.png', html: buildSmallHtml('light'), w: 55, h: 55 },
    { file: 'wizard-small-dark.png', html: buildSmallHtml('dark'), w: 55, h: 55 },
  ];

  for (const job of jobs) {
    const outPath = path.join(OUT_DIR, job.file);
    renderPng(chrome, job.html, job.w, job.h, outPath);
    const kb = (fs.statSync(outPath).size / 1024).toFixed(1);
    console.log(`Generated ${path.relative(REPO_ROOT, outPath)} (${job.w * 2}x${job.h * 2}, ${kb} KB)`);
  }
}

main();
