# OarChat Quiet Precision v5.0 — Typography Standard

> **Scope**: All 6 Pure Rust `longbridge/nsh` client targets (`macOS`, `Windows`, `Linux`, `iOS`, `Android`, `Web`), the isolated Web Ops Console (`apps/ops_console`), the Astro static website (`apps/site`), Markdown / E2EE Notebook reading surfaces, and App Store / Google Play / installer artwork.
> **Canonical Sources**: Aligned 1:1 with `apps/crates/oarchat-theme/src/typography.rs`, `apps/crates/oarchat-ui/src/viewport_profile.rs`, `apps/crates/oarchat-ui/src/fonts.rs`, `apps/site/src/styles/quiet-precision.css`, and `docs/brand/DESIGN_SYSTEM.md`.
> **Foundational Reference**: Adapted from Cuvii's *Notes — Typography* (`cuvii.dev/notes/zh/typography/`), Oliver Reichenstein (*Web Design is 95% Typography*), Matthew Butterick (*Practical Typography*), W3C *CLREQ* (*Requirements for Chinese Text Layout*), and Nikita Prokopov (*Font size is useless; let's fix it*).

---

## 1. Core Philosophy: Structure Before Reading

Typography is **information delivery and attention allocation** first, visual style second.

- **Squint Test (Typographic Color & Block Density)**: If a screen is blurred or zoomed out until individual letterforms disappear, a reader must still immediately tell headings from body prose, see where each new section begins, and distinguish dense paragraphs (even medium gray), airy lists (lighter right-hand whitespace), and section pauses (wide vertical breathing room).
- **Restraint Over Stacked Styling**: Size, weight, ink tone, indentation, position, and spacing are all tools for hierarchy—**never stack all of them at once**. When every label is simultaneously oversized, bold, tinted, and boxed, nothing has emphasis.
- **Legibility Floor**: Preserve WCAG AAA contrast for body ink (`>= 15:1` Alabaster Light `#141413`, `>= 14.1:1` Obsidian Dark `#ECEBE8`) and verify every native screen at `320px` width under `90%–130%` dynamic text scaling (`TideTypography::scaled`).

---

## 2. Hierarchy, Proximity & Divider Restraint

Related items belong close together; unrelated groups belong visibly apart (**Proximity / 内紧外松**).

### 2.1 Spacing-First Hierarchy
- **Asymmetric Heading Margins**: Always tighten space **below** a heading (attaching it to its content) and widen space **above** it (separating it from the previous section), targeting at least a **2:1 to 3.5:1 top-to-bottom ratio**:
  - Long-form / Notebook / Website prose headings: e.g. `20–24px` top / `6–8px` bottom (`H4` can even share `15px` body size + `600` weight and still read unmistakably as a subheading purely via `22px` top vs `6px` bottom).
  - Compact chat Markdown headings (`message_stream.rs`): keep top padding strictly larger than bottom padding (`>= 2×` ratio, e.g. `12–16px` top / `4–6px` bottom for H1–H2, `8–10px` top / `2–4px` bottom for H3–H4).
- **Settings & Form Grouping**: Pair each label tightly with its helper description (`4px` intra-group) and separate sibling items generously (`20–24px` inter-group on free-standing layouts, or inside calm grouped ceramic cards with clear vertical section gaps).

### 2.2 Anti-Slop Divider Policy
Unnecessary horizontal rules between every item are visual clutter (classic AI-generated UI slop).

- **Default to Whitespace, Not Lines**: Never insert `ui_divider()`, `<hr>`, or `border-bottom` between stacked headings, paragraphs, or freestanding settings when `4px` vs `20–24px` spacing already makes ownership obvious.
- **Permitted Structural `1px` Hairlines (`P::line()` / `var(--line)`)**:
  1. Explicit destructive separation in menus (`ContextMenuAction { danger: true, divider_before: true, .. }`).
  2. Crisp `1px` inset separators between sibling `settings_row` items *inside* a single rounded ceramic settings card (`R::LG`) where rows share a compact `44–48pt` touch rhythm.
  3. Major architectural boundaries (app chrome header/rail edges, table headers, website `.band-ruled` chapter transitions).

---

## 3. Measure, Line Height, Tracking & Typographic Color

