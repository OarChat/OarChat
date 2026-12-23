#!/usr/bin/env node
/**
 * IndexNow Instant Indexing Notifier for Bing, ChatGPT Search, Copilot, Yandex & Naver.
 * Reads every canonical <loc> URL from `apps/site/dist/sitemap.xml` and submits a single
 * batch payload to `https://api.indexnow.org/indexnow`.
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const siteRoot = path.resolve(__dirname, '..');
const sitemapPath = path.join(siteRoot, 'dist', 'sitemap.xml');

const INDEXNOW_KEY = 'f66add886a22d33030605495ce3e8f79';
const SITE_URL = (process.env.PUBLIC_SITE_URL || 'https://oarchat.com').replace(/\/+$/, '');
const HOST = new URL(SITE_URL).hostname;
const KEY_LOCATION = `${SITE_URL}/${INDEXNOW_KEY}.txt`;

if (!fs.existsSync(sitemapPath)) {
  console.error(`IndexNow skipped: missing ${sitemapPath} (run npm run build first).`);
  process.exit(1);
}

const xml = fs.readFileSync(sitemapPath, 'utf8');
const urls = [...new Set([...xml.matchAll(/<loc>(https?:\/\/[^<]+)<\/loc>/g)].map((m) => m[1]))];
if (urls.length === 0) {
  console.error('IndexNow skipped: zero URLs found in sitemap.xml.');
  process.exit(1);
}

const payload = {
  host: HOST,
  key: INDEXNOW_KEY,
  keyLocation: KEY_LOCATION,
  urlList: urls,
};

console.log(`Submitting ${urls.length} URLs for ${HOST} to IndexNow (${KEY_LOCATION})...`);

try {
  const res = await fetch('https://api.indexnow.org/indexnow', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json; charset=utf-8' },
    body: JSON.stringify(payload),
  });
  const body = await res.text().catch(() => '');
  if (res.status === 200 || res.status === 202) {
    console.log(`IndexNow accepted (${res.status}) for ${urls.length} URLs.`);
    process.exit(0);
  }
  console.warn(`IndexNow returned HTTP ${res.status}: ${body.slice(0, 300)}`);
  // Non-fatal in CI so temporary upstream rate-limits never block site deploys
  if (process.env.INDEXNOW_STRICT === '1') {
    process.exit(1);
  }
} catch (err) {
  console.warn(`IndexNow request failed: ${err?.message || err}`);
  if (process.env.INDEXNOW_STRICT === '1') {
    process.exit(1);
  }
}
