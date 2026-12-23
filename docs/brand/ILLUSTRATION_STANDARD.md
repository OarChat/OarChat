# OarChat Quiet Precision v5.0 — Editorial Illustration & Store Artwork Standard

> **Scope**: App Store & Google Play listing graphics, onboarding / empty-state spot art, website editorial vignettes, changelog headers, and social cards.
> **Canonical Tokens**: Aligned 1:1 with `apps/crates/oarchat-theme/src/palette.rs`, `docs/brand/`, and `scripts/generate_appstore_screenshots.mjs`.

---

## 1. Aesthetic Direction: Calm Monoline Editorial Ink

OarChat illustrations follow a **Notion × Anthropic inspired minimalist editorial spot-illustration** aesthetic:

- **Voice**: Calm, poetic, understated, human, and architectural. Communicate one clear product idea per vignette with minimal strokes and generous negative space.
- **Line Work**: Consistent, uniform monoline pen weight throughout the scene—crisp hand-drawn editorial poise rather than rigid CAD wireframes or exaggerated cartoon outlines.
- **No Text Inside Art**: **Never** include letters, words, numbers, readable code characters, or watermarks inside illustrations. Represent message/code lines strictly with 1–3 simple horizontal ink strokes.
- **Zero Decorative Clutter**: Never add tilted sticker tiles, floating micro-tag badges, dashed connector wires, registration crosshairs (`+`), background grid lines, or concentric radar rings around illustrations.

---

## 2. Dual-Theme Palette Tokens

Every illustration must exist in strict **Alabaster Light** or **Obsidian Dark** polarity—never muddy mid-tones, neon glows, 3D renders, or multi-stop gradients.

| Role | Alabaster Light (温润浅色) | Obsidian Dark (护眼深色) |
| :--- | :--- | :--- |
| **Canvas Ground** (uniform flat before cutout) | `#F4F3EE` (`#F6F5F0` page blend) | `#0D0F14` (`#111319` page blend) |
| **Primary Ink Line** | `#141413` (`TideColors::INK`) | `#ECEBE8` (`TidePalette::dark().ink`) |
| **Interior Solid Fill** | `#FFFFFF` (crisp pure white paper/clothes) | `#161820` (deep obsidian surface) |
| **Primary Brand Accent** (selective, <= 15% area) | `#2B5B84` (`TideColors::ACCENT`) | `#3B6E9C` / `#6EA8DC` (`DARK_BRAND_SURFACE` / dark `accent`) |
| **Soft Tint Shadow / Water / Glass** | `#DCE6EE` (pale Tide Slate tint) | `#1E2A38` (muted dark slate tint) |
| **Optional Single Micro-Accent** (at most 1 tiny cue) | `#D97706` (warm muted amber: moon / bookmark dot) | `#34D399` (subtle emerald dot only when signifying offline-ready) |

---

## 3. Character Continuity & Metaphor Vocabulary

Maintain a single cohesive cast and symbolic grammar across multi-screen campaigns so the entire series reads as one unified editorial world:

- **Character Cast**: Relaxed, friendly minimal line-art teammates (simple dot eyes, subtle smile, clean hair silhouettes—e.g. bob-hair with round glasses, long-haired teammate, short-haired teammate). Keep head-to-body proportions and stroke thickness identical across all frames.
- **Core OarChat Visual Metaphors**:
  - **Open-Source & Teamwork** (`hero-open-source-oar.png`): Teammates rowing calmly together in a crisp white origami paper boat—open Tide Slate blueprint with branch nodes, minimal speech bubble, Tide Slate oar on a single thin ripple.
  - **Dark-Mode Channels & Code** (`slide2-dark-chat.png`): Two teammates collaborating peacefully at a curved desk arc under a small crescent moon, with a floating Tide Blue code-bar card and speech bubble.
  - **Threads & Later** (`slide3-light-threads.png`): Two teammates tidily stacking three discussion cards along a single vertical thread line, tucking a Tide Slate bookmark ribbon onto the top card.
  - **Offline Search & Travel Sync** (`slide4-dark-search.png`): A teammate seated by an arched train/flight window using a Tide Blue magnifying glass over floating message/file cards while a minimal origami paper plane glides upward.
  - **Focus & Data Sovereignty** (`slide5-light-focus.png`): A calm teammate centered inside a quiet sanctuary arch holding a Tide Slate checkmark shield, flanked by a 2-block server stack and a floating muted bell + amber crescent moon.

---

## 4. Asset Preparation & Seamless Integration