### 3.1 Reading Measure (Line Length)
Overly wide lines force long horizontal eye sweeps back to the left edge, causing line-skipping and re-reading.

| Context | Target Measure | CSS / NSH Rule |
| :--- | :--- | :--- |
| **English / Latin Prose** | 2–3 lowercase alphabets (`a–z`), ~45–75 chars (`450–660px` at `16px` Inter) | Web CSS: `max-width: 65ch` (`45ch–65ch` optimal). |
| **CJK Prose** | ~35–42 ideographs (`~640px` at `16px`) | Web CSS: `max-width: 40ic` (scales proportionally with `font-size`, e.g. `800px` at `20px`). |
| **Bilingual / Mixed Long-Form** (Notebook, Guides, Legal, Docs) | `640–680px` prose column | Constrain paragraph text blocks to `640–680px` while allowing **tables, code blocks, charts, and media** to break out wider (up to `860–960px` canvas). |
| **Chat Stream** | Fluid within active island, comfortable desktop scan width | Desktop chat messages in ultra-wide windows should avoid unbounded wall-to-wall prose runs; keep generous horizontal padding and clear avatar gutters. |

### 3.2 Line Height (Leading)
Line height is baseline-to-baseline distance and must co-vary with both **measure** and **font size**.

- **Wider Measure → Looser Leading**: When a column widens, increase line height so the eye tracks cleanly back to the next line.
- **Larger Size → Tighter Ratio**: Never apply one flat `1.5×` multiplier to both body copy and display headlines. `1.5×–1.65×` reads comfortably for `14–16px` body text, while `32–48px` display headlines drift apart at `1.5×` and must tighten to **`1.10×–1.20×`**.
- **Descender Clipping Guard**: Latin descenders (`g`, `y`, `p`, `q`, `j`) extend below the baseline. Any element with `overflow_hidden()` / `overflow: hidden` or single-line truncation **must** provide sufficient `line_height(px(...))` (`>= size + 4px` for UI controls, `>= size * 1.25` for multi-line clamped copy) so descenders are never sliced off.
- **Explicit Pixel Line Heights in NSH**: Always set explicit pixel `.line_height(px(...))` paired with `TideTypography::scaled_line_height(...)` on NSH text nodes (never rely on implicit engine defaults that vary across OS text shapers).

### 3.3 Tracking (`letter-spacing`) & Kerning
- **Optical Tracking Ladder**: Letter gaps appear wider as font size grows and tighter in small all-caps labels.

| Role | Size Range | Tracking Target | NSH API / CSS |
| :--- | :--- | :--- | :--- |
| **Hero / Display Headlines** | `30–56px` | **`-0.03em` to `-0.038em`** (`-0.025em` CJK) | CSS `letter-spacing: -0.03em` |
| **Section / Modal Titles** | `18–26px` | **`-0.02em` to `-0.025em`** | NSH `.letter_spacing(px(-0.4))` / CSS `-0.022em` |
| **Dense Body (`15px` Inter)** | `14–16px` | **`0em` to `-0.011em`** (Latin; keep `0` for pure CJK) | Default `0` or subtle `-0.011em` on Latin-dominant dense UI |
| **Standard UI Labels** | `12–14px` | **`0em`** | Default |
| **Uppercase Eyebrows / Micro Tags** | `10–12px` ALL-CAPS | **`+0.06em` to `+0.09em`** | NSH `.letter_spacing(px(0.8))` / CSS `0.08em` |

- **Tracking vs Kerning**: Use `letter-spacing` only for uniform scale-driven adjustments (display tightening, all-caps loosening). Leave glyph-pair kerning (`AV`, `To`, `AWAY`) to OpenType font metrics (`font-kerning: normal` default); never override kerning manually with spans except for bespoke static SVG lockups.

