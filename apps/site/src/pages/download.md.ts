import type { APIRoute } from 'astro';
import {
  DOWNLOAD_DATA,
  LATEST_RELEASE_DATE,
  LATEST_RELEASE_PAGE,
  LATEST_TAG,
  LATEST_VERSION,
  MOBILE_STORE_STATUS,
  RELEASE_ASSETS,
  UPDATER_PUBLIC_KEY,
} from '../data/downloads';
import { APP_URL, GITHUB_URL, SITE_URL, SUPPORT_EMAIL } from '../lib/site';

export const GET: APIRoute = ({ site }) => {
  const origin = (site?.origin ?? SITE_URL).replace(/\/+$/, '');
  const en = DOWNLOAD_DATA.en;

  const md = `# Download OarChat — Native Pure Rust Clients (v${LATEST_VERSION})
Canonical: ${origin}/download/
Latest GitHub Release: ${LATEST_RELEASE_PAGE}
Repository (AGPLv3): ${GITHUB_URL}
Support Contact: ${SUPPORT_EMAIL}
Release Tag: ${LATEST_TAG} (${LATEST_RELEASE_DATE})

## Direct Answer · TL;DR
${en.verdict}

## Direct Official Downloads (${LATEST_TAG})
| Platform | Architecture / Target | Format | Size | Direct Download URL |
| --- | --- | --- | --- | --- |
| macOS (Apple Silicon M1–M4) | aarch64 · AppKit Native (macOS 14+) | ${RELEASE_ASSETS['macos-arm64'].format} | ${RELEASE_ASSETS['macos-arm64'].size} | ${RELEASE_ASSETS['macos-arm64'].url} |
| macOS (Intel) | x86_64 · AppKit Native (macOS 14+) | ${RELEASE_ASSETS['macos-x64'].format} | ${RELEASE_ASSETS['macos-x64'].size} | ${RELEASE_ASSETS['macos-x64'].url} |
| macOS (Universal) | Apple Silicon + Intel · AppKit Native (macOS 14+) | ${RELEASE_ASSETS['macos-universal'].format} | ${RELEASE_ASSETS['macos-universal'].size} | ${RELEASE_ASSETS['macos-universal'].url} |
| Windows (x64) | x86_64 · Win32 / Direct2D Native (Win10 1903+/11) | ${RELEASE_ASSETS['windows-x64'].format} | ${RELEASE_ASSETS['windows-x64'].size} | ${RELEASE_ASSETS['windows-x64'].url} |
| Windows (ARM64) | aarch64 · Win32 / Direct2D Native (Win10 1903+/11) | ${RELEASE_ASSETS['windows-arm64'].format} | ${RELEASE_ASSETS['windows-arm64'].size} | ${RELEASE_ASSETS['windows-arm64'].url} |
| Linux (x64) | x86_64 · GTK 4.14+ Native | ${RELEASE_ASSETS['linux-x64'].format} | ${RELEASE_ASSETS['linux-x64'].size} | ${RELEASE_ASSETS['linux-x64'].url} |
| Linux (ARM64) | aarch64 · GTK 4.14+ Native | ${RELEASE_ASSETS['linux-arm64'].format} | ${RELEASE_ASSETS['linux-arm64'].size} | ${RELEASE_ASSETS['linux-arm64'].url} |
| Android (Google Play) | Native Android Views (Android 8.0+ / API 26+) | Google Play | ${MOBILE_STORE_STATUS.googlePlayLive ? 'Live' : 'In Review'} | ${MOBILE_STORE_STATUS.googlePlayLive && MOBILE_STORE_STATUS.googlePlayUrl ? MOBILE_STORE_STATUS.googlePlayUrl : `${origin}/download/#android`} |
| Android (Signed APK) | Official Signed APK (Android 8.0+ / API 26+) | ${RELEASE_ASSETS['android-apk'].format} | ${RELEASE_ASSETS['android-apk'].size} | ${RELEASE_ASSETS['android-apk'].url} |
| iOS & iPadOS | UIKit Native (iOS 15.0+ / iPadOS 15.0+) | App Store | ${MOBILE_STORE_STATUS.iosAppStoreLive ? 'Live' : 'In Review'} | ${MOBILE_STORE_STATUS.iosAppStoreLive && MOBILE_STORE_STATUS.iosAppStoreUrl ? MOBILE_STORE_STATUS.iosAppStoreUrl : `${origin}/download/#ios`} |
| Web Client | Pure Rust WebAssembly (\`longbridge/nsh\`) | Browser (No Install) | ~5.3 MB (br) | ${APP_URL} |
| Self-Hosted Server (AGPLv3) | 2 Containers (Rust + PG 16) | Docker / 1-Line Script | $0 Forever | \`curl -fsSL ${origin}/install.sh | sh\` |

## System Requirements
| Platform | OS Requirement | Native Backend | Idle RAM | Package |
| --- | --- | --- | --- | --- |
${en.requirements.map((r) => `| ${r.platform} | ${r.osVersion} | ${r.nativeBackend} | ${r.idleRam} | ${r.packageFormat} |`).join('\n')}

## Cryptographic Verification & Auto-Updates
- **Ed25519 Auto-Updater Public Key**: \`${UPDATER_PUBLIC_KEY}\`
- **macOS Code Signing**: Apple Developer ID signed and notarized via \`notarytool\`.
- **Self-Hosted Compatibility**: Every official desktop and mobile app connects directly to both OarChat Official Cloud and any AGPLv3 self-hosted server URL.

## Frequently Asked Questions
${en.faqs.map((f) => `### ${f.question}\n${f.answer}`).join('\n\n')}
`;

  return new Response(md, {
    headers: { 'Content-Type': 'text/markdown; charset=utf-8' },
  });
};