1. **Aspect Ratio & Margin**: Generate spot illustrations in wide **3:2 landscape** with the subject centered (~65–70% width) on a completely flat, uniform canvas color (`#F4F3EE` light / `#0D0F14` dark)—zero vignette shading, paper grain, borders, or drop shadows.
2. **Seamless Exterior Cutout**: Convert generated illustrations to tightly cropped transparent-background **RGBA PNG** via exterior-only BFS flood-fill + 1px anti-aliased edge ramp (preserving 100% opaque interior `#FFFFFF` / `#161820` fills so white boats/cards never dim). Illustrations must float directly on the page background with **zero visible rectangle seam**.
3. **Canonical Reference Assets**:
   - `docs/store/appstore/assets/hero-open-source-oar.png`
   - `docs/store/appstore/assets/slide2-dark-chat.png`
   - `docs/store/appstore/assets/slide3-light-threads.png`
   - `docs/store/appstore/assets/slide4-dark-search.png`
   - `docs/store/appstore/assets/slide5-light-focus.png`

---

## 5. App Store & Google Play Listing Standard

Every store screenshot set follows the exact same **4-element minimalist vertical composition** and **Light → Dark → Light → Dark → Light** alternating rhythm:

1. **Unboxed Minimal Masthead** (top):
   - Slide 1 (Hero): Carbon **OarChat App Icon** (`docs/brand/oarchat-app-icon.svg`) + `OarChat` | emerald dot `AGPLv3 开源` / `AGPLv3 Open Source`.
   - Slides 2–5: Single clean dot + short feature eyebrow (no boxed pill chrome).
2. **Editorial Illustration Stage**: Uniform fixed vertical slot so all 5 slides align cleanly across the store carousel.
3. **Two-Line Display Headline + Single-Line Subtitle**:
   - Line 1 in primary ink (`#141413` light / `#ECEBE8` dark), Line 2 in Tide Slate (`#2B5B84` light / `#6EA8DC` dark).
   - Tight tracking (`-0.025em` CJK, `-0.032em` Latin), concise copy, zero competitor names, zero off-app pricing claims.
4. **Rising Platform-Native Device Frame**:
   - **Apple App Store — iPhone 6.9"**: `1320 × 2868 px` (Portrait), Natural Titanium (Light slides) / Black Titanium (Dark slides), Dynamic Island + iOS `9:41` status bar.
   - **Google Play — Android Phone**: `1080 × 1920 px` (`9:16` Portrait, ratio `1.78 <= 2.0`, short edge `>= 1080px`), flagship Android Titanium frame with centered punch-hole camera + native Android `9:41` status bar (never reuse iPhone hardware on Android store listings).
   - **Apple App Store — iPad 13" Display (Landscape)**: `2752 × 2064 px` (`4:3`, auto-scales to 11" & iPad mini), top editorial band (left-aligned masthead + 2-line headline + subtitle, right-aligned seamless monoline illustration) above a rising Titanium iPad frame showcasing OarChat's multi-pane floating ceramic island UI (`Icon Rail + Channel Sidebar + Active Pane / Split Thread Inspector`).
   - **Google Play — 7" & 10" Tablets (16:9 Landscape)**: `1920 × 1080 px` (`16:9`, short edge `>= 1080px`, `<= 8 MB`, qualifies for both 7-inch and 10-inch Play tablet slots), asymmetric 2-column split (left editorial column with masthead, seamless illustration, 2-line headline & subtitle; right rising flagship Android Tablet frame with native Android status bar and `Ctrl K` search shortcut—zero iPad/macOS copy or chrome).
   - **Apple App Store — iPhone Duo Inner & Outer Displays (2026 Foldable)**:
     - **Inner (Unfolded) Display (Landscape)**: `2853 × 2007 px`, top editorial band above a rising book-fold Titanium frame with subtle top hinge cap and centered fold spine; Slide 3 aligns the `#channel | Thread` dual-pane gutter directly on the 50% fold hinge.
     - **Outer (Cover) Display (Portrait)**: `1398 × 2034 px`, 4-element vertical composition above a rising 2:3 Titanium cover frame with subtle left hinge edge and Dynamic Island.
   - **Clean Bottom Crop**: Verify visually that the bottom canvas edge always cuts cleanly between complete UI rows or keeps bottom composers & rail avatars 100% intact—never slicing an avatar, input box, or text line in half.
   - **File Compliance**: Export strictly as **24-bit `RGB` PNG with no alpha channel** (`<= 8 MB`).