### 3.4 Typographic Color, Variable Weights & Font Smoothing
- **Tuning Visual Darkness Without Changing Hex**: If a body block feels visually heavy even with the right ink token, loosen line height slightly, widen tracking slightly, or reduce weight before weakening ink contrast.
- **Continuous Variable Weights**: Both `apps/oarchat` (`Inter-Variable.ttf`) and `apps/site` / `apps/ops_console` (`inter-latin-var.woff2`) ship **Inter Variable**, and `nsh-core` defines `FontWeight(pub u16)` directly.
  - Standard semantic weights: `NORMAL (400)` for body prose, `MEDIUM (500)` for interactive labels/buttons/row titles, `SEMIBOLD (600)` for headings/senders/badges, `BOLD (700)` sparingly for Markdown `**strong**` or KPI hero figures.
  - When `400` feels too thin on dark/HiDPI prose and `500` feels too heavy, intermediate variable weights (e.g. `FontWeight(450)` — Linear's `15px / 450 / 1.60 / -0.011em` pattern) are permitted for calibrated prose presets, verified in both Alabaster Light and Obsidian Dark.
- **macOS Web Smoothing**: On `apps/site`, `-webkit-font-smoothing: antialiased; -moz-osx-font-smoothing: grayscale;` is enabled globally to prevent overly heavy subpixel strokes on macOS dark mode. Keep body ink contrast high (`>= 14.1:1`) to compensate for the slightly lighter stroke weight.

---

## 4. Paragraph Layout, Wrapping & Line Breaks

### 4.1 Alignment & Rag Hygiene
- **Default to Left-Aligned (Ragged-Right)**: Never use `text-align: justify` in responsive UI or web prose—greedy line-by-line justification creates glaring whitespace "rivers" (when one line has huge word gaps, the root cause is usually the *previous* line pulling one word too many).
- **Avoid Awkward Rags & Runts (孤字)**: A single short word stranded on the last line of a heading or paragraph weakens visual balance.

### 4.2 CSS Wrapping Rules (`apps/site` & Web Views)
- **Standard Headings (`h1`–`h3`, card titles, empty-state titles)**: Apply **`text-wrap: balance`** so 2–3 line headings distribute evenly without a lone trailing word.
- **Prose Paragraphs (`p`, descriptions, callouts, FAQ answers)**: Apply **`text-wrap: pretty`** to reduce single-word runts on the final line.
- **Hero / Landing Display Headlines**: Do **not** blindly force equal line lengths on marketing hero headlines—prefer **semantic phrase breaks** (keeping a clause intact on one line even if two lines differ in length).
- **Keep Phrases & Value+Unit Pairs Together**:
  - Prefer non-breaking space (`&nbsp;` / `\u{00A0}`) over hard `<br>` when two tokens must stay on one line across arbitrary viewport widths.
  - **Mandatory NBSP Rule (Native + Web + i18n)**: Always join numeric values with their unit via `\u{00A0}` (e.g. `128\u{00A0}GB`, `42\u{00A0}ms`, `16\u{00A0}MB`, `100\u{00A0}%` where spaced) so a unit never wraps alone onto the next line.

---

## 5. Typeface Selection & Optical Size Calibration

### 5.1 Canonical OarChat Font Stack
Never judge a UI typeface from oversized hero specimen posters—evaluate paragraph density, multi-level hierarchy, and small-size legibility (`I / l / 1`, `rn` vs `m`).

| Role | Native NSH (`apps/oarchat`) | Web (`apps/site` & `apps/ops_console`) | Purpose |
| :--- | :--- | :--- | :--- |
| **UI & Prose (`SANS`)** | `Inter` (`Inter-Variable.ttf`, `TideFontFamilies::SANS`) + OS CJK (`PingFang SC` / `Microsoft YaHei UI` / `NotoSansSC-LinuxFallback`) | `'Inter', -apple-system, BlinkMacSystemFont, 'PingFang SC', 'Hiragino Sans', 'Microsoft YaHei UI', 'Noto Sans CJK SC', sans-serif` | All interface chrome, chat streams, Notebook prose, headings |
| **Code & Metrics (`MONO`)** | `IBM Plex Mono` (`400/500/600`, `TideFontFamilies::MONO`) | `'IBM Plex Mono', 'SF Mono', Menlo, Consolas, 'Cascadia Mono', monospace` | Code blocks, inline code, shortcuts (`kbd`), API keys, commit hashes, version numbers, logs |
| **Editorial Pull Quotes** (Site only) | N/A | `'Georgia', 'Songti SC', 'Noto Serif SC', serif` (`.serif-quote`) | Reserved strictly for rare long-form editorial pull quotes |

### 5.2 Tabular Numerals (`tabular-nums`)
Proportional digits jitter horizontally when values tick or align vertically in columns.
- **Always apply** `.tabular_nums()` (NSH) or `font-variant-numeric: tabular-nums` / `.tabular` (Web) on:
  - Timestamps (`13:42`, message & search timestamps), unread badges, reaction counts, thread reply counts, pagination counts, file sizes, download progress, pricing numbers, Benchmark/Pulse/Beacon KPI tables, and Ops Console metrics.
- Prefer `Inter` + `tabular_nums` for UI numbers rather than switching the whole string to `MONO` unless monospace glyph semantics (code/IDs/keys) are intended.

### 5.3 Optical Size & Inline Code Scaling
`font-size: 16px` only sets the invisible **em square**, not visible letter height. Visual size is driven primarily by **x-height** (at `16px`, Inter has a large `~8.7px` / `55%` x-height vs serif faces like Newsreader at `~7.1px`) and character advance width.

- **Inline Code Rule**: Monospace glyphs (`IBM Plex Mono`) are significantly wider and visually heavier than `Inter` at the same nominal `px` size. Always scale inline `code` down to **`~0.875×` (88%)** of surrounding body text:
  - `16px` body → **`14px`** inline code
  - `15px` body → **`13px–13.5px`** inline code
  - `14px` body → **`12px–12.5px`** inline code
  - CSS: `.inline-code, p code, li code { font-size: 0.88em; }`
  - NSH Markdown / Composer: standardize on `(body_size * 0.88).max(11.5)` rather than mixing ad-hoc `0.90` vs `bs - 1.5` offsets.

---

## 6. CJK + Latin Mixed Typesetting (中英混排)

OarChat is natively bilingual (`zh-CN` / `en`) across the client and serves CJK-capable user content everywhere.

### 6.1 Optical Balance Between CJK & Latin
Independently designed Latin and CJK typefaces rarely share identical visual height or stroke density at the same nominal `font-size`.
- `Inter` (high `55%` x-height) pairs much better with `PingFang SC` / `Noto Sans SC` than low-x-height neo-grotesques or serifs, minimizing the "shrunken Latin" effect.
- Avoid introducing low-x-height Latin fonts into bilingual UI without explicit `size-adjust` calibration.

### 6.2 CJK–Latin / Digit Spacing
Per W3C *CLREQ* and Japanese *shibuaki* (四分アキ), spacing between Han ideographs and adjacent Latin letters/digits should be subtle—**at most `1/4` of a full-width ideograph** (`~0.125em–0.25em`).
- **Web (`apps/site`, Web views, Support Widget)**: Enable progressive enhancement **`text-autospace: normal`** on root/prose containers (supported in Chrome 140+, Safari 18.4+, Firefox 145+, safely ignored by older engines) so browser shaping inserts calibrated optical space without polluting clipboard text.
- **Native NSH & `oarchat-i18n` Copy**: Until NSH text shaping applies automatic script-boundary spacing across all 6 backends, follow one consistent convention in `apps/crates/oarchat-i18n`:
  - Keep a single half-width space between CJK and Latin/digits in UI strings (`已导出 3 个 PNG 文件`), **except** immediately adjacent to full-width CJK punctuation (`，。：！？（）「」`).
  - Never insert spaces around full-width punctuation.

### 6.3 Optical Centering With Trailing Full-Width Punctuation
Full-width Chinese periods (`。`), exclamation marks (`！`), and closing brackets occupy a full ideograph box with >50% empty space on the right.
- **In centered titles, empty states, and store-slide headlines**: Omit trailing `。` on short centered headings. If a fixed centered marketing headline intentionally ends with a full-width period, apply **`-0.5em` optical centering compensation** (excluding the trailing period from the centered box) so the text does not drift visibly left.

### 6.4 Chinese Line Breaking & Word Protection
Unlike English (which breaks at spaces), CJK breaks between almost any two characters, easily splitting two-character words across lines.
- **Dynamic Content (chat messages, lists, user-generated notes)**: Leave default breaking intact—never spam `nowrap` on dynamic copy, which creates huge ragged gaps on narrow mobile screens.
- **Fixed Marketing / Store / Onboarding Copy**: Audit at wide, medium, and narrow breakpoints **from first line to last**, wrapping only specific split words in `white-space: nowrap` (fixing an earlier word often resolves downstream splits automatically).
- **Values + Units**: Always bind with `\u{00A0}` (`128\u{00A0}GB`, `3\u{00A0}天`, `24\u{00A0}h`).

---

## 7. Type Scale Architecture (High-Density Craft Scale)

Dense productivity tools (like Craft Agents and Linear) cannot rely on coarse `12 / 14 / 16px` web scales—fine `1px` steps between `11px` and `16px` create calm, unmistakable hierarchy without shouting.

### 7.1 Native Client & Ops Console (`TideTypography`)
Source of truth: `apps/crates/oarchat-theme/src/typography.rs` and `apps/crates/oarchat-ui/src/viewport_profile.rs`.

| Token | Size (`pt`) | Target Line Height (`px`) | Weight | Tracking | Canonical Usage |
| :--- | :---: | :---: | :---: | :---: | :--- |
| `DISPLAY` | `22.0` | `28.0` (`1.27×`) | `SEMIBOLD (600)` | `-0.4px` | Onboarding/empty hero, KPI hero values, Notebook mobile title |
| `TITLE_LG` | `18.0` | `24.0` (`1.33×`) | `SEMIBOLD (600)` | `-0.3px` | Modal/sheet primary title, workspace header, section H1 |
| `TITLE` | `16.0` | `22.0` (`1.38×`) | `SEMIBOLD (600)` | `-0.2px` | Panel/card header, channel header, dialog title |
| `CHAT_BODY_MOBILE` | `16.0` | `24.0` (`1.50×`) | `NORMAL (400)` | `0` | Touch phone chat message prose (`15.5pt` on Pad) |
| `CHAT_BODY_DESKTOP` | `15.0` | `23.0` (`1.53×`) | `NORMAL (400)` | `0` | Desktop chat message prose, Notebook body |
| `BODY_MOBILE` | `15.0` | `22.0` (`1.47×`) | `NORMAL` / `MEDIUM` | `0` | Mobile UI labels, settings row titles, inputs |
| `BODY_DESKTOP` | `14.0` | `20.0` (`1.43×`) | `NORMAL` / `MEDIUM` | `0` | Desktop UI labels, sidebar items, settings rows, buttons |
| `SUBHEAD` | `13.0` | `18.0` (`1.38×`) | `NORMAL` / `MEDIUM` | `0` | Compact secondary rows, tool/audit entries, inline code (`15pt` body), metadata values |
| `CAPTION` | `12.0` | `17.0` (`1.42×`) | `NORMAL` / `SEMIBOLD` | `0` | Timestamps (`tabular_nums`), helper subtitles, filenames, section labels, chips |
| `MICRO` | `11.0` | `15.0` (`1.36×`) | `MEDIUM` / `SEMIBOLD` | `+0.6px` (ALL-CAPS) | Micro badges, uppercase section eyebrows, keyboard shortcut hints, status tags |

> **Sub-`11pt` Rule**: Avoid text smaller than `11pt` (`MICRO`). Sizes `9–10.5pt` are strictly restricted to compact numeric unread counters (`.tabular_nums()`) or compact 2–3 letter monospace badges (`BOT`, `GET`, `ESC`) with high contrast and explicit pixel line height.
> **Starter Skeleton for New Views**: Build every new dense UI screen first with the **4-step backbone** — `11pt (MICRO)` · `13pt (SUBHEAD)` · `14pt (BODY_DESKTOP)` · `15pt (CHAT_BODY_DESKTOP / BODY_MOBILE)` — then tune line height and spacing before reaching for larger sizes or extra weights.

### 7.2 Official Website (`apps/site`) Editorial Scale
- **Hero H1**: `clamp(2rem, 4.2vw, 3.1rem)`, `line-height: 1.10–1.13`, `letter-spacing: -0.036em`, semantic phrase breaks.
- **Section H2**: `clamp(25px, 3.1vw, 36px)`, `line-height: 1.18`, `letter-spacing: -0.034em`, `text-wrap: balance`.
- **Card / Sub-Section H3**: `18–20px`, `line-height: 1.30`, `letter-spacing: -0.022em`, `text-wrap: balance`.
- **Body Prose**: `15.5–16px`, `line-height: 1.65–1.68`, measure `max-width: 65ch` (`~640–660px`), `text-wrap: pretty`.
- **Uppercase Eyebrow**: `11–12px`, `font-weight: 600–700`, `letter-spacing: 0.06em–0.09em`.
- **Inline Code**: `0.88em` (`IBM Plex Mono`).

---

## 8. Font Loading, Subsetting & Zero-CLS Delivery

### 8.1 Preventing FOUT Layout Shifts (CLS)
When `font-display: swap` replaces a system fallback font with a web font, even a few pixels of width difference can re-wrap a heading from 2 lines to 1 and shift the entire page vertically.
- **Calibrated Fallback `@font-face` (`apps/site` & Web entrypoints)**: Declare a metric-matched fallback face (`'Inter Fallback'` backed by `local('Arial')` / `local('Helvetica Neue')`) using `size-adjust`, `ascent-override`, and `descent-override` (noting older Safari only honors `size-adjust`, which still prevents most horizontal re-wrapping).
- **Preload Critical Primary Slice**: Preload `inter-latin-var.woff2` (`as="font" type="font/woff2" crossorigin`) on landing pages where above-the-fold hero typography renders immediately.

### 8.2 Subsetting, `unicode-range` & CJK Payload Hygiene
- **Latin Web Fonts (`apps/site` & `apps/ops_console`)**: Keep `Inter` split into `inter-latin-var.woff2` (`~65 KB`, primary Latin range) and `inter-ext-var.woff2` (`~136 KB`, extended Latin/Cyrillic/Greek) via `unicode-range` so standard English pages never download extended slices.
- **Zero CJK Web Font Bloat**: CJK web fonts weigh several megabytes. Rely on native OS CJK stacks (`PingFang SC`, `Microsoft YaHei UI`, `Noto Sans CJK SC`) on web targets; if a static marketing page ever needs a custom display CJK face, subset strictly to the exact characters used on that page.
- **Single-Character Slice Trap**: Even **one** CJK character (such as a `中` language-switcher label on an English page) will trigger downloading an entire CJK webfont slice if it inherits a webfont family. Always assign system fonts or render such single-glyph UI markers as SVG.
- **Native App Font Registration (`apps/crates/oarchat-ui/src/fonts.rs`)**: Register `Inter-Variable.ttf` and `IBMPlexMono-{Regular,Medium,SemiBold}.ttf` once via `register_oarchat_fonts()` at startup; keep `NotoSansSC-LinuxFallback.ttf` strictly scoped to Linux fallback so macOS/Windows/iOS/Android/Web bundles never carry unnecessary CJK weight.

---

## 9. OarChat Current-State Gap Audit & Adoption Checklist

> Audited against the current repository before modifying business code. Track these concrete gaps incrementally in follow-up PRs (each scoped to its own crate/target per `AGENTS.md`).

| Priority | Surface / File | Observed Current State | Target Alignment With This Standard |
| :---: | :--- | :--- | :--- |
| **P1** | `apps/crates/oarchat-views/src/notebook_view/blocks.rs` | `NOTEBOOK_DESKTOP_CANVAS_MAX_W = 960.0` (`TABLET = 860.0`) applies directly to prose paragraphs, stretching long-form text past ~90–110 Latin chars / ~60 CJK chars per line. | Constrain prose blocks (paragraphs, headings, blockquotes, lists) to **`640–680px`** readable measure while letting tables, code cards, and media expand up to the `960px` canvas. |
| **P1** | `apps/crates/oarchat-views/src/message_stream.rs` (`MarkdownBlock::Heading`) | Heading top/bottom margins are nearly symmetric (`pt: 6 / pb: 4` for H1, `5 / 3` for H2, `4 / 2` for H3), weakening section proximity cues in multi-section messages. | Increase top-to-bottom asymmetry to `>= 2:1` (e.g. H1 `14/4`, H2 `12/4`, H3 `8/2`, H4 `6/2`) so headings visibly attach to their following block. |
| **P1** | `apps/crates/oarchat-i18n/src/formatters.rs` (`format_bytes`) | Joins number and unit with regular ASCII spaces (`format!("{bytes} B")`, `"{:.1} MB"`), allowing units to orphan onto a new line in narrow columns. | Switch value-unit separator to NBSP (`\u{00A0}`) in `format_bytes` and any new metric/unit formatters. |
| **P1** | `apps/site/src/styles/quiet-precision.css` | Self-hosts `Inter` (`font-display: swap`, `unicode-range` split) without calibrated `@font-face` fallback overrides (`size-adjust` / `ascent-override` / `descent-override`). | Add an `'Inter Fallback'` `@font-face` with metric overrides immediately after `'Inter'` in `--font-sans` to eliminate font-swap CLS. |
| **P2** | `apps/crates/oarchat-theme/src/typography.rs` | Locks font sizes and chat line heights only; lacks canonical UI line-height constants, tracking constants, and `INLINE_CODE_RATIO`. | Add explicit line-height constants (`DISPLAY_LH`, `TITLE_LH`, `BODY_DESKTOP_LH`, etc.), tracking constants (`TRACKING_DISPLAY`, `TRACKING_EYEBROW`), and `INLINE_CODE_RATIO = 0.88` (unifying `0.90` in `message_stream.rs`, `bs - 1.5` in `composer_editor.rs`, and `0.88em` on `apps/site`). |
| **P2** | `apps/crates/oarchat-ui/` & `apps/ops_console/` | `.letter_spacing(...)` (supported by `nsh-core`) is currently unused across all views; uppercase `MICRO` eyebrows and `DISPLAY` headings render at `0` tracking. | Apply subtle negative tracking on `DISPLAY`/`TITLE_LG` and positive tracking (`+0.6px`–`+0.8px`) on uppercase `MICRO` eyebrows via `ui_txt` / helper constructors. |
| **P2** | `apps/site/src/styles/quiet-precision.css` & `.astro` views | `text-wrap: balance` and `text-wrap: pretty` are repeated via inline `style="..."` across 10+ views; `text-autospace: normal` is not set; prose widths use hardcoded `660px`/`680px` instead of `65ch`/`40ic` tokens. | Promote `text-wrap: balance` (headings) and `text-wrap: pretty` (prose `<p>`) into base CSS rules, add `text-autospace: normal` on `:root`/`body`, and define `--measure-prose: 65ch` / `--measure-cjk: 40ic`. |
| **P3** | `apps/crates/oarchat-ui/` & `apps/crates/oarchat-views/` & `apps/ops_console/` | ~338 `ui_divider` / `border_b` / `border_t` usages across UI; `settings_row` uses `2px` inner gap (`ui_col(2.0)`). | Audit non-structural dividers during view touch-ups (replace with `4px` inner / `20–24px` outer spacing where appropriate); standardize `settings_row` title-subtitle gap to `4px` on 4pt grid. |
| **P3** | `apps/crates/oarchat-views/` (proportional counters & KPIs) | `tabular_nums()` is consistently applied to badges, search timestamps, and Ops Console `mono()`, but should be audited on proportional `Inter` analytics/billing/monitor counters. | Ensure every dynamically updating or vertically aligned numeric text node calls `.tabular_nums()`. |

---

## 10. Quick Pre-Merge Typography Checklist

Before shipping any new UI view, dialog, Markdown block, or website page:

- [ ] **Squint check**: Clear visual hierarchy without stacking size + bold + color + border + divider simultaneously.
- [ ] **Proximity**: Headings sit noticeably closer to their own content than to the preceding block (`top >= 2× bottom`); no decorative dividers where `4px` vs `20–24px` spacing suffices.
- [ ] **Measure & leading**: Long-form prose stays within `640–680px` (`65ch` / `40ic`); display headings tighten line-height (`1.1–1.25×`) and tracking (`-0.025em` to `-0.036em`); uppercase micro labels open tracking (`+0.06em`–`+0.09em`).
- [ ] **No clipped descenders**: Every `overflow_hidden` / truncated text node has explicit pixel `line_height(px(...))` with clearance for `g/y/p/q/j`.
- [ ] **Optical parity**: Inline code is scaled to `~88%` of surrounding body text; numbers in lists/timestamps/KPIs use `tabular_nums`; value+unit pairs use `\u{00A0}` / `&nbsp;`.
- [ ] **Scale & accessibility**: Native views tested at `320px` width under `130%` text scale without overlap or broken wrapping.
- [ ] **Web delivery**: Headings use `text-wrap: balance` (or semantic breaks on hero displays), prose uses `text-wrap: pretty`, `text-autospace: normal` is active, and webfont fallbacks minimize CLS without pulling unwanted CJK slices.
