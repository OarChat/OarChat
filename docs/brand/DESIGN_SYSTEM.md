# OarChat Design System — Quiet Precision v5.0 (Tide Slate)

> **Single Source of Truth Index** for OarChat across all 6 Pure Rust native app targets (`macOS`, `Windows`, `Linux`, `iOS`, `Android`, `Web`), the isolated Ops Console, the Astro static website (`apps/site`), and App Store / Google Play brand assets.

---

## 1. Core Principles

1. **Quiet Restraint**: Calm ceramic surfaces, whisper-thin `1px` hairlines, generous negative space, and zero decorative noise (no neon glows, no sticker clutter, no competing accent badges).
2. **Single Primary Focus**: Reserve `palette.brand_surface` (`#2B5B84` light / `#3B6E9C` dark) for **at most one primary CTA** per viewport, modal, or hero section. Secondary and utility actions stay neutral (`secondary` / `soft` / `ghost`).
3. **1:1 Cross-Platform Parity**: Desktop (`shells/desktop_island.rs`) and Mobile (`shells/mobile_hub.rs`) share `>= 92%` Pure Rust UI code driven by one `ViewportProfile` / `ShellSizeClass` signal (`apps/crates/oarchat-ui/src/viewport_profile.rs`: compact touch shell `< 600pt`, desktop sidebar drawer `< 900pt`; native desktop windows never drop into `mobile_hub_shell`). Mobile is touch-native (`>= 44pt` targets, full-width grouped rows with `ChevronRight`), never shrunk desktop.
4. **Legibility First**: Body copy strictly meets WCAG AAA (`>= 15:1` Light, `>= 14.1:1` Dark); brand buttons and semantic diff/alert text meet WCAG AA+ (`>= 4.5:1`–`7.0:1`), verified in unit tests.
5. **Editorial Clarity Without Sacrificing SEO/GEO**: On `apps/site`, keep human-facing layouts airy, scannable, and illustration-led while preserving 100% crawlable static SSR HTML, `<details>` progressive disclosures, JSON-LD `@graph`, `.md` twin routes, and `llms.txt` / `llms-full.txt`.

---

## 2. Brand Marks & App Icon (`docs/brand/`)

| Asset | File | Usage |
| :--- | :--- | :--- |
| **App Icon (Carbon Squircle)** | `docs/brand/oarchat-app-icon.svg` | OS launcher icon, store mastheads, favicon (`#242422 → #10100F` carbon gradient, `rx=228`, white twin-oar mark) |
| **Twin-Oar Brand Mark** | `docs/brand/oarchat-mark.svg`, `oarchat-mark-slate.svg`, `oarchat-mark-ink.svg`, `oarchat-mark-paper.svg` | Inline brand signifier, minimal lockups, monochrome watermarks |
| **Wordmark Lockups** | `docs/brand/oarchat-lockup-light.svg`, `oarchat-lockup-dark.svg` | README, documentation headers, press & social banners |

---

## 3. Color System (`apps/crates/oarchat-theme/src/palette.rs`)

> **Mechanical Rule (`oarchat-design-guard`)**: Hardcoded hex or `rgba(...)` colors are forbidden outside `oarchat-theme`. All client views must consume `TideAdaptivePalette`.

| Token | Alabaster Light (温润浅色) | Obsidian Dark (护眼深色) | Usage |
| :--- | :--- | :--- | :--- |
| `canvas` / `rail_bg` | `#F2F1ED` (Site `#F7F6F3`) | `#0C0D0F` | App background, mobile root tabs, desktop rail |
| `surface` / `paper` | `#FFFFFF` | `#131417` | Primary floating islands, cards, chat stream |
| `subtle` / `paper3` | `#F7F6F3` | `#1D2027` | Subtle hover fills, icon tiles, quoted cards |
| `well` / `paper4` | `#EAE8E2` | `#232730` | Search pills, segmented tracks, inactive switches |
| `sheet_bg` | `#FAF9F6` | `#16181D` | Modal sheets, dialogs, code/card headers |
| `ink` | `#141413` (`>= 15:1`) | `#ECEBE8` (`>= 14.1:1`) | Primary headings, chat body, active labels |
| `ink2` | `#555450` (`>= 7:1`) | `#A6A5A0` (`>= 7:1`) | Subtitles, secondary body, muted icons |
| `ink3` / `ink4` | `#8A8883` / `#BCB9B2` | `#74736E` / `#4A4945` | Timestamps, placeholders, disabled states, chevrons |
| `line` / `line_strong` | `rgba(20,20,19, 0.075 / 0.133)` | `rgba(255,255,255, 0.08 / 0.14)` | Crisp `1px` hairlines and card borders |
| `brand_surface` | `#2B5B84` (Deep `#214869`) | `#3B6E9C` (Deep `#2E5880`) | Primary CTA fill, active badge pill, active switch |
| `accent` | `#2B5B84` | `#6EA8DC` | Links, focus borders (`selection_border`), thread counts |
| `green` / `amber` / `purple` / `red` | `#16A34A` / `#D97706` / `#7C3AED` / `#DC2626` | `#34D399` / `#FBBF24` / `#A78BFA` / `#F87171` | Presence, Focus/Draft/Mention, file badges, danger |

