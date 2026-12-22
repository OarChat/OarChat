# OarChat Visual & Performance Baseline Inventory (Pre-Cutover Archive)

> Archived visual parity catalog prior to retiring the legacy Flutter client.

## 1. Flutter Software-Rasterized Golden Catalog (`flutter_goldens/`, 38 PNGs)

These 38 PNGs represent the canonical **scenario coverage catalog** that must be reproduced 1:1 in `apps/oarchat` (`OARCHAT_SCREENSHOT_SCENARIO=<scene_id>`) and verified against real same-platform OS captures:

- **Auth & Workspace Core**: `auth_login.png`, `workspace_light.png`, `workspace_dark.png`, `workspace_empty.png`, `workspace_wide.png`, `workspace_narrow.png`, `workspace_narrow_320.png`, `workspace_light_130.png`, `workspace_long_channel.png`
- **Density & Mobile Shells**: `workspace_compact.png`, `workspace_cozy.png`, `density_comparison.png`, `mobile_hub_light.png`, `mobile_chat_dark.png`
- **Interactive Hover / Popover / Command States**: `interaction_hover_idle.png`, `interaction_hover_channel.png`, `interaction_hover_message.png`, `interaction_message_menu.png`, `interaction_codeblock_hover.png`, `interaction_command_palette.png`, `workspace_channel_menu.png`
- **Right Docked Panels & Panes**: `panel_thread.png`, `panel_members.png`, `pane_mentions.png`
- **Settings Suite**: `settings_account.png`, `settings_shell_account.png`, `settings_appearance.png`, `settings_appearance_130.png`, `settings_dark.png`, `settings_narrow.png`, `settings_messages.png`, `settings_notifications.png`, `settings_notifications_exceptions.png`, `settings_workspace.png`, `settings_members.png`, `settings_invites.png`, `settings_audit.png`, `settings_audit_narrow.png`

## 2. Live NSH Pixel Baselines & Platform Coverage Boundary

### Verified & Enforced in `make visual-check` (Committed in `tests/visual_baselines/nsh/`, 11 PNGs)
All 11 live NSH `--target web` 2x Retina PNG captures are committed under `tests/visual_baselines/nsh/` and mechanically verified on every `make visual-check` run (resolution, non-blank luminance σ >= 4.0, calibrated per-screen cross-engine SSIM floors against `flutter_goldens/`, plus `>= 0.95` same-platform SSIM regression gate when passing `<compare_dir>`):
- Client (10 screens): `auth_login.png`, `workspace_light.png`, `workspace_dark.png`, `mobile_hub_light.png`, `mobile_chat_dark.png`, `workspace_narrow_320.png`, `settings_account.png`, `settings_audit.png`, `settings_audit_narrow.png`, `settings_narrow.png`
- Ops Console (1 screen): `ops_console_overview.png` (public website `apps/site` uses Astro 5 pure-static SSG and is verified by `make site-build` / `verify-seo`)

### Pending Platform-Specific Native OS Captures (CI Matrix Follow-Up)
Because local offline verification runs on a single macOS host + headless Chromium without Windows/Linux/iOS/Android OS display runners attached, real-OS native window captures for the following directories are not yet committed and remain tracked for multi-OS CI runners:
- `tests/visual_baselines/macos/` (AppKit window frame + native traffic lights at `9..69 × 9..23` — verified structurally in `nsh.json` + Headless suite)
- `tests/visual_baselines/windows/` (Win32/D2D + app-drawn `138×32` caption buttons)
- `tests/visual_baselines/linux/` (GTK 4.14+ + Pango)
- `tests/visual_baselines/ios/` (UIKit simulator)
- `tests/visual_baselines/android/` (Android Views emulator)

## 3. Legacy Codebase Metrics (Snapshot at Cutover Start)

- Dart business source files (`apps/oarchat_app/lib/`): **121 files**, **175,232 lines** (excluding `.g.dart`)
- Dart test files (`apps/oarchat_app/test/`): **95,409 lines**
- Native shell runners (`macos`/`ios`/`windows`/`linux`/`android`): **7,671 lines** (Swift/Kotlin/C++)
- Localization keys (`apps/crates/oarchat-i18n/locales/`): **1,746 symmetrical keys** (expanding legacy 1,327 ARB keys with 9 zh / 14 en plural rules)
- Backend contract snapshots (`contracts/http_contracts.json` & `contracts/ws_events.json`): **3/3 passing**
- Preserved platform identifiers for lossless upgrades:
  - Android `applicationId`: `com.omachat.omachat_app` (keystore alias `oarchat_session_aes_gcm_key`)
  - macOS `bundleId`: `com.omachat.omachatApp` (App Sandbox + same Team ID)
  - iOS `bundleId`: `com.oarchat.app`