### Reusable Generator Command
```bash
# Phones (Apple App Store 6.9" iPhone + Google Play Android Phone)
node scripts/generate_appstore_screenshots.mjs --platform appstore --locale zh-Hans
node scripts/generate_appstore_screenshots.mjs --platform appstore --locale en-US
node scripts/generate_appstore_screenshots.mjs --platform google-play --locale zh-Hans
node scripts/generate_appstore_screenshots.mjs --platform google-play --locale en-US

# Large Screens & Foldable (iPad 13", Google Play 7"&10" Tablet, iPhone Duo Inner + Outer)
node scripts/generate_tablet_and_duo_screenshots.mjs --platform all --locale all
```

---

## 6. Prompt Skeleton for Future Matching Illustrations

When generating new spot art (e.g. onboarding, empty states, Feature Graphic, or blog covers), always pass `docs/store/appstore/assets/hero-open-source-oar.png` as the style reference and enforce:

- **Light Mode**: `Minimalist 3:2 editorial spot illustration in Notion/Anthropic monoline ink style matching the exact pen weight and character proportions of hero-open-source-oar.png. Flat uniform solid #F4F3EE background all the way to all four edges (no border, no grain, no vignette). Crisp #141413 charcoal lines, pure #FFFFFF interior fills, selective calm Tide Slate #2B5B84 and #DCE6EE accents. Zero text, letters, numbers, gradients, or 3D.`
- **Dark Mode**: `Same monoline ink style inverted cleanly for dark mode on a flat uniform solid #0D0F14 background (no glow, no vignette, no grain). Crisp warm off-white #ECEBE8 lines, deep #161820 interior fills, selective calm Tide Slate Blue #3B6E9C / #6EA8DC and #1E2A38 accents. Zero neon, zero text, zero gradients.`

## macOS DMG Installer Artwork Standard

- **Canvas & Resolution**: Logical Finder window `660 × 440 pt`, exported as paired Retina PNGs (`apps/oarchat/assets/installer/macos/dmg-background.png` at `660×440 @72dpi` and `dmg-background@2x.png` at `1320×880 @144dpi`) via `scripts/generate_macos_dmg_background.mjs`, combined into a multi-resolution TIFF via `tiffutil -cathidpicheck` during `scripts/package_macos_dmg.sh`.
- **Composition**: Flat Alabaster Light (`#F4F3EE`) ground → unboxed `OarChat` double-oar masthead → centered seamless monoline `hero-open-source-oar.png` illustration → single-line English cue (`Drag OarChat to Applications`) → two `154×162 pt` Finder-safe plinths (left solid ceramic for `OarChat.app` at `{185, 278}`, right dashed Tide Slate for `Applications` at `{475, 278}`, `104 pt` icon size, window bounds `660×474 pt` including titlebar with `#F4F3EE` fallback background color so both icon + Finder label sit optically centered inside each plinth with ~22–24 pt top/bottom padding and zero scrollbars) linked by a single Tide Slate `#2B5B84` monoline arrow → subtle footer line.

## Windows Inno Setup `.exe` Installer Artwork Standard

- **Engine & Dynamic Theme**: Inno Setup `6.7+` (`WizardStyle=modern dynamic windows11`) compiled via `scripts/installer/oarchat-windows.iss` and `scripts/package_windows_exe.ps1`, automatically following Windows 10/11 Light (`#FFFFFF` / `#F4F3EE`) and Dark (`#131417` / `#0D0F14`) themes.
- **Paired Retina PNG Assets** (`scripts/generate_windows_installer_assets.mjs` → `apps/oarchat/assets/installer/windows/`):
  - `wizard-side-light.png` & `wizard-side-dark.png` (`328 × 628 px`, 2× of `164 × 314`): flat Alabaster (`#F4F3EE`) / Obsidian (`#0D0F14`) panel → unboxed Carbon Squircle + `OarChat` lockup → centered seamless monoline `oar-team-{light,dark}.webp` illustration → hairline footer (`Pure Rust Native / AGPLv3 · Quiet Precision`).
  - `wizard-small-light.png` & `wizard-small-dark.png` (`110 × 110 px`, 2× of `55 × 55`): Carbon Squircle app icon centered on `#FFFFFF` / `#131417` header background with subtle luminous rim in Dark mode.
- **Delta-Update Isolation**: Always unpack the application payload into `{app}\app\` while keeping Inno Setup's `unins000.exe/.dat` in parent `{app}\` so `nsh-updater`'s `delta::base` tree stays byte-identical to `OarChat-{ver}-windows-{arch}.zip`.