---

## 4. Typography, Spacing & Radius

Full specification: **[docs/brand/TYPOGRAPHY_STANDARD.md](TYPOGRAPHY_STANDARD.md)**

Sources: `apps/crates/oarchat-theme/src/typography.rs`, `radius.rs`, `apps/oarchat/assets/fonts/`, `apps/site/src/styles/quiet-precision.css`

- **Hierarchy & Divider Restraint**: Establish structure with proximity first (`4px` intra-group, `20–24px` inter-group, asymmetric heading margins `top >= 2× bottom`) rather than stacking size + bold + color + decorative dividers. Reserve `1px` `P::line()` hairlines strictly for intentional structural boundaries (destructive menu separation, grouped card rows, app chrome edges).
- **Font Stack**:
  - UI & Body: `'Inter'` (`Inter-Variable.ttf` / `inter-latin-var.woff2` + `tabular-nums` for all aligned/ticking numerals) + system CJK (`PingFang SC` / `Microsoft YaHei UI` / `NotoSansSC-LinuxFallback`).
  - Code & Metrics: `'IBM Plex Mono'` (`400` / `500` / `600`), scaled to `~88%` (`0.88em`) when rendered as inline code inside proportional prose.
- **High-Density Type Scale (with explicit pixel line heights)**:
  - `DISPLAY`: `22pt / 28px` | `TITLE_LG`: `18pt / 24px` | `TITLE`: `16pt / 22px`
  - `CHAT_BODY_MOBILE`: `16pt / 24px` | `CHAT_BODY_DESKTOP`: `15pt / 23px`
  - `BODY_MOBILE`: `15pt / 22px` | `BODY_DESKTOP`: `14pt / 20px` | `SUBHEAD`: `13pt / 18px` | `CAPTION`: `12pt / 17px` | `MICRO`: `11pt / 15px`
  - Starter UI backbone: `11 / 13 / 14 / 15pt`; dynamic accessibility text scaling `90%–130%` (verified at `320px` narrow width).
- **Measure, Wrapping & CJK+Latin**: Keep long-form prose to `640–680px` (`65ch` Latin / `40ic` CJK; tables/code/media may expand wider), tighten tracking/leading on display headlines (`-0.025em` to `-0.036em`, `1.1–1.2×`), open tracking on uppercase micro eyebrows (`+0.06em`–`+0.09em`), bind value+unit pairs with `\u{00A0}` / `&nbsp;`, and use `text-wrap: balance` (headings), `text-wrap: pretty` (prose), `text-autospace: normal`, and metric-matched `@font-face` fallbacks on web surfaces.
- **Spacing Grid**: Strict 4pt cadence (`4 / 8 / 12 / 16 / 20 / 24`).
- **Corner Radii (`TideRadius`)**: `XS = 6pt`, `SM = 8pt`, `MD = 10pt`, `LG = 14pt`, `FULL = 999pt`. Always maintain concentric corner math (`outer_r = inner_r + padding`).

---

## 5. Surfaces, Elevation & Liquid Glass

Sources: `apps/crates/oarchat-theme/src/elevation.rs`, `liquid_glass.rs`

- **Desktop Floating Island**: `14pt` radius ceramic islands (`surface`) resting on `canvas` (`#F2F1ED` / `#0C0D0F`) with soft ambient shadows (`island_shadows`), never heavy black drop shadows.
- **Mobile Liquid Glass 4-Tab Capsule Dock**: Floating `28pt`-radius translucent capsule (`blur_sigma = 22.0`, WGSL backdrop shader, luminous top specular rim) with sliding active glass lens and Tide Slate unread pills.
- **Selected Media / Emoji Tiles**: Ceramic `surface` + `1.5px` `selection_border` (Tide Slate)—never solid dark fills that swallow color graphics.

---

## 6. Motion & Accessibility (`apps/crates/oarchat-theme/src/motion.rs`)

- **Durations (`TideMotion`)**: Restrained `110–240ms` ladder (`HOVER_BAR 110ms`, `MICRO 120ms`, `POPOVER 130ms`, `SURFACE 140ms`, `DIALOG/CONTROL 160ms`, `DRAWER/TOAST 180ms`, `DOCK 220ms`, `SHEET 240ms`).
- **Curves & Springs**: `easeOutCubic [0.33, 1.0, 0.68, 1.0]`, `easeOutQuint [0.22, 1.0, 0.36, 1.0]`, critically damped springs (`damping >= 0.90`, zero cartoonish overshoot).
- **Reduced Motion**: `TideMotion::duration(ms, reduce_motion)` strictly returns `0ms` when `reduce_motion` is active.

---

## 7. Components, Chrome, Icons & Preset Avatars

- **Icons (`apps/crates/oarchat-ui/src/icons.rs`)**: Unified `TideIcon` Lucide-style stroke icons (`stroke-width: 1.55`, `round` cap/join).
- **Dialogs vs Bottom Sheets**: Centered `OarChatDialog` (direct fade, no keyboard slide jump) for forms, edits, inspectors, and destructive confirmations (`OarChatConfirmDialog(destructive = true)` with Cancel autofocus). Reserve `OarChatModalSheet` for bottom action menus, pickers, and custom status. Isolate destructive menu items with `divider_before: true`.
- **Toast Restraint (`ops_toast.rs`, `toast.rs`)**: Never toast auto-saving toggles, sort changes, or radios. Reserve `TideToast` (`Success` / `Info` / `Warning` / `Error`) for explicit user actions and errors.
- **Desktop Window Chrome (`viewport_profile.rs`)**: macOS uses `TitleBarStyle::Hidden` with native traffic lights (`9..69 × 9..23`); Windows/Linux use `TitleBarStyle::Hidden` + `controls: app` self-drawn `138×32` caption buttons.
- **Preset Avatars (`preset_avatars.rs`)**: Direction B ("暖陶极简人物") `100×100` pure-vector portraits on muted mineral pastel tiles.

---

## 8. Editorial Illustration & Store Artwork

Full specification: **[docs/brand/ILLUSTRATION_STANDARD.md](ILLUSTRATION_STANDARD.md)**

- **Canonical Style**: **Notion × Anthropic inspired calm monoline editorial ink illustrations** with uniform stroke weight, unified teammate cast, zero embedded text, dual-theme flat palettes (`#F4F3EE` Alabaster Light / `#0D0F14` Obsidian Dark), and seamless flood-filled transparent RGBA exteriors.
- **Usage Boundary**:
  - **Editorial Spot Illustrations** (Hero, value pillars, security, onboarding, empty states, store galleries): Always use monoline editorial ink illustrations (`apps/site/public/illustrations/` & `docs/store/appstore/assets/`).
  - **Data Visuals** (RAM/Startup/Switch benchmark bars, ROI calculator sliders): Clean flat tabular bar charts and numbers only—never decorative schematic box-and-wire diagrams or floating sticker soup.
- **Store Listings**: `1320 × 2868 px` (App Store 6.9" iPhone Dynamic Island) and `1080 × 1920 px` (Google Play 9:16 punch-hole Android flagship), 24-bit `RGB` PNG without alpha, Light → Dark → Light → Dark → Light rhythm, zero competitor names or off-app pricing.

---

## 9. Official Website (`apps/site`) Editorial & SEO/GEO Standard

- **Visual Rhythm**: Generous vertical whitespace (`80–96px` section bands), crisp 2-line headlines, 1–2 sentence scannable copy (`<= 680px` reading measure), zero box-in-box nesting, and dual-theme monoline illustrations that switch seamlessly between Light and Dark mode.
- **100% SEO & GEO Preservation**:
  - Heavy reference tables (4-tier pricing specs, raw benchmark datasets, secondary trade-off notes) and FAQ answers live in **native semantic SSR `<details>` disclosures**—visually serene for human visitors while remaining 100% indexable by Googlebot, OAI-SearchBot, ClaudeBot, and PerplexityBot.
  - Preserve every canonical English public HTML route (legacy `/zh/*` paths 301-redirect in `functions/_middleware.js`), all `6` `noindex` auth handoff routes (`/invite`, `/verify`, `/magic-link`, `/reset`, `/oauth`, `/sso`), 1:1 Markdown twins (`*.md`), `llms.txt`, `llms-full.txt`, `sitemap.xml`, `robots.txt`, `rss.xml`, `.well-known/*` AgentReady manifests, `openapi.json`, `api/catalog.json`, JSON-LD `@graph` + `speakable`, and WebMCP registration.

---

## 10. Automated Enforcement & Verification

| Gate | Command | What It Enforces |
| :--- | :--- | :--- |
| **Static Design Guard** | `cargo test -p oarchat-design-guard` | Zero hardcoded colors, zero inline locale branches/raw CJK, Pure Rust purity, Ops Console isolation, iOS bounce opt-out |
| **Token & Contrast Tests** | `cargo test --manifest-path apps/Cargo.toml -p oarchat-theme` | WCAG AAA/AA+ contrast ratios, motion ordering, `reduce_motion = 0ms`, typography scale |
| **Visual Pixel Baselines** | `make visual-check` | 11 live NSH Retina PNG baselines (`tests/visual_baselines/BASELINE_INVENTORY.md`) |
| **Website SEO/GEO/AgentReady** | `make site-build` | Astro SSG build + `apps/site/scripts/verify-seo.mjs` + `cargo run -p xtask -- verify-seo` |
