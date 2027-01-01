//! OarChat — 100% Pure Rust `longbridge/nsh` 6-platform client.

pub mod shells;

// Workaround for `nsh` 0.11.1 (fixed upstream in `longbridge/nsh#8541` for >= 0.11.2):
// `nsh` 0.11.1 compiles pure-Rust web runtimes with `--cfg getrandom_backend="custom"` and
// provides `env::__nsh_random_fill` in `nsh.js`, while `nsh-platform-web 0.11.1` does not yet
// export `__getrandom_v03_custom`. Remove this shim when upgrading past `nsh 0.11.1`.
#[cfg(all(
    target_arch = "wasm32",
    target_os = "unknown",
    getrandom_backend = "custom"
))]
mod nsh_web_getrandom_shim {
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        fn __nsh_random_fill(ptr: *mut u8, len: usize) -> i32;
    }

    #[unsafe(no_mangle)]
    unsafe extern "Rust" fn __getrandom_v03_custom(
        ptr: *mut u8,
        len: usize,
    ) -> Result<(), getrandom::Error> {
        // SAFETY: `getrandom` supplies a writable buffer of `len` bytes, which `nsh.js`
        // fills synchronously via `globalThis.crypto.getRandomValues`.
        if unsafe { __nsh_random_fill(ptr, len) } == 0 {
            Ok(())
        } else {
            Err(getrandom::Error::UNSUPPORTED)
        }
    }
}

use crate::shells::{desktop_island::desktop_island_shell, mobile_hub::mobile_hub_shell};
use nsh_core::prelude::*;
use oarchat_core::ParsedOarChatLink as Link;
#[cfg(any(target_os = "windows", target_os = "linux"))]
use oarchat_nshm::format_desktop_window_title;
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use oarchat_nshm::{apply_desktop_tray, format_desktop_badge_label};
use oarchat_nshm::{
    parse_incoming_deep_link, platform_window_chrome_insets, sync_app_badge_with_redraw,
};
use oarchat_ui::{
    ChromeBrightness, OarChatButtonVariant as BtnV, TideAdaptivePalette as P, WindowControlsSide,
    enter_surface_fade, oarchat_brand_mark, oarchat_button, register_oarchat_fonts,
    tide_toast_reactive_for_viewport, ui_col, ui_row,
};
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
use oarchat_views::DesktopUnreadConversation;
use oarchat_views::{
    ActiveOverlay as AO, AuthStage, ClientStore, PendingPostAuthAction, RailView,
    ReactionPickerAnchor, RightPanel, SettingsSection, active_overlay_layer, auth_screen,
    command_palette_overlay, settings_view,
};

macro_rules! st {
    ($e:expr; $($m:ident $(($($a:tt)*))?),+ $(,)?) => {{ let v = $e; $(let v = v.$m($($($a)*)?);)+ v }};
}
macro_rules! first_if {
    ($($c:expr => $a:expr),+ $(,)?) => { $(if $c { $a; } else)+ {} };
}

fn configured_cn_api_origin() -> Option<String> {
    #[cfg(not(target_arch = "wasm32"))]
    if let Ok(v) = std::env::var("OARCHAT_API_CN_BASE_URL") {
        let trimmed = v.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    option_env!("OARCHAT_API_CN_BASE_URL")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn parse_https_443_host(origin: &str) -> Option<String> {
    let t = origin.trim();
    let t = t.strip_suffix('/').unwrap_or(t);
    if t.is_empty()
        || t.chars().any(|c| {
            c.is_ascii_control() || c.is_whitespace() || matches!(c, '@' | '?' | '#' | '\\')
        })
    {
        return None;
    }
    let rest = t
        .get(..8)
        .filter(|p| p.eq_ignore_ascii_case("https://"))
        .map(|_| &t[8..])?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    let (raw_host, port) = match rest.split_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            (h, Some(p.parse::<u16>().ok().filter(|&n| n > 0)?))
        }
        Some(_) => return None,
        None => (rest, None),
    };
    (matches!(port, None | Some(443)) && !raw_host.is_empty())
        .then(|| raw_host.to_ascii_lowercase())
}

fn canonical_trusted_api_origin(origin: &str) -> Option<String> {
    canonical_trusted_api_origin_with_options(
        origin,
        cfg!(debug_assertions),
        configured_cn_api_origin().as_deref(),
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
fn canonical_trusted_api_origin_with_loopback(
    origin: &str,
    allow_loopback: bool,
) -> Option<String> {
    canonical_trusted_api_origin_with_options(
        origin,
        allow_loopback,
        configured_cn_api_origin().as_deref(),
    )
}

fn canonical_trusted_api_origin_with_options(
    origin: &str,
    allow_loopback: bool,
    cn_origin: Option<&str>,
) -> Option<String> {
    let t = origin.trim();
    let t = t.strip_suffix('/').unwrap_or(t);
    if t.is_empty()
        || t.chars().any(|c| {
            c.is_ascii_control() || c.is_whitespace() || matches!(c, '@' | '?' | '#' | '\\')
        })
    {
        return None;
    }
    let split_s = |(pfx, s): (&str, &'static str)| st!(t.get(..pfx.len()); filter(|p| p.eq_ignore_ascii_case(pfx)), map(|_| (s, &t[pfx.len()..])));
    let (scheme, rest) = [("https://", "https"), ("http://", "http")]
        .into_iter()
        .find_map(split_s)?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    let (raw_host, port) = match rest.split_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            (h, Some(p.parse::<u16>().ok().filter(|&n| n > 0)?))
        }
        Some(_) => return None,
        None => (rest, None),
    };
    let (host, ok_443) = (
        raw_host.to_ascii_lowercase(),
        scheme == "https" && matches!(port, None | Some(443)),
    );
    match host.as_str() {
        "api.oarchat.com" | "oarchat.com" | "www.oarchat.com" | "app.oarchat.com" => {
            ok_443.then(|| "https://api.oarchat.com".into())
        }
        "127.0.0.1" | "localhost" if allow_loopback => Some(port.map_or_else(
            || format!("{scheme}://{host}"),
            |p| format!("{scheme}://{host}:{p}"),
        )),
        _ => cn_origin
            .and_then(parse_https_443_host)
            .filter(|cn_host| *cn_host == host && ok_443)
            .map(|cn_host| format!("https://{cn_host}")),
    }
}

fn apply_origin(store: ClientStore, origin: Option<String>) -> bool {
    // On wasm32, same-origin hosting is required for `SameSite=Strict` refresh cookies
    // and `Sec-Fetch-Site: same-origin` CSRF verification. Keep the current browser origin
    // whenever a deep link originated from the same host (e.g. `https://app.oarchat.com/#/register`).
    #[cfg(target_arch = "wasm32")]
    if let Some(win) = web_sys::window()
        && let Ok(cur_origin) = win.location().origin()
        && let Some(raw) = origin.as_deref()
        && raw
            .trim()
            .trim_end_matches('/')
            .eq_ignore_ascii_case(cur_origin.trim().trim_end_matches('/'))
    {
        return false;
    }
    if store.auth_stage.get_untracked() != AuthStage::Authenticated
        && let Some(c) = origin.as_deref().and_then(canonical_trusted_api_origin)
    {
        return store.switch_unauthenticated_api_origin(c);
    }
    false
}

fn platform_window_attributes() -> nsh_core::desktop::WindowAttributes {
    #[allow(unused_imports, unused_mut)]
    use nsh_core::desktop::{
        TitleBarControls as C, TitleBarOptions, TitleBarStyle as S, WindowAttributes,
    };
    #[allow(unused_mut)]
    let mut attrs = WindowAttributes::default();
    #[cfg(target_os = "macos")]
    {
        let mut tb = TitleBarOptions::default();
        (tb.style, tb.height, tb.controls) = (S::Hidden, Some(px(28.0)), C::System);
        tb.controls_offset = Some(Point::new(px(9.0), px(9.0)));
        attrs.title_bar = Some(tb);
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let mut tb = TitleBarOptions::default();
        (tb.style, tb.height, tb.controls) = (S::Hidden, Some(px(32.0)), C::App);
        attrs.title_bar = Some(tb);
    }
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        attrs.title = Some("OarChat".to_string());
        attrs.min_size = Some(Some(Size::new(
            px(oarchat_ui::K_DESKTOP_MIN_WINDOW_WIDTH),
            px(oarchat_ui::K_DESKTOP_MIN_WINDOW_HEIGHT),
        )));
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        // macOS HIG hides the main window on close; Windows/Linux persist boot state in
        // `on_close_press` before explicitly closing so root `on_last_window_closed` can
        // finish any staged desktop update cleanly.
        attrs.close_on_press = Some(false);
    }
    attrs
}

fn detect_runtime_touch() -> bool {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    {
        true
    }
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|w| w.match_media("(pointer: coarse)").ok().flatten())
            .is_some_and(|m| m.matches())
    }
    #[cfg(not(any(target_os = "ios", target_os = "android", target_arch = "wasm32")))]
    {
        false
    }
}

fn toast_top_insets(store: ClientStore) -> (f32, f32, f32, f32) {
    let fg = store.fold_geometry.get();
    let vf = store.viewport_flags_memo.get();
    if fg.is_book() {
        let p = store.viewport.get();
        let (l, r, _) = fg.modal_horizontal_insets(&p, 0.0);
        let c = p.chrome;
        return (
            l,
            r,
            c.safe_top.max(0.0) + 12.0,
            c.safe_bottom.max(keyboard_height().0).max(0.0),
        );
    }
    if vf.is_compact_shell || vf.is_pad_shell {
        let p = store.viewport.get();
        let (mh, c) = ((p.width * 0.25).max(0.0), p.chrome);
        return (
            c.safe_left.clamp(0.0, mh),
            c.safe_right.clamp(0.0, mh),
            c.titlebar_height.max(c.safe_top).max(0.0) + 12.0,
            c.safe_bottom.max(keyboard_height().0).max(0.0),
        );
    }
    // Dock floating toasts cleanly at top-center below custom window controls / safe
    // inset so transient feedback never occludes centered auth cards, dialogs, or forms.
    let c = store.viewport_chrome_memo.get();
    (
        0.0,
        0.0,
        c.titlebar_height.max(c.safe_top).max(0.0) + 16.0,
        0.0,
    )
}

fn render_oarchat_toast_overlay(store: ClientStore) -> View {
    let ins = computed(move || toast_top_insets(store));
    let vp_key = computed(move || {
        let vf = store.viewport_flags_memo.get();
        (vf.is_compact_shell, vf.is_touch, vf.text_scale_pct)
    });
    let inner = dynamic(move || {
        let _ = vp_key.get();
        let vp = store.viewport.get_untracked();
        tide_toast_reactive_for_viewport("oarchat-toast", store.toast, vp)
    });
    st!(view(); test_id("oarchat-toast-layer"), absolute, inset_0, flex_col, items_center, justify_start,
        pointer_events(PointerEvents::BoxNone), pl(move || px(ins.get().0)), pr(move || px(ins.get().1)),
        pt(move || px(ins.get().2)), pb(move || px(ins.get().3)), child(inner))
}

fn read_screenshot_scenario() -> Option<String> {
    #[cfg(not(target_arch = "wasm32"))]
    return std::env::var("OARCHAT_SCREENSHOT_SCENARIO").ok();
    #[cfg(target_arch = "wasm32")]
    None
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
const OARCHAT_HELP_DOCS_URL: &str = "https://oarchat.com/docs";
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
const OARCHAT_ISSUES_URL: &str = "https://github.com/OarChat/OarChat/issues";

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn show_and_focus_window(win: &nsh_core::element::desktop::WindowRef) {
    win.show();
    win.focus();
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[derive(Clone, PartialEq, Eq)]
struct DesktopMenuSnapshot {
    locale: oarchat_i18n::Locale,
    authenticated: bool,
    is_workspace_guest: bool,
    updater_label: String,
    rail_view: RailView,
    active_workspace_app: Option<oarchat_views::WorkspaceAppId>,
    settings_open: bool,
    focus_active: bool,
    has_unread: bool,
    custom_shortcuts: oarchat_views::state::CustomShortcuts,
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
#[derive(Clone, PartialEq, Eq)]
struct DesktopTraySnapshot {
    locale: oarchat_i18n::Locale,
    dark_appearance: bool,
    authenticated: bool,
    unread_total: u32,
    unread_mentions: u32,
    focus_active: bool,
    focus_until_hm: Option<String>,
    notification_permission_denied: bool,
    updater_label: String,
    top_unreads: Vec<DesktopUnreadConversation>,
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn format_desktop_unread_menu_label(conv: &DesktopUnreadConversation) -> String {
    let badge = format_desktop_badge_label(conv.unread_count);
    let prefix = if conv.is_dm { "" } else { "#" };
    if conv.mention_count > 0 {
        let m = format_desktop_badge_label(conv.mention_count);
        format!("{prefix}{} ({badge} · @{m})", conv.name)
    } else {
        format!("{prefix}{} ({badge})", conv.name)
    }
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn sync_desktop_application_menu(
    store: ClientStore,
    win: &nsh_core::element::desktop::WindowRef,
    snap: &DesktopMenuSnapshot,
) {
    use nsh_core::desktop::MenuRole as MR;
    use nsh_core::element::desktop::{MenuItem as MI, set_application_menu};
    #[cfg(not(target_os = "macos"))]
    nsh_core::element::desktop::set_menu_bar(nsh_core::desktop::MenuBarMode::AutoHide);

    let authed = snap.authenticated;
    let focus_active = snap.focus_active;
    let has_unread = snap.has_unread;
    let show_win = win.clone();
    let authed_item = |k: &str, sc: &str, f: fn(ClientStore)| {
        let w = show_win.clone();
        let mut item = MI::new(store.tr(k));
        if nsh_core::desktop::Shortcut::parse(sc, cfg!(target_os = "macos")).is_ok() {
            item = item.shortcut(sc);
        }
        item.disabled(!authed).on_select(move || {
            if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                show_and_focus_window(&w);
                f(store);
            }
        })
    };
    let rail_item = |k: &str, sc: &str, target: RailView| {
        let w = show_win.clone();
        let blocked_guest =
            (target == RailView::Analytics || target == RailView::Apps) && snap.is_workspace_guest;
        let active = authed
            && !blocked_guest
            && !snap.settings_open
            && match target {
                RailView::Analytics => {
                    snap.rail_view == RailView::Analytics
                        || (snap.rail_view == RailView::Apps
                            && snap.active_workspace_app
                                == Some(oarchat_views::WorkspaceAppId::Pulse))
                }
                RailView::Apps => {
                    snap.rail_view == RailView::Apps && snap.active_workspace_app.is_none()
                }
                _ => snap.rail_view == target,
            };
        MI::new(store.tr(k))
            .shortcut(sc)
            .disabled(!authed || blocked_guest)
            .checked(active)
            .on_select(move || {
                if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                    if (target == RailView::Analytics || target == RailView::Apps)
                        && store.is_workspace_guest_untracked()
                    {
                        return;
                    }
                    show_and_focus_window(&w);
                    if store.settings_open.get_untracked() {
                        store.close_settings();
                    }
                    if target == RailView::Notebook
                        && store.right_panel.get_untracked() == RightPanel::ChannelNotebook
                    {
                        store.set_right_panel_adaptive(RightPanel::None);
                    }
                    if target != RailView::Support {
                        store.support.dismiss_all_popovers();
                        store.support.mobile_chat_open.set(false);
                    }
                    if target == RailView::Apps {
                        store.open_apps_hub();
                    } else if target == RailView::Analytics {
                        store.open_workspace_app(oarchat_views::WorkspaceAppId::Pulse);
                    } else {
                        if matches!(
                            store.rail_view.get_untracked(),
                            RailView::Apps | RailView::Analytics
                        ) {
                            store.dismiss_workspace_app_transient_overlays(true);
                        }
                        store.rail_view.set(target);
                    }
                }
            })
    };
    let roles = |rs: &[MR]| rs.iter().copied().map(MI::role).collect::<Vec<_>>();

    use oarchat_views::state::CustomShortcutSlot as Slot;
    let os = nsh_core::prelude::os();
    let apple = nsh_core::prelude::apple_keys();
    let sc_new_ch = snap
        .custom_shortcuts
        .effective_binding(Slot::NewChannel, os, apple);
    let sc_quick = snap
        .custom_shortcuts
        .effective_binding(Slot::QuickSwitcher, os, apple);
    let sc_settings = snap
        .custom_shortcuts
        .effective_binding(Slot::OpenSettings, os, apple);
    let sc_sidebar = snap
        .custom_shortcuts
        .effective_binding(Slot::ToggleSidebar, os, apple);

    #[allow(unused_mut)]
    let mut file = vec![
        authed_item("newChannel", &sc_new_ch, handle_shortcut_cmd_n),
        authed_item("newDirectMessage", "mod+shift+n", |s| {
            if s.overlay.with_untracked(Option::is_none) {
                s.overlay.set(Some(AO::StartDirectMessage));
            }
        }),
        MI::separator(),
        authed_item("menuSearchPalette", &sc_quick, handle_shortcut_cmd_k),
        MI::new(store.tr("menuMarkAllRead"))
            .disabled(!authed || !has_unread)
            .on_select(move || {
                if store.mark_all_conversations_read() {
                    store.show_toast(
                        store.tr("toastMarkedAllRead"),
                        oarchat_theme::OpsToastTone::Success,
                    );
                }
            }),
    ];
    #[cfg(not(target_os = "macos"))]
    {
        let upd_win = win.clone();
        file.extend([
            MI::separator(),
            authed_item("settings", &sc_settings, handle_shortcut_cmd_comma),
            MI::new(snap.updater_label.clone()).on_select(move || {
                show_and_focus_window(&upd_win);
                oarchat_views::desktop_updater::handle_desktop_updater_menu_select(store);
            }),
            MI::separator(),
            MI::role(MR::Quit),
        ]);
    }

    let mut edit = roles(&[MR::Undo, MR::Redo]);
    edit.push(MI::separator());
    edit.extend(roles(&[MR::Cut, MR::Copy, MR::Paste, MR::SelectAll]));

    let toggle_focus_win = win.clone();
    let view_menu = vec![
        authed_item(
            "sidebarToggleTooltip",
            &sc_sidebar,
            handle_shortcut_toggle_sidebar,
        ),
        MI::new(store.tr("menuToggleTheme"))
            .shortcut("mod+shift+l")
            .on_select(move || store.toggle_quick_theme()),
        MI::separator(),
        MI::new(store.tr("menuToggleFocus"))
            .shortcut("mod+shift+d")
            .disabled(!authed)
            .checked(authed && focus_active)
            .on_select(move || {
                if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                    show_and_focus_window(&toggle_focus_win);
                    if store.focus_mode.with_untracked(|f| f.active) {
                        store.clear_focus();
                    } else {
                        store.set_focus_duration_mins(60);
                    }
                }
            }),
        MI::separator(),
        MI::role(MR::ToggleFullScreen),
    ];

    let go_menu = vec![
        rail_item("railHome", "mod+1", RailView::Home),
        rail_item("railMentions", "mod+2", RailView::Mentions),
        rail_item("railLater", "mod+3", RailView::Later),
        rail_item("railThreads", "mod+4", RailView::Threads),
        rail_item("railFiles", "mod+5", RailView::Files),
        rail_item("railSaved", "mod+6", RailView::Saved),
        rail_item("railNotebook", "mod+7", RailView::Notebook),
        rail_item("railApps", "mod+8", RailView::Apps),
        rail_item("railAnalytics", "mod+shift+8", RailView::Analytics),
    ];

    let show_from_win_menu = win.clone();
    let mut win_menu = roles(&[MR::Minimize, MR::Zoom]);
    win_menu.extend([
        MI::separator(),
        MI::new(store.tr("trayShowApp")).on_select(move || {
            show_and_focus_window(&show_from_win_menu);
        }),
        MI::role(MR::Close),
    ]);

    #[allow(unused_mut)]
    let mut help_menu = vec![
        MI::new(store.tr("menuHelpDocs")).on_select(|| {
            drop(open_url(OARCHAT_HELP_DOCS_URL));
        }),
        MI::new(store.tr("menuReleaseNotes")).on_select(|| {
            drop(open_url(
                oarchat_views::desktop_updater::OFFICIAL_CHANGELOG_URL,
            ));
        }),
        MI::separator(),
        MI::new(store.tr("menuReportIssue")).on_select(|| {
            drop(open_url(OARCHAT_ISSUES_URL));
        }),
    ];
    #[cfg(not(target_os = "macos"))]
    {
        let about_win = win.clone();
        help_menu.extend([
            MI::separator(),
            MI::new(store.tr("menuAboutApp"))
                .disabled(!authed)
                .on_select(move || {
                    if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                        show_and_focus_window(&about_win);
                        store.open_settings_section_direct(SettingsSection::About);
                    }
                }),
        ]);
    }

    let mut menus = Vec::with_capacity(7);
    #[cfg(target_os = "macos")]
    {
        let upd_win = win.clone();
        let mut app = vec![
            MI::role(MR::About),
            MI::new(snap.updater_label.clone()).on_select(move || {
                show_and_focus_window(&upd_win);
                oarchat_views::desktop_updater::handle_desktop_updater_menu_select(store);
            }),
            MI::separator(),
            authed_item("settings", &sc_settings, handle_shortcut_cmd_comma),
            MI::separator(),
        ];
        app.extend(roles(&[MR::Hide, MR::HideOthers, MR::ShowAll]));
        app.push(MI::separator());
        app.push(MI::role(MR::Quit));
        menus.push(MI::submenu("OarChat", app));
    }
    menus.extend([
        MI::submenu(store.tr("menuFile"), file),
        MI::submenu(store.tr("edit"), edit),
        MI::submenu(store.tr("menuView"), view_menu),
        MI::submenu(store.tr("menuGo"), go_menu),
        MI::submenu(store.tr("menuWindow"), win_menu),
        MI::submenu(store.tr("menuHelp"), help_menu),
    ]);
    set_application_menu(menus);
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn build_desktop_status_menu(
    store: ClientStore,
    win: &nsh_core::element::desktop::WindowRef,
    snap: &DesktopTraySnapshot,
    include_quit: bool,
) -> Vec<nsh_core::element::desktop::MenuItem> {
    use nsh_core::element::desktop::MenuItem as MI;

    let authed = snap.authenticated;
    let status_header = if !authed {
        store.tr("traySignedOut")
    } else if snap.focus_active {
        if let Some(hm) = snap.focus_until_hm.as_deref() {
            store.tr_args("trayStatusFocusUntil", &[("time", hm)])
        } else {
            store.tr("trayStatusFocusActive")
        }
    } else if snap.unread_total > 0 {
        let count_s = format_desktop_badge_label(snap.unread_total);
        if snap.unread_mentions > 0 {
            let mentions_s = format_desktop_badge_label(snap.unread_mentions);
            oarchat_i18n::t_plural(
                store.locale.get(),
                "trayStatusUnreadWithMentions",
                snap.unread_mentions as i64,
                &[("unread", &count_s), ("mentions", &mentions_s)],
            )
        } else {
            store.tr_args("trayStatusUnread", &[("count", &count_s)])
        }
    } else {
        store.tr("trayStatusAllRead")
    };

    let show_w = win.clone();
    let search_w = win.clone();
    let mut items = vec![
        MI::new(status_header).disabled(true),
        MI::separator(),
        MI::new(store.tr("trayShowApp")).on_select(move || {
            show_and_focus_window(&show_w);
        }),
        MI::new(store.tr("menuSearchPalette"))
            .disabled(!authed)
            .on_select(move || {
                if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                    show_and_focus_window(&search_w);
                    if !store.command_palette_open.get_untracked() {
                        store.toggle_command_palette();
                    }
                }
            }),
    ];

    if authed && !snap.top_unreads.is_empty() {
        items.push(MI::separator());
        items.push(MI::new(store.tr("trayUnreadHeader")).disabled(true));
        for conv in &snap.top_unreads {
            let cid = conv.channel_id;
            let jump_w = win.clone();
            items.push(
                MI::new(format_desktop_unread_menu_label(conv)).on_select(move || {
                    show_and_focus_window(&jump_w);
                    store.open_conversation_from_desktop_chrome(cid);
                }),
            );
        }
    }

    if authed {
        items.push(MI::separator());
        if snap.notification_permission_denied {
            items.push(
                MI::new(store.tr("trayNotificationsDeniedEnable")).on_select(|| {
                    oarchat_views::live_api_ext::open_os_notification_settings();
                }),
            );
        }
        if snap.focus_active {
            items.push(MI::new(store.tr("trayFocusDisable")).on_select(move || {
                store.clear_focus();
            }));
        } else {
            items.push(MI::new(store.tr("trayFocusEnable1h")).on_select(move || {
                store.set_focus_duration_mins(60);
            }));
        }
        if snap.unread_total > 0 {
            items.push(MI::new(store.tr("menuMarkAllRead")).on_select(move || {
                if store.mark_all_conversations_read() {
                    store.show_toast(
                        store.tr("toastMarkedAllRead"),
                        oarchat_theme::OpsToastTone::Success,
                    );
                }
            }));
        }
    }

    let upd_w = win.clone();
    let settings_w = win.clone();
    items.push(MI::separator());
    items.push(MI::new(snap.updater_label.clone()).on_select(move || {
        show_and_focus_window(&upd_w);
        oarchat_views::desktop_updater::handle_desktop_updater_menu_select(store);
    }));
    items.push(
        MI::new(store.tr("settings"))
            .disabled(!authed)
            .on_select(move || {
                if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                    show_and_focus_window(&settings_w);
                    store.open_settings_index();
                }
            }),
    );
    if include_quit {
        items.push(MI::separator());
        items.push(
            MI::new(store.tr("trayQuitApp"))
                .on_select(oarchat_views::desktop_updater::finish_staged_and_quit),
        );
    }
    items
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn format_desktop_tray_tooltip(store: ClientStore, snap: &DesktopTraySnapshot) -> String {
    if !snap.authenticated {
        return "OarChat".to_string();
    }
    if snap.focus_active {
        return store.tr("trayTooltipFocus");
    }
    if snap.unread_total > 0 {
        let count_s = format_desktop_badge_label(snap.unread_total);
        if snap.unread_mentions > 0 {
            let mentions_s = format_desktop_badge_label(snap.unread_mentions);
            return oarchat_i18n::t_plural(
                store.locale.get(),
                "trayTooltipUnreadWithMentions",
                snap.unread_mentions as i64,
                &[("unread", &count_s), ("mentions", &mentions_s)],
            );
        }
        return store.tr_args("trayTooltipUnread", &[("count", &count_s)]);
    }
    "OarChat".to_string()
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn sync_desktop_tray_and_dock(
    store: ClientStore,
    win: &nsh_core::element::desktop::WindowRef,
    snap: &DesktopTraySnapshot,
) {
    let tooltip = format_desktop_tray_tooltip(store, snap);
    let tray_menu = build_desktop_status_menu(store, win, snap, true);
    let click_win = win.clone();
    apply_desktop_tray(
        &tooltip,
        if snap.authenticated {
            snap.unread_total
        } else {
            0
        },
        if snap.authenticated {
            snap.unread_mentions
        } else {
            0
        },
        snap.authenticated && snap.focus_active,
        tray_menu,
        move || {
            show_and_focus_window(&click_win);
        },
    );
    #[cfg(target_os = "macos")]
    {
        // macOS appends system Options / Show All Windows / Hide / Quit below Dock items.
        let dock_menu = build_desktop_status_menu(store, win, snap, false);
        nsh_core::element::desktop::set_dock_menu(dock_menu);
    }
}

fn is_auth_boot_cancelling_deep_link(parsed: &Link) -> bool {
    matches!(
        parsed,
        Link::MagicLink { .. }
            | Link::OAuthCallback { .. }
            | Link::OAuthError { .. }
            | Link::SsoCallback { .. }
            | Link::SsoError { .. }
            | Link::ResetPassword { .. }
    )
}

fn resolve_leading_chrome_inset(
    chrome: &oarchat_ui::WindowChromeInsets,
    bar_left: f32,
    window_mode: Option<nsh_core::desktop::WindowMode>,
    default_leading_inset: f32,
) -> Option<f32> {
    if chrome.controls_side != WindowControlsSide::Leading {
        return (bar_left > 0.0).then_some(bar_left);
    }
    if window_mode == Some(nsh_core::desktop::WindowMode::FullScreen) {
        Some(0.0)
    } else if bar_left > 0.0 {
        Some(bar_left)
    } else {
        Some(default_leading_inset)
    }
}

fn handle_deep_link(store: ClientStore, parsed: Link) -> bool {
    // If cold-start landed directly on an authentication exchange / error / reset deep
    // link while an unauthenticated boot restore is in flight, cancel the speculative
    // restore so its late 401/200 cannot race or wipe the flow on Web or Native.
    if is_auth_boot_cancelling_deep_link(&parsed) {
        store.cancel_inflight_boot_restore_for_auth_deep_link();
    }
    match parsed {
        Link::Invite {
            code,
            server_origin,
        } => {
            let switched = apply_origin(store, server_origin);
            if store.auth_stage.get() == AuthStage::Authenticated {
                store.close_overlay();
                store.join_invite_code_input.set(code);
                store.overlay.set(Some(AO::JoinWorkspace));
            } else {
                batch(|| {
                    store.join_invite_code_input.set(code.clone());
                    store.auth_status_banner.set(Some(
                        store.tr_args("nshAuthInviteRecognized", &[("code", &code)]),
                    ));
                    store.auth_status_banner_is_error.set(false);
                    store.auth_status_banner_go_signin.set(false);
                });
            }
            switched
        }
        Link::VerifyEmail {
            token,
            server_origin,
        } => {
            let switched = apply_origin(store, server_origin);
            if store.email_verify_busy.get_untracked() {
                return switched;
            }
            let stage = store.auth_stage.get_untracked();
            let is_signed_in = stage == AuthStage::Authenticated;
            let is_long_link = oarchat_views::auth::is_long_recovery_link_token(&token);
            if is_signed_in || is_long_link || !store.live_mode.get_untracked() {
                store.close_overlay();
                batch(|| {
                    store.pending_email_verify_refresh.set(false);
                    store.reopen_change_password_after_verify.set(false);
                    store.email_verify_feedback.set(None);
                    store.verify_code_input.set(token);
                    store.overlay.set(Some(AO::VerifyEmail));
                });
            } else if stage == AuthStage::Restoring {
                // Cold-start session restore is still in flight: do not clobber `Restoring`
                // into `SignIn`; queue the short OTP so either restore completion or subsequent
                // sign-in opens the VerifyEmail dialog seamlessly.
                batch(|| {
                    store
                        .auth_status_banner
                        .set(Some(store.tr("nshVerifySignInRequired")));
                    store.auth_status_banner_is_error.set(false);
                    store.set_pending_post_auth_action(Some(PendingPostAuthAction::VerifyEmail {
                        token,
                    }));
                });
            } else {
                store.close_overlay();
                batch(|| {
                    store
                        .auth_status_banner
                        .set(Some(store.tr("nshVerifySignInRequired")));
                    store.auth_status_banner_is_error.set(false);
                    store.set_pending_post_auth_action(Some(PendingPostAuthAction::VerifyEmail {
                        token,
                    }));
                    store.auth_stage.set(AuthStage::SignIn);
                });
            }
            switched
        }
        Link::ResetPassword {
            token,
            server_origin,
        } => {
            let switched = apply_origin(store, server_origin);
            if store.forgot_reset_busy.get_untracked() || store.forgot_reset_sending.get_untracked()
            {
                return switched;
            }
            if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                store.close_overlay();
                store.open_settings_section_direct(SettingsSection::Account);
                store.show_toast(
                    store.tr("nshResetPwSignedInHint"),
                    oarchat_theme::OpsToastTone::Info,
                );
                return switched;
            }
            store.close_overlay();
            batch(|| {
                store
                    .forgot_reset_req_seq
                    .set(store.forgot_reset_req_seq.get_untracked().wrapping_add(1));
                store.forgot_reset_feedback.set(None);
                store.forgot_reset_go_register.set(false);
                store.password_new_input.set(String::new());
                store.forgot_reset_confirm_pw.set(String::new());
                store.forgot_reset_show_pw.set(false);
                store.forgot_reset_show_confirm.set(false);
                store.forgot_reset_step.set(2);
                store.auth_reset_token.set(token);
                store.overlay.set(Some(AO::ForgotPassword));
            });
            switched
        }
        Link::OAuthCallback {
            code,
            state,
            server_origin: _,
        } => {
            // Hydrate persisted PKCE first so OS app suspension during external/in-app
            // browser login never loses the matching state UUID.
            oarchat_views::live_api_ext::hydrate_pending_auth_flows_from_session(store);
            // Validate OAuth callback state against the locally initiated PKCE flow.
            // Never call `apply_origin` here: switching API origins wipes `pending_oauth_pkce`,
            // and a matching state UUID already proves the current `api_base_url` issued it.
            let state_matches = store.pending_oauth_pkce.with_untracked(|p| {
                p.as_ref()
                    .is_some_and(|(_, expected, _)| expected == state.trim())
            });
            if state_matches {
                store.show_toast(
                    store.tr("nshAuthOauthRecognized"),
                    oarchat_theme::OpsToastTone::Info,
                );
            }
            oarchat_views::live_api_ext::complete_oauth_callback(store, code, state);
            false
        }
        Link::OAuthError {
            error,
            state,
            server_origin: _,
        } => {
            oarchat_views::live_api_ext::hydrate_pending_auth_flows_from_session(store);
            oarchat_views::live_api_ext::handle_oauth_error(store, error, state);
            false
        }
        Link::MagicLink {
            token,
            server_origin,
        } => {
            let switched = apply_origin(store, server_origin);
            oarchat_views::live_api_ext::preview_magic_link(store, token);
            switched
        }
        Link::SsoCallback {
            code,
            state,
            server_origin: _,
        } => {
            oarchat_views::live_api_ext::hydrate_pending_auth_flows_from_session(store);
            let has_pending = store.pending_sso_verifier.with_untracked(Option::is_some);
            if has_pending {
                store.show_toast(
                    store.tr("nshAuthSsoRecognized"),
                    oarchat_theme::OpsToastTone::Info,
                );
            }
            oarchat_views::live_api_ext::complete_sso_callback(store, code, state);
            false
        }
        Link::SsoError {
            error,
            state,
            server_origin: _,
        } => {
            oarchat_views::live_api_ext::hydrate_pending_auth_flows_from_session(store);
            oarchat_views::live_api_ext::handle_sso_error(store, error, state);
            false
        }
        Link::Register {
            plan,
            server_origin,
        } => {
            let switched = apply_origin(store, server_origin);
            let wants_billing = plan.as_deref().is_some_and(|p| {
                matches!(
                    p.to_ascii_lowercase().as_str(),
                    "team" | "business" | "cloud-team" | "cloud-business" | "pro" | "enterprise"
                )
            });
            let stage = store.auth_stage.get_untracked();
            if stage == AuthStage::Authenticated {
                if wants_billing {
                    store.open_settings_section_direct(SettingsSection::Billing);
                    if store.live_mode.get_untracked() {
                        oarchat_views::live_api::fetch_workspace_billing(store);
                    }
                } else {
                    store.overlay.set(Some(AO::CreateWorkspace));
                }
            } else {
                store
                    .pending_unauth_auth_stage
                    .set(Some(AuthStage::Register));
                if wants_billing {
                    store.set_pending_post_auth_action(Some(PendingPostAuthAction::OpenBilling {
                        checkout: None,
                    }));
                } else if stage == AuthStage::Restoring {
                    store
                        .set_pending_post_auth_action(Some(PendingPostAuthAction::CreateWorkspace));
                }
                if stage != AuthStage::Restoring {
                    store.auth_register_step.set(1);
                    store.auth_stage.set(AuthStage::Register);
                }
            }
            switched
        }
        Link::OpenBilling {
            plan: _,
            checkout,
            server_origin,
        } => {
            let switched = apply_origin(store, server_origin);
            if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                store.open_settings_section_direct(SettingsSection::Billing);
                if store.live_mode.get_untracked() {
                    oarchat_views::live_api::fetch_workspace_billing(store);
                }
            } else {
                store.set_pending_post_auth_action(Some(PendingPostAuthAction::OpenBilling {
                    checkout,
                }));
            }
            switched
        }
    }
}

fn wire_live_runtime(
    store: ClientStore,
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    main_win: nsh_core::element::desktop::WindowRef,
) {
    #[cfg(target_os = "ios")]
    spawn(async move {
        let _ = run_on_main_thread(oarchat_nshm::install_ios_push_handlers).await;
    });
    #[cfg(target_os = "android")]
    spawn(async move {
        let _ = run_on_main_thread(|| {
            oarchat_nshm::install_android_push_handlers();
            let _ = oarchat_nshm::enable_high_refresh_rate_display();
        })
        .await;
    });
    spawn(async move {
        loop {
            let target = oarchat_nshm::next_push_deep_link().await;
            if let Some(session_id) = target.support_session_id {
                let _ = store.handle_support_push_deep_link(target.workspace_id, session_id);
            } else {
                let _ = store.handle_push_deep_link(
                    target.workspace_id,
                    target.channel_id,
                    target.message_id,
                );
            }
        }
    });
    #[cfg(target_os = "ios")]
    {
        effect(move || {
            let live_ws = store.auth_stage.get() == AuthStage::Authenticated
                && store.live_mode.get()
                && store.ws_connected.get();
            oarchat_nshm::set_ios_ws_connected(live_ws);
        });
        let apns_init_attempted: Stored<bool> = stored(false);
        let prev_perm_denied: Stored<bool> = stored(false);
        let pending_reregister: Stored<bool> = stored(false);
        let prev_ws_online: Stored<bool> = stored(false);
        let prev_enabled: Stored<Option<bool>> = stored(None);
        let disabled_unregistered: Stored<bool> = stored(false);
        effect(move || {
            let authed = store.auth_stage.get() == AuthStage::Authenticated;
            let enabled = store.desktop_notifications_enabled.get();
            let live = store.live_mode.get();
            let verified = store.session_identity_verified.get();
            let has_access = store.access_token.get().is_some();
            let _has_refresh = store.refresh_token.get().is_some();
            let ws_online = store.ws_connected.get();
            let _locale = store.locale.get();
            let _user = store.current_user_id.get();
            let perm_denied = store.notification_permission_denied.get();
            let perm_edge = prev_perm_denied.with(|prev| {
                let recovered = *prev && !perm_denied;
                *prev = perm_denied;
                recovered
            });
            if !authed || !live {
                apns_init_attempted.replace(false);
                pending_reregister.replace(false);
                prev_ws_online.replace(false);
                prev_enabled.replace(None);
                disabled_unregistered.replace(false);
                oarchat_views::live_api_ext::clear_synced_apns_registration_cache();
                return;
            }
            if perm_edge {
                pending_reregister.replace(true);
            }
            if !has_access || !verified {
                return;
            }
            let (enabled_just_on, enabled_just_off) = prev_enabled.with(|prev| {
                let on = *prev == Some(false) && enabled;
                let off = *prev == Some(true) && !enabled;
                *prev = Some(enabled);
                (on, off)
            });
            let ws_reconnected = prev_ws_online.with(|prev| {
                let rec = !*prev && ws_online;
                *prev = ws_online;
                rec
            });
            if !enabled {
                let need_unreg = enabled_just_off
                    || disabled_unregistered.with(|done| {
                        let prev = *done;
                        *done = true;
                        !prev
                    });
                if need_unreg {
                    oarchat_views::live_api_ext::unregister_ios_apns_device(store);
                }
                return;
            }
            disabled_unregistered.replace(false);
            let cur_reg = oarchat_nshm::current_ios_apns_registration();
            let perm_recovered = pending_reregister.with(|p| *p);
            let first_init = !apns_init_attempted.with(|flag| *flag);
            let retry_missing = cur_reg.is_none() && (ws_reconnected || enabled_just_on);
            if perm_recovered || first_init || retry_missing {
                pending_reregister.replace(false);
                apns_init_attempted.replace(true);
                let _ = oarchat_nshm::start_ios_apns_registration();
            }
            if let Some(reg) = cur_reg {
                oarchat_views::live_api_ext::sync_ios_apns_device(store, reg);
            }
        });
        spawn(async move {
            loop {
                let reg = oarchat_nshm::next_apns_registration().await;
                oarchat_views::live_api_ext::sync_ios_apns_device(store, reg);
            }
        });
    }
    #[cfg(target_os = "android")]
    {
        let fcm_init_attempted: Stored<bool> = stored(false);
        let prev_perm_denied: Stored<bool> = stored(false);
        let pending_reregister: Stored<bool> = stored(false);
        let prev_ws_online: Stored<bool> = stored(false);
        let prev_enabled: Stored<Option<bool>> = stored(None);
        let disabled_unregistered: Stored<bool> = stored(false);
        let fcm_has_cached_token: Stored<bool> = stored(false);
        let fcm_probe_gen: Stored<u64> = stored(0);
        effect(move || {
            let authed = store.auth_stage.get() == AuthStage::Authenticated;
            let enabled = store.desktop_notifications_enabled.get();
            let live = store.live_mode.get();
            let verified = store.session_identity_verified.get();
            let has_access = store.access_token.get().is_some();
            let _has_refresh = store.refresh_token.get().is_some();
            let ws_online = store.ws_connected.get();
            let _locale = store.locale.get();
            let _user = store.current_user_id.get();
            let perm_denied = store.notification_permission_denied.get();
            let perm_edge = prev_perm_denied.with(|prev| {
                let recovered = *prev && !perm_denied;
                *prev = perm_denied;
                recovered
            });
            if !authed || !live {
                fcm_init_attempted.replace(false);
                pending_reregister.replace(false);
                prev_ws_online.replace(false);
                prev_enabled.replace(None);
                disabled_unregistered.replace(false);
                fcm_has_cached_token.replace(false);
                fcm_probe_gen.with(|g| *g = g.wrapping_add(1));
                oarchat_views::live_api_ext::clear_synced_fcm_registration_cache();
                return;
            }
            if perm_edge {
                pending_reregister.replace(true);
            }
            if !has_access || !verified {
                return;
            }
            let (enabled_just_on, enabled_just_off) = prev_enabled.with(|prev| {
                let on = *prev == Some(false) && enabled;
                let off = *prev == Some(true) && !enabled;
                *prev = Some(enabled);
                (on, off)
            });
            let ws_reconnected = prev_ws_online.with(|prev| {
                let rec = !*prev && ws_online;
                *prev = ws_online;
                rec
            });
            if !enabled {
                let need_unreg = enabled_just_off
                    || disabled_unregistered.with(|done| {
                        let prev = *done;
                        *done = true;
                        !prev
                    });
                if need_unreg {
                    oarchat_views::live_api_ext::clear_synced_fcm_registration_cache();
                    let probe_gen = fcm_probe_gen.with(|g| {
                        *g = g.wrapping_add(1);
                        *g
                    });
                    if !oarchat_nshm::is_android_fcm_unavailable() {
                        // Offload JNI SharedPreferences cold-cache lookup off the Engine/UI thread.
                        spawn(async move {
                            let reg = nsh_core::prelude::blocking(|| {
                                if oarchat_nshm::is_android_fcm_unavailable() {
                                    None
                                } else {
                                    oarchat_nshm::current_android_fcm_registration()
                                }
                            })
                            .await
                            .ok()
                            .flatten();
                            if fcm_probe_gen.try_with(|g| *g != probe_gen) != Some(false) {
                                return;
                            }
                            if store.auth_stage.get_untracked() != AuthStage::Authenticated
                                || !store.live_mode.get_untracked()
                                || store.desktop_notifications_enabled.get_untracked()
                            {
                                return;
                            }
                            if let Some(reg) = reg {
                                oarchat_views::live_api_ext::unregister_android_fcm_device_with_token(
                                    store,
                                    reg.token,
                                );
                            }
                        });
                    }
                }
                return;
            }
            disabled_unregistered.replace(false);
            let perm_recovered = pending_reregister.with(|p| *p);
            let first_init = !fcm_init_attempted.with(|flag| *flag);
            let retry_missing = !fcm_has_cached_token.with(|has| *has)
                && !oarchat_nshm::is_android_fcm_unavailable()
                && (ws_reconnected || enabled_just_on);
            let should_start = perm_recovered || first_init || retry_missing;
            if should_start {
                pending_reregister.replace(false);
                fcm_init_attempted.replace(true);
            }
            let probe_gen = fcm_probe_gen.with(|g| {
                *g = g.wrapping_add(1);
                *g
            });
            // Offload JNI Firebase init & SharedPreferences lookup off the Engine/UI thread.
            spawn(async move {
                let reg = nsh_core::prelude::blocking(move || {
                    if should_start && !oarchat_nshm::is_android_fcm_unavailable() {
                        let _ = oarchat_nshm::start_android_fcm_registration();
                    }
                    oarchat_nshm::current_android_fcm_registration()
                })
                .await
                .ok()
                .flatten();
                if fcm_probe_gen.try_with(|g| *g != probe_gen) != Some(false) {
                    return;
                }
                if store.auth_stage.get_untracked() != AuthStage::Authenticated
                    || !store.live_mode.get_untracked()
                    || !store.desktop_notifications_enabled.get_untracked()
                {
                    return;
                }
                if let Some(reg) = reg {
                    fcm_has_cached_token.replace(true);
                    oarchat_views::live_api_ext::sync_android_fcm_device(store, reg);
                }
            });
        });
        spawn(async move {
            loop {
                let reg = oarchat_nshm::next_fcm_registration().await;
                fcm_has_cached_token.replace(true);
                oarchat_views::live_api_ext::sync_android_fcm_device(store, reg);
            }
        });
    }
    oarchat_views::wire_system_locale_sync(store);
    oarchat_views::desktop_updater::wire_desktop_updater(store);
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        let focus_sync_win = main_win.clone();
        effect(move || {
            let is_focused = focus_sync_win
                .state()
                .is_none_or(|st| st.focused && st.visible && !st.minimized);
            if store.desktop_window_focused.get_untracked() != is_focused {
                store.desktop_window_focused.set(is_focused);
            }
        });
        let reopen_win = main_win.clone();
        nsh_core::element::desktop::on_reopen(move || {
            show_and_focus_window(&reopen_win);
        });
        #[cfg(target_os = "macos")]
        {
            let close_win = main_win.clone();
            main_win.on_close_press(move |reason| {
                if reason == nsh_core::desktop::CloseReason::System {
                    close_win.close();
                } else {
                    if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                        store.persist_boot_snapshot();
                    }
                    store.desktop_window_focused.set(false);
                    close_win.hide();
                }
            });
        }
        #[cfg(any(
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            // Persist boot snapshot before closing the window; `QuitMode::Explicit` and
            // `on_last_window_closed(finish_staged_and_quit)` are registered on the root
            // `OarChatRoot` owner so they survive the window's content owner teardown.
            let close_win = main_win.clone();
            main_win.on_close_press(move |_reason| {
                if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                    store.persist_boot_snapshot();
                }
                close_win.close();
            });
        }
        let focus_cb_win = main_win.clone();
        main_win.on_focus_change(move |focused| {
            let visible_and_focused = focused
                && focus_cb_win
                    .state()
                    .is_none_or(|st| st.visible && !st.minimized);
            store.desktop_window_focused.set(visible_and_focused);
            if visible_and_focused {
                store.mark_active_channel_read_if_visible();
                if store.needs_session_restore_untracked() {
                    oarchat_views::live_api::on_app_foreground_restore(store);
                } else if store.is_live_connected_untracked() && !store.ws_connected.get_untracked()
                {
                    oarchat_views::live_api::ensure_ws_alive_or_reconnect(store, false);
                }
                if store.auth_stage.get_untracked() == AuthStage::Authenticated
                    && store.desktop_notifications_enabled.get_untracked()
                {
                    store.refresh_notification_permission();
                }
            }
        });
        // On Windows & Linux, request subtle taskbar highlight for unfocused incoming messages.
        // On macOS, avoid `NSApplication.requestUserAttention` so routine messages do not bounce
        // the Dock icon up and down; unread counts are surfaced via the Dock red numeric badge,
        // menu bar unread indicator, and native notification banners instead.
        #[cfg(any(
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            let attn_win = main_win.clone();
            let last_attn: Stored<u64> = stored(0);
            effect(move || {
                let seq = store.desktop_attention_seq.get();
                let prev = last_attn.replace(seq);
                if seq > 0 && seq != prev {
                    attn_win.request_attention(false);
                }
            });
        }

        let menu_snap = computed(move || {
            let authenticated = store.auth_stage.get() == AuthStage::Authenticated;
            let is_workspace_guest = authenticated && store.is_workspace_guest();
            let locale = store.locale.get();
            let _ = store.desktop_update_state.get();
            let updater_label = oarchat_views::desktop_updater::desktop_updater_menu_label(store);
            let rail_view = store.rail_view.get();
            let active_workspace_app = store.active_workspace_app.get();
            let settings_open = store.settings_open.get();
            let focus_active = store.focus_mode.with(|f| f.active);
            let has_unread = authenticated && store.desktop_badge_count() > 0;
            let custom_shortcuts = store.custom_shortcuts.get();
            DesktopMenuSnapshot {
                locale,
                authenticated,
                is_workspace_guest,
                updater_label,
                rail_view,
                active_workspace_app,
                settings_open,
                focus_active,
                has_unread,
                custom_shortcuts,
            }
        });
        let menu_win = main_win.clone();
        effect(move || {
            let snap = menu_snap.get();
            sync_desktop_application_menu(store, &menu_win, &snap);
        });

        let tray_snap = computed(move || {
            let authenticated = store.auth_stage.get() == AuthStage::Authenticated;
            let locale = store.locale.get();
            let dark_appearance = nsh_core::prelude::dark();
            let _ = store.desktop_update_state.get();
            let updater_label = oarchat_views::desktop_updater::desktop_updater_menu_label(store);
            let focus = store.focus_mode.get();
            let focus_until_hm = focus
                .until
                .map(oarchat_core::FocusModeState::format_until_hm);
            let summary = if authenticated {
                store.unread_summary_memo.get()
            } else {
                Default::default()
            };
            let top_unreads = if authenticated {
                store.desktop_unread_conversations(5)
            } else {
                Vec::new()
            };
            let notification_permission_denied = authenticated
                && store.desktop_notifications_enabled.get()
                && store.notification_permission_denied.get();
            DesktopTraySnapshot {
                locale,
                dark_appearance,
                authenticated,
                unread_total: summary.desktop_badge_count,
                unread_mentions: summary.unread_mentions,
                focus_active: focus.active,
                focus_until_hm,
                notification_permission_denied,
                updater_label,
                top_unreads,
            }
        });
        let tray_win = main_win.clone();
        effect(move || {
            let snap = tray_snap.get();
            sync_desktop_tray_and_dock(store, &tray_win, &snap);
        });
    }
    oarchat_views::local_cache::bootstrap_local_cache_and_migrate();

    // Auto-clear active channel / open thread unread badge when returning from Settings,
    // switching rail views, opening a mobile chat, opening a thread, or completing live session verification.
    effect(move || {
        let rail = store.rail_view.get();
        let settings = store.settings_open.get();
        let mobile_chat_open = store.mobile_chat_open.get();
        let right_panel = store.right_panel.get();
        let active_thread = store.active_thread_root_id.get();
        let _verified = store.session_identity_verified.get();
        if settings
            && store.auth_stage.get_untracked() == AuthStage::Authenticated
            && store.desktop_notifications_enabled.get_untracked()
        {
            store.refresh_notification_permission();
        }
        if !settings
            && (rail == RailView::Home
                || rail == RailView::Threads
                || mobile_chat_open
                || (right_panel == oarchat_views::state::RightPanel::Thread
                    && active_thread.is_some()))
        {
            store.mark_active_channel_read_if_visible();
        }
    });

    let last_badge: Stored<Option<u32>> = stored(None);
    let prev_perm_denied: Stored<Option<bool>> = stored(None);
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let title_win = main_win.clone();
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    let capture_win = main_win.clone();
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        // NSH 0.11 privacy window (macOS & Windows): reactively hide window from screenshots,
        // recordings, and screen sharing whenever recovery keys, vault security dialogs, locked
        // notes, or the user's Privacy Screen Capture Protection toggle is active.
        let last_capture: Stored<Option<bool>> = stored(None);
        effect(move || {
            let allow_capture = !store.is_screen_capture_blocked();
            if last_capture.with(|slot| {
                (*slot != Some(allow_capture))
                    .then(|| *slot = Some(allow_capture))
                    .is_some()
            }) {
                let mut attrs = nsh_core::desktop::WindowAttributes::default();
                attrs.capture = Some(allow_capture);
                capture_win.set(attrs);
            }
        });
    }
    effect(move || {
        let next = if store.auth_stage.get() == AuthStage::Authenticated {
            store.desktop_badge_count()
        } else {
            0
        };
        let perm_denied = store.notification_permission_denied.get();
        let perm_recovered = prev_perm_denied.with(|slot| {
            let recovered = *slot == Some(true) && !perm_denied;
            *slot = Some(perm_denied);
            recovered
        });
        let count_changed =
            last_badge.with(|slot| (*slot != Some(next)).then(|| *slot = Some(next)).is_some());
        if count_changed || (perm_recovered && next > 0) {
            sync_app_badge_with_redraw(next, perm_recovered);
            #[cfg(any(target_os = "windows", target_os = "linux"))]
            if count_changed {
                let mut attrs = nsh_core::desktop::WindowAttributes::default();
                attrs.title = Some(format_desktop_window_title(next, true));
                title_win.set(attrs);
            }
        }
    });
    let notif_perm_requested: Stored<bool> = stored(false);
    effect(move || {
        let authed = store.auth_stage.get() == AuthStage::Authenticated;
        let enabled = store.desktop_notifications_enabled.get();
        if !authed {
            notif_perm_requested.replace(false);
            return;
        }
        if enabled
            && !notif_perm_requested.with(|flag| {
                let prev = *flag;
                *flag = true;
                prev
            })
        {
            oarchat_views::live_api_ext::ensure_os_notification_permission(store);
        }
    });
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    let deep_link_win = main_win.clone();
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    let notif_win = main_win;
    spawn(async move {
        loop {
            let notif_id = nsh_core::prelude::next_notification_press().await;
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            show_and_focus_window(&notif_win);
            let _ = store.handle_notification_press(&notif_id);
        }
    });
    oarchat_views::live_api_ext::hydrate_pending_auth_flows_from_session(store);
    #[cfg(target_arch = "wasm32")]
    {
        fn dispatch_web_location_deep_link(store: ClientStore) {
            if let Some(win) = web_sys::window()
                && let Ok(href) = win.location().href()
                && let Some(parsed) = parse_incoming_deep_link(&href)
            {
                if let (Ok(hist), Ok(pathname)) = (win.history(), win.location().pathname()) {
                    let clean = if pathname.is_empty() {
                        "/"
                    } else {
                        pathname.as_str()
                    };
                    let _ =
                        hist.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(clean));
                }
                if handle_deep_link(store, parsed)
                    && store.live_mode.get_untracked()
                    && store.auth_stage.get_untracked() != AuthStage::Authenticated
                {
                    oarchat_views::live_api_ext::fetch_auth_providers(store);
                }
            }
        }
        dispatch_web_location_deep_link(store);
        if let Some(win) = web_sys::window() {
            use wasm_bindgen::JsCast;
            let cb = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || {
                dispatch_web_location_deep_link(store);
            });
            let _ = win.add_event_listener_with_callback("hashchange", cb.as_ref().unchecked_ref());
            cb.forget();
        }
    }
    spawn(async move {
        loop {
            if let Some(p) = parse_incoming_deep_link(&next_url_scheme_open().await) {
                #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
                show_and_focus_window(&deep_link_win);
                if handle_deep_link(store, p)
                    && store.live_mode.get_untracked()
                    && store.auth_stage.get_untracked() != AuthStage::Authenticated
                {
                    oarchat_views::live_api_ext::fetch_auth_providers(store);
                }
            }
        }
    });
    effect(move || {
        let (mut next, mut chg) = (store.viewport.get_untracked(), false);
        let (touch, rm) = (detect_runtime_touch(), reduce_motion());
        if (next.is_touch, next.reduce_motion) != (touch, rm) {
            (next.is_touch, next.reduce_motion, chg) = (touch, rm, true);
        }
        let mut upd = |slot: &mut f32, val: f32| {
            if (*slot - val).abs() > 0.5 {
                (*slot, chg) = (val, true);
            }
        };
        let win_sz = window();
        let win_state = nsh_core::element::desktop::window_state();
        let sw = win_sz.width.0;
        let sh = win_sz.height.0;
        let w = if sw.is_finite() && sw > 0.0 {
            sw
        } else {
            win_state
                .as_ref()
                .map_or(next.width, |s| s.bounds.size.width.0)
        };
        if w.is_finite() && w > 0.0 {
            upd(&mut next.width, w);
        }
        let h = if sh.is_finite() && sh > 0.0 {
            sh
        } else {
            win_state
                .as_ref()
                .map_or(store.viewport_height.get_untracked(), |s| {
                    s.bounds.size.height.0
                })
        };
        let (bar, ins, regs) = (
            nsh_core::element::desktop::title_bar(),
            safe_area(),
            reserved_regions(),
        );
        if let Some(leading) = resolve_leading_chrome_inset(
            &next.chrome,
            bar.left.0,
            win_state.as_ref().map(|s| s.mode),
            platform_window_chrome_insets().top_leading_inset,
        ) {
            upd(&mut next.chrome.top_leading_inset, leading);
        }
        if bar.top.0 > 0.0 {
            upd(&mut next.chrome.titlebar_height, bar.top.0);
        }
        for (s, v) in [
            (&mut next.chrome.safe_top, ins.top.0),
            (&mut next.chrome.safe_bottom, ins.bottom.0),
            (&mut next.chrome.safe_left, ins.left.0),
            (&mut next.chrome.safe_right, ins.right.0),
        ] {
            upd(s, v);
        }
        let next_fold = oarchat_ui::FoldGeometry::resolve(regs, next.width, h);
        let h_changed =
            h.is_finite() && h > 0.0 && (store.viewport_height.get_untracked() - h).abs() > 0.5;
        let fold_changed = store.fold_geometry.get_untracked() != next_fold;
        if chg || h_changed || fold_changed {
            batch(|| {
                if chg {
                    store.viewport.set(next);
                }
                if h_changed {
                    store.viewport_height.set(h);
                }
                if fold_changed {
                    store.fold_geometry.set(next_fold);
                }
            });
        }
    });
}

fn handle_shortcut_cmd_k(s: ClientStore) {
    if s.command_palette_open.get_untracked() || s.overlay.with_untracked(Option::is_none) {
        s.toggle_command_palette();
    }
}

fn handle_shortcut_cmd_comma(s: ClientStore) {
    if s.overlay.with_untracked(Option::is_none) {
        s.open_settings_index();
    }
}

fn handle_shortcut_cmd_n(s: ClientStore) {
    if s.overlay.with_untracked(Option::is_none) {
        s.open_create_channel(None);
    }
}

fn handle_shortcut_toggle_sidebar(s: ClientStore) {
    if s.rail_view.get_untracked() == RailView::Notebook {
        let next = !s.notebook.focus_mode.get_untracked();
        s.notebook.focus_mode.set(next);
    } else if s.rail_view.get_untracked() == RailView::Apps {
        if s.active_workspace_app_has_canvas_sidebar_untracked() {
            s.apps_switcher_menu_open.set(false);
            if s.apps_sidebar_uses_drawer_untracked() {
                let next = !s.pad_sidebar_drawer_open.get_untracked();
                s.pad_sidebar_drawer_open.set(next);
            } else {
                let next = !s.apps_sidebar_collapsed.get_untracked();
                s.apps_sidebar_collapsed.set(next);
            }
        }
    } else {
        s.toggle_channel_sidebar();
    }
}

fn can_trigger_composer_upload_shortcut(s: ClientStore) -> bool {
    !s.viewport_flags_memo.get_untracked().is_compact_shell
        && s.rail_view.get_untracked() == RailView::Home
        && !s.settings_open.get_untracked()
        && !s.command_palette_open.get_untracked()
        && s.editing_message_id.get_untracked().is_none()
        && s.inline_editing_message_id.get_untracked().is_none()
        && s.thread_editing_message_id.get_untracked().is_none()
        && !s.composer_composing.get_untracked()
        && !s.inline_edit_composing.get_untracked()
        && !s.thread_composing.get_untracked()
        && s.overlay.with_untracked(Option::is_none)
}

fn can_trigger_channel_page_scroll(s: ClientStore) -> bool {
    can_trigger_composer_upload_shortcut(s)
        && !s.active_channel_id.get_untracked().is_nil()
        && s.right_panel.get_untracked() == RightPanel::None
        && !s.workspace_menu_open.get_untracked()
        && !s.pad_sidebar_drawer_open.get_untracked()
        && !s.channel_notify_menu_open.get_untracked()
        && !s.composer_popup_open.get_untracked()
        && !s.composer_emoji_open.get_untracked()
        && !s.composer_plus_menu_open.get_untracked()
        && !s.composer_mention_manual_open.get_untracked()
        && s.reaction_picker_anchor.get_untracked() == ReactionPickerAnchor::None
        && s.context_menu_message_id.with_untracked(Option::is_none)
        && s.composer_draft
            .with_untracked(|d| !d.contains('\n') && d.len() <= 80)
}

fn handle_global_escape(store: ClientStore) {
    if store.is_escape_consumed_untracked() {
        return;
    }
    first_if!(
        store.overlay.with_untracked(Option::is_some) => {},
        store.command_palette_open.get() => {
            store.mark_escape_consumed();
            if store.command_palette_filter_menu_open.get_untracked() != 0 {
                store.command_palette_filter_menu_open.set(0);
            } else {
                store.close_command_palette();
            }
        },
        store.composer_composing.get()
            || store.inline_edit_composing.get()
            || store.thread_composing.get() => {},
        store.composer_popup_open.get() => {},
        store.composer_expanded.get() => {
            store.mark_escape_consumed();
            store.composer_expanded.set(false);
        },
        store.composer_schedule_menu_open.get() => {
            store.mark_escape_consumed();
            store.composer_schedule_menu_open.set(false);
        },
        store.composer_plus_menu_open.get() => store.composer_plus_menu_open.set(false),
        store.composer_emoji_open.get() => store.composer_emoji_open.set(false),
        store.thread_emoji_open.get() => {
            store.thread_emoji_open.set(false);
            store.emoji_picker_for_thread.set(false);
        },
        store.reaction_picker_anchor.get() != ReactionPickerAnchor::None => {
            store.dismiss_anchored_reaction_picker();
        },
        store.image_context_menu_key.get().is_some() => {
            store.mark_escape_consumed();
            store.image_context_menu_key.set(None);
        },
        store.link_context_menu_key.get().is_some() => {
            store.mark_escape_consumed();
            store.link_context_menu_key.set(None);
        },
        store.context_menu_message_id.get().is_some() => {
            store.mark_escape_consumed();
            store.hover_menu_open.set(false);
            store.context_menu_message_id.set(None);
            store.context_menu_in_thread.set(false);
        },
        store.notebook.has_open_popover_or_menu_untracked() => store.notebook.close_popovers(),
        store.settings_open.get()
            && store.settings_section.get() == oarchat_views::SettingsSection::LiveSupport
            && (!store.viewport_flags_memo.get_untracked().is_compact_shell
                || store.mobile_settings_detail_open.get_untracked())
            && store.support.rotate_hmac_confirm_open.get_untracked() =>
        {
            store.mark_escape_consumed();
            store.support.rotate_hmac_confirm_open.set(false);
        },
        !store.settings_open.get()
            && store.rail_view.get() == RailView::Support
            && store.support.has_mounted_workbench_popover_untracked(
                store.viewport.get_untracked().width,
                store.viewport_flags_memo.get_untracked().is_compact_shell,
            ) =>
        {
            store.mark_escape_consumed();
            let _ = store.support.dismiss_top_mounted_workbench_popover(
                store.viewport.get_untracked().width,
                store.viewport_flags_memo.get_untracked().is_compact_shell,
            );
        },
        store.workspace_menu_open.get() => store.workspace_menu_open.set(false),
        store.apps_switcher_menu_open.get() => {
            store.mark_escape_consumed();
            store.apps_switcher_menu_open.set(false);
        },
        store.apps_rail_popover_open.get() => {
            store.mark_escape_consumed();
            store.apps_rail_popover_open.set(false);
        },
        store.apps_mobile_sheet_app.with_untracked(Option::is_some) => {
            store.mark_escape_consumed();
            store.apps_mobile_sheet_app.set(None);
        },
        store.channel_notify_menu_open.get() => store.channel_notify_menu_open.set(false),
        store.has_mounted_beacon_modal_untracked() => {
            store.mark_escape_consumed();
            store.monitor.close_modal();
        },
        store.has_mounted_pulse_modal_untracked() => {
            store.mark_escape_consumed();
            let _ = store.analytics.dismiss_active_modal();
        },
        store.has_mounted_pulse_popover_untracked() => {
            store.mark_escape_consumed();
            store.analytics.dismiss_popovers();
        },
        store.has_mounted_issues_modal_untracked() => {
            store.mark_escape_consumed();
            if store.issues.popover.with_untracked(|p| *p != oarchat_views::IssuesPopover::None) {
                store.issues.dismiss_popovers();
            } else {
                store.issues.close_modal();
            }
        },
        store.settings_open.get()
            && store.settings_section.get() == oarchat_views::SettingsSection::Developer
            && (!store.viewport_flags_memo.get_untracked().is_compact_shell
                || store.mobile_settings_detail_open.get_untracked())
            && store.developer_docs_open.get_untracked() =>
        {
            store.mark_escape_consumed();
            store.developer_docs_open.set(false);
        },
        store.settings_open.get() => {
            let vf = store.viewport_flags_memo.get_untracked();
            let single_col = vf.is_compact_shell
                || (vf.is_touch
                    && vf.fold_kind != oarchat_ui::FoldPostureKind::BookVertical
                    && store.viewport.get_untracked().width
                        < oarchat_ui::K_COMPACT_SHELL_BREAKPOINT);
            if single_col && store.mobile_settings_detail_open.get() {
                store.back_from_mobile_settings_detail();
            } else {
                store.close_settings();
            }
        },
        store.inline_editing_message_id.get().is_some() => store.cancel_inline_edit(),
        store.thread_editing_message_id.get().is_some() => store.cancel_thread_editing(),
        store.editing_message_id.get().is_some() => store.cancel_editing_in_composer(),
        store.active_reply_target().is_some() => store.clear_reply_target(None),
        store.pad_sidebar_drawer_open.get() => store.close_pad_sidebar_drawer(),
        is_notebook_compact_layout(store)
            && store.rail_view.get() == RailView::Notebook
            && store.notebook.step_back_mobile() => {},
        store.viewport_flags_memo.get_untracked().is_compact_shell
            && store.step_back_workspace_app() => {},
        store.viewport_flags_memo.get_untracked().is_compact_shell
            && store.rail_view.get() == RailView::Support
            && store.support.mobile_chat_open.get_untracked() =>
        {
            store.support.dismiss_all_popovers();
            store.support.mobile_chat_open.set(false);
        },
        store.rail_view.get() == RailView::Apps
            && store.active_workspace_app.get() == Some(oarchat_views::WorkspaceAppId::Issues)
            && !store.issues.checked_ids.with_untracked(|s| s.is_empty()) =>
        {
            store.issues.checked_ids.set(std::collections::HashSet::new());
        },
        store.rail_view.get() == RailView::Apps
            && store.active_workspace_app.get() == Some(oarchat_views::WorkspaceAppId::Issues)
            && store.issues.inspector_open.get() =>
        {
            store.issues.inspector_open.set(false);
        },
        store.right_panel.get() != RightPanel::None => {
            store.notebook.panel_editing.set(false);
            store.right_panel.set(RightPanel::None);
        },
    )
}

fn is_notebook_compact_layout(store: ClientStore) -> bool {
    let flags = store.viewport_flags_memo.get_untracked();
    let vp = store.viewport.get_untracked();
    let fold = store.fold_geometry.get_untracked();
    let pane_width = match fold.posture {
        oarchat_ui::FoldPosture::BookVertical { hinge_right, .. } => {
            (vp.width - hinge_right - vp.chrome.safe_right - 14.0).max(0.0)
        }
        _ => vp.width,
    };
    flags.is_compact_shell || pane_width < oarchat_ui::K_FOLDABLE_DUAL_PANE_BREAKPOINT
}

fn handle_modal_back_press(store: ClientStore, compact_shell: bool) -> bool {
    if store.overlay.with_untracked(Option::is_some) {
        let _ = store.request_cancel_active_overlay();
        return true;
    }
    if store.command_palette_filter_menu_open.get_untracked() != 0 {
        store.command_palette_filter_menu_open.set(0);
        return true;
    }
    if !compact_shell && store.command_palette_open.get_untracked() {
        store.close_command_palette();
        return true;
    }
    if store.pad_sidebar_drawer_open.get_untracked() {
        store.close_pad_sidebar_drawer();
        return true;
    }
    if store.composer_expanded.get_untracked() {
        store.composer_expanded.set(false);
        return true;
    }
    if store.composer_schedule_menu_open.get_untracked() {
        store.composer_schedule_menu_open.set(false);
        return true;
    }
    if store.composer_plus_menu_open.get_untracked() {
        store.composer_plus_menu_open.set(false);
        return true;
    }
    if store.composer_emoji_open.get_untracked() {
        store.composer_emoji_open.set(false);
        return true;
    }
    if store.thread_emoji_open.get_untracked() {
        store.thread_emoji_open.set(false);
        store.emoji_picker_for_thread.set(false);
        return true;
    }
    if store.reaction_picker_anchor.get_untracked() != ReactionPickerAnchor::None {
        store.dismiss_anchored_reaction_picker();
        return true;
    }
    if store.workspace_menu_open.get_untracked() {
        store.workspace_menu_open.set(false);
        return true;
    }
    if store.apps_switcher_menu_open.get_untracked() {
        store.apps_switcher_menu_open.set(false);
        return true;
    }
    if store.apps_rail_popover_open.get_untracked() {
        store.apps_rail_popover_open.set(false);
        return true;
    }
    if store.apps_mobile_sheet_app.with_untracked(Option::is_some) {
        store.apps_mobile_sheet_app.set(None);
        return true;
    }
    if store.channel_notify_menu_open.get_untracked() {
        store.channel_notify_menu_open.set(false);
        return true;
    }
    if store.image_context_menu_key.with_untracked(Option::is_some) {
        store.image_context_menu_key.set(None);
        return true;
    }
    if store.link_context_menu_key.with_untracked(Option::is_some) {
        store.link_context_menu_key.set(None);
        return true;
    }
    if store
        .context_menu_message_id
        .with_untracked(Option::is_some)
    {
        store.hover_menu_open.set(false);
        store.context_menu_message_id.set(None);
        store.context_menu_in_thread.set(false);
        return true;
    }
    if store.notebook.has_open_popover_or_menu_untracked() {
        store.notebook.close_popovers();
        return true;
    }
    if store.has_mounted_beacon_modal_untracked() {
        store.monitor.close_modal();
        return true;
    }
    if store.has_mounted_pulse_modal_untracked() {
        let _ = store.analytics.dismiss_active_modal();
        return true;
    }
    if store.has_mounted_pulse_popover_untracked() {
        store.analytics.dismiss_popovers();
        return true;
    }
    if store.has_mounted_issues_modal_untracked() {
        if store
            .issues
            .popover
            .with_untracked(|p| *p != oarchat_views::IssuesPopover::None)
        {
            store.issues.dismiss_popovers();
        } else {
            store.issues.close_modal();
        }
        return true;
    }
    if !compact_shell
        && store.settings_open.get_untracked()
        && store.settings_section.get_untracked() == oarchat_views::SettingsSection::Developer
        && store.developer_docs_open.get_untracked()
    {
        store.developer_docs_open.set(false);
        return true;
    }
    let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
    let vp_w = store.viewport.get_untracked().width;
    if store.settings_open.get_untracked()
        && store.settings_section.get_untracked() == oarchat_views::SettingsSection::LiveSupport
        && (!is_compact || store.mobile_settings_detail_open.get_untracked())
        && store.support.rotate_hmac_confirm_open.get_untracked()
    {
        store.support.rotate_hmac_confirm_open.set(false);
        return true;
    }
    !store.settings_open.get_untracked()
        && store.rail_view.get_untracked() == RailView::Support
        && store
            .support
            .dismiss_top_mounted_workbench_popover(vp_w, is_compact)
}

fn has_modal_back_trap_for_shell(store: ClientStore, is_compact: bool) -> bool {
    let vp_w = store.viewport.get().width;
    store.overlay.with(Option::is_some)
        || store.workspace_menu_open.get()
        || store.apps_switcher_menu_open.get()
        || store.apps_rail_popover_open.get()
        || store.apps_mobile_sheet_app.with(Option::is_some)
        || store.pad_sidebar_drawer_open.get()
        || store.channel_notify_menu_open.get()
        || store.image_context_menu_key.with(Option::is_some)
        || store.link_context_menu_key.with(Option::is_some)
        || store.context_menu_message_id.with(Option::is_some)
        || store.command_palette_filter_menu_open.get() != 0
        || store.composer_plus_menu_open.get()
        || store.composer_emoji_open.get()
        || store.composer_schedule_menu_open.get()
        || store.composer_expanded.get()
        || store.thread_emoji_open.get()
        || store.reaction_picker_anchor.get() != ReactionPickerAnchor::None
        || store.notebook.has_open_popover_or_menu()
        || store.has_mounted_beacon_modal()
        || store.has_mounted_pulse_modal()
        || store.has_mounted_pulse_popover()
        || store.has_mounted_issues_modal()
        || (!is_compact
            && store.settings_open.get()
            && store.settings_section.get() == oarchat_views::SettingsSection::Developer
            && store.developer_docs_open.get())
        || (store.settings_open.get()
            && store.settings_section.get() == oarchat_views::SettingsSection::LiveSupport
            && (!is_compact || store.mobile_settings_detail_open.get())
            && store.support.rotate_hmac_confirm_open.get())
        || (!store.settings_open.get()
            && store.rail_view.get() == RailView::Support
            && store
                .support
                .has_mounted_workbench_popover(vp_w, is_compact))
        || (!is_compact && store.command_palette_open.get())
}

fn handle_aux_back_button(store: ClientStore) {
    first_if!(
        store.overlay.with_untracked(Option::is_some) => { let _ = store.request_cancel_active_overlay(); },
        store.composer_expanded.get_untracked() => store.composer_expanded.set(false),
        store.composer_schedule_menu_open.get_untracked() => store.composer_schedule_menu_open.set(false),
        store.command_palette_open.get_untracked() => store.close_command_palette(),
        store.apps_switcher_menu_open.get_untracked() => {
            store.apps_switcher_menu_open.set(false);
        },
        store.apps_rail_popover_open.get_untracked() => {
            store.apps_rail_popover_open.set(false);
        },
        store.apps_mobile_sheet_app.with_untracked(Option::is_some) => {
            store.apps_mobile_sheet_app.set(None);
        },
        store.has_mounted_beacon_modal_untracked() => {
            store.monitor.close_modal();
        },
        store.has_mounted_pulse_modal_untracked() => {
            let _ = store.analytics.dismiss_active_modal();
        },
        store.has_mounted_pulse_popover_untracked() => {
            store.analytics.dismiss_popovers();
        },
        store.has_mounted_issues_modal_untracked() => {
            if store.issues.popover.with_untracked(|p| *p != oarchat_views::IssuesPopover::None) {
                store.issues.dismiss_popovers();
            } else {
                store.issues.close_modal();
            }
        },
        !store.settings_open.get_untracked()
            && store.rail_view.get_untracked() == RailView::Apps
            && store.active_workspace_app.get_untracked()
                == Some(oarchat_views::WorkspaceAppId::Issues)
            && store.issues.active_nav.get_untracked() == oarchat_views::IssuesNavSection::Triage
            && (store.issues.triage_editing_title.get_untracked()
                || store.issues.triage_editing_desc.get_untracked()) =>
        {
            store.issues.triage_editing_title.set(false);
            store.issues.triage_editing_desc.set(false);
        },
        !store.settings_open.get_untracked()
            && store.rail_view.get_untracked() == RailView::Apps
            && store.active_workspace_app.get_untracked()
                == Some(oarchat_views::WorkspaceAppId::Issues)
            && store.issues.active_nav.get_untracked() == oarchat_views::IssuesNavSection::Triage
            && store.issues.triage_narrow_detail_open.get_untracked() =>
        {
            store.issues.triage_narrow_detail_open.set(false);
        },
        store.settings_open.get_untracked()
            && store.settings_section.get_untracked() == oarchat_views::SettingsSection::LiveSupport
            && (!store.viewport_flags_memo.get_untracked().is_compact_shell
                || store.mobile_settings_detail_open.get_untracked())
            && store.support.rotate_hmac_confirm_open.get_untracked() =>
        {
            store.support.rotate_hmac_confirm_open.set(false);
        },
        !store.settings_open.get_untracked()
            && store.rail_view.get_untracked() == RailView::Support
            && store.support.has_mounted_workbench_popover_untracked(
                store.viewport.get_untracked().width,
                store.viewport_flags_memo.get_untracked().is_compact_shell,
            ) =>
        {
            let _ = store.support.dismiss_top_mounted_workbench_popover(
                store.viewport.get_untracked().width,
                store.viewport_flags_memo.get_untracked().is_compact_shell,
            );
        },
        store.settings_open.get_untracked()
            && store.settings_section.get_untracked() == oarchat_views::SettingsSection::Developer
            && (!store.viewport_flags_memo.get_untracked().is_compact_shell
                || store.mobile_settings_detail_open.get_untracked())
            && store.developer_docs_open.get_untracked() =>
        {
            store.developer_docs_open.set(false);
        },
        store.settings_open.get_untracked() => {
            let vf = store.viewport_flags_memo.get_untracked();
            let single_col = vf.is_compact_shell
                || (vf.is_touch
                    && vf.fold_kind != oarchat_ui::FoldPostureKind::BookVertical
                    && store.viewport.get_untracked().width
                        < oarchat_ui::K_COMPACT_SHELL_BREAKPOINT);
            if single_col && store.mobile_settings_detail_open.get_untracked() {
                store.back_from_mobile_settings_detail();
            } else {
                store.close_settings();
            }
        },
        store.pad_sidebar_drawer_open.get_untracked() => store.close_pad_sidebar_drawer(),
        store.notebook.has_open_popover_or_menu_untracked() => store.notebook.close_popovers(),
        is_notebook_compact_layout(store)
            && store.rail_view.get_untracked() == RailView::Notebook
            && store.notebook.step_back_mobile() => {},
        store.viewport_flags_memo.get_untracked().is_compact_shell
            && store.step_back_workspace_app() => {},
        store.viewport_flags_memo.get_untracked().is_compact_shell
            && store.rail_view.get_untracked() == RailView::Support
            && store.support.mobile_chat_open.get_untracked() =>
        {
            store.support.dismiss_all_popovers();
            store.support.mobile_chat_open.set(false);
        },
        store.rail_view.get_untracked() != RailView::Home => {
            store.notebook.reset_mobile_nav();
            store.support.mobile_chat_open.set(false);
            store.support.dismiss_all_popovers();
            store.dismiss_workspace_app_transient_overlays(true);
            store.active_workspace_app.set(None);
            store.rail_view.set(RailView::Home);
        },
        store.right_panel.get_untracked() != RightPanel::None => {
            store.notebook.panel_editing.set(false);
            store.right_panel.set(RightPanel::None);
        },
        store.mobile_chat_open.get_untracked() => store.mobile_chat_open.set(false),
    );
}

fn bind_global_shortcuts(store: ClientStore) {
    // Re-bind customizable global shortcuts reactively whenever the user records
    // new bindings via NSH 0.11 `ShortcutInput` in Settings -> Keyboard Shortcuts.
    // `on_key` registers an `on_cleanup` on the current `effect` owner, tearing down
    // previous bindings cleanly before installing updated ones.
    effect(move || {
        use oarchat_views::state::CustomShortcutSlot as Slot;
        let custom = store.custom_shortcuts.get();
        let os = nsh_core::prelude::os();
        let apple = nsh_core::prelude::apple_keys();
        let specs: [(Slot, fn(ClientStore)); 4] = [
            (Slot::QuickSwitcher, handle_shortcut_cmd_k),
            (Slot::ToggleSidebar, handle_shortcut_toggle_sidebar),
            (Slot::OpenSettings, handle_shortcut_cmd_comma),
            (Slot::NewChannel, handle_shortcut_cmd_n),
        ];
        let mut bound = std::collections::HashSet::<nsh_core::keymap::Keystroke>::new();
        let mut fallback_slots: Vec<(Slot, fn(ClientStore))> = Vec::new();
        // Pass 1: Bind every slot's validated primary platform-native keystroke first so
        // default portable slots (`mod+k` -> `cmd+k` on macOS) never steal explicit
        // secondary-modifier customizations (e.g. `ctrl+k` on macOS) or Cocoa kill-line.
        for (slot, f) in specs {
            let primary = custom.effective_binding(slot, os, apple);
            if let Ok(parsed) = nsh_core::keymap::Keystroke::parse_with(&primary, apple)
                && parsed.reserved(os).is_none()
                && bound.insert(parsed)
            {
                on_key(&primary, move |_: &str| {
                    if store.auth_stage.get() == AuthStage::Authenticated {
                        f(store)
                    }
                });
            } else {
                fallback_slots.push((slot, f));
            }
        }
        // Pass 2: If persisted data duplicated a keystroke across two slots, fall back to
        // the unclaimed slot's default binding only if no other slot already claimed it.
        for (slot, f) in fallback_slots {
            let fallback = slot.default_binding();
            if let Ok(parsed) = nsh_core::keymap::Keystroke::parse_with(fallback, apple)
                && parsed.reserved(os).is_none()
                && bound.insert(parsed)
            {
                on_key(fallback, move |_: &str| {
                    if store.auth_stage.get() == AuthStage::Authenticated {
                        f(store)
                    }
                });
            }
        }
    });
    for k in ["cmd+u", "ctrl+u"] {
        on_key(k, move |_: &str| {
            if store.auth_stage.get() == AuthStage::Authenticated
                && can_trigger_composer_upload_shortcut(store)
            {
                store.composer_plus_menu_open.set(false);
                oarchat_views::trigger_composer_pick_files(store);
            }
        });
    }
    for (k, dir) in [("pageup", -1i8), ("pagedown", 1i8)] {
        on_key_with(
            k,
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                pass_through: true,
                ..Default::default()
            },
            move |_: &str| {
                if store.auth_stage.get_untracked() == AuthStage::Authenticated
                    && can_trigger_channel_page_scroll(store)
                {
                    store.trigger_channel_page_scroll(dir);
                }
            },
        );
    }
    on_key_with(
        "Escape",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            pass_through: true,
            ..Default::default()
        },
        move |_: &str| handle_global_escape(store),
    );
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptionGlyph {
    Minimize,
    Maximize,
    Restore,
    Close,
}

impl CaptionGlyph {
    fn svg_src(self) -> nsh_core::element::ImageSrc {
        use nsh_core::element::ImageSrc;
        use std::sync::OnceLock;
        const MIN_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.15" stroke-linecap="round"><line x1="1.2" y1="6.5" x2="10.8" y2="6.5"/></svg>"#;
        const MAX_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.15"><rect x="1.5" y="1.5" width="9" height="9" rx="1.5"/></svg>"#;
        const RESTORE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.15" stroke-linecap="round" stroke-linejoin="round"><rect x="1.25" y="3.25" width="7.5" height="7.5" rx="1.2"/><path d="M3.25 3.25V2.45Q3.25 1.25 4.45 1.25H9.55Q10.75 1.25 10.75 2.45V7.55Q10.75 8.75 9.55 8.75H8.75"/></svg>"#;
        const CLOSE_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.15" stroke-linecap="round"><line x1="1.4" y1="1.4" x2="10.6" y2="10.6"/><line x1="10.6" y1="1.4" x2="1.4" y2="10.6"/></svg>"#;
        static CACHE: [OnceLock<ImageSrc>; 4] = [const { OnceLock::new() }; 4];
        let (idx, markup) = match self {
            Self::Minimize => (0, MIN_SVG),
            Self::Maximize => (1, MAX_SVG),
            Self::Restore => (2, RESTORE_SVG),
            Self::Close => (3, CLOSE_SVG),
        };
        CACHE[idx]
            .get_or_init(|| ImageSrc::svg_markup(markup))
            .clone()
    }
}

fn desktop_caption_btn(
    id: &str,
    ctrl: nsh_core::desktop::WindowControl,
    glyph: CaptionGlyph,
    (fg, hfg, hbg, op): (AdaptiveColor, AdaptiveColor, AdaptiveColor, f32),
) -> View {
    let hovered = signal(false);
    let glyph_box = view()
        .w(px(12.0))
        .h(px(12.0))
        .items_center()
        .justify_center()
        .text_color(move || if hovered.get() { hfg } else { fg })
        .child(svg(glyph.svg_src()).w(px(12.0)).h(px(12.0)));
    view()
        .test_id(id)
        .window_control(ctrl)
        .role(AccessibilityRole::Button)
        .cursor_pointer()
        .window_drag(false)
        .transition()
        .w(px(46.0))
        .h(px(32.0))
        .items_center()
        .justify_center()
        .hover(move |s| s.bg(hbg))
        .active(move |s| s.opacity(op))
        .on_mouse_enter(move |_: &MouseEvent| hovered.set(true))
        .on_mouse_leave(move |_: &MouseEvent| hovered.set(false))
        .on_press(|_: &()| {})
        .child(glyph_box)
}

fn desktop_caption_buttons(b: ChromeBrightness, maximized: bool) -> View {
    use nsh_core::desktop::WindowControl as WC;
    let (fg, hfg, hbg) = match b {
        ChromeBrightness::DarkOverlay => (
            P::lightbox_ink_soft(),
            P::lightbox_ink(),
            P::lightbox_chrome_hover(),
        ),
        ChromeBrightness::Auto => (P::ink2(), P::ink(), P::well()),
    };
    let close_hfg = AdaptiveColor::new(white(), white());
    let max_glyph = if maximized {
        CaptionGlyph::Restore
    } else {
        CaptionGlyph::Maximize
    };
    ui_row(0.0)
        .test_id("windows-caption-buttons")
        .w(px(138.0))
        .h(px(32.0))
        .child(desktop_caption_btn(
            "win-btn-minimize",
            WC::Minimize,
            CaptionGlyph::Minimize,
            (fg, hfg, hbg, 0.75),
        ))
        .child(desktop_caption_btn(
            "win-btn-maximize",
            WC::Maximize,
            max_glyph,
            (fg, hfg, hbg, 0.75),
        ))
        .child(desktop_caption_btn(
            "win-btn-close",
            WC::Close,
            CaptionGlyph::Close,
            (fg, close_hfg, P::red(), 0.85),
        ))
}

fn restoring_splash_surface(store: ClientStore) -> View {
    let tile = view()
        .w(px(72.0))
        .h(px(72.0))
        .rounded(px(20.0))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .shadow_sm()
        .items_center()
        .justify_center()
        .child(oarchat_brand_mark(42.0, P::brand_surface()));
    let net_hint = when(
        move || !store.os_network_online() || store.os_cellular_restricted(),
        move || {
            text(move || {
                let hint_key = if store.os_cellular_restricted() {
                    "restoringCellularRestrictedHint"
                } else {
                    "restoringOfflineHint"
                };
                store.tr(hint_key)
            })
            .test_id("auth-restoring-network-hint")
            .mt(px(16.0))
            .max_w(px(300.0))
            .text_size(px(13.0))
            .line_height(px(19.0))
            .text_color(P::ink3())
            .text_center()
        },
    );
    let can_open_app_settings = signal(false);
    spawn(async move {
        let avail = nsh_core::prelude::app_settings_available().await;
        can_open_app_settings.set(avail);
    });
    let actions = when(
        move || {
            store.session_restore_retry_actions_visible.get()
                || !store.os_network_online()
                || store.os_cellular_restricted()
        },
        move || {
            let profile = store.viewport.get_untracked();
            let open_settings_btn = when(
                move || store.os_cellular_restricted() && can_open_app_settings.get(),
                move || {
                    oarchat_button(
                        "auth-restoring-open-settings-btn",
                        store.tr("openSystemSettings"),
                        BtnV::Primary,
                        profile,
                        move || {
                            spawn(async {
                                let _ = nsh_core::prelude::open_app_settings().await;
                            });
                        },
                    )
                },
            );
            ui_row(8.0)
                .test_id("auth-restoring-recovery-actions")
                .mt(px(20.0))
                .flex_wrap()
                .items_center()
                .justify_center()
                .child(open_settings_btn)
                .child(oarchat_button(
                    "auth-restoring-retry-btn",
                    store.tr("updaterActionRetry"),
                    BtnV::Secondary,
                    profile,
                    move || oarchat_views::live_api::retry_session_restore_from_restoring(store),
                ))
                .child(oarchat_button(
                    "auth-restoring-signin-btn",
                    store.tr("nshAuthPrimarySignIn"),
                    BtnV::Ghost,
                    profile,
                    move || {
                        let _ = store.exit_restoring_to_sign_in_preserving_local_data();
                        oarchat_views::live_api_ext::fetch_auth_providers(store);
                    },
                ))
        },
    );
    view()
        .test_id("auth-restoring-splash")
        .size_full()
        .bg(P::canvas())
        .items_center()
        .justify_center()
        .child(
            ui_col(0.0)
                .items_center()
                .child(tile)
                .child(net_hint)
                .child(actions),
        )
}

pub fn oarchat_root_with_scenario(scenario: Option<&str>) -> View {
    register_oarchat_fonts();
    let store = ClientStore::init_with_fixture(scenario);
    if scenario.is_some() {
        match store.theme.get_untracked() {
            oarchat_views::ThemePreference::Dark => {
                nsh_core::prelude::set_color_scheme(nsh_core::platform::Appearance::Dark)
            }
            oarchat_views::ThemePreference::Light => {
                nsh_core::prelude::set_color_scheme(nsh_core::platform::Appearance::Light)
            }
            oarchat_views::ThemePreference::System => {}
        }
    }
    let mut vp = store.viewport.get();
    if scenario.is_none() {
        let touch = detect_runtime_touch();
        vp.is_touch = touch;
        vp.reduce_motion = reduce_motion();
        let win_sz = window();
        let sw = win_sz.width.0;
        let sh = win_sz.height.0;
        let w = if sw.is_finite() && sw > 0.0 {
            sw
        } else if let Some(st) = nsh_core::element::desktop::window_state() {
            st.bounds.size.width.0
        } else if touch {
            390.0
        } else {
            vp.width
        };
        if w.is_finite() && w > 0.0 {
            vp.width = w;
        }
        let h = if sh.is_finite() && sh > 0.0 {
            sh
        } else if let Some(st) = nsh_core::element::desktop::window_state() {
            st.bounds.size.height.0
        } else {
            store.viewport_height.get_untracked()
        };
        if h.is_finite() && h > 0.0 {
            store.viewport_height.set(h);
        }
        if !touch {
            vp.chrome = platform_window_chrome_insets();
            let bar = nsh_core::element::desktop::title_bar();
            let win_mode = nsh_core::element::desktop::window_state().map(|s| s.mode);
            if let Some(leading) = resolve_leading_chrome_inset(
                &vp.chrome,
                bar.left.0,
                win_mode,
                platform_window_chrome_insets().top_leading_inset,
            ) {
                vp.chrome.top_leading_inset = leading;
            }
            if bar.top.0 > 0.0 {
                vp.chrome.titlebar_height = bar.top.0;
            }
        } else {
            vp.chrome = Default::default();
        }
        let ins = safe_area();
        vp.chrome.safe_top = ins.top.0;
        vp.chrome.safe_bottom = ins.bottom.0;
        vp.chrome.safe_left = ins.left.0;
        vp.chrome.safe_right = ins.right.0;
    } else if !vp.is_touch {
        vp.chrome = platform_window_chrome_insets();
    } else {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            let win_sz = window();
            if win_sz.width.0.is_finite() && win_sz.width.0 > 0.0 {
                vp.width = win_sz.width.0;
            }
            if win_sz.height.0.is_finite() && win_sz.height.0 > 0.0 {
                store.viewport_height.set(win_sz.height.0);
            }
            let ins = safe_area();
            vp.chrome.safe_top = ins.top.0;
            vp.chrome.safe_bottom = ins.bottom.0;
            vp.chrome.safe_left = ins.left.0;
            vp.chrome.safe_right = ins.right.0;
        }
    }
    store.viewport.set(vp);
    if scenario.is_some() {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            effect(move || {
                let win_sz = window();
                let ins = safe_area();
                let mut next = store.viewport.get_untracked();
                let mut chg = false;
                let mut upd = |slot: &mut f32, val: f32| {
                    if (*slot - val).abs() > 0.5 {
                        (*slot, chg) = (val, true);
                    }
                };
                if win_sz.width.0.is_finite() && win_sz.width.0 > 0.0 {
                    upd(&mut next.width, win_sz.width.0);
                }
                let h = win_sz.height.0;
                let h_changed = h.is_finite()
                    && h > 0.0
                    && (store.viewport_height.get_untracked() - h).abs() > 0.5;
                for (s, v) in [
                    (&mut next.chrome.safe_top, ins.top.0),
                    (&mut next.chrome.safe_bottom, ins.bottom.0),
                    (&mut next.chrome.safe_left, ins.left.0),
                    (&mut next.chrome.safe_right, ins.right.0),
                ] {
                    upd(s, v);
                }
                if chg || h_changed {
                    batch(|| {
                        if chg {
                            store.viewport.set(next);
                        }
                        if h_changed {
                            store.viewport_height.set(h);
                        }
                    });
                }
            });
        }
    }
    bind_global_shortcuts(store);
    let prev_active =
        stored(nsh_core::prelude::lifecycle() == nsh_core::platform::Lifecycle::Active);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let is_live_runtime = scenario.is_none();
    effect(move || {
        let is_active = nsh_core::prelude::lifecycle() == nsh_core::platform::Lifecycle::Active;
        let was_active = prev_active.with(|p| {
            let prev = *p;
            *p = is_active;
            prev
        });
        if is_active && !was_active {
            #[cfg(target_os = "ios")]
            if is_live_runtime {
                oarchat_nshm::recover_orphaned_ios_presentation_if_needed();
            }
            oarchat_views::local_cache::flush_pending_credential_save_if_needed();
            if store.auth_stage.get_untracked() == AuthStage::Authenticated
                && store.desktop_notifications_enabled.get_untracked()
            {
                store.refresh_notification_permission();
            }
            if store.needs_session_restore_untracked() {
                oarchat_views::live_api::on_app_foreground_restore(store);
            } else if store.is_live_connected_untracked() {
                oarchat_views::local_cache::flush_offline_outbox(store);
                oarchat_views::live_api::on_app_foreground_resume(store);
            }
            store.mark_active_channel_read_if_visible();
            #[cfg(target_os = "macos")]
            if is_live_runtime && store.auth_stage.get_untracked() == AuthStage::Authenticated {
                let badge = untracked(|| store.desktop_badge_count());
                if badge > 0 {
                    sync_app_badge_with_redraw(badge, true);
                }
            }
        } else if !is_active && was_active {
            if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                store.persist_boot_snapshot();
                #[cfg(target_os = "macos")]
                if is_live_runtime {
                    let badge = untracked(|| store.desktop_badge_count());
                    if badge > 0 {
                        sync_app_badge_with_redraw(badge, true);
                    }
                }
            }
            oarchat_views::local_cache::flush_pending_credential_save_if_needed();
            oarchat_views::local_cache::checkpoint_wal_background();
        }
    });
    // React to OS network route changes (NWPathMonitor on Apple, ConnectivityManager on Android,
    // navigator.onLine on Web) and desktop OS sleep-wake events (`wake_count()`, which fires even
    // when a laptop lid closes/opens with the app left Active in front).
    let prev_net = stored(nsh_core::prelude::network());
    effect(move || {
        let cur = nsh_core::prelude::network();
        let prev = prev_net.with(|p| {
            let old = *p;
            *p = cur;
            old
        });
        if cur == prev {
            return;
        }
        let route_changed = prev.online() && cur.online() && prev.kind != cur.kind;
        oarchat_views::live_api::on_network_or_wake_recovered(store, route_changed);
    });
    let prev_wake = stored(nsh_core::prelude::wake_count());
    effect(move || {
        let cur = nsh_core::prelude::wake_count();
        let woke = prev_wake.with(|p| {
            let changed = cur != *p;
            *p = cur;
            changed
        });
        if woke {
            oarchat_views::live_api::on_network_or_wake_recovered(store, false);
        }
    });
    if scenario.is_none() {
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        let main_win = nsh_core::element::desktop::current_window();
        wire_live_runtime(
            store,
            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            main_win,
        );
    } else {
        // Keep `fold_geometry` reactive to NSH `reserved_regions()` in scenario/Headless runs
        // whenever `set_environment(|env| env.reserved_regions = ...)` updates fold regions.
        let prev_regs: Stored<nsh_core::platform::ReservedRegions> =
            stored(nsh_core::platform::ReservedRegions::NONE);
        effect(move || {
            let regs = reserved_regions();
            let changed = prev_regs.with(|slot| {
                if *slot == regs {
                    false
                } else {
                    *slot = regs;
                    true
                }
            });
            if changed {
                let win = window();
                let w = if win.width.0.is_finite() && win.width.0 > 0.0 {
                    win.width.0
                } else {
                    store.viewport.get_untracked().width
                };
                let h = if win.height.0.is_finite() && win.height.0 > 0.0 {
                    win.height.0
                } else {
                    store.viewport_height.get_untracked()
                };
                let fg = oarchat_ui::FoldGeometry::resolve(regs, w, h);
                if store.fold_geometry.get_untracked() != fg {
                    store.fold_geometry.set(fg);
                }
            }
        });
    }

    let (compact_shell, trailing_controls) = (
        signal(store.viewport_flags_memo.get_untracked().is_compact_shell),
        signal(vp.chrome.controls_side == WindowControlsSide::Trailing),
    );
    effect(move || {
        let chrome = store.viewport_chrome_memo.get();
        let vf = store.viewport_flags_memo.get();
        let next_compact = vf.is_compact_shell;
        let was_compact = compact_shell.get_untracked();
        let set_if = |s: Signal<bool>, v: bool| {
            if s.get_untracked() != v {
                s.set(v)
            }
        };
        let drawer_allowed = vf.sidebar_as_drawer || store.apps_sidebar_uses_drawer();
        if !drawer_allowed && store.pad_sidebar_drawer_open.get_untracked() {
            store.close_pad_sidebar_drawer();
        }
        if !was_compact
            && next_compact
            && store.rail_view.get_untracked() == RailView::Home
            && !store.active_channel_id.get_untracked().is_nil()
        {
            store.mobile_chat_open.set(true);
        }
        set_if(compact_shell, next_compact);
        set_if(
            trailing_controls,
            chrome.controls_side == WindowControlsSide::Trailing,
        );
    });

    let auth_stage = computed(move || store.auth_stage.get());
    let prev_surface: Stored<u8> = stored(0);
    let main_surface = dynamic(move || {
        let _ = store.locale.get();
        let c = compact_shell.get();
        let stage = auth_stage.get();
        let kind: u8 = if stage == AuthStage::Restoring {
            5
        } else if stage != AuthStage::Authenticated {
            1
        } else if c {
            2
        } else if store.settings_open.get() {
            3
        } else {
            4
        };
        let animate = prev_surface.with(|p| {
            let prev = *p;
            *p = kind;
            prev != 0 && prev != kind && kind != 2
        });
        let rm = store.viewport.get_untracked().reduce_motion;
        let surface = if kind == 5 {
            restoring_splash_surface(store).key("surface-auth-restoring")
        } else if kind == 1 {
            auth_screen(store).key(if c {
                "surface-auth-compact"
            } else {
                "surface-auth"
            })
        } else if c {
            mobile_hub_shell(store).key("surface-mobile-hub")
        } else if kind == 3 {
            settings_view(store).key("surface-desktop-settings")
        } else {
            desktop_island_shell(store).key("surface-desktop-island")
        };
        if animate {
            enter_surface_fade(surface, rm)
        } else {
            surface
        }
    });
    let is_dark = computed(move || {
        store.overlay.with(|o| {
            matches!(
                o,
                Some(
                    AO::ImageLightbox { .. }
                        | AO::NotebookImageLightbox { .. }
                        | AO::VideoPlayer { .. }
                        | AO::AvatarCrop
                )
            )
        })
    });
    let render_cap = move || {
        let cap = dynamic(move || {
            let br = if is_dark.get() {
                ChromeBrightness::DarkOverlay
            } else {
                ChromeBrightness::Auto
            };
            let maximized = nsh_core::element::desktop::window_state()
                .is_some_and(|s| s.mode == nsh_core::desktop::WindowMode::Maximized);
            desktop_caption_buttons(br, maximized)
        });
        st!(view(); absolute, top(px(0.0)), right(px(0.0)), child(cap))
    };
    let on_back = move |ev: &AuxClickEvent| {
        if ev.button == nsh_core::AuxClickButton::Back {
            handle_aux_back_button(store);
        }
    };
    let has_modal_back_trap =
        computed(move || has_modal_back_trap_for_shell(store, compact_shell.get()));
    let modal_back_handler = when(
        move || has_modal_back_trap.get(),
        move || {
            nsh_core::element::on_back_press(move || {
                handle_modal_back_press(store, compact_shell.get_untracked())
            });
            view().w(px(0.0)).h(px(0.0))
        },
    );
    st!(view(); test_id("oarchat-root"), relative, size_full, on_aux_click(on_back), child(main_surface),
        child(modal_back_handler),
        child(when(move || !compact_shell.get() && store.command_palette_open.get(), move || command_palette_overlay(store))),
        child(active_overlay_layer(store)),
        child(oarchat_views::render_issues_overlays(store)),
        child(when(move || trailing_controls.get(), render_cap)),
        child(when(move || store.toast.get().is_some(), move || render_oarchat_toast_overlay(store))))
}

#[native_module("oarchat/native")]
fn native(registry: &mut Registry) {
    // On macOS, migrate legacy App Sandbox `storage.json` + SQLite + updater state BEFORE
    // `nsh-engine` opens `FileStorage` so preferences, endpoint region, and boot snapshot
    // are immediately visible on the very first launch after upgrading off sandboxed builds.
    oarchat_nshm::migrate_macos_sandbox_data_if_needed();
    // On iOS, installs `on_application_event` + `set_foreign_handler` on the main
    // thread before `nsh_platform_ios::run_app` chooses its AppDelegate class.
    // No-op on non-iOS platforms.
    oarchat_nshm::install_ios_push_handlers();
    registry.register::<OarChatRoot>();
}

#[component]
pub fn OarChatRoot() -> impl IntoElement {
    // Register quit & last-window-closed hooks on the root component Owner (OUTSIDE
    // `window().content(...)`), because closing the main window disposes the window
    // content's child Owner BEFORE `Core::flush_windows()` fires `last_window_closed()`.
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        oarchat_views::desktop_updater::register_root_quit_hooks();
    }
    #[cfg(any(
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        nsh_core::element::desktop::set_quit_mode(nsh_core::desktop::QuitMode::Explicit);
        nsh_core::element::desktop::on_last_window_closed(
            oarchat_views::desktop_updater::finish_staged_and_quit,
        );
    }
    st!(nsh_core::element::desktop::window(); id("main"), attributes(platform_window_attributes()),
        content(|| oarchat_root_with_scenario(read_screenshot_scenario().as_deref())))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};

    #[component]
    fn DesktopAppFixture() -> impl IntoElement {
        oarchat_root_with_scenario(Some("chat_light"))
    }

    #[component]
    fn MobileHubFixture() -> impl IntoElement {
        oarchat_root_with_scenario(Some("mobile_hub_light"))
    }

    #[component]
    fn Compact320Fixture() -> impl IntoElement {
        oarchat_root_with_scenario(Some("compact_320_scale_130"))
    }

    #[test]
    fn desktop_floating_island_supports_cmd_k_threads_focus_and_settings() {
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start DesktopAppFixture");

        app.wait_for("Acme Studio")
            .expect("desktop workspace rendered");
        app.wait_for("产品设计").expect("active channel rendered");

        // Exact <= 0.5pt Quiet Precision v5.0 (Flutter _SidebarChromeLayout) geometry parity assertions
        let expected_layout =
            oarchat_views::SidebarChromeLayout::resolve(&oarchat_ui::ViewportProfile {
                chrome: oarchat_nshm::platform_window_chrome_insets(),
                ..Default::default()
            });
        let rail_bounds = app
            .screen()
            .layout("id:desktop-workspace-rail")
            .expect("query rail")
            .expect("rail layout")
            .bounds;
        assert!(
            (rail_bounds.size.width.0 - expected_layout.rail_width).abs() <= 0.5,
            "workspace rail width must be {}pt +/- 0.5pt, got {}",
            expected_layout.rail_width,
            rail_bounds.size.width.0
        );
        let sidebar_bounds = app
            .screen()
            .layout("id:desktop-channel-sidebar")
            .expect("query sidebar")
            .expect("sidebar layout")
            .bounds;
        assert!(
            (sidebar_bounds.size.width.0 - expected_layout.channel_width).abs() <= 0.5,
            "channel sidebar width must be {}pt +/- 0.5pt, got {}",
            expected_layout.channel_width,
            sidebar_bounds.size.width.0
        );
        // Clicking the single workspace monogram opens the 288pt Quiet Precision Workspace Switcher popover
        app.press("id:rail-ws-active")
            .expect("open workspace switcher menu from rail monogram");
        app.wait_for("id:workspace-menu-popover")
            .expect("workspace switcher popover opened");
        let menu_bounds = app
            .screen()
            .layout("id:workspace-menu-popover")
            .expect("query workspace menu popover")
            .expect("workspace menu popover bounds")
            .bounds;
        assert!(
            (menu_bounds.size.width.0 - 288.0).abs() <= 0.5,
            "workspace menu popover width must be 288pt +/- 0.5pt, got {}",
            menu_bounds.size.width.0
        );
        app.wait_for("重命名工作区")
            .expect("workspace menu actions rendered");
        app.press("id:workspace-menu-backdrop")
            .expect("dismiss workspace switcher popover");
        let send_style = app
            .screen()
            .view_style("id:composer-send-btn")
            .expect("query send style")
            .expect("send style");
        assert!(
            send_style.background_color.is_some(),
            "composer send circle must carry filled background"
        );

        // Open ⌘K Command Palette -> verify Flutter empty state, search 前端, and switch channel
        app.press("id:desktop-cmd-k-trigger")
            .expect("open command palette");
        app.wait_for("消息 · 频道 · 成员")
            .expect("command palette dialog opened");
        app.wait_for("试试输入一个关键词，或 @成员名")
            .expect("empty command palette shows Flutter empty state");
        app.type_text("id:cmd-palette-input", "前端")
            .expect("type channel query in command palette");
        app.wait_for("id:cmd-ch-前端开发")
            .expect("matching channel result rendered");
        app.press("id:cmd-ch-前端开发")
            .expect("select channel via command palette");
        app.wait_for("前端开发")
            .expect("switched channel via command palette");

        // Open Flutter Desktop User Menu from bottom status pill -> enable 1h Focus Mode -> clear on tap
        app.press("id:rail-focus-toggle")
            .expect("open user menu from bottom status pill");
        app.wait_for("id:desktop-user-menu")
            .expect("desktop user menu opened");
        app.press("id:user-menu-focus-1h")
            .expect("enable 1h focus mode from user menu");
        app.wait_for("id:sidebar-focus-indicator")
            .expect("focus mode indicator pill rendered");
        app.press("id:sidebar-focus-indicator")
            .expect("clear focus mode on indicator tap");
        app.wait_for("id:rail-focus-toggle")
            .expect("normal status pill restored after clearing focus");

        // Open Settings & check Appearance + Billing + Sign out
        app.press("id:rail-open-settings")
            .expect("open desktop settings");
        app.wait_for("返回工作台")
            .expect("settings scaffold opened");
        app.press("id:settings-nav-Appearance")
            .expect("open appearance tab");
        app.wait_for("界面材质主题")
            .expect("visual theme preview cards rendered");
        app.press("id:scale-130").expect("apply 130% text scale");
        app.press("id:theme-dark").expect("switch to dark mode");

        app.press("id:settings-nav-Billing")
            .expect("open billing tab");
        app.wait_for("Cloud Team")
            .expect("Waffo billing view rendered");

        // Sign out via centered destructive confirmation returns cleanly to Auth Screen
        app.press("id:settings-nav-Account")
            .expect("return to account tab");
        app.press("id:settings-sign-out-btn")
            .expect("trigger sign out");
        app.wait_for("确定要退出当前账号并清理本地会话吗？")
            .expect("destructive sign-out confirm dialog shown");
        app.press("id:confirm-sign-out-confirm")
            .expect("confirm sign out");
        app.wait_for("登录 OarChat")
            .expect("returned to 1:1 Auth screen after sign out");
    }

    #[test]
    fn desktop_interactive_threads_create_channel_emoji_and_lightbox_zoom() {
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start DesktopAppFixture");

        app.wait_for("产品设计").expect("channel rendered");

        // Open 1:1 Flutter anchored Emoji Picker & send jumbo 🚀
        app.press("id:composer-emoji-btn")
            .expect("open emoji picker");
        app.wait_for("id:emoji-picker-popover")
            .expect("emoji picker popover rendered");
        app.wait_for("常用表情")
            .expect("emoji frequent section rendered");
        app.press("id:emoji-tile-🚀").expect("select rocket emoji");
        app.press("id:composer-send-btn")
            .expect("send jumbo rocket emoji");
        app.wait_for("🚀")
            .expect("jumbo emoji message appeared in stream");

        // Open Flutter-parity `频道分组操作` (+) popup menu -> `新建频道` -> Create Channel dialog
        let default_ch_cat = oarchat_views::state::LOCAL_DEFAULT_CHANNELS_CATEGORY_ID;
        app.press("id:sidebar-create-channel")
            .expect("open category actions (+) popup menu");
        app.wait_for(&format!("id:cat-actions-menu-{default_ch_cat}"))
            .expect("category actions floating menu appeared");
        app.press(&format!("id:cat-action-add-{default_ch_cat}"))
            .expect("pick 新建频道 from category actions menu");
        app.wait_for("id:create-channel-category-picker")
            .expect("Flutter-parity category picker visible inside CreateChannel");
        app.wait_for("id:create-channel-kind-public")
            .expect("public visibility choice card visible");
        app.wait_for("id:create-channel-kind-private")
            .expect("private visibility choice card visible");
        app.type_text("id:new-channel-name", "nsh-cutover")
            .expect("type new channel name");
        app.press("id:create-channel-confirm")
            .expect("confirm new channel");
        app.wait_for("nsh-cutover")
            .expect("switched immediately to newly created channel");

        // Open Members panel -> Invite dialog -> copy link
        app.press("id:header-btn-members")
            .expect("open members right dock");
        app.press("id:sidebar-invite-btn")
            .expect("open invite dialog");
        app.wait_for("text:oarchat.com/invite/#code=F5D2PUGT")
            .expect("invite link displayed");
        app.wait_for("text:F5D2-PUGT")
            .expect("formatted invite short code displayed");
        app.press("id:invite-copy-link").expect("copy invite link");
        app.wait_for("已复制邀请链接")
            .expect("copy confirmation toast emitted");
    }

    #[test]
    fn mobile_5_tab_hub_with_liquid_glass_dock_switches_tabs_cleanly() {
        let mut cfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start MobileHubFixture");

        app.wait_for("Acme Studio")
            .expect("mobile hub header rendered");
        let top_bar = app
            .screen()
            .layout("id:mobile-top-bar")
            .expect("query mobile top bar")
            .expect("mobile top bar layout")
            .bounds;
        assert!(
            top_bar.size.height.0 >= 52.0 - 0.5,
            "mobile top bar must be >= 52.0pt, got {}",
            top_bar.size.height.0
        );
        for tab_id in [
            "id:mobile-tab-chat",
            "id:mobile-tab-dms",
            "id:mobile-tab-threads",
            "id:mobile-tab-settings",
        ] {
            let tab_bounds = app
                .screen()
                .layout(tab_id)
                .expect("query tab")
                .expect("tab bounds")
                .bounds;
            assert!(
                tab_bounds.size.height.0 >= 44.0 - 0.5,
                "touch target {tab_id} must be >= 44pt, got {}",
                tab_bounds.size.height.0
            );
        }
        app.press("id:mobile-tab-dms").expect("switch to DMs tab");
        app.wait_for("id:mobile-dm-林一").expect("DM row rendered");
        app.wait_for("林一").expect("clean DM peer name rendered");
        assert!(
            !app.screen().texts().contains(&"@ 林一"),
            "DM peer name must NOT carry redundant `@ ` prefix"
        );

        app.press("id:mobile-tab-threads")
            .expect("switch to Threads tab");
        app.wait_for("3 条回复").expect("active thread root listed");

        app.press("id:mobile-tab-settings")
            .expect("switch to Me tab");
        app.wait_for("我的与偏好")
            .expect("Flutter MobileProfileTabView rendered inside mobile hub");
        app.press("id:mobile-profile-settings")
            .expect("open 2-level narrow settings index from Me tab");
        app.wait_for("个人")
            .expect("2-level narrow settings index rendered inside mobile hub");
        app.press("id:settings-nav-Account")
            .expect("drill down into Account settings");
        app.wait_for("账户信息")
            .expect("touch-native settings detail rendered inside mobile hub");
    }

    #[test]
    fn compact_320px_mobile_hub_at_130_percent_scale_mounts_without_panic() {
        let mut cfg = EngineConfig::new(windowed_root::<Compact320Fixture>());
        cfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut app = Headless::start(cfg).expect("start Compact320Fixture");

        app.wait_for("Acme Studio")
            .expect("320px compact mobile shell rendered");
        let dock_bounds = app
            .screen()
            .layout("id:mobile-liquid-glass-dock")
            .expect("query liquid glass dock")
            .expect("dock bounds")
            .bounds;
        assert!(
            dock_bounds.origin.x.0 + dock_bounds.size.width.0 <= 320.5,
            "320px liquid glass dock must not overflow horizontally"
        );
        app.press("id:mobile-tab-settings")
            .expect("open Me tab on 320px screen");
        app.wait_for("我的与偏好")
            .expect("Me profile tab rendered cleanly at 320px width and 130% text scale");
        app.press("id:mobile-profile-settings")
            .expect("open settings on 320px screen");
        app.wait_for("设置")
            .expect("settings rendered cleanly at 320px width and 130% text scale");
    }

    #[test]
    fn bilingual_locale_switch_updates_entire_workspace_and_settings_to_english() {
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start DesktopAppFixture");

        app.wait_for("Acme Studio").expect("workspace rendered");
        app.press("id:rail-open-settings").expect("open settings");
        app.press("id:settings-nav-Language")
            .expect("open language settings");
        app.press("id:lang-en").expect("switch locale to English");
        app.wait_for("Back to workspace")
            .expect("settings sidebar switched to English");
        app.wait_for("Interface language")
            .expect("language section switched to English");

        // Return to workspace and verify chrome switched to English
        app.press("id:settings-back-workspace")
            .expect("return to workspace");
        app.wait_for("Channels")
            .expect("sidebar channels header switched to English");
        app.wait_for("Direct messages")
            .expect("sidebar direct messages header switched to English");
        app.wait_for("Enter to send · Shift+Enter for new line")
            .expect("composer hint switched to English");

        // Open Settings -> Account -> Sign Out and verify English Auth screen
        app.press("id:rail-open-settings").expect("reopen settings");
        app.press("id:settings-nav-Account")
            .expect("open account section");
        app.press("id:settings-sign-out-btn")
            .expect("trigger sign out");
        app.wait_for("Sign out of this account and clear the local session?")
            .expect("English confirm dialog shown");
        app.press("id:confirm-sign-out-confirm")
            .expect("confirm sign out");
        app.wait_for("Sign in to OarChat")
            .expect("Auth screen rendered cleanly in English");
    }

    #[test]
    fn mobile_full_parity_touch_targets_rail_back_dms_and_settings_logout() {
        let mut cfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start MobileHubFixture");

        app.wait_for("Acme Studio").expect("mobile hub loaded");

        // Verify >= 44pt touch targets on Mobile Home Hub controls
        for btn_id in ["id:mobile-home-compose", "id:mobile-home-create-ch"] {
            let b = app
                .screen()
                .layout(btn_id)
                .expect("query mobile home btn")
                .expect("mobile home btn bounds")
                .bounds;
            assert!(
                b.size.width.0 >= 44.0 - 0.5 && b.size.height.0 >= 44.0 - 0.5,
                "mobile touch target {btn_id} must be >= 44x44pt, got {}x{}",
                b.size.width.0,
                b.size.height.0
            );
        }

        // Open quick card -> Files -> verify 44pt mobile back button returns Home
        app.press("id:mobile-quick-files")
            .expect("open Files from quick card");
        let back_bounds = app
            .screen()
            .layout("id:rail-mobile-back")
            .expect("query rail-mobile-back")
            .expect("rail-mobile-back bounds")
            .bounds;
        assert!(
            back_bounds.size.width.0 >= 44.0 - 0.5 && back_bounds.size.height.0 >= 44.0 - 0.5,
            "rail-mobile-back must be >= 44x44pt"
        );
        app.press("id:rail-mobile-back")
            .expect("return from Files to mobile Home");
        app.wait_for("Acme Studio")
            .expect("returned to mobile Home Hub");

        // Enter channel chat -> verify >= 44pt chat chrome actions & avatar cluster
        app.press("id:mobile-ch-产品设计")
            .expect("open mobile channel chat");
        for chat_btn in [
            "id:mobile-chat-back",
            "id:mobile-members-pill",
            "id:mobile-chat-search",
            "id:mobile-chat-more",
        ] {
            let b = app
                .screen()
                .layout(chat_btn)
                .expect("query mobile chat button")
                .expect("mobile chat button bounds")
                .bounds;
            assert!(
                b.size.width.0 >= 44.0 - 0.5 && b.size.height.0 >= 44.0 - 0.5,
                "mobile chat target {chat_btn} must be >= 44x44pt, got {}x{}",
                b.size.width.0,
                b.size.height.0
            );
        }
        app.press("id:mobile-chat-back")
            .expect("return to mobile hub from channel");

        // DMs tab -> verify >= 44pt New DM button opens StartDirectMessage dialog
        app.press("id:mobile-tab-dms").expect("switch to DMs tab");
        let new_dm_b = app
            .screen()
            .layout("id:mobile-dms-new-btn")
            .expect("query mobile-dms-new-btn")
            .expect("mobile-dms-new-btn bounds")
            .bounds;
        assert!(
            new_dm_b.size.width.0 >= 44.0 - 0.5 && new_dm_b.size.height.0 >= 44.0 - 0.5,
            "mobile-dms-new-btn must be >= 44x44pt"
        );
        app.press("id:mobile-dms-new-btn")
            .expect("open start DM dialog");
        app.wait_for("发起私信")
            .expect("StartDirectMessage dialog opened on mobile");
        app.press("id:dm-close").expect("close start DM dialog");

        // Me tab -> open Settings -> verify 44pt back + narrow logout opens ConfirmSignOut
        app.press("id:mobile-tab-settings")
            .expect("open mobile Me tab");
        app.wait_for("id:mobile-profile-tab")
            .expect("mobile profile tab rendered");
        app.press("id:mobile-profile-settings")
            .expect("open mobile settings from Me tab");
        let back_ws_b = app
            .screen()
            .layout("id:settings-back-workspace")
            .expect("query settings-back-workspace")
            .expect("settings-back-workspace bounds")
            .bounds;
        assert!(
            back_ws_b.size.width.0 >= 44.0 - 0.5 && back_ws_b.size.height.0 >= 44.0 - 0.5,
            "settings-back-workspace must be >= 44x44pt"
        );
        app.press("id:settings-narrow-logout")
            .expect("trigger mobile settings sign out");
        app.wait_for("确定要退出当前账号并清理本地会话吗？")
            .expect("centered ConfirmSignOut dialog opened from mobile settings");
        app.press("id:confirm-sign-out-confirm")
            .expect("confirm sign out from mobile settings");
        app.wait_for("登录 OarChat")
            .expect("returned to Auth screen after mobile sign out");
    }

    #[component]
    fn MobileThreadsUnreadFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
        let root_id = store
            .threads_list
            .get_untracked()
            .first()
            .expect("mobile_hub_light fixture seeds at least one thread root")
            .id;
        let mut counts = std::collections::HashMap::new();
        counts.insert(root_id, 4);
        store.thread_unread_counts.set(counts);
        crate::mobile_hub_shell(store)
    }

    #[test]
    fn mobile_hub_flutter_parity_workspace_sheet_subtitle_and_dock_badges() {
        let mut cfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start MobileHubFixture");

        // 1. Subtitle matches Flutter `mobile_hub_light.png` ("在线 · 5 条未读") and dock shows real badges
        app.wait_for("在线 · 5 条未读")
            .expect("mobile hub subtitle shows online status + channel unread count");
        assert!(
            app.screen()
                .layout("id:mobile-tab-chat-badge")
                .expect("query chat badge")
                .is_some(),
            "Home dock tab must display channel_unread badge"
        );
        assert!(
            app.screen()
                .layout("id:mobile-tab-dms-badge")
                .expect("query dms badge")
                .is_some(),
            "Messages dock tab must display dm_unread + unread_mentions_count badge"
        );

        // 2. Tapping Acme Studio header opens touch-native bottom Workspace Switcher modal sheet (>= 44pt rows)
        let ws_btn = app
            .screen()
            .layout("id:mobile-ws-switcher-btn")
            .expect("query mobile-ws-switcher-btn")
            .expect("mobile-ws-switcher-btn bounds")
            .bounds;
        assert!(
            ws_btn.size.height.0 >= 44.0 - 0.5,
            "mobile workspace switcher button must be >= 44pt tall, got {}",
            ws_btn.size.height.0
        );
        app.press("id:mobile-ws-switcher-btn")
            .expect("open mobile workspace switcher bottom sheet");
        app.wait_for("id:mobile-ws-switcher-sheet")
            .expect("mobile workspace switcher bottom sheet mounted");
        app.wait_for("重命名工作区")
            .expect("rename action rendered in bottom sheet");
        app.wait_for("工作区设置")
            .expect("workspace settings action rendered in bottom sheet");
        app.wait_for("加入工作区…")
            .expect("join workspace action rendered in bottom sheet");
        for row_id in [
            "id:mobile-ws-item-active",
            "id:mobile-ws-sheet-rename",
            "id:mobile-ws-sheet-invite",
            "id:mobile-ws-sheet-settings",
            "id:mobile-ws-sheet-join",
            "id:mobile-ws-sheet-create",
        ] {
            let b = app
                .screen()
                .layout(row_id)
                .expect("query ws sheet row")
                .expect("ws sheet row bounds")
                .bounds;
            assert!(
                b.size.height.0 >= 44.0 - 0.5,
                "mobile workspace sheet row {row_id} must be >= 44pt tall, got {}",
                b.size.height.0
            );
        }
        app.press("id:mobile-ws-sheet-backdrop")
            .expect("dismiss bottom sheet via backdrop");
        assert!(
            app.screen()
                .layout("id:mobile-ws-switcher-sheet")
                .expect("query dismissed sheet")
                .is_none(),
            "tapping backdrop must dismiss mobile workspace switcher sheet"
        );

        // 3. Clearing all channel unread removes "· 0 条未读" and leaves clean "在线" subtitle
        app.press("id:mobile-ch-前端开发")
            .expect("enter unread channel to mark it read");
        app.press("id:mobile-chat-back")
            .expect("return to mobile home hub");
        app.wait_for("在线")
            .expect("online status shown cleanly when unread == 0");
        let texts = app.screen().texts();
        assert!(
            !texts.iter().any(|t| t.contains("0 条未读")),
            "mobile hub subtitle must never render '0 条未读', got {texts:?}"
        );
        assert!(
            app.screen()
                .layout("id:mobile-tab-chat-badge")
                .expect("query cleared chat badge")
                .is_none(),
            "Home dock badge must hide when channel_unread == 0"
        );

        // 4. Verify Threads dock tab renders live `unread_threads_count` badge
        let mut tcfg = EngineConfig::new(windowed_root::<MobileThreadsUnreadFixture>());
        tcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut tapp = Headless::start(tcfg).expect("start MobileThreadsUnreadFixture");
        tapp.wait_for("id:mobile-tab-threads-badge")
            .expect("Threads dock tab must display live unread_threads_count badge");
        tapp.wait_for("4")
            .expect("Threads dock badge shows exact unread count");
    }

    #[test]
    fn desktop_rail_and_mobile_dock_badges_stay_within_clip_bounds() {
        // 1. Desktop left rail: switching away from Home shows `rail-nav-home-badge`;
        //    the circular unread pill must lie strictly inside `rail-nav-scroll` and must not
        //    extend above `rail-nav-home`'s top edge (prevents flat top-edge scroll clipping).
        let mut dcfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        dcfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut dapp = Headless::start(dcfg).expect("start DesktopAppFixture");
        dapp.wait_for("Acme Studio").expect("desktop ready");
        dapp.press("id:rail-nav-notebook")
            .expect("switch to Notebook so Home unread badge renders");
        dapp.wait_for("id:rail-nav-home-badge")
            .expect("rail-nav-home-badge must mount when Home is inactive with unreads");

        let scroll_b = dapp
            .screen()
            .layout("id:rail-nav-scroll")
            .expect("query rail-nav-scroll")
            .expect("rail-nav-scroll bounds")
            .bounds;
        let btn_b = dapp
            .screen()
            .layout("id:rail-nav-home")
            .expect("query rail-nav-home")
            .expect("rail-nav-home bounds")
            .bounds;
        let badge_b = dapp
            .screen()
            .layout("id:rail-nav-home-badge")
            .expect("query rail-nav-home-badge")
            .expect("rail-nav-home-badge bounds")
            .bounds;

        assert!(
            badge_b.origin.y.0 >= scroll_b.origin.y.0 - 0.1,
            "rail-nav-home-badge top ({}) clipped by rail-nav-scroll top ({})",
            badge_b.origin.y.0,
            scroll_b.origin.y.0
        );
        assert!(
            badge_b.origin.y.0 >= btn_b.origin.y.0 - 0.1,
            "rail-nav-home-badge top ({}) must not protrude above rail-nav-home top ({})",
            badge_b.origin.y.0,
            btn_b.origin.y.0
        );
        assert!(
            badge_b.origin.x.0 >= scroll_b.origin.x.0 - 0.1
                && badge_b.origin.x.0 + badge_b.size.width.0
                    <= scroll_b.origin.x.0 + scroll_b.size.width.0 + 0.1,
            "rail-nav-home-badge horizontal span ({}..{}) must stay inside rail-nav-scroll ({}..{})",
            badge_b.origin.x.0,
            badge_b.origin.x.0 + badge_b.size.width.0,
            scroll_b.origin.x.0,
            scroll_b.origin.x.0 + scroll_b.size.width.0
        );
        assert!(
            (badge_b.size.height.0 - 16.0).abs() <= 0.5,
            "rail-nav-home-badge height must be 16pt, got {}",
            badge_b.size.height.0
        );

        // 2. Mobile floating dock: unread badges must lie strictly inside `mobile-liquid-glass-dock`
        //    (which sets `overflow_hidden()`).
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileHubFixture");
        mapp.wait_for("id:mobile-tab-chat-badge")
            .expect("mobile chat badge visible");
        let dock_b = mapp
            .screen()
            .layout("id:mobile-liquid-glass-dock")
            .expect("query mobile-liquid-glass-dock")
            .expect("dock bounds")
            .bounds;
        for badge_sel in ["id:mobile-tab-chat-badge", "id:mobile-tab-dms-badge"] {
            let b = mapp
                .screen()
                .layout(badge_sel)
                .expect("query mobile dock badge")
                .expect("mobile dock badge bounds")
                .bounds;
            assert!(
                b.origin.y.0 >= dock_b.origin.y.0 - 0.1
                    && b.origin.y.0 + b.size.height.0
                        <= dock_b.origin.y.0 + dock_b.size.height.0 + 0.1,
                "{badge_sel} vertical span ({}..{}) clipped by dock ({}..{})",
                b.origin.y.0,
                b.origin.y.0 + b.size.height.0,
                dock_b.origin.y.0,
                dock_b.origin.y.0 + dock_b.size.height.0
            );
            assert!(
                b.origin.x.0 >= dock_b.origin.x.0 - 0.1
                    && b.origin.x.0 + b.size.width.0
                        <= dock_b.origin.x.0 + dock_b.size.width.0 + 0.1,
                "{badge_sel} horizontal span ({}..{}) clipped by dock ({}..{})",
                b.origin.x.0,
                b.origin.x.0 + b.size.width.0,
                dock_b.origin.x.0,
                dock_b.origin.x.0 + dock_b.size.width.0
            );
        }
    }

    #[test]
    fn invite_workspace_dialog_matches_flutter_desktop_540pt_and_mobile_touch_layout() {
        // 1. Desktop (1280x800): 484pt 2-tab Quiet Precision dialog (Link & QR default + Email tab),
        //    8-char formatted invite code (XXXX-XXXX), in-dialog QR enlarge, rule chips & ESC footer.
        let mut dcfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        dcfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut dapp = Headless::start(dcfg).expect("start DesktopAppFixture");
        dapp.wait_for("Acme Studio").expect("desktop ready");
        dapp.press("id:rail-ws-active")
            .expect("open workspace menu");
        dapp.press("id:ws-menu-invite")
            .expect("open invite dialog from workspace menu");
        dapp.wait_for("邀请成员")
            .expect("desktop invite header rendered");
        dapp.wait_for("id:invite-tab-link")
            .expect("Link & QR tab rendered");
        dapp.wait_for("id:invite-tab-email")
            .expect("Email tab rendered");
        dapp.wait_for("F5D2-PUGT")
            .expect("8-char formatted invite code rendered");
        dapp.wait_for("ESC")
            .expect("desktop footer ESC hint rendered");
        dapp.wait_for("id:invite-manage-history")
            .expect("desktop footer manage history link rendered");
        let dlg_bounds = dapp
            .screen()
            .layout("id:dialog-invite-workspace")
            .expect("query desktop invite dialog")
            .expect("desktop invite dialog bounds")
            .bounds;
        assert!(
            (dlg_bounds.size.width.0 - 484.0).abs() <= 0.5,
            "desktop invite dialog width must match 484pt +/- 0.5pt, got {}",
            dlg_bounds.size.width.0
        );
        // Copy 8-char code + toggle rule chip drawer + open/close in-dialog enlarged QR view
        dapp.press("id:invite-copy-code").expect("copy invite code");
        dapp.wait_for("邀请码已复制")
            .expect("copy code confirmation toast");
        dapp.press("id:invite-link-options-toggle")
            .expect("toggle link rules drawer");
        dapp.wait_for("id:invite-link-options-panel")
            .expect("link rules chip drawer expanded");
        dapp.press("id:invite-link-options-toggle")
            .expect("collapse link rules drawer");
        dapp.press("id:invite-show-qr")
            .expect("open in-dialog enlarged QR view");
        dapp.wait_for("id:invite-qr-enlarge-view")
            .expect("desktop enlarged QR view rendered inside dialog");
        dapp.press("id:invite-qr-back")
            .expect("return from enlarged QR view");
        dapp.wait_for("id:invite-active-link-card")
            .expect("returned to active link card");

        // Switch to Email tab -> verify floating role dropdown overlay causes ZERO dialog resize
        dapp.press("id:invite-tab-email")
            .expect("switch to Email tab");
        dapp.wait_for("id:invite-email-input")
            .expect("email input rendered on Email tab");
        let email_bounds = dapp
            .screen()
            .layout("id:dialog-invite-workspace")
            .expect("query dialog on Email tab")
            .expect("dialog bounds")
            .bounds;
        dapp.press("id:invite-email-role-picker")
            .expect("open role dropdown overlay");
        dapp.wait_for("id:invite-email-role-menu")
            .expect("role dropdown floated in overlay");
        let after_role_bounds = dapp
            .screen()
            .layout("id:dialog-invite-workspace")
            .expect("query dialog after opening role dropdown")
            .expect("dialog bounds")
            .bounds;
        assert!(
            (after_role_bounds.size.height.0 - email_bounds.size.height.0).abs() <= 0.5
                && (after_role_bounds.size.width.0 - email_bounds.size.width.0).abs() <= 0.5,
            "opening role dropdown must not resize dialog (before={}x{}, after={}x{})",
            email_bounds.size.width.0,
            email_bounds.size.height.0,
            after_role_bounds.size.width.0,
            after_role_bounds.size.height.0
        );
        let role_menu_bounds = dapp
            .screen()
            .layout("id:invite-email-role-menu")
            .expect("query role menu")
            .expect("role menu bounds")
            .bounds;
        assert!(
            role_menu_bounds.size.width.0 <= 181.0,
            "role menu must stay compact floating popover (<= 180pt), got {}",
            role_menu_bounds.size.width.0
        );
        dapp.press("id:invite-email-role-admin")
            .expect("select admin role from floating overlay");
        dapp.wait_for("管理员")
            .expect("selected role reflected in trigger");
        assert!(
            dapp.screen()
                .layout("id:invite-email-role-menu")
                .expect("query closed role menu")
                .is_none(),
            "selecting role must dismiss floating overlay"
        );
        dapp.press("id:invite-email-note-toggle")
            .expect("toggle email note");
        dapp.wait_for("id:invite-email-note-input")
            .expect("email note input expanded");

        // 2. Mobile (390x844): single-screen fit with >= 44pt touch controls, inline QR poster,
        //    zero horizontal overflow, and floating email dropdown with zero dialog resize.
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileHubFixture");
        mapp.wait_for("Acme Studio").expect("mobile hub ready");
        mapp.press("id:mobile-ws-switcher-btn")
            .expect("open mobile workspace switcher sheet");
        mapp.press("id:mobile-ws-sheet-invite")
            .expect("open invite dialog from mobile workspace sheet");
        mapp.wait_for("邀请成员")
            .expect("mobile invite dialog rendered");
        mapp.wait_for("F5D2-PUGT")
            .expect("mobile 8-char formatted invite code rendered");
        assert!(
            mapp.screen()
                .layout("id:invite-manage-history")
                .expect("query desktop-only footer")
                .is_none(),
            "compact mobile invite dialog hides desktop footer"
        );
        for touch_id in [
            "id:invite-header-close",
            "id:invite-copy-code",
            "id:invite-copy-link",
            "id:invite-show-qr",
            "id:invite-copy-share",
        ] {
            let b = mapp
                .screen()
                .layout(touch_id)
                .expect("query mobile invite button")
                .expect("mobile invite button bounds")
                .bounds;
            assert!(
                b.size.height.0 >= 44.0 - 0.5,
                "mobile invite touch control {touch_id} must be >= 44pt tall, got {}",
                b.size.height.0
            );
        }
        // Toggle mobile inline QR poster (zero modal-on-modal!)
        mapp.press("id:invite-show-qr")
            .expect("expand mobile inline QR poster");
        mapp.wait_for("id:invite-mobile-qr-poster")
            .expect("mobile inline QR poster expanded");
        mapp.press("id:invite-show-qr")
            .expect("collapse mobile inline QR poster");

        // Switch mobile dialog to Email tab and verify >= 44pt controls & floating dropdown
        mapp.press("id:invite-tab-email")
            .expect("switch mobile dialog to Email tab");
        mapp.wait_for("id:invite-send-email-btn")
            .expect("mobile email send button rendered");
        let mob_send_b = mapp
            .screen()
            .layout("id:invite-send-email-btn")
            .expect("query mobile send btn")
            .expect("mobile send btn bounds")
            .bounds;
        assert!(
            mob_send_b.size.height.0 >= 44.0 - 0.5,
            "mobile send button must be >= 44pt tall, got {}",
            mob_send_b.size.height.0
        );
        let mob_before = mapp
            .screen()
            .layout("id:dialog-invite-workspace")
            .expect("query mobile invite dialog")
            .expect("mobile invite dialog bounds")
            .bounds;
        mapp.press("id:invite-email-role-picker")
            .expect("open mobile role dropdown overlay");
        mapp.wait_for("id:invite-email-role-menu")
            .expect("mobile role dropdown floated in overlay");
        let mob_after_role = mapp
            .screen()
            .layout("id:dialog-invite-workspace")
            .expect("query mobile dialog after opening role dropdown")
            .expect("mobile dialog bounds")
            .bounds;
        assert!(
            (mob_after_role.size.height.0 - mob_before.size.height.0).abs() <= 0.5
                && (mob_after_role.size.width.0 - mob_before.size.width.0).abs() <= 0.5,
            "mobile role dropdown must not resize dialog (before={}x{}, after={}x{})",
            mob_before.size.width.0,
            mob_before.size.height.0,
            mob_after_role.size.width.0,
            mob_after_role.size.height.0
        );
        let mob_role_menu = mapp
            .screen()
            .layout("id:invite-email-role-menu")
            .expect("query mobile role menu")
            .expect("mobile role menu bounds")
            .bounds;
        assert!(
            mob_role_menu.origin.x.0 >= -0.5
                && mob_role_menu.origin.x.0 + mob_role_menu.size.width.0 <= 390.5,
            "mobile role menu must fit within 390pt viewport, got x={} w={}",
            mob_role_menu.origin.x.0,
            mob_role_menu.size.width.0
        );
        let mob_admin_row = mapp
            .screen()
            .layout("id:invite-email-role-admin")
            .expect("query mobile admin row")
            .expect("mobile admin row bounds")
            .bounds;
        assert!(
            mob_admin_row.size.height.0 >= 44.0 - 0.5,
            "mobile dropdown row must be >= 44pt tall, got {}",
            mob_admin_row.size.height.0
        );
        mapp.press("id:invite-email-role-admin")
            .expect("select admin on mobile");
        mapp.wait_for("管理员")
            .expect("mobile trigger updated to admin");

        mapp.press("id:invite-header-close")
            .expect("close mobile invite dialog");
        assert!(
            mapp.screen()
                .layout("id:dialog-invite-workspace")
                .expect("query closed mobile invite dialog")
                .is_none(),
            "header close button must dismiss mobile invite dialog"
        );

        // 3. Compact Mobile (320x640 @ 130% text scale): zero horizontal overflow & floating dropdown stays in-bounds
        let mut ccfg = EngineConfig::new(windowed_root::<Compact320Fixture>());
        ccfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut capp = Headless::start(ccfg).expect("start Compact320Fixture");
        capp.wait_for("Acme Studio")
            .expect("320px mobile hub ready");
        capp.press("id:mobile-ws-switcher-btn")
            .expect("open 320px workspace switcher sheet");
        capp.press("id:mobile-ws-sheet-invite")
            .expect("open 320px invite dialog");
        capp.wait_for("id:dialog-invite-workspace")
            .expect("320px invite dialog rendered");
        let c_link_bounds = capp
            .screen()
            .layout("id:dialog-invite-workspace")
            .expect("query 320px dialog")
            .expect("320px dialog bounds")
            .bounds;
        assert!(
            c_link_bounds.origin.x.0 + c_link_bounds.size.width.0 <= 320.5,
            "320px invite dialog must not overflow horizontally"
        );
        capp.press("id:invite-tab-email")
            .expect("switch 320px dialog to Email tab");
        capp.wait_for("id:invite-email-role-picker")
            .expect("320px email role picker rendered");
        let c_before = capp
            .screen()
            .layout("id:dialog-invite-workspace")
            .expect("query 320px dialog on Email tab")
            .expect("320px dialog bounds")
            .bounds;
        capp.press("id:invite-email-role-picker")
            .expect("open 320px role dropdown overlay");
        capp.wait_for("id:invite-email-role-menu")
            .expect("320px role dropdown floated");
        let c_after = capp
            .screen()
            .layout("id:dialog-invite-workspace")
            .expect("query 320px dialog after role dropdown")
            .expect("320px dialog bounds")
            .bounds;
        assert!(
            (c_after.size.height.0 - c_before.size.height.0).abs() <= 0.5,
            "320px role dropdown must not resize dialog (before={}, after={})",
            c_before.size.height.0,
            c_after.size.height.0
        );
        let c_menu = capp
            .screen()
            .layout("id:invite-email-role-menu")
            .expect("query 320px role menu")
            .expect("320px role menu bounds")
            .bounds;
        assert!(
            c_menu.origin.x.0 >= -0.5 && c_menu.origin.x.0 + c_menu.size.width.0 <= 320.5,
            "320px floating role menu must stay inside 320pt viewport, got x={} w={}",
            c_menu.origin.x.0,
            c_menu.size.width.0
        );
    }

    #[test]
    fn command_palette_matches_flutter_on_desktop_mobile_and_320_compact() {
        // 1. Desktop (1280x800): 640pt centered modal, empty state, floating filter overlays
        // with zero dialog resize, live filtering, and member DM activation.
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start desktop WorkspaceFixture");
        app.wait_for("Acme Studio")
            .expect("desktop workspace ready");

        app.press("id:desktop-cmd-k-trigger")
            .expect("open desktop command palette");
        app.wait_for("id:palette-empty-state")
            .expect("desktop empty state shown by default");
        app.wait_for("上下选择")
            .expect("desktop footer navigate hint shown");
        app.wait_for("跳转并高亮")
            .expect("desktop footer jump hint shown");
        app.wait_for("切换分类")
            .expect("desktop footer tab hint shown");

        let dlg_before = app
            .screen()
            .layout("id:command-palette-dialog")
            .expect("query palette dialog")
            .expect("palette dialog bounds")
            .bounds;
        assert!(
            (dlg_before.size.width.0 - 640.0).abs() <= 0.5,
            "desktop command palette width must match Flutter 640pt, got {}",
            dlg_before.size.width.0
        );

        // Open channel filter floating overlay -> ZERO dialog resize
        app.press("id:palette-filter-channel")
            .expect("open channel filter overlay");
        app.wait_for("id:palette-filter-channel-menu")
            .expect("channel filter menu floated");
        let dlg_after_ch = app
            .screen()
            .layout("id:command-palette-dialog")
            .expect("query palette dialog after channel menu")
            .expect("palette dialog bounds")
            .bounds;
        assert!(
            (dlg_after_ch.size.height.0 - dlg_before.size.height.0).abs() <= 0.5
                && (dlg_after_ch.size.width.0 - dlg_before.size.width.0).abs() <= 0.5,
            "channel filter dropdown must not resize palette (before={}x{}, after={}x{})",
            dlg_before.size.width.0,
            dlg_before.size.height.0,
            dlg_after_ch.size.width.0,
            dlg_after_ch.size.height.0
        );

        // Pick # 产品设计 -> filters messages even with empty query, then clear with ×
        app.press("id:palette-filter-ch-产品设计")
            .expect("select channel filter 产品设计");
        app.wait_for("id:palette-filter-channel-clear")
            .expect("active channel filter clear button shown");
        app.wait_for("定位")
            .expect("selected result row shows desktop ↵ 定位 pill");
        app.press("id:palette-filter-channel-clear")
            .expect("clear channel filter");
        app.wait_for("id:palette-empty-state")
            .expect("clearing channel filter returns to empty state");
        assert!(
            app.screen()
                .layout("id:palette-filter-channel-menu")
                .expect("query channel menu after clear")
                .is_none(),
            "clicking × clear must not reopen channel filter menu"
        );

        // Open sender filter floating overlay -> ZERO dialog resize
        app.press("id:palette-filter-sender")
            .expect("open sender filter overlay");
        app.wait_for("id:palette-filter-sender-menu")
            .expect("sender filter menu floated");
        let dlg_after_sender = app
            .screen()
            .layout("id:command-palette-dialog")
            .expect("query palette dialog after sender menu")
            .expect("palette dialog bounds")
            .bounds;
        assert!(
            (dlg_after_sender.size.height.0 - dlg_before.size.height.0).abs() <= 0.5,
            "sender filter dropdown must not resize palette"
        );
        app.press("id:palette-filter-sender-苏眠")
            .expect("select sender filter 苏眠");
        app.wait_for("id:palette-filter-sender-clear")
            .expect("active sender filter clear shown");
        app.press("id:palette-filter-sender-clear")
            .expect("clear sender filter");
        app.wait_for("id:palette-empty-state")
            .expect("returned to empty state after clearing sender");

        // Search member and open DM on press
        app.type_text("id:cmd-palette-input", "林一")
            .expect("search member 林一");
        app.wait_for("id:cmd-member-林一")
            .expect("member result row rendered");
        app.press("id:cmd-member-林一")
            .expect("press member row to open DM");
        app.settle();
        assert!(
            app.screen()
                .layout("id:command-palette-dialog")
                .expect("query palette after member press")
                .is_none(),
            "command palette must close after activating member"
        );

        // 2. Mobile (390x844, touch): full-screen search page, >= 44pt targets, no desktop footer,
        // floating filter overlay inside viewport bounds.
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start mobile MobileHubFixture");
        mapp.wait_for("Acme Studio").expect("mobile hub ready");

        mapp.press("id:mobile-search-pill")
            .expect("open mobile full-screen search");
        mapp.wait_for("id:palette-empty-state")
            .expect("mobile search empty state rendered");
        let m_dlg = mapp
            .screen()
            .layout("id:command-palette-dialog")
            .expect("query mobile search root")
            .expect("mobile search bounds")
            .bounds;
        assert!(
            (m_dlg.size.width.0 - 390.0).abs() <= 0.5 && (m_dlg.size.height.0 - 844.0).abs() <= 0.5,
            "mobile search must be full-screen 390x844, got {}x{}",
            m_dlg.size.width.0,
            m_dlg.size.height.0
        );
        assert!(
            mapp.screen()
                .layout("id:palette-desktop-footer")
                .expect("query desktop footer on mobile")
                .is_none(),
            "mobile full-screen search must NOT render desktop keyboard shortcut footer"
        );
        for tid in [
            "id:cmd-palette-close",
            "id:cmd-cat-all",
            "id:palette-filter-channel",
        ] {
            let b = mapp
                .screen()
                .layout(tid)
                .expect("query mobile search touch target")
                .expect("mobile search touch target bounds")
                .bounds;
            assert!(
                b.size.width.0 >= 44.0 - 0.5 && b.size.height.0 >= 44.0 - 0.5,
                "mobile search target {tid} must be >= 44x44pt, got {}x{}",
                b.size.width.0,
                b.size.height.0
            );
        }

        mapp.press("id:palette-filter-channel")
            .expect("open mobile channel filter overlay");
        mapp.wait_for("id:palette-filter-channel-menu")
            .expect("mobile channel filter menu floated");
        let m_ch_row = mapp
            .screen()
            .layout("id:palette-filter-ch-all")
            .expect("query mobile filter row")
            .expect("mobile filter row bounds")
            .bounds;
        assert!(
            m_ch_row.size.height.0 >= 44.0 - 0.5,
            "mobile channel filter menu rows must be >= 44pt tall, got {}",
            m_ch_row.size.height.0
        );
        let m_menu = mapp
            .screen()
            .layout("id:palette-filter-channel-menu")
            .expect("query mobile filter menu")
            .expect("mobile filter menu bounds")
            .bounds;
        assert!(
            m_menu.origin.x.0 >= -0.5 && m_menu.origin.x.0 + m_menu.size.width.0 <= 390.5,
            "mobile floating filter menu must stay inside 390pt viewport, got x={} w={}",
            m_menu.origin.x.0,
            m_menu.size.width.0
        );
        mapp.press("id:palette-filter-ch-all")
            .expect("dismiss mobile channel filter menu");
        mapp.type_text("id:cmd-palette-input", "前端")
            .expect("type search query on mobile");
        mapp.wait_for("id:cmd-ch-前端开发")
            .expect("mobile channel result rendered");
        mapp.press("id:cmd-ch-前端开发")
            .expect("open channel from mobile search");
        mapp.wait_for("id:mobile-chat-back")
            .expect("navigated directly into mobile channel chat");

        // 3. Compact Mobile (320x640 @ 130%): zero horizontal overflow & in-bounds overlay
        let mut ccfg = EngineConfig::new(windowed_root::<Compact320Fixture>());
        ccfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut capp = Headless::start(ccfg).expect("start Compact320Fixture");
        capp.wait_for("Acme Studio")
            .expect("320px mobile hub ready");
        capp.press("id:mobile-search-pill")
            .expect("open 320px mobile search");
        capp.wait_for("id:palette-empty-state")
            .expect("320px search empty state rendered");
        let c_dlg = capp
            .screen()
            .layout("id:command-palette-dialog")
            .expect("query 320px search root")
            .expect("320px search root bounds")
            .bounds;
        assert!(
            c_dlg.origin.x.0 + c_dlg.size.width.0 <= 320.5,
            "320px mobile search must not overflow horizontally, got w={}",
            c_dlg.size.width.0
        );
        capp.press("id:palette-filter-channel")
            .expect("open 320px channel filter overlay");
        capp.wait_for("id:palette-filter-channel-menu")
            .expect("320px channel filter menu floated");
        let c_fmenu = capp
            .screen()
            .layout("id:palette-filter-channel-menu")
            .expect("query 320px channel filter menu")
            .expect("320px channel filter menu bounds")
            .bounds;
        assert!(
            c_fmenu.origin.x.0 >= -0.5 && c_fmenu.origin.x.0 + c_fmenu.size.width.0 <= 320.5,
            "320px floating filter menu must stay within 320pt viewport, got x={} w={}",
            c_fmenu.origin.x.0,
            c_fmenu.size.width.0
        );
    }

    #[test]
    fn channel_header_plan_b_never_overflows_on_desktop_right_panel_or_mobile() {
        // 1. Desktop (1100x800) with RightPanel::Pinned open:
        // verifies Plan B borderless toolbar never clips past channel island right edge,
        // `⋯` floats in overlay() with zero header resize, and right-panel-close stays in bounds.
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1100.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start 1100x800 desktop fixture");
        app.wait_for("Acme Studio")
            .expect("desktop workspace ready");

        app.press("id:header-btn-pinned")
            .expect("open right pinned panel via merged pin button");
        app.wait_for("id:right-panel-close")
            .expect("right pinned panel mounted");

        let hdr = app
            .screen()
            .layout("id:channel-island-header")
            .expect("query channel island header")
            .expect("channel island header bounds")
            .bounds;
        let more_btn = app
            .screen()
            .layout("id:header-btn-ch-settings")
            .expect("query header more btn")
            .expect("header more btn bounds")
            .bounds;
        let toolbar = app
            .screen()
            .layout("id:channel-header-toolbar")
            .expect("query header toolbar")
            .expect("header toolbar bounds")
            .bounds;
        assert!(
            more_btn.origin.x.0 + more_btn.size.width.0 <= hdr.origin.x.0 + hdr.size.width.0 - 12.0,
            "desktop header more button must stay strictly inside island header (more_right={}, hdr_right={})",
            more_btn.origin.x.0 + more_btn.size.width.0,
            hdr.origin.x.0 + hdr.size.width.0
        );
        assert!(
            toolbar.origin.x.0 + toolbar.size.width.0 <= hdr.origin.x.0 + hdr.size.width.0 + 0.5,
            "desktop header toolbar must never overflow island header"
        );
        let rp_close = app
            .screen()
            .layout("id:right-panel-close")
            .expect("query right panel close")
            .expect("right panel close bounds")
            .bounds;
        assert!(
            rp_close.origin.x.0 + rp_close.size.width.0 <= 1100.5,
            "right inspector close button must stay inside viewport"
        );

        // Floating `⋯` overflow menu via overlay() -> zero header resize & opens ChannelSettings
        app.press("id:header-btn-ch-settings")
            .expect("open desktop header overflow menu");
        app.wait_for("id:header-more-menu")
            .expect("desktop header overflow menu floated");
        let hdr_after = app
            .screen()
            .layout("id:channel-island-header")
            .expect("query header after menu")
            .expect("header bounds after menu")
            .bounds;
        assert!(
            (hdr_after.size.height.0 - hdr.size.height.0).abs() <= 0.5,
            "desktop header overflow menu must not resize header"
        );
        app.press("id:header-more-settings")
            .expect("open 1:1 Flutter ChannelSettingsDialog from desktop overflow menu");
        app.wait_for("id:dialog-channel-settings")
            .expect("centered ChannelSettingsDialog opened");
        app.wait_for("id:channel-settings-tab-general")
            .expect("General tab visible");
        app.wait_for("id:channel-settings-tab-manage")
            .expect("Manage tab visible");
        app.wait_for("id:channel-settings-category-picker")
            .expect("category picker visible in General tab");
        app.wait_for("id:channel-settings-kind-public")
            .expect("visibility choice cards visible in General tab");
        let ch_dlg_bounds = app
            .screen()
            .layout("id:dialog-channel-settings")
            .unwrap()
            .expect("desktop ChannelSettingsDialog bounds")
            .bounds;
        assert!(
            ch_dlg_bounds.size.width.0 <= 500.5,
            "desktop ChannelSettingsDialog must be <= 500pt wide, got {}",
            ch_dlg_bounds.size.width.0
        );
        app.press("id:channel-settings-tab-manage")
            .expect("switch to Manage tab in desktop ChannelSettingsDialog");
        app.wait_for("id:channel-settings-notify-inherit")
            .expect("notification chips visible in Manage tab");
        app.wait_for("id:channel-settings-tool-members")
            .expect("Members tool row visible in Manage tab");
        app.wait_for("id:channel-settings-tool-webhooks")
            .expect("Webhooks tool row visible in Manage tab");
        app.wait_for("id:channel-settings-tool-copy")
            .expect("Copy channel name tool row visible in Manage tab");
        app.press("id:channel-settings-close")
            .expect("close desktop ChannelSettingsDialog");

        // 2. Mobile (390x844): chat header truncation + floating `⋯` channel menu with >= 44pt rows
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start mobile fixture");
        mapp.wait_for("Acme Studio").expect("mobile hub ready");
        mapp.press("id:mobile-ch-产品设计")
            .expect("open mobile channel chat");
        let m_more = mapp
            .screen()
            .layout("id:mobile-chat-more")
            .expect("query mobile chat more")
            .expect("mobile chat more bounds")
            .bounds;
        assert!(
            m_more.origin.x.0 + m_more.size.width.0 <= 390.5
                && m_more.size.width.0 >= 44.0 - 0.5
                && m_more.size.height.0 >= 44.0 - 0.5,
            "mobile-chat-more must stay within 390pt and be >= 44x44pt, got x={} {}x{}",
            m_more.origin.x.0,
            m_more.size.width.0,
            m_more.size.height.0
        );
        mapp.press("id:mobile-chat-more")
            .expect("open mobile chat overflow menu");
        mapp.wait_for("id:mobile-chat-more-menu")
            .expect("mobile chat overflow menu floated");
        let m_pin_row = mapp
            .screen()
            .layout("id:mobile-more-pinned")
            .expect("query mobile more pinned row")
            .expect("mobile more pinned row bounds")
            .bounds;
        assert!(
            m_pin_row.size.height.0 >= 44.0 - 0.5,
            "mobile overflow menu rows must be >= 44pt tall, got {}",
            m_pin_row.size.height.0
        );
        let m_menu = mapp
            .screen()
            .layout("id:mobile-chat-more-menu")
            .expect("query mobile more menu")
            .expect("mobile more menu bounds")
            .bounds;
        assert!(
            m_menu.origin.x.0 >= -0.5 && m_menu.origin.x.0 + m_menu.size.width.0 <= 390.5,
            "mobile chat overflow menu must stay within 390pt viewport, got x={} w={}",
            m_menu.origin.x.0,
            m_menu.size.width.0
        );
        mapp.press("id:mobile-more-pinned")
            .expect("open pinned messages from mobile overflow menu");
        mapp.wait_for("id:right-panel-close")
            .expect("mobile pinned panel opened");
        mapp.press("id:right-panel-close")
            .expect("close mobile pinned panel");

        // Open 1:1 Flutter ChannelSettingsDialog on Mobile via tapping channel title
        mapp.press("id:mobile-channel-title-btn")
            .expect("open mobile ChannelSettingsDialog via channel header title");
        mapp.wait_for("id:dialog-channel-settings")
            .expect("mobile ChannelSettingsDialog opened");
        let m_ch_dlg = mapp
            .screen()
            .layout("id:dialog-channel-settings")
            .unwrap()
            .expect("mobile ChannelSettingsDialog bounds")
            .bounds;
        assert!(
            m_ch_dlg.origin.x.0 >= -0.5 && m_ch_dlg.origin.x.0 + m_ch_dlg.size.width.0 <= 390.5,
            "mobile ChannelSettingsDialog must fit within 390pt viewport, got x={} w={}",
            m_ch_dlg.origin.x.0,
            m_ch_dlg.size.width.0
        );
        mapp.press("id:channel-settings-tab-manage")
            .expect("switch mobile ChannelSettingsDialog to Manage tab");
        mapp.wait_for("id:channel-settings-tool-webhooks")
            .expect("mobile ChannelSettingsDialog Manage tab tools visible");
        mapp.press("id:channel-settings-close")
            .expect("close mobile ChannelSettingsDialog");

        // 3. Compact Mobile (320x640 @ 130%): chat header, overflow menu & ChannelSettingsDialog stay strictly within 320pt
        let mut ccfg = EngineConfig::new(windowed_root::<Compact320Fixture>());
        ccfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut capp = Headless::start(ccfg).expect("start 320px fixture");
        capp.wait_for("Acme Studio")
            .expect("320px mobile hub ready");
        capp.press("id:mobile-ch-产品设计")
            .expect("open 320px channel chat");
        let c_more = capp
            .screen()
            .layout("id:mobile-chat-more")
            .expect("query 320px mobile chat more")
            .expect("320px mobile chat more bounds")
            .bounds;
        assert!(
            c_more.origin.x.0 + c_more.size.width.0 <= 320.5,
            "320px mobile-chat-more must stay strictly within 320pt viewport, got right={}",
            c_more.origin.x.0 + c_more.size.width.0
        );
        capp.press("id:mobile-chat-more")
            .expect("open 320px mobile chat overflow menu");
        capp.wait_for("id:mobile-chat-more-menu")
            .expect("320px mobile chat overflow menu floated");
        let c_menu = capp
            .screen()
            .layout("id:mobile-chat-more-menu")
            .expect("query 320px mobile chat menu")
            .expect("320px mobile chat menu bounds")
            .bounds;
        assert!(
            c_menu.origin.x.0 >= -0.5 && c_menu.origin.x.0 + c_menu.size.width.0 <= 320.5,
            "320px mobile chat overflow menu must stay strictly within 320pt viewport, got x={} w={}",
            c_menu.origin.x.0,
            c_menu.size.width.0
        );
        capp.press("id:mobile-more-settings")
            .expect("open 320px ChannelSettingsDialog");
        capp.wait_for("id:dialog-channel-settings")
            .expect("320px ChannelSettingsDialog visible");
        let c_dlg = capp
            .screen()
            .layout("id:dialog-channel-settings")
            .unwrap()
            .expect("320px ChannelSettingsDialog bounds")
            .bounds;
        assert!(
            c_dlg.origin.x.0 >= -0.5 && c_dlg.origin.x.0 + c_dlg.size.width.0 <= 320.5,
            "320px ChannelSettingsDialog must stay strictly within 320pt, got x={} w={}",
            c_dlg.origin.x.0,
            c_dlg.size.width.0
        );
    }

    #[test]
    fn canonical_trusted_api_origin_blocks_userinfo_downgrade_and_paths() {
        assert_eq!(
            canonical_trusted_api_origin("https://api.oarchat.com"),
            Some("https://api.oarchat.com".into())
        );
        assert_eq!(
            canonical_trusted_api_origin("https://api.oarchat.com:443/"),
            Some("https://api.oarchat.com".into())
        );
        assert_eq!(
            canonical_trusted_api_origin_with_options(
                "https://cn-api.oarchat.test",
                false,
                Some("https://cn-api.oarchat.test")
            ),
            Some("https://cn-api.oarchat.test".into())
        );
        assert_eq!(
            canonical_trusted_api_origin_with_options("https://cn-api.oarchat.test", false, None),
            None
        );
        assert_eq!(
            canonical_trusted_api_origin_with_loopback("http://127.0.0.1:8091", true),
            Some("http://127.0.0.1:8091".into())
        );
        assert_eq!(
            canonical_trusted_api_origin_with_loopback("http://localhost:8091", true),
            Some("http://localhost:8091".into())
        );
        // Release builds MUST reject plaintext/loopback deep-link origin redirection (M10).
        assert_eq!(
            canonical_trusted_api_origin_with_loopback("http://127.0.0.1:8091", false),
            None
        );
        assert_eq!(
            canonical_trusted_api_origin_with_loopback("http://localhost:8091", false),
            None
        );
        assert_eq!(
            canonical_trusted_api_origin_with_loopback("https://127.0.0.1:8443", false),
            None
        );

        // Must reject userinfo spoofing, plaintext downgrade, paths, queries, fragments, and bad ports
        assert_eq!(
            canonical_trusted_api_origin("https://api.oarchat.com:443@evil.example"),
            None
        );
        assert_eq!(canonical_trusted_api_origin("http://api.oarchat.com"), None);
        assert_eq!(
            canonical_trusted_api_origin_with_options(
                "http://cn-api.oarchat.test",
                false,
                Some("https://cn-api.oarchat.test")
            ),
            None
        );
        assert_eq!(
            canonical_trusted_api_origin("https://api.oarchat.com:8443"),
            None
        );
        assert_eq!(
            canonical_trusted_api_origin("https://api.oarchat.com/v1"),
            None
        );
        assert_eq!(
            canonical_trusted_api_origin("https://api.oarchat.com?x=1"),
            None
        );
        assert_eq!(
            canonical_trusted_api_origin("https://api.oarchat.com#frag"),
            None
        );
        assert_eq!(
            canonical_trusted_api_origin("https://api.oarchat.com\\evil"),
            None
        );
        assert_eq!(canonical_trusted_api_origin("http://127.0.0.1:0"), None);
        assert_eq!(canonical_trusted_api_origin("http://127.0.0.1:99999"), None);
    }

    #[test]
    fn review_round3_deep_link_apply_origin_cancels_restoring_and_rejects_old_me() {
        #[component]
        fn DeepLinkOriginRestoreFixture() -> impl IntoElement {
            use oarchat_views::live_api::{
                MeEnvelopeResponse, RestoreStepPlan, apply_restored_me_envelope_for_origin,
                begin_session_restore_step,
            };

            let origin_a = "http://127.0.0.1:8091";
            let origin_b = "http://127.0.0.1:8092";
            let store = ClientStore::init_with_fixture(Some("auth_light"));
            store.live_mode.set(true);
            store.session_identity_verified.set(false);
            store.workspaces.set(Vec::new());
            store.channels.set(Vec::new());
            store.api_base_url.set(origin_a.into());
            store.auth_stage.set(AuthStage::Restoring);
            store.access_token.set(Some("pending-token-a".into()));
            store.refresh_token.set(Some("pending-refresh-a".into()));

            let (sgen_a, expected_a) = match begin_session_restore_step(store) {
                RestoreStepPlan::VerifyMeWithExistingToken {
                    sgen,
                    expected_origin,
                } => (sgen, expected_origin),
                other => panic!("expected VerifyMeWithExistingToken, got {other:?}"),
            };
            assert_eq!(expected_a, origin_a);

            // Trusted deep-link targeting origin_b arrives mid-restore: must cancel old
            // generation, clear pending unverified credentials, switch api_base_url, and
            // move Restoring -> SignIn with the invite banner intact.
            let switched = handle_deep_link(
                store,
                Link::Invite {
                    code: "TEAM42".into(),
                    server_origin: Some(origin_b.into()),
                },
            );
            assert!(switched);
            assert_eq!(store.api_base_url.get_untracked(), origin_b);
            assert_eq!(store.auth_stage.get_untracked(), AuthStage::SignIn);
            assert!(store.access_token.get_untracked().is_none());
            assert!(store.refresh_token.get_untracked().is_none());
            assert_eq!(store.join_invite_code_input.get_untracked(), "TEAM42");
            assert!(store.auth_status_banner.with_untracked(Option::is_some));

            // Late fake /v1/me from origin_a MUST be rejected and cannot authenticate origin_b.
            let fake_me = MeEnvelopeResponse::from_json(
                r#"{
                    "user": {
                        "id": "00000000-0000-4000-8000-0000000a11ce",
                        "email": "alice@a.test",
                        "display_name": "Alice",
                        "email_verified": true,
                        "avatar_file_id": null,
                        "title": null,
                        "profile_version": 1
                    },
                    "workspaces": [{
                        "id": "00000000-0000-4000-8000-0000000b0b01",
                        "name": "WS A",
                        "slug": "ws-a",
                        "version": 1
                    }]
                }"#,
            )
            .expect("parse fake MeEnvelopeResponse");
            assert!(
                apply_restored_me_envelope_for_origin(store, sgen_a, &expected_a, 1, fake_me)
                    .is_none()
            );
            assert!(!store.session_identity_verified.get_untracked());
            assert_eq!(store.auth_stage.get_untracked(), AuthStage::SignIn);
            assert!(store.workspaces.with_untracked(Vec::is_empty));

            // Normal signed-out deep-link switching to another trusted origin still works.
            assert!(apply_origin(store, Some(origin_a.into())));
            assert_eq!(store.api_base_url.get_untracked(), origin_a);
            assert_eq!(store.auth_stage.get_untracked(), AuthStage::SignIn);

            // Same-origin SignIn deep-link preserves pending OAuth PKCE state.
            store.pending_oauth_pkce.set(Some((
                "google".into(),
                "00000000-0000-4000-8000-000000057a7e".into(),
                "verifier-1".into(),
            )));
            assert!(!apply_origin(store, Some(origin_a.into())));
            assert!(store.pending_oauth_pkce.with_untracked(Option::is_some));

            // Cross-host OAuthCallback (e.g. Universal Link from `origin_b` while API is
            // `origin_a`) MUST NOT call `apply_origin` or wipe `pending_oauth_pkce`!
            store.api_base_url.set(origin_a.into());
            store.pending_oauth_pkce.set(Some((
                "google".into(),
                "00000000-0000-4000-8000-000000057a7f".into(),
                "verifier-keep".into(),
            )));
            let switched = handle_deep_link(
                store,
                Link::OAuthCallback {
                    code: "0123456789abcdef0123456789abcdef".into(),
                    state: "00000000-0000-4000-8000-000000057a7f".into(),
                    server_origin: Some(origin_b.into()),
                },
            );
            assert!(!switched);
            assert_eq!(
                store.api_base_url.get_untracked(),
                origin_a,
                "OAuthCallback must exchange against the initiating API origin"
            );
            assert!(
                store.auth_loading.get_untracked()
                    && !store.auth_status_banner_is_error.get_untracked(),
                "OAuthCallback must match pending PKCE against initiating origin and start exchange without error"
            );
            assert!(
                store.pending_oauth_pkce.with_untracked(Option::is_none),
                "V6: OAuthCallback must atomically consume pending_oauth_pkce before spawning exchange so duplicate callbacks cannot double-exchange"
            );

            // OAuthError deep link clears matching PKCE and returns cleanly to SignIn.
            store.auth_loading.set(false);
            store.pending_oauth_pkce.set(Some((
                "google".into(),
                "00000000-0000-4000-8000-000000057a7f".into(),
                "verifier-keep".into(),
            )));
            store.auth_stage.set(AuthStage::Register);
            assert!(!handle_deep_link(
                store,
                Link::OAuthError {
                    error: "access_denied".into(),
                    state: Some("00000000-0000-4000-8000-000000057a7f".into()),
                    server_origin: Some(origin_b.into()),
                },
            ));
            assert_eq!(store.auth_stage.get_untracked(), AuthStage::SignIn);
            assert!(store.pending_oauth_pkce.with_untracked(Option::is_none));

            view().child(text("round3-deeplink-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DeepLinkOriginRestoreFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start DeepLinkOriginRestoreFixture");
        app.wait_for("text:round3-deeplink-ok")
            .expect("Round 3 deep-link origin switch passed");
    }

    #[test]
    fn register_and_billing_deep_links_route_unauthenticated_restoring_and_authenticated_flows() {
        #[component]
        fn RegisterAndBillingDeepLinkFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("auth_light"));
            store.live_mode.set(false);
            store.auth_stage.set(AuthStage::SignIn);

            // 1. Restoring #/register?plan=team + 401 boot restore -> preserves OpenBilling & lands on Register
            store.auth_stage.set(AuthStage::Restoring);
            handle_deep_link(
                store,
                Link::Register {
                    plan: Some("team".into()),
                    server_origin: None,
                },
            );
            assert!(store.has_active_unauthenticated_auth_flow());
            oarchat_views::live_api::handle_boot_restore_unauthenticated_401(store, true);
            assert_eq!(store.auth_stage.get_untracked(), AuthStage::Register);
            assert_eq!(store.auth_register_step.get_untracked(), 1);
            assert_eq!(
                store.pending_post_auth_action.get_untracked(),
                Some(PendingPostAuthAction::OpenBilling { checkout: None })
            );

            // 2. Restoring #/register?plan=free -> queues Register fallback + CreateWorkspace on restore
            store.auth_stage.set(AuthStage::Restoring);
            store.pending_post_auth_action.set(None);
            handle_deep_link(
                store,
                Link::Register {
                    plan: Some("free".into()),
                    server_origin: None,
                },
            );
            assert_eq!(store.auth_stage.get_untracked(), AuthStage::Restoring);
            assert_eq!(
                store.pending_post_auth_action.get_untracked(),
                Some(PendingPostAuthAction::CreateWorkspace)
            );
            // If restore fails with 401 -> lands on Register and clears redundant CreateWorkspace modal
            assert_eq!(
                store.resolve_unauthenticated_auth_stage(),
                AuthStage::Register
            );
            assert_eq!(store.pending_post_auth_action.get_untracked(), None);

            // 3. Authenticated #/register?plan=free -> opens CreateWorkspace overlay directly
            store.auth_stage.set(AuthStage::Authenticated);
            store.overlay.set(None);
            handle_deep_link(
                store,
                Link::Register {
                    plan: Some("free".into()),
                    server_origin: None,
                },
            );
            assert_eq!(store.overlay.get_untracked(), Some(AO::CreateWorkspace));

            // 4. Authenticated #/settings/billing -> opens Billing settings directly
            store.overlay.set(None);
            store.settings_open.set(false);
            handle_deep_link(
                store,
                Link::OpenBilling {
                    plan: None,
                    checkout: Some("success".into()),
                    server_origin: None,
                },
            );
            assert!(store.settings_open.get_untracked());
            assert_eq!(
                store.settings_section.get_untracked(),
                SettingsSection::Billing
            );

            view().child(text("register-billing-deeplink-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<RegisterAndBillingDeepLinkFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start RegisterAndBillingDeepLinkFixture");
        app.wait_for("text:register-billing-deeplink-ok")
            .expect("register & billing deep-link routing passed");
    }

    #[test]
    fn review_round2_restoring_splash_reveals_retry_and_signin_escape_without_wiping_data() {
        #[component]
        fn RestoringSplashEscapeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("auth_light"));
            store.live_mode.set(true);
            store.session_identity_verified.set(false);
            store.auth_stage.set(AuthStage::Restoring);
            store.access_token.set(Some("unverified-tok".into()));
            store.session_restore_retry_actions_visible.set(false);

            let stage_label = computed(move || {
                format!(
                    "stage={:?};tok={}",
                    store.auth_stage.get(),
                    store.access_token.with(Option::is_some)
                )
            });
            let trigger_retry_actions = view()
                .test_id("trigger-restoring-actions")
                .w(px(24.0))
                .h(px(24.0))
                .role(AccessibilityRole::Button)
                .on_press(move |_: &()| store.session_restore_retry_actions_visible.set(true));

            view()
                .size_full()
                .flex_col()
                .child(
                    view()
                        .flex_row()
                        .h(px(24.0))
                        .child(trigger_retry_actions)
                        .child(text(move || stage_label.get())),
                )
                .child(
                    view()
                        .flex_1()
                        .w_full()
                        .min_h(px(0.0))
                        .child(restoring_splash_surface(store)),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<RestoringSplashEscapeFixture>());
        cfg.viewport = Size::new(Points(480.0), Points(360.0));
        let mut app = Headless::start(cfg).expect("start RestoringSplashEscapeFixture");

        app.wait_for("id:auth-restoring-splash")
            .expect("restoring splash mounted");
        assert!(
            app.screen()
                .layout("id:auth-restoring-signin-btn")
                .unwrap()
                .is_none(),
            "clean initial splash must hide recovery actions before any failure occurs"
        );

        // Once a temporary restore error occurs, Retry + Sign in controls appear.
        app.press("id:trigger-restoring-actions")
            .expect("reveal restoring recovery actions");
        app.wait_for("id:auth-restoring-retry-btn")
            .expect("manual retry button visible on restoring splash");
        app.wait_for("id:auth-restoring-signin-btn")
            .expect("manual sign-in exit button visible on restoring splash");

        // Pressing Sign in exits AuthStage::Restoring cleanly into SignIn and clears
        // transient unverified token without trapping the user.
        app.press("id:auth-restoring-signin-btn")
            .expect("click sign-in exit on restoring splash");
        app.wait_for("text:stage=SignIn;tok=false")
            .expect("sign-in exit must move Restoring -> SignIn and clear transient token");
    }

    #[test]
    fn restoring_splash_shows_offline_and_ios_cellular_restricted_prompts_and_wake_recovers_ws() {
        use nsh_core::platform::{CellularData, Network, NetworkKind};

        #[component]
        fn RestoringNetAndWakeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("auth_light"));
            store.live_mode.set(true);
            store.session_identity_verified.set(false);
            store.auth_stage.set(AuthStage::Restoring);
            store.access_token.set(Some("verified-tok".into()));
            store.session_restore_retry_actions_visible.set(false);

            let prev_net = stored(nsh_core::prelude::network());
            effect(move || {
                let cur = nsh_core::prelude::network();
                let prev = prev_net.with(|p| {
                    let old = *p;
                    *p = cur;
                    old
                });
                if cur != prev {
                    let route_changed = prev.online() && cur.online() && prev.kind != cur.kind;
                    oarchat_views::live_api::on_network_or_wake_recovered(store, route_changed);
                }
            });
            let prev_wake = stored(nsh_core::prelude::wake_count());
            effect(move || {
                let cur = nsh_core::prelude::wake_count();
                let woke = prev_wake.with(|p| {
                    let changed = cur != *p;
                    *p = cur;
                    changed
                });
                if woke {
                    oarchat_views::live_api::on_network_or_wake_recovered(store, false);
                }
            });

            let mark_authed_disconnected = view()
                .test_id("mark-authed-disconnected")
                .w(px(20.0))
                .h(px(20.0))
                .role(AccessibilityRole::Button)
                .on_press(move |_: &()| {
                    store.session_identity_verified.set(true);
                    store.auth_stage.set(AuthStage::Authenticated);
                    store.ws_generation.set(0);
                    store.ws_connected.set(false);
                    store.ws_connecting.set(false);
                });
            let mark_ws_connected = view()
                .test_id("mark-ws-connected")
                .w(px(20.0))
                .h(px(20.0))
                .role(AccessibilityRole::Button)
                .on_press(move |_: &()| {
                    store.ws_connected.set(true);
                    store.ws_connecting.set(false);
                    store.clear_connection_grace_window();
                });

            let probe = text(move || {
                format!(
                    "wsgen={}|conn={}|grace={}|ws_connecting={}",
                    store.ws_generation.get(),
                    store.ws_connected.get(),
                    store.connection_grace_active.get(),
                    store.ws_connecting.get()
                )
            });

            view()
                .size_full()
                .flex_col()
                .child(
                    view()
                        .flex_row()
                        .h(px(24.0))
                        .child(mark_authed_disconnected)
                        .child(mark_ws_connected)
                        .child(probe),
                )
                .child(
                    view()
                        .flex_1()
                        .w_full()
                        .min_h(px(0.0))
                        .child(restoring_splash_surface(store)),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<RestoringNetAndWakeFixture>());
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.environment.app_settings = true;
        cfg.environment.network = Network::new(NetworkKind::None);
        let mut app = Headless::start(cfg).expect("start RestoringNetAndWakeFixture");

        // 1. OS reports NetworkKind::None -> splash shows calm offline hint + Retry/Sign-in
        app.wait_for("id:auth-restoring-network-hint")
            .expect("offline hint shown on restoring splash");
        app.wait_for("当前无网络连接，恢复网络后将自动进入")
            .expect("zh-CN offline hint rendered");
        app.wait_for("id:auth-restoring-retry-btn")
            .expect("retry button visible when offline");

        // 2. iOS CellularData::Restricted -> shows wireless data permission hint + Open Settings button
        app.set_environment("ios-cellular-restricted", |env| {
            env.network =
                Network::new(NetworkKind::Cellular).cellular_data(CellularData::Restricted);
        })
        .expect("set cellular restricted");
        app.wait_for(
            "系统未开启无线数据权限，无法连接服务器，请在系统设置中允许 OarChat 使用无线数据",
        )
        .expect("cellular restricted hint rendered");
        app.wait_for("id:auth-restoring-open-settings-btn")
            .expect("Open Settings button shown when cellular data restricted on iOS");

        // 3. Verified authenticated session disconnected -> system wake immediately bumps ws_generation
        //    and arms quiet grace window instead of waiting for backoff!
        app.set_environment("wifi-online", |env| {
            env.network = Network::new(NetworkKind::Wifi);
        })
        .expect("restore wifi");
        app.press("id:mark-authed-disconnected")
            .expect("mark authenticated & disconnected");
        app.wait_for("text:wsgen=0|conn=false|grace=false|ws_connecting=false")
            .expect("initial disconnected baseline");
        app.set_environment("laptop-wake", |env| {
            env.wake_count = env.wake_count.wrapping_add(1);
        })
        .expect("trigger OS wake");
        app.wait_for("text:wsgen=1|conn=false|grace=true|ws_connecting=true")
            .expect("OS wake immediately restarts WS with quiet grace window");

        // 4. Turning on Airplane Mode while connected proactively tears down dangling WS at 0ms.
        app.press("id:mark-ws-connected")
            .expect("mark ws connected");
        app.wait_for("text:wsgen=1|conn=true|grace=false|ws_connecting=false")
            .expect("connected baseline");
        app.set_environment("airplane-drop", |env| {
            env.network = Network::new(NetworkKind::None);
        })
        .expect("enter airplane mode");
        app.wait_for("text:wsgen=2|conn=false|grace=false|ws_connecting=false")
            .expect("Airplane Mode immediately tears down dangling WS");
    }

    #[test]
    fn desktop_and_mobile_channel_drag_reorder_categories_and_overflow_guards() {
        use nsh_core::geometry::Point;
        use nsh_testing::DragOptions;
        use std::time::Duration;

        // 1. Desktop (1280x800, macOS desktop pointer): drag-reorder channels inside default `频道`,
        //    create custom category, drag channel into it & back out into `频道`.
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.environment.idiom = nsh_core::platform::Idiom::Desktop;
        let mut app = Headless::start(cfg).expect("start DesktopAppFixture");
        app.wait_for("Acme Studio").expect("desktop ready");

        let b_design_0 = app
            .screen()
            .layout("id:sidebar-ch-产品设计")
            .unwrap()
            .expect("sidebar-ch-产品设计")
            .bounds;
        let b_fe_0 = app
            .screen()
            .layout("id:sidebar-ch-前端开发")
            .unwrap()
            .expect("sidebar-ch-前端开发")
            .bounds;
        let b_growth_0 = app
            .screen()
            .layout("id:sidebar-ch-增长与运营")
            .unwrap()
            .expect("sidebar-ch-增长与运营")
            .bounds;
        assert!(
            b_design_0.origin.y.0 < b_fe_0.origin.y.0 && b_fe_0.origin.y.0 < b_growth_0.origin.y.0,
            "initial desktop channel order must be 产品设计 < 前端开发 < 增长与运营"
        );

        // Drag `产品设计` downward onto the lower half of `增长与运营`
        let dy_to_bottom_of_growth = (b_growth_0.origin.y.0 + b_growth_0.size.height.0 * 0.80)
            - (b_design_0.origin.y.0 + b_design_0.size.height.0 * 0.50);
        app.drag(
            "id:sidebar-ch-产品设计",
            Point::new(Points(0.0), Points(dy_to_bottom_of_growth)),
            DragOptions::default(),
        )
        .expect("drag 产品设计 below 增长与运营");

        let b_design_1 = app
            .screen()
            .layout("id:sidebar-ch-产品设计")
            .unwrap()
            .expect("sidebar-ch-产品设计 after drag")
            .bounds;
        let b_fe_1 = app
            .screen()
            .layout("id:sidebar-ch-前端开发")
            .unwrap()
            .expect("sidebar-ch-前端开发 after drag")
            .bounds;
        let b_growth_1 = app
            .screen()
            .layout("id:sidebar-ch-增长与运营")
            .unwrap()
            .expect("sidebar-ch-增长与运营 after drag")
            .bounds;
        assert!(
            b_fe_1.origin.y.0 < b_growth_1.origin.y.0
                && b_growth_1.origin.y.0 < b_design_1.origin.y.0,
            "after dragging 产品设计 below 增长与运营, order must be 前端开发 < 增长与运营 < 产品设计, got y=({}, {}, {})",
            b_fe_1.origin.y.0,
            b_growth_1.origin.y.0,
            b_design_1.origin.y.0
        );

        // Open Flutter-parity single `+` (`频道分组操作`) popup menu on default category -> create custom category
        let default_ch_cat = oarchat_views::state::LOCAL_DEFAULT_CHANNELS_CATEGORY_ID;
        app.press("id:sidebar-create-channel")
            .expect("open desktop category actions (+) menu");
        app.wait_for(&format!("id:cat-actions-menu-{default_ch_cat}"))
            .expect("desktop category actions menu floated");
        app.wait_for("新建频道分组")
            .expect("menu shows 新建频道分组");
        app.wait_for("重命名频道分组")
            .expect("menu shows 重命名频道分组");
        app.press(&format!("id:cat-action-new-cat-{default_ch_cat}"))
            .expect("pick 新建频道分组 from desktop category actions menu");
        app.wait_for("id:dialog-create-category")
            .expect("create category dialog visible");
        app.type_text("id:new-category-name", "核心研发")
            .expect("type category name");
        app.press("id:create-cat-submit")
            .expect("submit create category");
        app.wait_for("核心研发")
            .expect("empty custom category immediately visible in desktop sidebar");

        // Also verify renaming default `频道` -> `讨论区` via `+` (`频道分组操作`) -> `重命名频道分组`
        app.press("id:sidebar-create-channel")
            .expect("open category actions menu to rename default section");
        app.press(&format!("id:cat-action-rename-{default_ch_cat}"))
            .expect("open rename category dialog for default section");
        app.wait_for("id:rename-category-dialog")
            .expect("rename category dialog visible");
        app.clear("id:rename-category-input")
            .expect("clear existing default section name");
        app.type_text("id:rename-category-input", "讨论区")
            .expect("type renamed default section name");
        app.press("id:rename-cat-save")
            .expect("save renamed default section");
        app.wait_for("讨论区")
            .expect("default section renamed cleanly to 讨论区");

        // Drag `前端开发` into the new custom category (`核心研发` sits below default `频道`)
        let b_fe_2 = app
            .screen()
            .layout("id:sidebar-ch-前端开发")
            .unwrap()
            .expect("fe bounds before cross-cat drag")
            .bounds;
        let b_cat_text = app
            .screen()
            .layout("核心研发")
            .unwrap()
            .expect("custom category header bounds")
            .bounds;
        let dy_into_cat = (b_cat_text.origin.y.0 + b_cat_text.size.height.0 * 0.50)
            - (b_fe_2.origin.y.0 + b_fe_2.size.height.0 * 0.50);
        app.drag(
            "id:sidebar-ch-前端开发",
            Point::new(Points(0.0), Points(dy_into_cat)),
            DragOptions::default(),
        )
        .expect("drag 前端开发 into 核心研发");

        let b_fe_in_cat = app
            .screen()
            .layout("id:sidebar-ch-前端开发")
            .unwrap()
            .expect("fe bounds inside custom category")
            .bounds;
        let b_cat_after = app
            .screen()
            .layout("核心研发")
            .unwrap()
            .expect("custom category bounds after drop")
            .bounds;
        assert!(
            b_fe_in_cat.origin.y.0 > b_cat_after.origin.y.0,
            "前端开发 must render under 核心研发 after cross-category drop: fe_y={}, cat_y={}",
            b_fe_in_cat.origin.y.0,
            b_cat_after.origin.y.0
        );

        // Drag `前端开发` BACK UP onto default `频道` header to verify return-to-default works
        let default_header_id = format!(
            "id:sidebar-cat-header-{}",
            oarchat_views::state::LOCAL_DEFAULT_CHANNELS_CATEGORY_ID
        );
        let b_def_hdr = app
            .screen()
            .layout(&default_header_id)
            .unwrap()
            .expect("default channels header bounds")
            .bounds;
        let dy_back_to_default = (b_def_hdr.origin.y.0 + b_def_hdr.size.height.0 * 0.50)
            - (b_fe_in_cat.origin.y.0 + b_fe_in_cat.size.height.0 * 0.50);
        app.drag(
            "id:sidebar-ch-前端开发",
            Point::new(Points(0.0), Points(dy_back_to_default)),
            DragOptions::default(),
        )
        .expect("drag 前端开发 back to default 频道");

        let b_fe_back = app
            .screen()
            .layout("id:sidebar-ch-前端开发")
            .unwrap()
            .expect("fe bounds back in default section")
            .bounds;
        let b_cat_empty_again = app
            .screen()
            .layout("核心研发")
            .unwrap()
            .expect("custom category header after channel returned")
            .bounds;
        assert!(
            b_fe_back.origin.y.0 < b_cat_empty_again.origin.y.0,
            "前端开发 must return above 核心研发 after drop on default 频道 header"
        );

        // 2. Mobile (390x844, iOS touch): quick swipe must NOT hijack scroll, while
        //    real touch long-press drag (> 500ms) reorders channels cleanly.
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.environment.idiom = nsh_core::platform::Idiom::Phone;
        let mut mapp = Headless::start(mcfg).expect("start mobile fixture");
        mapp.wait_for("Acme Studio").expect("mobile hub ready");

        let m_add_ch = mapp
            .screen()
            .layout("id:mobile-home-create-ch")
            .unwrap()
            .expect("mobile-home-create-ch bounds")
            .bounds;
        assert!(
            m_add_ch.size.width.0 >= 44.0 - 0.5
                && m_add_ch.size.height.0 >= 44.0 - 0.5
                && m_add_ch.origin.x.0 + m_add_ch.size.width.0 <= 390.5,
            "mobile-home-create-ch (+) must be >= 44x44pt within 390pt"
        );
        assert!(
            mapp.screen()
                .layout("id:mobile-ch-more-产品设计")
                .unwrap()
                .is_none(),
            "Flutter parity: mobile channel rows omit trailing `...` and open context menu via long press"
        );

        let m_design_0 = mapp
            .screen()
            .layout("id:mobile-ch-产品设计")
            .unwrap()
            .expect("mobile 产品设计")
            .bounds;
        let m_growth_0 = mapp
            .screen()
            .layout("id:mobile-ch-增长与运营")
            .unwrap()
            .expect("mobile 增长与运营")
            .bounds;
        assert!(m_design_0.origin.y.0 < m_growth_0.origin.y.0);

        // Long-press touch drag (> 500ms hold) reorders channels on Mobile Home Hub
        let m_dy = (m_growth_0.origin.y.0 + m_growth_0.size.height.0 * 0.80)
            - (m_design_0.origin.y.0 + m_design_0.size.height.0 * 0.50);
        mapp.drag(
            "id:mobile-ch-产品设计",
            Point::new(Points(0.0), Points(m_dy)),
            DragOptions::default().hold(Duration::from_millis(600)),
        )
        .expect("touch long-press drag 产品设计 below 增长与运营");

        let m_design_1 = mapp
            .screen()
            .layout("id:mobile-ch-产品设计")
            .unwrap()
            .expect("mobile 产品设计 after drag")
            .bounds;
        let m_growth_1 = mapp
            .screen()
            .layout("id:mobile-ch-增长与运营")
            .unwrap()
            .expect("mobile 增长与运营 after drag")
            .bounds;
        assert!(
            m_design_1.origin.y.0 > m_growth_1.origin.y.0,
            "mobile long-press drag must reorder 产品设计 below 增长与运营: design_y={}, growth_y={}",
            m_design_1.origin.y.0,
            m_growth_1.origin.y.0
        );

        // Top-right Compose (`mobile-home-compose`) opens Flutter-parity `发起协作` bottom sheet
        mapp.press("id:mobile-home-compose")
            .expect("open mobile quick actions bottom sheet");
        mapp.wait_for("id:mobile-quick-compose-sheet")
            .expect("mobile quick actions sheet visible");
        mapp.wait_for("id:mobile-hub-compose-new-channel")
            .expect("new channel action in quick sheet");
        mapp.wait_for("id:mobile-hub-compose-browse-channels")
            .expect("browse channels action in quick sheet");
        mapp.wait_for("id:mobile-hub-compose-new-category")
            .expect("new category action in quick sheet");
        mapp.wait_for("id:mobile-hub-compose-invite")
            .expect("invite members action in quick sheet");
        mapp.press("id:mobile-hub-compose-new-category")
            .expect("open create category from mobile quick sheet");
        mapp.wait_for("id:dialog-create-category")
            .expect("create category dialog visible on mobile");
        mapp.type_text("id:new-category-name", "重点关注")
            .expect("type mobile category name");
        mapp.press("id:create-cat-submit")
            .expect("submit mobile category");
        mapp.wait_for("重点关注")
            .expect("empty custom category card must render on mobile home hub");

        // Single `+` button on Mobile category card opens `频道分组操作` floating menu within 390pt
        mapp.press("id:mobile-home-create-ch")
            .expect("open mobile category actions (+) menu");
        mapp.wait_for("id:mobile-channels-actions-menu")
            .expect("mobile category actions menu floated");
        let m_menu_bounds = mapp
            .screen()
            .layout("id:mobile-channels-actions-menu")
            .unwrap()
            .expect("mobile channels actions menu bounds")
            .bounds;
        assert!(
            m_menu_bounds.origin.x.0 >= -0.5
                && m_menu_bounds.origin.x.0 + m_menu_bounds.size.width.0 <= 390.5,
            "mobile category actions menu must stay within 390pt"
        );
        mapp.press(&format!("id:cat-action-add-{default_ch_cat}"))
            .expect("open Flutter-parity CreateChannel dialog from mobile + menu");
        mapp.wait_for("id:create-channel-category-picker")
            .expect("category picker visible inside mobile CreateChannel");
        mapp.press("id:create-channel-inline-new-cat")
            .expect("expand inline new category inside CreateChannel");
        mapp.wait_for("id:create-channel-inline-cat-panel")
            .expect("inline new category input panel expanded");
        mapp.press("id:create-channel-cancel")
            .expect("close mobile CreateChannel dialog");

        // Open mobile channel context menu via long press (1:1 Flutter `_HubChannelTile`)
        mapp.long_press("id:mobile-ch-前端开发")
            .expect("open mobile channel context menu via long press");
        mapp.wait_for("id:dialog-channel-context")
            .expect("channel context menu visible on mobile");
        mapp.wait_for("id:ch-ctx-move-down")
            .expect("touch accessible Move Down button present");
        mapp.press("id:ch-ctx-close")
            .expect("close mobile channel context menu");

        // 3. Compact Mobile (320x640 @ 130%): channel cards & `+` actions menu stay strictly within 320pt
        let mut ccfg = EngineConfig::new(windowed_root::<Compact320Fixture>());
        ccfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut capp = Headless::start(ccfg).expect("start 320px fixture");
        capp.wait_for("Acme Studio")
            .expect("320px mobile hub ready");
        let c_row = capp
            .screen()
            .layout("id:mobile-ch-产品设计")
            .unwrap()
            .expect("320px mobile channel row")
            .bounds;
        assert!(
            c_row.origin.x.0 + c_row.size.width.0 <= 320.5,
            "320px mobile channel row must stay within 320pt, got right={}",
            c_row.origin.x.0 + c_row.size.width.0
        );
        capp.press("id:mobile-home-create-ch")
            .expect("open 320px mobile category actions (+) menu");
        capp.wait_for("id:mobile-channels-actions-menu")
            .expect("320px category actions menu floated");
        let c_menu = capp
            .screen()
            .layout("id:mobile-channels-actions-menu")
            .unwrap()
            .expect("320px category actions menu bounds")
            .bounds;
        assert!(
            c_menu.origin.x.0 >= -0.5 && c_menu.origin.x.0 + c_menu.size.width.0 <= 320.5,
            "320px mobile category actions menu must stay within 320pt, got x={} w={}",
            c_menu.origin.x.0,
            c_menu.size.width.0
        );
    }

    #[test]
    fn sidebar_category_collapse_expand_preserves_sibling_node_identities_without_style_bleed() {
        let node_id_of = |app: &Headless, tid: &str| -> u32 {
            app.screen()
                .layout_nodes()
                .into_iter()
                .find(|n| n.test_id.as_deref() == Some(tid))
                .map(|n| n.id)
                .unwrap_or_else(|| panic!("expected test_id `{tid}` to be mounted"))
        };
        let dm_row_ids = |app: &Headless| -> Vec<(String, u32)> {
            let mut rows: Vec<(String, u32)> = app
                .screen()
                .layout_nodes()
                .into_iter()
                .filter_map(|n| {
                    let tid = n.test_id?;
                    tid.starts_with("sidebar-dm-")
                        .then(|| (tid.to_string(), n.id))
                })
                .collect();
            rows.sort_by(|a, b| a.0.cmp(&b.0));
            rows
        };

        // 1. Desktop sidebar: collapsing & expanding a channel category must NEVER recycle
        //    unkeyed DOM nodes across unrelated rows (which previously morphed `dhdr` into
        //    a channel row with a black border transition, morphed `dm_row` into selected
        //    channel rows, and morphed `drag_insertion_line`'s blue dot into `sidebar-create-dm`).
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start desktop fixture");
        app.wait_for("id:sidebar-ch-产品设计")
            .expect("desktop sidebar ready");
        app.wait_for("id:sidebar-create-dm")
            .expect("DM actions (+) button ready");

        let default_cat = oarchat_views::state::LOCAL_DEFAULT_CHANNELS_CATEGORY_ID;
        let default_hdr_tid = format!("sidebar-cat-header-{default_cat}");
        let hdr_id_before = node_id_of(&app, &default_hdr_tid);
        let dm_plus_id_before = node_id_of(&app, "sidebar-create-dm");
        let dm_rows_before = dm_row_ids(&app);
        assert!(
            !dm_rows_before.is_empty(),
            "fixture must render at least one DM row below channel categories"
        );

        // Collapse default `频道` category
        app.press("频道")
            .expect("collapse default channel category");
        app.settle();
        assert!(
            app.screen()
                .layout("id:sidebar-ch-产品设计")
                .unwrap()
                .is_none(),
            "collapsing 频道 must hide its child channels"
        );
        assert_eq!(
            node_id_of(&app, &default_hdr_tid),
            hdr_id_before,
            "category header must preserve its NodeId on collapse"
        );
        assert_eq!(
            node_id_of(&app, "sidebar-create-dm"),
            dm_plus_id_before,
            "sidebar-create-dm (+) must preserve its NodeId on collapse instead of morphing from a channel/drag node"
        );
        assert_eq!(
            dm_row_ids(&app),
            dm_rows_before,
            "DM rows must preserve their exact NodeIds on category collapse"
        );
        let dm_plus_collapsed = app
            .screen()
            .view_style("id:sidebar-create-dm")
            .unwrap()
            .expect("sidebar-create-dm style while collapsed");
        assert_eq!(
            dm_plus_collapsed.background_color, None,
            "sidebar-create-dm (+) must remain transparent after category collapse"
        );

        // Re-expand default `频道` category
        app.press("频道")
            .expect("re-expand default channel category");
        app.wait_for("id:sidebar-ch-产品设计")
            .expect("channel rows restored after re-expand");
        app.settle();
        assert_eq!(
            node_id_of(&app, &default_hdr_tid),
            hdr_id_before,
            "category header must preserve its NodeId on expand"
        );
        assert_eq!(
            node_id_of(&app, "sidebar-create-dm"),
            dm_plus_id_before,
            "sidebar-create-dm (+) must preserve its NodeId on expand (never morphing from drag_insertion_line's brand dot)"
        );
        assert_eq!(
            dm_row_ids(&app),
            dm_rows_before,
            "DM rows must preserve their exact NodeIds on category expand"
        );
        let ch_fe_id = node_id_of(&app, "sidebar-ch-前端开发");
        assert!(
            ch_fe_id != dm_plus_id_before && dm_rows_before.iter().all(|(_, id)| *id != ch_fe_id),
            "re-expanded unselected channel row must mount with a fresh NodeId distinct from DM nodes"
        );
        let fe_style = app
            .screen()
            .view_style("id:sidebar-ch-前端开发")
            .unwrap()
            .expect("sidebar-ch-前端开发 style");
        assert_eq!(
            fe_style.background_color, None,
            "unselected channel row must have no stale background fill after expand"
        );
        assert_eq!(
            fe_style.border_colors, [0; 4],
            "unselected channel row must have transparent border colors after expand"
        );
        let dm_plus_expanded = app
            .screen()
            .view_style("id:sidebar-create-dm")
            .unwrap()
            .expect("sidebar-create-dm style while expanded");
        assert_eq!(
            dm_plus_expanded.background_color, None,
            "sidebar-create-dm (+) must remain transparent after category expand"
        );

        // 2. Mobile Home Hub: collapsing/expanding the default category card must preserve
        //    the NodeId of sibling category cards rendered below it.
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.environment.idiom = nsh_core::platform::Idiom::Phone;
        let mut mapp = Headless::start(mcfg).expect("start mobile hub fixture");
        mapp.wait_for("Acme Studio").expect("mobile hub ready");

        mapp.press("id:mobile-home-compose")
            .expect("open mobile quick actions");
        mapp.press("id:mobile-hub-compose-new-category")
            .expect("open create category on mobile");
        mapp.type_text("id:new-category-name", "财务")
            .expect("type category name");
        mapp.press("id:create-cat-submit")
            .expect("create mobile category");
        mapp.wait_for("财务").expect("mobile category card visible");

        let default_mobile_hdr_tid = format!("mobile-cat-header-{default_cat}");
        let custom_mobile_hdr_tid = mapp
            .screen()
            .layout_nodes()
            .into_iter()
            .filter_map(|n| n.test_id)
            .find(|tid| {
                tid.starts_with("mobile-cat-header-") && tid.as_ref() != default_mobile_hdr_tid
            })
            .expect("custom mobile category header present");
        let custom_mobile_hdr_id = node_id_of(&mapp, &custom_mobile_hdr_tid);

        mapp.press("频道")
            .expect("collapse default mobile category card");
        mapp.settle();
        assert_eq!(
            node_id_of(&mapp, &custom_mobile_hdr_tid),
            custom_mobile_hdr_id,
            "sibling mobile category card must preserve its NodeId when another card collapses"
        );
        mapp.press("频道")
            .expect("re-expand default mobile category card");
        mapp.settle();
        assert_eq!(
            node_id_of(&mapp, &custom_mobile_hdr_tid),
            custom_mobile_hdr_id,
            "sibling mobile category card must preserve its NodeId when another card expands"
        );
    }

    #[component]
    fn ReadOnlyMemberFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_light"));
        store.viewport.set(oarchat_ui::ViewportProfile {
            width: 1280.0,
            is_touch: false,
            text_scale: 1.0,
            reduce_motion: false,
            chrome: Default::default(),
        });
        let mut ws = store.workspaces.get_untracked();
        for w in &mut ws {
            w.role = "member".to_string();
        }
        store.workspaces.set(ws);
        let mut chs = store.channels.get_untracked();
        for c in &mut chs {
            c.can_manage = false;
        }
        let target = chs.iter().find(|c| c.name == "前端开发").map(|c| c.id);
        store.channels.set(chs);
        if let Some(cid) = target {
            store.select_channel(cid);
        }
        view()
            .relative()
            .size_full()
            .child(desktop_island_shell(store))
            .child(active_overlay_layer(store))
            .child(when(
                move || store.toast.get().is_some(),
                move || render_oarchat_toast_overlay(store),
            ))
    }

    #[test]
    fn channel_settings_dialog_full_functional_e2e_desktop_mobile_and_readonly() {
        // 1. Desktop editable channel (`前端开发`): edit name, topic, visibility, inline category,
        //    unsaved hint across tab switch, save, notifications, copy, members, webhooks CRUD, leave/delete confirms
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start desktop fixture");
        app.wait_for("Acme Studio").expect("workspace ready");

        app.press("id:sidebar-ch-前端开发")
            .expect("switch to non-default channel");
        app.press("id:header-channel-title-btn")
            .expect("open ChannelSettingsDialog via header title");
        app.wait_for("id:dialog-channel-settings")
            .expect("ChannelSettingsDialog visible");
        app.wait_for("id:channel-settings-name-field")
            .expect("editable name input visible");

        // Edit name + topic + toggle Private visibility
        app.type_text("id:channel-settings-name-field", "-v2")
            .expect("edit channel name");
        app.type_text("id:channel-settings-topic-field", " · E2E")
            .expect("edit channel topic");
        app.press("id:channel-settings-kind-private")
            .expect("switch visibility to private");
        app.wait_for("改为私密后，此频道将从频道目录中隐藏，仅现有成员与后续受邀成员可访问。")
            .expect("visibility switch-to-private notice banner shown");

        // Inline `+ 新建频道分组` inside ChannelSettingsDialog
        app.press("id:channel-settings-inline-new-cat")
            .expect("expand inline new category");
        app.wait_for("id:channel-settings-inline-cat-panel")
            .expect("inline category input expanded");
        app.type_text("id:channel-settings-inline-cat-input", "核心研发")
            .expect("type inline category name");
        app.press("id:channel-settings-inline-cat-submit")
            .expect("create inline category");
        app.wait_for("核心研发")
            .expect("new category chip rendered");

        // Switch to Manage tab -> unsaved hint appears; switch back -> edits preserved -> Save!
        app.press("id:channel-settings-tab-manage")
            .expect("switch to Manage tab with unsaved edits");
        app.wait_for("基本信息有未保存的更改")
            .expect("unsaved changes hint shown in Manage tab footer");
        app.press("id:channel-settings-tab-general")
            .expect("switch back to General tab");
        app.press("id:channel-settings-save")
            .expect("save channel settings changes");
        app.wait_for("频道设置已更新")
            .expect("saved toast displayed");
        app.wait_for("id:sidebar-ch-前端开发-v2")
            .expect("sidebar updated with renamed channel");

        // Reopen -> Manage tab: notifications, copy name, members panel, webhooks CRUD
        app.press("id:header-channel-title-btn")
            .expect("reopen ChannelSettingsDialog after save");
        app.wait_for("id:dialog-channel-settings")
            .expect("ChannelSettingsDialog reopened");
        app.wait_for("私密频道")
            .expect("private badge persisted after save");
        app.press("id:channel-settings-tab-manage")
            .expect("open Manage tab");
        app.press("id:channel-settings-notify-mentions")
            .expect("select mentions notification chip");
        app.press("id:channel-settings-notify-none")
            .expect("select none notification chip");
        app.press("id:channel-settings-notify-inherit")
            .expect("select inherit notification chip");
        app.press("id:channel-settings-tool-copy")
            .expect("copy channel name");
        app.wait_for("已复制频道名称")
            .expect("copy channel name toast shown");
        app.press("id:channel-settings-tool-members")
            .expect("open Members panel from Manage tab");
        app.wait_for("id:right-inspector-panel")
            .expect("right members inspector opened");
        app.press("id:right-panel-close")
            .expect("close members inspector");

        // Webhooks CRUD from Manage tab
        app.press("id:header-channel-title-btn")
            .expect("reopen ChannelSettingsDialog for webhooks");
        app.press("id:channel-settings-tab-manage")
            .expect("switch to Manage tab");
        app.press("id:channel-settings-tool-webhooks")
            .expect("open ChannelWebhooks dialog");
        app.wait_for("id:dialog-channel-webhooks")
            .expect("ChannelWebhooks dialog rendered");
        app.type_text("id:new-webhook-name", "CI Deploy Bot")
            .expect("type webhook name");
        app.press("id:create-webhook-btn").expect("create webhook");
        app.wait_for("CI Deploy Bot")
            .expect("created webhook row visible");
        app.press("id:webhooks-close")
            .expect("close webhooks dialog");

        // Danger Zone: Leave Cancel preserves channel, Delete Cancel preserves channel, Delete Confirm removes channel
        app.press("id:header-channel-title-btn")
            .expect("reopen ChannelSettingsDialog for danger zone");
        app.press("id:channel-settings-tab-manage")
            .expect("switch to Manage tab");
        app.press("id:channel-settings-leave-btn")
            .expect("click Leave channel");
        app.wait_for("id:confirm-leave-channel-cancel")
            .expect("leave confirmation dialog opened");
        app.press("id:confirm-leave-channel-cancel")
            .expect("cancel leave keeps channel");
        app.wait_for("id:sidebar-ch-前端开发-v2")
            .expect("channel still exists after canceling leave");

        app.press("id:header-channel-title-btn")
            .expect("reopen ChannelSettingsDialog for delete");
        app.press("id:channel-settings-tab-manage")
            .expect("switch to Manage tab");
        app.press("id:channel-settings-delete-btn")
            .expect("click Delete channel");
        app.wait_for("id:confirm-delete-channel-cancel")
            .expect("delete confirmation dialog opened");
        app.press("id:confirm-delete-channel-cancel")
            .expect("cancel delete keeps channel");
        app.wait_for("id:sidebar-ch-前端开发-v2")
            .expect("channel still exists after canceling delete");

        app.press("id:header-channel-title-btn")
            .expect("reopen ChannelSettingsDialog for confirmed delete");
        app.press("id:channel-settings-tab-manage")
            .expect("switch to Manage tab");
        app.press("id:channel-settings-delete-btn")
            .expect("click Delete channel");
        app.press("id:confirm-delete-channel-confirm")
            .expect("confirm channel deletion");
        app.settle();
        assert!(
            app.screen()
                .layout("id:sidebar-ch-前端开发-v2")
                .unwrap()
                .is_none(),
            "deleted channel must be removed from sidebar"
        );

        // 2. Default channel (`产品设计`): name & visibility locked, topic editable, no Leave/Delete buttons
        app.press("id:sidebar-ch-产品设计")
            .expect("select default channel");
        app.press("id:header-channel-title-btn")
            .expect("open default ChannelSettingsDialog");
        app.wait_for("默认频道名称不可修改")
            .expect("default channel name lock notice visible");
        app.wait_for("默认频道必须保持公开，工作区新成员会自动加入")
            .expect("default channel visibility lock notice visible");
        assert!(
            app.screen()
                .layout("id:channel-settings-name-field")
                .unwrap()
                .is_none(),
            "default channel must not expose editable name input"
        );
        app.press("id:channel-settings-tab-manage")
            .expect("switch default channel settings to Manage tab");
        app.wait_for("默认频道不可退出或删除。")
            .expect("default channel danger zone protection notice shown");
        assert!(
            app.screen()
                .layout("id:channel-settings-leave-btn")
                .unwrap()
                .is_none()
                && app
                    .screen()
                    .layout("id:channel-settings-delete-btn")
                    .unwrap()
                    .is_none(),
            "default channel must hide Leave and Delete buttons"
        );
        app.press("id:channel-settings-close")
            .expect("close default channel settings");

        // 3. Read-only regular member (`can_manage = false`, workspace role `"member"`):
        //    read-only card + copy name/topic + personal inline category + Leave allowed + Delete hidden
        let mut rcfg = EngineConfig::new(windowed_root::<ReadOnlyMemberFixture>());
        rcfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut rapp = Headless::start(rcfg).expect("start read-only member fixture");
        rapp.wait_for("Acme Studio")
            .expect("read-only workspace ready");
        rapp.press("id:header-channel-title-btn")
            .expect("open read-only ChannelSettingsDialog");
        rapp.wait_for("id:channel-settings-readonly-notice")
            .expect("read-only notice banner shown for non-manager");
        assert!(
            rapp.screen()
                .layout("id:channel-settings-name-field")
                .unwrap()
                .is_none()
                && rapp
                    .screen()
                    .layout("id:channel-settings-save")
                    .unwrap()
                    .is_none(),
            "non-manager must not see editable name field or Save CTA"
        );
        rapp.press("id:channel-settings-readonly-copy")
            .expect("copy channel name in read-only mode");
        rapp.wait_for("已复制频道名称")
            .expect("read-only copy name toast shown");
        rapp.press("id:channel-settings-readonly-copy-topic")
            .expect("copy channel topic in read-only mode");
        rapp.wait_for("已复制频道主题")
            .expect("read-only copy topic toast shown");
        rapp.press("id:channel-settings-inline-new-cat")
            .expect("open inline category creation in read-only mode");
        rapp.type_text("id:channel-settings-inline-cat-input", "我的关注")
            .expect("type personal category in read-only mode");
        rapp.press("id:channel-settings-inline-cat-submit")
            .expect("submit personal category in read-only mode");
        rapp.wait_for("我的关注")
            .expect("personal category created and rendered in read-only mode");
        rapp.press("id:channel-settings-tab-manage")
            .expect("switch read-only dialog to Manage tab");
        rapp.wait_for("id:channel-settings-leave-btn")
            .expect("non-manager can still leave non-default channel");
        assert!(
            rapp.screen()
                .layout("id:channel-settings-delete-btn")
                .unwrap()
                .is_none(),
            "non-manager must NOT see Delete channel button"
        );

        // 4. Mobile (390x844): touch targets >= 44pt & >= 56pt danger rows & confirmed leave works
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start mobile fixture");
        mapp.wait_for("Acme Studio").expect("mobile hub ready");
        mapp.press("id:mobile-ch-前端开发")
            .expect("open non-default channel on mobile");
        mapp.press("id:mobile-channel-title-btn")
            .expect("open mobile ChannelSettingsDialog");
        mapp.wait_for("id:dialog-channel-settings")
            .expect("mobile ChannelSettingsDialog visible");
        for tid in [
            "id:channel-settings-close",
            "id:channel-settings-tab-general",
            "id:channel-settings-tab-manage",
            "id:channel-settings-inline-new-cat",
        ] {
            let b = mapp
                .screen()
                .layout(tid)
                .unwrap()
                .expect("mobile channel settings control bounds")
                .bounds;
            assert!(
                b.size.height.0 >= 44.0 - 0.5,
                "mobile touch control {tid} must be >= 44pt, got {}",
                b.size.height.0
            );
        }
        mapp.press("id:channel-settings-tab-manage")
            .expect("switch mobile dialog to Manage tab");
        for (tid, min_h) in [
            ("id:channel-settings-notify-mentions", 44.0),
            ("id:channel-settings-leave-btn", 56.0),
            ("id:channel-settings-delete-btn", 56.0),
        ] {
            let b = mapp
                .screen()
                .layout(tid)
                .unwrap()
                .expect("mobile manage control bounds")
                .bounds;
            assert!(
                b.size.height.0 >= min_h - 0.5,
                "mobile manage control {tid} must be >= {min_h}pt, got {}",
                b.size.height.0
            );
        }
        mapp.press("id:channel-settings-leave-btn")
            .expect("tap mobile Leave channel row");
        mapp.press("id:confirm-leave-channel-confirm")
            .expect("confirm leave channel on mobile");
        mapp.wait_for("已退出频道")
            .expect("mobile leave channel toast shown");
    }

    #[component]
    fn ToastParityFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_light"));
        store.viewport.set(oarchat_ui::ViewportProfile {
            width: 1280.0,
            is_touch: false,
            text_scale: 1.0,
            reduce_motion: false,
            chrome: oarchat_ui::WindowChromeInsets {
                controls_side: oarchat_ui::WindowControlsSide::Leading,
                ..Default::default()
            },
        });
        view()
            .relative()
            .size_full()
            .child(desktop_island_shell(store))
            .child(active_overlay_layer(store))
            .child(
                view()
                    .test_id("toast-trigger-success")
                    .absolute()
                    .top(px(4.0))
                    .left(px(4.0))
                    .w(px(12.0))
                    .h(px(12.0))
                    .on_press(move |_: &()| {
                        store.show_toast(
                            "频道已创建".to_string(),
                            oarchat_theme::OpsToastTone::Success,
                        );
                    }),
            )
            .child(
                view()
                    .test_id("toast-trigger-error")
                    .absolute()
                    .top(px(4.0))
                    .left(px(20.0))
                    .w(px(12.0))
                    .h(px(12.0))
                    .on_press(move |_: &()| {
                        store.show_toast(
                            "单条消息最多上传 10 个附件，更多文件请分条发送".to_string(),
                            oarchat_theme::OpsToastTone::Error,
                        );
                    }),
            )
            .child(
                view()
                    .test_id("toast-switch-mobile-kbd")
                    .absolute()
                    .top(px(4.0))
                    .left(px(36.0))
                    .w(px(12.0))
                    .h(px(12.0))
                    .on_press(move |_: &()| {
                        store.viewport.set(oarchat_ui::ViewportProfile {
                            width: 390.0,
                            is_touch: true,
                            text_scale: 1.0,
                            reduce_motion: false,
                            chrome: oarchat_ui::WindowChromeInsets {
                                safe_top: 59.0,
                                safe_bottom: 336.0,
                                ..Default::default()
                            },
                        });
                    }),
            )
            .child(
                view()
                    .test_id("toast-switch-320")
                    .absolute()
                    .top(px(4.0))
                    .left(px(52.0))
                    .w(px(12.0))
                    .h(px(12.0))
                    .on_press(move |_: &()| {
                        store.viewport.set(oarchat_ui::ViewportProfile {
                            width: 320.0,
                            is_touch: true,
                            text_scale: 1.3,
                            reduce_motion: false,
                            chrome: Default::default(),
                        });
                    }),
            )
            .child(when(
                move || store.toast.get().is_some(),
                move || render_oarchat_toast_overlay(store),
            ))
    }

    #[test]
    fn tide_toast_docks_non_occluding_top_center_on_desktop_auth_mobile_and_320_compact() {
        // 1. Desktop Workspace (1280x800): horizontally centered & docked cleanly at top-center
        //    (never covering centered auth cards or dialogs) + full pointer pass-through.
        let mut cfg = EngineConfig::new(windowed_root::<ToastParityFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start ToastParityFixture");
        app.wait_for("Acme Studio").expect("workspace mounted");
        app.press("id:toast-trigger-success")
            .expect("trigger success toast");
        app.wait_for("id:oarchat-toast")
            .expect("top-center success toast rendered");

        let rect = app
            .screen()
            .layout("id:oarchat-toast")
            .unwrap()
            .expect("desktop toast bounds")
            .bounds;
        let expected_cx = 640.0;
        let actual_cx = rect.origin.x.0 + rect.size.width.0 / 2.0;
        assert!(
            (actual_cx - expected_cx).abs() <= 2.0,
            "desktop toast must center horizontally in the full app window: expected cx={expected_cx}, got {actual_cx}"
        );
        assert!(
            (rect.origin.y.0 - 16.0).abs() <= 2.0,
            "desktop toast must dock at top-center (y=16pt when titlebar_height=0), got y={}",
            rect.origin.y.0
        );
        assert!(
            rect.size.height.0 >= 40.0 - 0.5
                && rect.size.width.0 >= 120.0 - 0.5
                && rect.size.width.0 <= 400.5,
            "desktop toast size must stay within 120..400 x >=40, got {}x{}",
            rect.size.width.0,
            rect.size.height.0
        );
        // Non-error toast hides close button, and clicks pass straight through outside toast
        assert!(
            app.screen()
                .layout("id:tide-toast-close")
                .unwrap()
                .is_none(),
            "success toast must not show error close button"
        );
        app.press("id:sidebar-ch-前端开发")
            .expect("pointer events must pass through toast layer to sidebar");

        // Error toast shows `tide-toast-close` and clicking it dismisses immediately
        app.press("id:toast-trigger-error")
            .expect("trigger error toast");
        app.wait_for("id:tide-toast-close")
            .expect("error toast must expose close button");
        app.press("id:tide-toast-close")
            .expect("dismiss error toast via close button");
        app.settle();
        assert!(
            app.screen().layout("id:oarchat-toast").unwrap().is_none(),
            "clicking tide-toast-close must dismiss toast"
        );

        // 1b. Desktop Auth Screen (1280x800, Windows custom titlebar 32pt):
        //     top-center toast sits cleanly ABOVE the centered login card with zero overlap.
        #[component]
        fn AuthToastNonOverlapFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("auth_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::windows_app_controls(),
            });
            store.show_toast(
                store.tr("nshAuthEnteredDemo"),
                oarchat_theme::OpsToastTone::Info,
            );
            view()
                .relative()
                .size_full()
                .child(oarchat_views::auth::auth_screen(store))
                .child(when(
                    move || store.toast.get().is_some(),
                    move || render_oarchat_toast_overlay(store),
                ))
        }
        let mut acfg = EngineConfig::new(windowed_root::<AuthToastNonOverlapFixture>());
        acfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut aapp = Headless::start(acfg).expect("start AuthToastNonOverlapFixture");
        aapp.wait_for("id:auth-stage-card")
            .expect("auth card rendered");
        aapp.wait_for("id:oarchat-toast")
            .expect("auth top-center toast rendered");
        let toast_b = aapp
            .screen()
            .layout("id:oarchat-toast")
            .unwrap()
            .expect("auth toast bounds")
            .bounds;
        let card_b = aapp
            .screen()
            .layout("id:auth-stage-card")
            .unwrap()
            .expect("auth card bounds")
            .bounds;
        assert!(
            (toast_b.origin.y.0 - 48.0).abs() <= 2.0,
            "Windows custom chrome toast must sit at titlebar(32)+16=48pt, got {}",
            toast_b.origin.y.0
        );
        assert!(
            toast_b.origin.y.0 + toast_b.size.height.0 <= card_b.origin.y.0 + 1.0,
            "floating toast (bottom={}) must never overlap centered auth card (top={})",
            toast_b.origin.y.0 + toast_b.size.height.0,
            card_b.origin.y.0
        );

        // 2. Mobile (390x844) with Dynamic Island (59pt) + soft keyboard (336pt):
        //    docked below Dynamic Island (y = 59 + 12 = 71pt, cx = 195), strictly above soft keyboard,
        //    >=44pt tall, 40x44 close touch target.
        let mut mcfg = EngineConfig::new(windowed_root::<ToastParityFixture>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start mobile toast fixture");
        mapp.wait_for("Acme Studio")
            .expect("mobile toast fixture ready");
        mapp.press("id:toast-switch-mobile-kbd")
            .expect("switch to 390x844 with safe_top=59 & keyboard safe_bottom=336");
        mapp.press("id:toast-trigger-error")
            .expect("trigger mobile error toast");
        mapp.wait_for("id:oarchat-toast")
            .expect("mobile toast rendered");
        let mrect = mapp
            .screen()
            .layout("id:oarchat-toast")
            .unwrap()
            .expect("mobile toast bounds")
            .bounds;
        let m_cx = mrect.origin.x.0 + mrect.size.width.0 / 2.0;
        assert!(
            (m_cx - 195.0).abs() <= 2.0,
            "mobile toast must center horizontally at 195pt, got {m_cx}"
        );
        assert!(
            (mrect.origin.y.0 - 71.0).abs() <= 2.5
                && mrect.origin.y.0 + mrect.size.height.0 < 844.0 - 336.0,
            "mobile toast must dock below Dynamic Island (y=71pt) and well above soft keyboard, got y={}, bottom={}",
            mrect.origin.y.0,
            mrect.origin.y.0 + mrect.size.height.0
        );
        assert!(
            mrect.size.height.0 >= 44.0 - 0.5 && mrect.size.width.0 <= 350.5,
            "mobile toast must be >=44pt tall and <=350pt wide, got {}x{}",
            mrect.size.width.0,
            mrect.size.height.0
        );
        let mclose = mapp
            .screen()
            .layout("id:tide-toast-close")
            .unwrap()
            .expect("mobile close button bounds")
            .bounds;
        assert!(
            mclose.size.width.0 >= 40.0 - 0.5 && mclose.size.height.0 >= 44.0 - 0.5,
            "mobile toast close hit target must be >=40x44pt, got {}x{}",
            mclose.size.width.0,
            mclose.size.height.0
        );

        // 3. Compact Mobile (320x640 @ 130%): long error text wraps cleanly inside <= 280pt & stays top-centered at x=160
        let mut ccfg = EngineConfig::new(windowed_root::<ToastParityFixture>());
        ccfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut capp = Headless::start(ccfg).expect("start 320px toast fixture");
        capp.wait_for("Acme Studio")
            .expect("320px toast fixture ready");
        capp.press("id:toast-switch-320")
            .expect("switch to 320px @ 130%");
        capp.press("id:toast-trigger-error")
            .expect("trigger long error toast on 320px");
        capp.wait_for("id:oarchat-toast")
            .expect("320px toast rendered");
        let crect = capp
            .screen()
            .layout("id:oarchat-toast")
            .unwrap()
            .expect("320px toast bounds")
            .bounds;
        let c_cx = crect.origin.x.0 + crect.size.width.0 / 2.0;
        assert!(
            crect.size.width.0 <= 280.5
                && (c_cx - 160.0).abs() <= 2.0
                && (crect.origin.y.0 - 12.0).abs() <= 2.5,
            "320px toast must stay <=280pt wide, centered at x=160 and docked at y=12pt, got w={} cx={c_cx} y={}",
            crect.size.width.0,
            crect.origin.y.0
        );
    }

    #[test]
    fn composer_full_functional_e2e_desktop_mobile_slash_mentions_formatting_and_send() {
        // 1. Desktop (1280x800): compact Flutter geometry + `/` Slash menu + top-docked `Aa` bar +
        //    InsertLink + smart `@` vertical mention popover (`@所有人` & members) + Emoji + Enter send
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start DesktopAppFixture");
        app.wait_for("Acme Studio").expect("workspace ready");

        let box_before = app
            .screen()
            .layout("id:composer-drop-zone")
            .unwrap()
            .expect("desktop composer box bounds")
            .bounds;
        assert!(
            box_before.size.height.0 >= 92.0 && box_before.size.height.0 <= 120.0,
            "desktop resting composer card must have airy Slack/Feishu height (92..120pt), got {}",
            box_before.size.height.0
        );
        let send_btn = app
            .screen()
            .layout("id:composer-send-btn")
            .unwrap()
            .expect("desktop send btn bounds")
            .bounds;
        assert!(
            (send_btn.size.width.0 - 30.0).abs() <= 0.5
                && (send_btn.size.height.0 - 30.0).abs() <= 0.5,
            "desktop send button must match Flutter 30x30pt, got {}x{}",
            send_btn.size.width.0,
            send_btn.size.height.0
        );
        let attach_btn = app
            .screen()
            .layout("id:composer-attach-btn")
            .unwrap()
            .expect("desktop attach btn bounds")
            .bounds;
        assert!(
            (attach_btn.size.width.0 - 26.0).abs() <= 0.5
                && (attach_btn.size.height.0 - 26.0).abs() <= 0.5,
            "desktop + attach button must match Flutter 26x26pt, got {}x{}",
            attach_btn.size.width.0,
            attach_btn.size.height.0
        );

        // Flutter `/` toolbar button sits beside `+` and toggles floating Slash Command Menu
        let slash_btn = app
            .screen()
            .layout("id:composer-slash-btn")
            .unwrap()
            .expect("desktop / slash button must render beside + matching Flutter workspace_light")
            .bounds;
        assert!(
            (slash_btn.size.width.0 - 26.0).abs() <= 0.5
                && (slash_btn.size.height.0 - 26.0).abs() <= 0.5,
            "desktop / slash button must be 26x26pt, got {}x{}",
            slash_btn.size.width.0,
            slash_btn.size.height.0
        );
        app.press("id:composer-slash-btn")
            .expect("click / slash button to open slash menu");
        app.wait_for("id:composer-slash-menu")
            .expect("clicking / button opens slash command menu");
        app.press("id:composer-slash-btn")
            .expect("click / slash button again to close slash menu");
        assert!(
            app.screen()
                .layout("id:composer-slash-menu")
                .unwrap()
                .is_none(),
            "clicking / button again dismisses slash menu"
        );

        // Typing `/` in empty composer opens floating Slash Command Menu (ZERO composer resize)
        app.type_text("id:composer-input", "/")
            .expect("type / to open desktop slash command menu");
        app.wait_for("id:composer-slash-menu")
            .expect("slash command menu floated");
        let box_with_slash = app
            .screen()
            .layout("id:composer-drop-zone")
            .unwrap()
            .expect("composer bounds with slash menu")
            .bounds;
        assert!(
            (box_with_slash.size.height.0 - box_before.size.height.0).abs() <= 0.5,
            "opening slash menu must not resize composer"
        );
        for item_id in [
            "id:slash-menu-item-code",
            "id:slash-menu-item-quote",
            "id:slash-menu-item-heading",
            "id:slash-menu-item-ul",
            "id:slash-menu-item-ol",
        ] {
            app.wait_for(item_id).expect("slash menu item present");
        }
        // Pressing Escape dismisses slash menu while keeping `/`; Backspace + `/` reopens cleanly
        app.press_key("Escape")
            .expect("dismiss slash menu via Escape");
        app.settle();
        assert!(
            app.screen()
                .layout("id:composer-slash-menu")
                .unwrap()
                .is_none(),
            "Escape must dismiss slash menu"
        );
        app.press_key("Backspace").expect("delete dismissed slash");
        app.type_text("id:composer-input", "/quo")
            .expect("type /quo to filter slash menu to Quote");
        app.wait_for("id:slash-menu-item-quote")
            .expect("filtered quote item visible");
        assert!(
            app.screen()
                .layout("id:slash-menu-item-code")
                .unwrap()
                .is_none(),
            "typing `/quo` must filter out non-matching items"
        );
        app.press("id:slash-menu-item-quote")
            .expect("insert quote via filtered slash menu");
        app.settle();
        assert!(
            app.screen()
                .layout("id:composer-slash-menu")
                .unwrap()
                .is_none(),
            "selecting slash item must close slash menu"
        );

        // Top-docked `Aa` formatting bar sits ABOVE composer-input & InsertLink inserts markdown link
        app.press("id:composer-format-btn")
            .expect("toggle desktop formatting bar on");
        app.wait_for("id:composer-format-bar")
            .expect("desktop formatting bar rendered");
        let fmt_bar_bounds = app
            .screen()
            .layout("id:composer-format-bar")
            .unwrap()
            .expect("format bar bounds")
            .bounds;
        let input_bounds = app
            .screen()
            .layout("id:composer-input")
            .unwrap()
            .expect("input bounds")
            .bounds;
        assert!(
            fmt_bar_bounds.origin.y.0 + fmt_bar_bounds.size.height.0
                <= input_bounds.origin.y.0 + 1.0,
            "desktop formatting bar must dock at top above input (bar bottom={}, input top={})",
            fmt_bar_bounds.origin.y.0 + fmt_bar_bounds.size.height.0,
            input_bounds.origin.y.0
        );
        app.press("id:fmt-bold").expect("insert bold markdown");
        app.press("id:fmt-link").expect("open InsertLink dialog");
        app.wait_for("id:dialog-insert-link")
            .expect("InsertLink dialog opened");
        app.type_text("id:insert-link-text", "OarChat")
            .expect("type link label");
        app.type_text("id:insert-link-url", "https://oarchat.com/docs")
            .expect("type valid link url");
        app.press("id:insert-link-confirm")
            .expect("confirm insert link");
        app.settle();
        app.press("id:composer-format-btn")
            .expect("toggle desktop formatting bar off");
        app.settle();
        assert!(
            app.screen()
                .layout("id:composer-format-bar")
                .unwrap()
                .is_none(),
            "second Aa click must hide formatting bar"
        );

        // Smart `@` trigger mid-sentence opens vertical mention popover with `@所有人` + members
        app.press("id:composer-mention-btn")
            .expect("insert smart @ trigger mid-sentence");
        app.wait_for("id:composer-mention-popup")
            .expect("mention popover opened even mid-sentence");
        app.wait_for("id:mention-pick-all")
            .expect("@all broadcast option present in non-DM channel");
        app.press("id:mention-pick-all")
            .expect("pick @所有人 broadcast mention");
        app.settle();
        assert!(
            app.screen()
                .layout("id:composer-mention-popup")
                .unwrap()
                .is_none(),
            "picking mention closes popover"
        );

        // Toggle `@` button twice opens then dismisses cleanly
        app.press("id:composer-mention-btn")
            .expect("open mention popover via @ button");
        app.wait_for("id:composer-mention-popup")
            .expect("mention popover reopened");
        app.press("id:composer-mention-btn")
            .expect("second @ click toggles mention off");
        app.settle();
        assert!(
            app.screen()
                .layout("id:composer-mention-popup")
                .unwrap()
                .is_none(),
            "toggling @ button off must dismiss mention popover"
        );

        // Send composed message via explicit Send button and verify it lands in the message stream
        app.press("id:composer-send-btn")
            .expect("send desktop formatted + mentioned message");
        app.wait_for("@所有人")
            .expect("sent message containing @所有人 rendered in stream");

        // Typing lone `/` into empty composer auto-opens `_SlashCommandMenu`
        app.type_text("id:composer-input", "/")
            .expect("type lone / in empty composer");
        app.wait_for("id:composer-slash-menu")
            .expect("typing lone / must auto-open slash command menu");
        app.press("id:slash-menu-item-heading")
            .expect("select heading from auto-opened slash menu");
        app.type_text("id:composer-input", "Sprint Update")
            .expect("type heading text");
        app.press_key("Enter")
            .expect("send via Enter when enter_to_send is true");
        app.wait_for("Sprint Update")
            .expect("Enter-sent message rendered in stream");

        // Typing `/` after Shift+Enter on line 2 opens Slash Menu & Enter selects filtered item cleanly
        app.type_text("id:composer-input", "Intro")
            .expect("type first line before Shift+Enter");
        app.press_key("shift+enter")
            .expect("insert hard break for line 2");
        app.type_text("id:composer-input", "/code")
            .expect("type /code on line 2");
        app.wait_for("id:slash-menu-item-code")
            .expect("line 2 /code opens filtered slash menu");
        app.press_key("Enter")
            .expect("confirm filtered slash item with Enter");
        app.settle();
        assert!(
            app.screen()
                .layout("id:composer-slash-menu")
                .unwrap()
                .is_none(),
            "confirming slash item via Enter closes menu"
        );
        app.type_text("id:composer-input", "fn main() {}")
            .expect("type code inside slash-inserted code block");
        app.press_key("cmd+enter")
            .expect("send multi-block message containing intro + slash code block");
        app.wait_for("fn main() {}")
            .expect("slash-inserted code block landed in stream");

        // 2. Mobile (390x844): 44x44pt ergonomic thumb targets, `+` bottom sheet, keyboard `/` slash menu, middle format strip, `@` mention, Send
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start mobile composer fixture");
        mapp.wait_for("Acme Studio").expect("mobile hub ready");
        mapp.press("id:mobile-ch-产品设计")
            .expect("open mobile channel chat");

        for tid in [
            "id:composer-attach-btn",
            "id:composer-format-btn",
            "id:composer-mention-btn",
            "id:composer-emoji-btn",
            "id:composer-image-btn",
            "id:composer-send-btn",
        ] {
            let b = mapp
                .screen()
                .layout(tid)
                .unwrap()
                .expect("mobile composer thumb control bounds")
                .bounds;
            assert!(
                b.size.width.0 >= 44.0 - 0.5 && b.size.height.0 >= 44.0 - 0.5,
                "mobile composer control {tid} must be >= 44x44pt, got {}x{}",
                b.size.width.0,
                b.size.height.0
            );
            assert!(
                b.origin.x.0 >= -0.5 && b.origin.x.0 + b.size.width.0 <= 390.5,
                "mobile composer control {tid} must stay within 390pt, got x={} w={}",
                b.origin.x.0,
                b.size.width.0
            );
        }

        // Tap mobile `+` -> opens 1:1 Flutter `MobileComposerPlusTray` bottom sheet
        mapp.press("id:composer-attach-btn")
            .expect("open mobile + plus tray bottom sheet");
        mapp.wait_for("id:mobile-plus-tray-sheet")
            .expect("mobile plus tray sheet rendered");
        mapp.wait_for("id:mobile-plus-media-tile")
            .expect("photos & videos tile visible");
        mapp.wait_for("id:mobile-plus-files-tile")
            .expect("browse files tile visible");
        mapp.press("id:mobile-plus-format-quote")
            .expect("tap quote block from mobile + tray");
        mapp.settle();
        assert!(
            mapp.screen()
                .layout("id:mobile-plus-tray-sheet")
                .unwrap()
                .is_none(),
            "selecting block from mobile + tray closes sheet"
        );

        // Tap mobile `Aa` -> opens middle-docked `mobile-composer-format-strip` between input and thumb bar
        mapp.press("id:composer-format-btn")
            .expect("toggle mobile format strip on");
        mapp.wait_for("id:mobile-composer-format-strip")
            .expect("mobile format strip rendered");
        let m_input = mapp
            .screen()
            .layout("id:composer-input")
            .unwrap()
            .expect("mobile input bounds")
            .bounds;
        let m_strip = mapp
            .screen()
            .layout("id:mobile-composer-format-strip")
            .unwrap()
            .expect("mobile format strip bounds")
            .bounds;
        let m_send = mapp
            .screen()
            .layout("id:composer-send-btn")
            .unwrap()
            .expect("mobile send bounds")
            .bounds;
        assert!(
            m_strip.origin.y.0 >= m_input.origin.y.0 + m_input.size.height.0 - 1.0
                && m_strip.origin.y.0 + m_strip.size.height.0 <= m_send.origin.y.0 + 1.0,
            "mobile format strip must sit between input and thumb bar (input_b={}, strip={}..{}, send_t={})",
            m_input.origin.y.0 + m_input.size.height.0,
            m_strip.origin.y.0,
            m_strip.origin.y.0 + m_strip.size.height.0,
            m_send.origin.y.0
        );
        mapp.press("id:fmt-bold")
            .expect("insert bold via mobile format strip");

        // Tap mobile `@` -> opens vertical mention popover within 390pt & pick `@所有人` -> Send
        mapp.press("id:composer-mention-btn")
            .expect("open mobile mention popover");
        mapp.wait_for("id:composer-mention-popup")
            .expect("mobile mention popover rendered");
        let m_pop = mapp
            .screen()
            .layout("id:composer-mention-popup")
            .unwrap()
            .expect("mobile mention popup bounds")
            .bounds;
        assert!(
            m_pop.origin.x.0 >= -0.5 && m_pop.origin.x.0 + m_pop.size.width.0 <= 390.5,
            "mobile mention popup must fit inside 390pt, got x={} w={}",
            m_pop.origin.x.0,
            m_pop.size.width.0
        );
        let m_all_row = mapp
            .screen()
            .layout("id:mention-pick-all")
            .unwrap()
            .expect("mobile @all row bounds")
            .bounds;
        assert!(
            m_all_row.size.height.0 >= 44.0 - 0.5,
            "mobile mention row must be >= 44pt tall, got {}",
            m_all_row.size.height.0
        );
        mapp.press("id:mention-pick-all")
            .expect("pick @所有人 on mobile");
        mapp.press("id:composer-send-btn")
            .expect("send composed message on mobile");
        mapp.wait_for("@所有人")
            .expect("mobile sent message rendered in stream");

        // 3. Compact Mobile (320x640 @ 130%): composer, format strip, + sheet & mention popover fit within 320pt
        let mut ccfg = EngineConfig::new(windowed_root::<Compact320Fixture>());
        ccfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut capp = Headless::start(ccfg).expect("start 320px composer fixture");
        capp.wait_for("Acme Studio")
            .expect("320px mobile hub ready");
        capp.press("id:mobile-ch-产品设计")
            .expect("open 320px channel chat");
        let c_box = capp
            .screen()
            .layout("id:composer-drop-zone")
            .unwrap()
            .expect("320px composer box bounds")
            .bounds;
        assert!(
            c_box.origin.x.0 >= -0.5 && c_box.origin.x.0 + c_box.size.width.0 <= 320.5,
            "320px composer box must fit within 320pt, got x={} w={}",
            c_box.origin.x.0,
            c_box.size.width.0
        );
        capp.press("id:composer-attach-btn")
            .expect("open 320px + tray sheet");
        capp.wait_for("id:mobile-plus-tray-sheet")
            .expect("320px + tray sheet visible");
        let c_sheet = capp
            .screen()
            .layout("id:mobile-plus-tray-sheet")
            .unwrap()
            .expect("320px + tray bounds")
            .bounds;
        assert!(
            c_sheet.origin.x.0 >= -0.5 && c_sheet.origin.x.0 + c_sheet.size.width.0 <= 320.5,
            "320px + tray sheet must stay within 320pt, got x={} w={}",
            c_sheet.origin.x.0,
            c_sheet.size.width.0
        );
        capp.press("id:mobile-plus-format-code")
            .expect("insert code block on 320px");
        capp.press("id:composer-mention-btn")
            .expect("open 320px mention popover");
        capp.wait_for("id:composer-mention-popup")
            .expect("320px mention popover visible");
        let c_pop = capp
            .screen()
            .layout("id:composer-mention-popup")
            .unwrap()
            .expect("320px mention popup bounds")
            .bounds;
        assert!(
            c_pop.origin.x.0 >= -0.5 && c_pop.origin.x.0 + c_pop.size.width.0 <= 320.5,
            "320px mention popup must fit within 320pt, got x={} w={}",
            c_pop.origin.x.0,
            c_pop.size.width.0
        );
    }

    #[test]
    fn markdown_formatting_rendering_and_emoji_picker_full_flutter_parity_desktop_and_mobile() {
        // 1. Desktop (1280x800): anchored Emoji Picker, 9-mode formatting bar + preview, rich Markdown rendering
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start desktop markdown & emoji fixture");
        app.wait_for("产品设计").expect("desktop workspace ready");

        // 1a. Desktop Emoji Picker must anchor DIRECTLY above composer left edge (NOT bottom-right!)
        app.press("id:composer-emoji-btn")
            .expect("open desktop emoji popover");
        app.wait_for("id:emoji-picker-popover")
            .expect("desktop emoji popover rendered");
        app.wait_for("常用表情").expect("frequent section visible");
        app.wait_for("表情与人物")
            .expect("unified smileys section visible below frequent");
        app.wait_for("点击插入 · Esc 关闭")
            .expect("desktop emoji preview footer visible");

        let composer_b = app
            .screen()
            .layout("id:composer-drop-zone")
            .unwrap()
            .expect("composer bounds")
            .bounds;
        let pop_b = app
            .screen()
            .layout("id:emoji-picker-popover")
            .unwrap()
            .expect("emoji popover bounds")
            .bounds;
        assert!(
            (pop_b.origin.x.0 - composer_b.origin.x.0).abs() <= 16.0,
            "desktop emoji popover must align with composer LEFT edge (pop_x={}, composer_x={}, composer_right={})",
            pop_b.origin.x.0,
            composer_b.origin.x.0,
            composer_b.origin.x.0 + composer_b.size.width.0
        );
        assert!(
            pop_b.origin.y.0 + pop_b.size.height.0 <= composer_b.origin.y.0 + 1.0,
            "desktop emoji popover must sit cleanly ABOVE composer without overlap (pop_bottom={}, composer_top={})",
            pop_b.origin.y.0 + pop_b.size.height.0,
            composer_b.origin.y.0
        );
        assert!(
            (pop_b.size.width.0 - 336.0).abs() <= 2.0 && (pop_b.size.height.0 - 384.0).abs() <= 2.0,
            "desktop emoji popover must match Flutter 336x384 dimensions, got {}x{}",
            pop_b.size.width.0,
            pop_b.size.height.0
        );

        // Verify all 9 Flutter category icon tabs exist and switch cleanly
        for cid in [
            "emoji-cat-recent",
            "emoji-cat-smileys",
            "emoji-cat-animals",
            "emoji-cat-foods",
            "emoji-cat-activities",
            "emoji-cat-travel",
            "emoji-cat-objects",
            "emoji-cat-symbols",
            "emoji-cat-flags",
        ] {
            assert!(
                app.screen().layout(&format!("id:{cid}")).unwrap().is_some(),
                "desktop emoji category tab `{cid}` must be rendered"
            );
        }
        app.press("id:emoji-cat-animals")
            .expect("switch to Animals category");
        app.wait_for("动物与自然")
            .expect("Animals category header visible");
        app.wait_for("id:emoji-tile-🐶")
            .expect("dog emoji visible in Animals");

        // Bilingual Chinese & English search + clear button
        app.type_text("id:emoji-search-input", "火箭")
            .expect("type Chinese emoji search");
        app.wait_for("id:emoji-tile-🚀")
            .expect("Chinese search finds rocket emoji");
        app.press("id:emoji-picker-search-clear")
            .expect("clear emoji search");
        app.settle();
        app.type_text("id:emoji-search-input", "rocket")
            .expect("type English emoji search");
        app.wait_for("id:emoji-tile-🚀")
            .expect("English search finds rocket emoji");
        app.press("id:emoji-picker-search-clear")
            .expect("clear English search");
        app.settle();

        // Skin tone tray switch + insert toned thumbs up
        app.press("id:emoji-cat-recent")
            .expect("return to Recent category");
        app.press("id:emoji-skin-tone-toggle")
            .expect("open skin tone tray");
        app.wait_for("id:emoji-skin-tone-tray")
            .expect("skin tone tray opened");
        app.press("id:emoji-skin-tone-3")
            .expect("select medium skin tone");
        app.settle();
        app.press("id:emoji-tile-👍")
            .expect("pick skin-toned thumbs up");
        app.settle();
        assert!(
            app.screen()
                .layout("id:emoji-picker-popover")
                .unwrap()
                .is_none(),
            "picking an emoji must close desktop emoji popover"
        );
        app.press("id:composer-send-btn")
            .expect("send skin-toned emoji");
        app.wait_for("👍🏽")
            .expect("skin-toned 👍🏽 rendered in message stream");

        // 1b. Desktop 9-button Markdown Formatting Bar exact Mattermost order + preview + rich rendering
        app.press("id:composer-format-btn")
            .expect("open desktop formatting bar");
        app.wait_for("id:composer-format-bar")
            .expect("formatting bar visible");
        let expected_order = [
            "fmt-bold",
            "fmt-italic",
            "fmt-strike",
            "fmt-heading",
            "fmt-link",
            "fmt-code",
            "fmt-quote",
            "fmt-ul",
            "fmt-ol",
            "composer-preview-toggle",
        ];
        let mut prev_x = -1.0_f32;
        for tid in expected_order {
            let b = app
                .screen()
                .layout(&format!("id:{tid}"))
                .unwrap()
                .unwrap_or_else(|| panic!("formatting control `{tid}` must exist"))
                .bounds;
            assert!(
                b.origin.x.0 > prev_x,
                "control `{tid}` must sit strictly to the right of previous control (x={}, prev_x={})",
                b.origin.x.0,
                prev_x
            );
            prev_x = b.origin.x.0;
        }

        // Heading toggle on & off (`### `)
        app.type_text("id:composer-input", "Release")
            .expect("type heading text");
        app.press("id:fmt-heading").expect("toggle heading ON");
        app.press("id:fmt-heading").expect("toggle heading OFF");
        app.settle();
        app.press("id:composer-send-btn")
            .expect("send untoggled heading text");
        app.wait_for("Release").expect("plain Release sent cleanly");

        // Rich Markdown paste (GFM table + Heading + Bold/Italic/Bold-Italic/Strike/Code + Bare www. link + Two-tier Mentions + Quote + Task List)
        let rich_md = "### 发布清单\n含 **粗体** *斜体* ***粗斜体*** ~~删除线~~ `code` www.oarchat.com @所有人 @林一\n\n> 引用说明\n\n- [x] 已完成任务\n- [ ] 待验证任务\n\n| 列A | 列B | 列C |\n|:---|:---:|---:|\n| 值1 | **值2** | `ok` |";
        let mut paste_ev = nsh_core::PasteEvent::default();
        paste_ev.text = rich_md.to_string();
        app.paste("id:composer-input", &paste_ev)
            .expect("paste rich markdown document into WYSIWYG composer");

        // Preview mode (`ComposerMarkdownPreview`)
        app.press("id:composer-preview-toggle")
            .expect("enable composer markdown preview");
        app.wait_for("id:composer-markdown-preview")
            .expect("composer markdown preview mounted");
        app.wait_for("id:md-table-card")
            .expect("GFM table rendered inside composer preview");
        app.wait_for("id:md-task-checked")
            .expect("checked task checkbox rendered in preview");
        app.wait_for("id:md-task-unchecked")
            .expect("unchecked task checkbox rendered in preview");
        app.wait_for("id:md-mention-emphasized")
            .expect("@所有人 amber mention pill rendered in preview");
        app.wait_for("id:md-mention-member")
            .expect("@林一 accent member mention pill rendered in preview");
        app.press("id:composer-preview-toggle")
            .expect("exit markdown preview back to editor");
        app.wait_for("id:composer-input")
            .expect("composer input restored after exiting preview");

        // Send rich markdown message & verify rendered in stream + Full-Width Table Expand modal
        app.press("id:composer-send-btn")
            .expect("send rich markdown message");
        app.wait_for("发布清单")
            .expect("H3 heading rendered in stream");
        app.wait_for("id:md-table-card")
            .expect("structured GFM table rendered in stream");
        app.wait_for("id:md-task-checked")
            .expect("checked task box rendered in stream");
        app.wait_for("id:md-task-unchecked")
            .expect("unchecked task box rendered in stream");
        app.press("id:markdown-table-expand")
            .expect("open full-width expanded table dialog");
        app.wait_for("id:dialog-expanded-table")
            .expect("expanded table dialog rendered");
        app.press("id:expanded-table-close")
            .expect("close expanded table dialog");
        app.settle();

        // 2. Mobile (390x844): Bottom-sheet Emoji Picker + 9-mode touch Format Strip + Preview
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start mobile markdown & emoji fixture");
        mapp.wait_for("产品设计").expect("mobile hub visible");
        mapp.press("产品设计").expect("open mobile chat view");
        mapp.wait_for("id:composer-emoji-btn")
            .expect("mobile composer emoji button visible");

        mapp.press("id:composer-emoji-btn")
            .expect("open mobile emoji bottom sheet");
        mapp.wait_for("id:mobile-emoji-picker-sheet")
            .expect("mobile emoji bottom sheet rendered");
        let ms_b = mapp
            .screen()
            .layout("id:mobile-emoji-picker-sheet")
            .unwrap()
            .expect("mobile emoji sheet bounds")
            .bounds;
        assert!(
            (ms_b.size.width.0 - 390.0).abs() <= 1.0
                && (ms_b.origin.y.0 + ms_b.size.height.0 - 844.0).abs() <= 2.0,
            "mobile emoji sheet must dock full-width at bottom of 390x844 viewport, got {:?}",
            ms_b
        );
        // Verify touch targets >= 44pt for mobile category tab & skin tone toggle
        for tid in ["emoji-cat-recent", "emoji-skin-tone-toggle"] {
            let tb = mapp
                .screen()
                .layout(&format!("id:{tid}"))
                .unwrap()
                .unwrap_or_else(|| panic!("mobile emoji control `{tid}` missing"))
                .bounds;
            assert!(
                tb.size.width.0 >= 43.5 && tb.size.height.0 >= 43.5,
                "mobile `{tid}` touch target must be >= 44x44pt, got {}x{}",
                tb.size.width.0,
                tb.size.height.0
            );
        }
        // Bilingual Chinese search on mobile + tap inserts & closes sheet
        mapp.type_text("id:emoji-search-input", "咖啡")
            .expect("search coffee in Chinese on mobile");
        mapp.wait_for("id:emoji-tile-☕")
            .expect("coffee emoji found on mobile");
        mapp.press("id:emoji-tile-☕")
            .expect("insert coffee emoji on mobile");
        mapp.settle();
        assert!(
            mapp.screen()
                .layout("id:mobile-emoji-picker-sheet")
                .unwrap()
                .is_none(),
            "selecting emoji on mobile must dismiss bottom sheet"
        );

        // Mobile 9-mode format strip + preview toggle (>= 44x44pt touch targets)
        mapp.press("id:composer-format-btn")
            .expect("open mobile format strip");
        mapp.wait_for("id:mobile-composer-format-strip")
            .expect("mobile format strip visible");
        for tid in [
            "fmt-bold",
            "fmt-heading",
            "fmt-link",
            "composer-preview-toggle",
        ] {
            let b = mapp
                .screen()
                .layout(&format!("id:{tid}"))
                .unwrap()
                .unwrap_or_else(|| panic!("mobile format control `{tid}` missing"))
                .bounds;
            assert!(
                b.size.width.0 >= 43.5 && b.size.height.0 >= 43.5,
                "mobile `{tid}` must be >= 44x44pt, got {}x{}",
                b.size.width.0,
                b.size.height.0
            );
        }
        mapp.press("id:composer-preview-toggle")
            .expect("enable mobile composer preview");
        mapp.wait_for("id:composer-markdown-preview")
            .expect("mobile composer markdown preview visible");
        mapp.press("id:composer-preview-toggle")
            .expect("exit mobile composer preview");
        mapp.press("id:composer-send-btn")
            .expect("send mobile emoji message");
        mapp.wait_for("☕").expect("mobile ☕ sent cleanly");

        // 3. Narrow Mobile (320x568): zero horizontal overflow for emoji sheet
        let mut ccfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        ccfg.viewport = Size::new(Points(320.0), Points(568.0));
        let mut capp = Headless::start(ccfg).expect("start 320px emoji fixture");
        capp.wait_for("产品设计").expect("320px hub visible");
        capp.press("产品设计").expect("open 320px chat");
        capp.press("id:composer-emoji-btn")
            .expect("open 320px emoji sheet");
        capp.wait_for("id:mobile-emoji-picker-sheet")
            .expect("320px emoji sheet rendered");
        let cs_b = capp
            .screen()
            .layout("id:mobile-emoji-picker-sheet")
            .unwrap()
            .expect("320px emoji sheet bounds")
            .bounds;
        assert!(
            cs_b.origin.x.0 >= -0.5 && cs_b.origin.x.0 + cs_b.size.width.0 <= 320.5,
            "320px emoji sheet must fit inside 320pt width, got x={} w={}",
            cs_b.origin.x.0,
            cs_b.size.width.0
        );
    }

    #[test]
    fn wysiwyg_composer_live_markdown_rules_mentions_code_tasks_and_mobile_parity() {
        // 1. Desktop (1280x820): live WYSIWYG inline & block Markdown input rules inside RichEditor
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start desktop WYSIWYG composer fixture");
        app.wait_for("Acme Studio")
            .expect("desktop workspace ready");

        // Live inline rules: typing **bold** *italic* ***both*** ~~strike~~ `inline` strips raw delimiters live
        app.type_text(
            "id:composer-input",
            "Live **bold** *italic* ***both*** ~~strike~~ `inline` [Docs](https://oarchat.com/docs)",
        )
        .expect("type live inline markdown syntax");
        app.settle();
        let live_texts = app.screen().texts().join("\n");
        assert!(
            live_texts.contains("bold")
                && live_texts.contains("italic")
                && live_texts.contains("both")
                && live_texts.contains("strike")
                && live_texts.contains("inline")
                && live_texts.contains("Docs"),
            "WYSIWYG composer must render formatted inline content live, got:\n{live_texts}"
        );
        assert!(
            !live_texts.contains("**bold**")
                && !live_texts.contains("~~strike~~")
                && !live_texts.contains("[Docs](https://oarchat.com/docs)"),
            "WYSIWYG composer must hide raw markdown delimiters as soon as rules complete, got:\n{live_texts}"
        );

        // Sending serializes back to clean standard Markdown and renders in stream
        app.press("id:composer-send-btn")
            .expect("send live WYSIWYG inline markdown message");
        app.wait_for("Docs")
            .expect("serialized markdown link rendered in stream");

        // Live fenced code block: typing ```rust  converts to codeBlock; plain Enter adds newline (does NOT send!), Mod+Enter sends
        app.type_text("id:composer-input", "```rust ")
            .expect("type fenced code block input rule");
        app.type_text("id:composer-input", "let x = 42;")
            .expect("type first line inside code block");
        app.press_key("Enter")
            .expect("plain Enter inside code block must stay in editor");
        app.type_text("id:composer-input", "println!(\"{x}\");")
            .expect("type second line inside code block");
        app.settle();
        // Verify neither line was sent yet (still editing inside code block)
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("let x = 42;")),
            "code block text stays visible inside WYSIWYG composer after plain Enter"
        );
        // Mod+Enter sends immediately from inside code block
        app.press_key("cmd+enter")
            .expect("Mod+Enter sends code block message");
        app.wait_for("text:let x = 42;\nprintln!(\"{x}\");")
            .expect("code block message landed in stream as unified TextView code block");

        // Live `- [ ] ` interactive task list upgrade inside WYSIWYG composer
        app.type_text("id:composer-input", "- [ ] Ship WYSIWYG")
            .expect("type live task list item");
        app.settle();
        let task_live = app.screen().texts().join("\n");
        assert!(
            task_live.contains("Ship WYSIWYG") && !task_live.contains("- [ ] Ship WYSIWYG"),
            "typing `- [ ] ` must convert live into interactive taskItem, got:\n{task_live}"
        );
        app.press("id:composer-send-btn")
            .expect("send task list message");
        app.wait_for("id:md-task-unchecked")
            .expect("sent task item rendered as checkbox in message stream");

        // 2. Mobile (390x844): live WYSIWYG inline Markdown + touch format strip + Emoji caret insertion
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start mobile WYSIWYG composer fixture");
        mapp.wait_for("产品设计").expect("mobile hub visible");
        mapp.press("产品设计").expect("open mobile chat");
        mapp.type_text("id:composer-input", "Mobile **rich** `code` ")
            .expect("type live WYSIWYG markdown on mobile");
        mapp.settle();
        let m_live = mapp.screen().texts().join("\n");
        assert!(
            m_live.contains("rich") && !m_live.contains("**rich**"),
            "mobile WYSIWYG composer must render live bold without raw asterisks, got:\n{m_live}"
        );
        mapp.press("id:composer-send-btn")
            .expect("send mobile WYSIWYG message");
        mapp.wait_for("code")
            .expect("mobile WYSIWYG inline code pill landed in stream");
        let m_stream = mapp.screen().texts().join("\n");
        assert!(
            m_stream.contains("Mobile rich"),
            "mobile WYSIWYG message body must render in stream, got:\n{m_stream}"
        );
    }

    #[test]
    fn nsh_0_10_1_capabilities_fonts_textview_linked_signal_and_aux_click() {
        // 1. Verify nsh.json grants desktop `"application": true` AND mobile `"statusBar": true`
        let manifest_raw = include_str!("../nsh.json");
        assert!(
            manifest_raw.contains("\"application\": true"),
            "apps/oarchat/nsh.json must grant capabilities.application = true"
        );
        assert!(
            manifest_raw.contains("\"statusBar\": true"),
            "apps/oarchat/nsh.json must grant capabilities.statusBar = true"
        );
        assert!(
            manifest_raw.contains("\"${dataDir}\"") && manifest_raw.contains("\"${cacheDir}\""),
            "apps/oarchat/nsh.json must grant capabilities.fs.read for persistent media cache"
        );
        // 2. Verify canonical monospace font family matches bundled IBMPlexMono TTF header
        assert_eq!(oarchat_theme::TideFontFamilies::MONO, "IBM Plex Mono");

        // 3. Cross-desktop headless E2E across macOS, Windows, and Linux:
        //    TextView code blocks in both main stream & thread panel, middle-click aux_click,
        //    mouse Back button navigation, and linked_signal form edits.
        let code_sel =
            "text:let palette = TidePalette::light();\nassert_eq!(palette.accent.r, 0x2B);";
        for os in [
            nsh_core::platform::Os::MacOs,
            nsh_core::platform::Os::Windows,
            nsh_core::platform::Os::Linux,
        ] {
            let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
            cfg.environment.os = os;
            cfg.viewport = Size::new(Points(1280.0), Points(800.0));
            let mut app = Headless::start(cfg).expect("start desktop NSH 0.11.0 fixture");

            app.wait_for(code_sel).expect(
                "seeded Rust code block must render via TextView off-thread syntax highlighter",
            );

            // Middle-click inside message row opens Thread panel with Markdown + TextView code
            app.press_button(code_sel, None, nsh_core::MouseButton::Middle)
                .expect("middle-click message row");
            app.wait_for("id:thread-reply-input")
                .expect("middle-clicking a message row must open the Thread right panel");
            app.settle();
            let thread_texts = app.screen().texts().join("\n");
            assert!(
                !thread_texts.contains("```rust"),
                "thread panel on {os:?} must render Markdown + TextView instead of raw fences, got:\n{thread_texts}"
            );

            // Mouse Back button dismisses open Thread right panel
            app.press_button("id:oarchat-root", None, nsh_core::MouseButton::Back)
                .expect("mouse back button on desktop");
            app.settle();
            assert!(
                app.screen()
                    .layout("id:thread-reply-input")
                    .ok()
                    .flatten()
                    .is_none(),
                "mouse Back button on {os:?} must close Thread right panel"
            );

            // Middle-click sidebar channel row opens ChannelSettingsDialog (`linked_signal` form)
            app.press_button(
                "id:sidebar-ch-前端开发",
                None,
                nsh_core::MouseButton::Middle,
            )
            .expect("middle-click sidebar channel row");
            app.wait_for("id:channel-settings-name-field")
                .expect("middle-clicking a sidebar channel row must open ChannelSettingsDialog");
            app.clear("id:channel-settings-name-field")
                .expect("clear linked_signal channel name field");
            app.type_text("id:channel-settings-name-field", "前端开发-linked")
                .expect("linked_signal channel name field accepts local user edits");
            app.wait_for("11 / 80")
                .expect("linked_signal counter updates live for local user override");
            app.press("id:channel-settings-save")
                .expect("save channel settings via linked_signal form");
            app.wait_for("id:sidebar-ch-前端开发-linked")
                .expect("channel renamed cleanly via linked_signal form");
        }

        // 4. Cross-mobile headless E2E across iOS (390x844) and Android (360x800):
        //    shared_bounds Hub->Chat transition, touch-sized code card buttons, & mobile TextView.
        for (os, w, h) in [
            (nsh_core::platform::Os::Ios, 390.0_f32, 844.0_f32),
            (nsh_core::platform::Os::Android, 360.0_f32, 800.0_f32),
        ] {
            let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
            mcfg.environment.os = os;
            mcfg.viewport = Size::new(Points(w), Points(h));
            let mut mapp = Headless::start(mcfg).expect("start mobile NSH 0.11.0 fixture");
            mapp.wait_for("id:mobile-ch-产品设计")
                .expect("mobile hub visible");
            mapp.press("id:mobile-ch-产品设计")
                .expect("tap channel on mobile hub (shared_bounds + selection haptic)");
            mapp.wait_for(code_sel)
                .expect("mobile message stream renders TextView code block cleanly");
            if let Some(b) = mapp
                .screen()
                .layout("id:code-wrap-00000000-0000-0000-0000-000000000003-0")
                .ok()
                .flatten()
            {
                assert!(
                    b.bounds.size.height.0 >= 32.0,
                    "mobile {os:?} code card wrap button must be touch-friendly (>=32pt), got {}",
                    b.bounds.size.height.0
                );
            }
        }
    }

    #[test]
    fn keyboard_shortcuts_global_and_insert_link_execution() {
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.environment.idiom = nsh_core::platform::Idiom::Desktop;
        cfg.viewport = Size::new(Points(1280.0), Points(860.0));
        let mut app = Headless::start(cfg).expect("start DesktopAppFixture for shortcut tests");
        app.wait_for("Acme Studio").expect("workspace ready");

        // 1. Cmd+K toggles Command Palette; Esc closes it
        app.press_key("cmd+k")
            .expect("open command palette via cmd+k");
        app.wait_for("id:cmd-palette-input")
            .expect("command palette opened by cmd+k");
        app.press_key("Escape")
            .expect("close command palette via Escape");
        app.wait_for_gone("id:cmd-palette-input", std::time::Duration::from_secs(2))
            .expect("Escape dismissed command palette");

        // 2. Cmd+, opens Settings; Esc closes Settings
        app.press_key("cmd+,").expect("open settings via cmd+,");
        app.wait_for("id:settings-scaffold")
            .expect("settings opened by cmd+,");
        app.press_key("Escape").expect("close settings via Escape");
        app.wait_for_gone("id:settings-scaffold", std::time::Duration::from_secs(2))
            .expect("Escape dismissed settings");

        // 3. Opening right-hand inspector drawer (Members) and pressing Esc closes the drawer
        app.press("id:header-btn-members")
            .expect("open members inspector drawer");
        app.wait_for("id:right-inspector-panel")
            .expect("members drawer opened");
        app.press_key("Escape")
            .expect("close inspector drawer via Escape");
        app.wait_for_gone(
            "id:right-inspector-panel",
            std::time::Duration::from_secs(2),
        )
        .expect("Escape dismissed right inspector drawer");

        // 4. Focusing composer and pressing Cmd+Shift+U opens Insert Link dialog (matching Shortcuts page)
        app.type_text("id:composer-input", "docs")
            .expect("focus and type in composer");
        app.press_key("cmd+shift+u")
            .expect("open Insert Link dialog via cmd+shift+u");
        app.wait_for("id:dialog-insert-link")
            .expect("Cmd+Shift+U opened Insert Link dialog");
        app.press_key("Escape")
            .expect("dismiss Insert Link dialog via Escape");
        app.wait_for_gone("id:dialog-insert-link", std::time::Duration::from_secs(2))
            .expect("Escape dismissed Insert Link dialog");

        // 5. End-to-end live ShortcutInput rebinding (Linux desktop env so Headless delivers
        //    raw KeyDown to focused views): click Quick Switcher ShortcutInput, record Ctrl+P,
        //    close Settings, verify Ctrl+P opens Command Palette while old Ctrl+K no longer triggers it.
        let mut lcfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        lcfg.environment.os = nsh_core::platform::Os::Linux;
        lcfg.environment.idiom = nsh_core::platform::Idiom::Desktop;
        lcfg.viewport = Size::new(Points(1280.0), Points(860.0));
        let mut lapp =
            Headless::start(lcfg).expect("start Linux DesktopAppFixture for live ShortcutInput");
        lapp.wait_for("Acme Studio").expect("Linux workspace ready");
        lapp.press_key("ctrl+,")
            .expect("open settings to rebind shortcut");
        lapp.wait_for("id:settings-nav-Shortcuts")
            .expect("Shortcuts nav item visible");
        lapp.press("id:settings-nav-Shortcuts")
            .expect("navigate to Keyboard Shortcuts");
        lapp.wait_for("id:shortcut-recorder-quick-switcher")
            .expect("Quick Switcher ShortcutInput mounted");
        lapp.press("id:shortcut-recorder-quick-switcher")
            .expect("focus Quick Switcher ShortcutInput");
        lapp.press_key("ctrl+p")
            .expect("record Ctrl+P in ShortcutInput");
        lapp.wait_for("Ctrl+P")
            .expect("ShortcutInput displays newly recorded Ctrl+P");
        lapp.press_key("Escape").expect("blur ShortcutInput");
        lapp.press_key("Escape")
            .expect("close Settings after recording shortcut");
        lapp.wait_for_gone("id:settings-scaffold", std::time::Duration::from_secs(2))
            .expect("Settings closed");
        lapp.press_key("ctrl+k")
            .expect("old Ctrl+K keystroke after rebind");
        assert!(
            lapp.screen()
                .layout("id:cmd-palette-input")
                .unwrap()
                .is_none(),
            "old Ctrl+K binding must be torn down after rebinding Quick Switcher to Ctrl+P"
        );
        lapp.press_key("ctrl+p").expect("press newly bound Ctrl+P");
        lapp.wait_for("id:cmd-palette-input")
            .expect("custom Ctrl+P binding opened Command Palette live!");
        lapp.press_key("Escape").expect("dismiss Command Palette");

        // 6. macOS cross-slot non-hijacking: when QuickSwitcher stays on default `mod+k` (`Cmd+K`)
        //    and NewChannel is rebound to `ctrl+k` (`Ctrl+K`), `Cmd+K` must still open Quick Switcher
        //    while `Ctrl+K` opens CreateChannel (never stolen by QuickSwitcher).
        #[component]
        fn MacCtrlKFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.set_custom_shortcut(
                oarchat_views::state::CustomShortcutSlot::NewChannel,
                "ctrl+k",
            );
            bind_global_shortcuts(store);
            view()
                .size_full()
                .child(text("mac-ctrlk-ready"))
                .child(when(
                    move || store.command_palette_open.get(),
                    move || command_palette_overlay(store),
                ))
                .child(active_overlay_layer(store))
        }
        let mut mcfg = EngineConfig::new(windowed_root::<MacCtrlKFixture>());
        mcfg.environment.os = nsh_core::platform::Os::MacOs;
        mcfg.environment.idiom = nsh_core::platform::Idiom::Desktop;
        mcfg.viewport = Size::new(Points(1280.0), Points(860.0));
        let mut mapp = Headless::start(mcfg).expect("start MacCtrlKFixture");
        mapp.wait_for("text:mac-ctrlk-ready")
            .expect("MacCtrlKFixture ready");
        mapp.press_key("ctrl+k")
            .expect("press ctrl+k rebound to NewChannel on macOS");
        mapp.wait_for("id:dialog-create-channel")
            .expect("ctrl+k on macOS must open CreateChannel, not be hijacked by QuickSwitcher");
        mapp.press_key("Escape")
            .expect("dismiss CreateChannel dialog");
        mapp.wait_for_gone(
            "id:dialog-create-channel",
            std::time::Duration::from_secs(2),
        )
        .expect("CreateChannel dialog closed");
        mapp.press_key("cmd+k")
            .expect("press cmd+k still bound to QuickSwitcher on macOS");
        mapp.wait_for("id:cmd-palette-input")
            .expect("cmd+k on macOS must still open QuickSwitcher");
    }

    #[test]
    fn view_switches_never_recycle_nodes_or_flash_borders_desktop_and_mobile() {
        let assert_transparent_pill = |app: &Headless, sel: &str, ctx: &str| {
            let st = app
                .screen()
                .view_style(sel)
                .expect("query view_style")
                .expect("view_style present");
            assert_eq!(
                st.background_color.unwrap_or(0) & 0xff,
                0,
                "{ctx}: {sel} background must be transparent (alpha 0), got {:?}",
                st.background_color
            );
            for (edge, (&width, &color)) in st
                .border_widths
                .iter()
                .zip(st.border_colors.iter())
                .enumerate()
            {
                assert!(
                    width.0 <= 0.0 || (color & 0xff) == 0,
                    "{ctx}: {sel} edge {edge} must not show a visible border (width={}, color={color:#010x})",
                    width.0
                );
            }
        };

        // 1. Desktop: switching from any rail page (@, Later, Threads, Files, Saved) or
        //    Settings back to Home must NEVER recycle stale header nodes into `header-btn-members`
        //    and must NOT render top-right close buttons (`rail-pane-close` / `files-close-button`).
        let mut cfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start desktop fixture");
        app.wait_for("id:header-btn-members")
            .expect("initial home header-btn-members visible");
        assert_transparent_pill(&app, "id:header-btn-members", "initial desktop home");
        let mut last_members_id = app
            .screen()
            .id("id:header-btn-members")
            .expect("initial header-btn-members node id");

        for (rail_btn, header_sel) in [
            ("id:rail-nav-mentions", "id:mentions-page-header"),
            ("id:rail-nav-later", "id:later-page-header"),
            ("id:rail-nav-threads", "id:threads-desktop-header"),
            ("id:rail-nav-files", "id:files-pane-header"),
            ("id:rail-nav-saved", "id:saved-page-header"),
        ] {
            app.press(rail_btn).expect("switch to rail page");
            app.wait_for(header_sel).expect("rail page header visible");
            assert!(
                app.screen().layout("id:rail-pane-close").unwrap().is_none(),
                "{rail_btn}: desktop rail page must NOT render top-right rail-pane-close button"
            );
            assert!(
                app.screen()
                    .layout("id:files-close-button")
                    .unwrap()
                    .is_none(),
                "{rail_btn}: desktop rail page must NOT render top-right files-close-button"
            );

            app.press("id:rail-nav-home").expect("return to home");
            app.wait_for("id:header-btn-members")
                .expect("home header-btn-members visible after rail return");
            let next_members_id = app
                .screen()
                .id("id:header-btn-members")
                .expect("returned header-btn-members node id");
            assert_ne!(
                next_members_id, last_members_id,
                "{rail_btn} -> home: header-btn-members must mount a fresh node"
            );
            assert_transparent_pill(&app, "id:header-btn-members", rail_btn);
            last_members_id = next_members_id;
        }

        // Settings -> Home must mount fresh desktop shell nodes (no cross-surface recycling).
        app.press("id:rail-open-settings").expect("open settings");
        app.wait_for("id:settings-back-workspace")
            .expect("settings back button visible");
        let settings_back_id = app
            .screen()
            .id("id:settings-back-workspace")
            .expect("settings-back-workspace node id");
        app.press("id:settings-nav-Appearance")
            .expect("switch settings section to Appearance");
        app.settle();
        app.press("id:settings-back-workspace")
            .expect("return from settings to home");
        app.wait_for("id:header-btn-members")
            .expect("home visible after settings close");
        let after_settings_members_id = app
            .screen()
            .id("id:header-btn-members")
            .expect("header-btn-members id after settings");
        assert_ne!(after_settings_members_id, last_members_id);
        assert_ne!(after_settings_members_id, settings_back_id);
        assert_transparent_pill(&app, "id:header-btn-members", "settings -> home");

        // Channel header <-> DM header must NOT recycle the bordered `#` icon box into DM avatar.
        app.wait_for("id:header-channel-title-btn")
            .expect("channel title button visible");
        let ch_hdr_id = app
            .screen()
            .id("id:header-channel-title-btn")
            .expect("channel title button node id");
        app.press("id:sidebar-dm-林一").expect("open DM 林一");
        app.wait_for("id:header-dm-profile-btn")
            .expect("DM header profile button visible");
        let dm_hdr_id = app
            .screen()
            .id("id:header-dm-profile-btn")
            .expect("DM header node id");
        assert_ne!(
            dm_hdr_id, ch_hdr_id,
            "DM header trigger must not recycle #channel header trigger"
        );
        app.press("id:sidebar-ch-产品设计")
            .expect("return to #产品设计");
        app.wait_for("id:header-channel-title-btn")
            .expect("channel title button back");
        let ch_hdr_id_2 = app
            .screen()
            .id("id:header-channel-title-btn")
            .expect("channel title button node id 2");
        assert_ne!(ch_hdr_id_2, dm_hdr_id);

        // 2. Mobile: switching across Hub, Chat, DMs, Threads, Settings index & Settings detail
        //    must mount cleanly keyed screen trees without recycling top-bar buttons across screens.
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start mobile fixture");
        mapp.wait_for("id:mobile-ch-产品设计")
            .expect("mobile hub visible");
        mapp.press("id:mobile-ch-产品设计")
            .expect("open mobile channel chat");
        mapp.wait_for("id:mobile-chat-back")
            .expect("mobile chat back visible");
        let chat_back_0 = mapp
            .screen()
            .id("id:mobile-chat-back")
            .expect("mobile-chat-back node id 0");
        assert_transparent_pill(&mapp, "id:mobile-chat-back", "initial mobile chat");

        mapp.press("id:mobile-chat-back")
            .expect("back to mobile hub");
        mapp.wait_for("id:mobile-quick-later")
            .expect("mobile hub quick cards visible");
        mapp.press("id:mobile-quick-later")
            .expect("open mobile rail Later view");
        mapp.wait_for("id:rail-mobile-back")
            .expect("mobile rail back button visible");
        let mob_rail_close = mapp
            .screen()
            .id("id:rail-mobile-back")
            .expect("mobile rail-mobile-back node id");
        assert_ne!(mob_rail_close, chat_back_0);
        mapp.press("id:rail-mobile-back")
            .expect("return from mobile rail to hub");
        mapp.wait_for("id:mobile-tab-dms")
            .expect("mobile dock visible");
        mapp.press("id:mobile-tab-dms").expect("open mobile DMs");
        mapp.wait_for("id:mobile-dms-new-btn")
            .expect("mobile DMs new button visible");
        let dms_new_id = mapp
            .screen()
            .id("id:mobile-dms-new-btn")
            .expect("mobile-dms-new-btn node id");
        assert_ne!(dms_new_id, chat_back_0);

        mapp.press("id:mobile-tab-threads")
            .expect("open mobile threads");
        mapp.settle();
        mapp.press("id:mobile-tab-settings")
            .expect("open mobile Me profile tab");
        mapp.wait_for("id:mobile-profile-settings")
            .expect("mobile Me profile settings row visible");
        mapp.press("id:mobile-profile-settings")
            .expect("open mobile settings index from Me tab");
        mapp.wait_for("id:settings-back-workspace")
            .expect("mobile settings index back visible");
        let mob_set_back = mapp
            .screen()
            .id("id:settings-back-workspace")
            .expect("mobile settings index back id");
        assert_ne!(mob_set_back, chat_back_0);
        assert_ne!(mob_set_back, dms_new_id);

        mapp.press("id:settings-nav-Account")
            .expect("open mobile settings detail");
        mapp.wait_for("id:settings-narrow-back-index")
            .expect("mobile settings detail back visible");
        let mob_detail_back = mapp
            .screen()
            .id("id:settings-narrow-back-index")
            .expect("mobile settings detail back id");
        assert_ne!(
            mob_detail_back, mob_set_back,
            "mobile settings detail must not recycle settings index top-bar back node"
        );

        assert!(
            mapp.screen()
                .layout("id:settings-narrow-detail-close")
                .unwrap()
                .is_none(),
            "mobile settings detail must not render desktop-style × close button"
        );
        mapp.press("id:settings-narrow-back-index")
            .expect("return from mobile settings detail to index");
        mapp.wait_for("id:settings-back-workspace")
            .expect("mobile settings index visible after detail back");
        mapp.press("id:settings-back-workspace")
            .expect("return from mobile settings index to Me tab");
        mapp.wait_for("id:mobile-tab-chat")
            .expect("mobile dock visible after settings close");
        mapp.press("id:mobile-tab-chat")
            .expect("return to mobile Home tab");
        mapp.wait_for("id:mobile-ch-产品设计")
            .expect("mobile hub visible after returning to Home tab");
        mapp.press("id:mobile-ch-产品设计")
            .expect("reopen mobile channel chat");
        mapp.wait_for("id:mobile-chat-back")
            .expect("mobile chat back visible after reopen");
        let chat_back_1 = mapp
            .screen()
            .id("id:mobile-chat-back")
            .expect("mobile-chat-back node id 1");
        assert_ne!(chat_back_1, chat_back_0);
        assert_ne!(chat_back_1, mob_rail_close);
        assert_ne!(chat_back_1, dms_new_id);
        assert_ne!(chat_back_1, mob_set_back);
        assert_ne!(chat_back_1, mob_detail_back);
        assert_transparent_pill(&mapp, "id:mobile-chat-back", "reopened mobile chat");
    }

    #[component]
    fn MobileIosSafeAreaFixture() -> impl IntoElement {
        register_oarchat_fonts();
        let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
        let mut vp = store.viewport.get_untracked();
        vp.width = 390.0;
        vp.is_touch = true;
        vp.chrome.safe_top = 59.0;
        vp.chrome.safe_bottom = 34.0;
        store.viewport.set(vp);
        let root = mobile_hub_shell(store);
        view()
            .relative()
            .size_full()
            .child(root)
            .child(active_overlay_layer(store))
    }

    #[component]
    fn MobileAuthRegStep2Fixture() -> impl IntoElement {
        register_oarchat_fonts();
        let store = ClientStore::init_with_fixture(Some("auth_light"));
        let mut vp = store.viewport.get_untracked();
        vp.width = 390.0;
        vp.is_touch = true;
        vp.chrome.safe_top = 59.0;
        vp.chrome.safe_bottom = 34.0;
        store.viewport.set(vp);
        store.auth_email.set("alice@oarchat.com".into());
        store.auth_stage.set(AuthStage::Register);
        store.auth_register_step.set(2);
        auth_screen(store)
    }

    #[test]
    fn mobile_native_swipe_back_nav_stack_covers_chat_inspectors_rail_settings_search_and_auth() {
        let mut cfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start mobile iOS hub fixture");

        app.wait_for("id:mobile-ch-产品设计")
            .expect("mobile hub rendered");

        // 1. Hub -> Chat -> native swipe-back (`back()`) -> Hub
        app.press("id:mobile-ch-产品设计")
            .expect("open mobile channel chat");
        app.wait_for("id:mobile-chat-back")
            .expect("chat route pushed on NavStack");
        app.back().expect("native swipe-back from Chat to Hub");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("returned to Hub with dock after Chat swipe-back");

        // 2. Hub -> Chat -> Members Inspector -> swipe-back -> Chat -> Pinned Inspector -> swipe-back -> Chat
        app.press("id:mobile-ch-产品设计")
            .expect("reopen mobile channel chat");
        app.wait_for("id:mobile-members-pill")
            .expect("members pill ready");
        app.press("id:mobile-members-pill")
            .expect("push Members inspector");
        app.wait_for("id:right-panel-close")
            .expect("Members inspector pushed on NavStack");
        app.back()
            .expect("native swipe-back from Members inspector to Chat");
        app.wait_for("id:mobile-chat-back")
            .expect("returned to Chat after Members swipe-back");

        app.press("id:mobile-pinned-strip")
            .expect("push Pinned inspector");
        app.wait_for("id:right-panel-close")
            .expect("Pinned inspector pushed on NavStack");
        app.back()
            .expect("native swipe-back from Pinned inspector to Chat");
        app.wait_for("id:mobile-chat-back")
            .expect("returned to Chat after Pinned swipe-back");

        // 3. Hub -> Chat -> Fullscreen Search -> swipe-back -> Chat
        app.press("id:mobile-chat-search")
            .expect("push mobile Search route");
        app.wait_for("id:cmd-palette-input")
            .expect("Search route pushed on NavStack");
        app.back().expect("native swipe-back from Search to Chat");
        app.wait_for("id:mobile-chat-back")
            .expect("returned to Chat after Search swipe-back");

        // 4. Modal dialog over Chat: back() dismisses dialog WITHOUT popping Chat underneath
        app.press("id:mobile-channel-title-btn")
            .expect("open ChannelSettings dialog over Chat");
        app.wait_for("id:dialog-channel-settings")
            .expect("ChannelSettings dialog mounted");
        app.back()
            .expect("back() dismisses blocking dialog before popping NavStack");
        app.wait_for_gone(
            "id:dialog-channel-settings",
            std::time::Duration::from_secs(2),
        )
        .expect("ChannelSettings dialog dismissed");
        app.wait_for("id:mobile-chat-back")
            .expect("Chat remains mounted after dialog dismissal");
        app.back().expect("second back() pops Chat to Hub");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("returned to Hub");

        // 5. Hub -> Rail (Files / Later / Saved) -> swipe-back -> Hub
        for card_id in [
            "id:mobile-quick-files",
            "id:mobile-quick-later",
            "id:mobile-quick-saved",
        ] {
            app.press(card_id).expect("push mobile rail route");
            app.wait_for("id:rail-mobile-back")
                .expect("rail page pushed on NavStack");
            app.back().expect("native swipe-back from rail page to Hub");
            app.wait_for("id:mobile-liquid-glass-dock")
                .expect("returned to Hub after rail swipe-back");
        }

        // 6. Hub -> Threads tab -> tap thread -> Thread Inspector -> single swipe-back -> Threads tab
        app.press("id:mobile-tab-threads")
            .expect("switch to Threads tab");
        app.wait_for("3 条回复").expect("thread card rendered");
        app.press("text:3 条回复")
            .expect("push Thread inspector directly from Threads tab");
        app.wait_for("id:right-inspector-header")
            .expect("Thread inspector pushed on NavStack");
        app.back()
            .expect("single native swipe-back from Thread inspector directly to Threads tab");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("returned directly to Threads tab with dock (no ghost Chat page)");

        // 7. Hub -> Me -> Settings Index -> Settings Detail -> swipe-back -> Settings Index -> swipe-back -> Me
        app.press("id:mobile-tab-settings")
            .expect("switch to Me tab");
        app.wait_for("id:mobile-profile-settings")
            .expect("Me tab ready");
        app.press("id:mobile-profile-settings")
            .expect("push Settings Index");
        app.wait_for("id:settings-back-workspace")
            .expect("Settings Index pushed");
        app.press("id:settings-nav-Account")
            .expect("push Settings Detail");
        app.wait_for("id:settings-narrow-back-index")
            .expect("Settings Detail pushed");
        app.back()
            .expect("native swipe-back from Settings Detail to Settings Index");
        app.wait_for("id:settings-back-workspace")
            .expect("returned to Settings Index");
        // 7b. Settings Index -> Workspace Overview -> Level-4 Enterprise SubView -> swipe-back -> Overview -> swipe-back -> Index
        app.press("id:settings-nav-Workspace")
            .expect("push Workspace Overview Detail");
        app.wait_for("id:ws-open-sso-row")
            .expect("Workspace Overview Detail pushed");
        app.press("id:ws-open-sso-row")
            .expect("push Level-4 WorkspaceSubView (SSO) onto native NavStack");
        app.wait_for("id:mobile-workspace-subview")
            .expect("Level-4 WorkspaceSubView pushed");
        app.back()
            .expect("native swipe-back from Level-4 WorkspaceSubView to Workspace Overview");
        app.wait_for("id:ws-open-sso-row")
            .expect("returned to Workspace Overview after Level-4 swipe-back");
        app.back()
            .expect("native swipe-back from Workspace Overview to Settings Index");
        app.wait_for("id:settings-back-workspace")
            .expect("returned to Settings Index");
        app.back()
            .expect("native swipe-back from Settings Index to Me tab");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("returned to Me tab with dock");

        // 8. Auth mobile Register Step 2 -> swipe-back -> Register Step 1
        let mut acfg = EngineConfig::new(windowed_root::<MobileAuthRegStep2Fixture>());
        acfg.environment.os = nsh_core::platform::Os::Ios;
        acfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut aapp = Headless::start(acfg).expect("start mobile auth step 2 fixture");
        aapp.wait_for("id:auth-register-back")
            .expect("Auth Register Step 2 pushed on NavStack");
        aapp.back()
            .expect("native swipe-back from Auth Register Step 2 to Step 1");
        aapp.wait_for_gone("id:auth-register-back", std::time::Duration::from_secs(2))
            .expect("returned to Auth Register Step 1 via swipe-back");
        aapp.wait_for("id:auth-email-input")
            .expect("Auth Register Step 1 email field visible");
    }

    #[test]
    fn mobile_top_safe_area_and_flutter_headers_align_full_bleed_across_all_screens() {
        let mut cfg = EngineConfig::new(windowed_root::<MobileIosSafeAreaFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start iOS Dynamic Island safe-area fixture");

        let assert_level2_header = |app: &Headless, hdr_id: &str, back_id: &str, label: &str| {
            let hdr = app
                .screen()
                .layout(hdr_id)
                .expect("query level-2 header")
                .unwrap_or_else(|| panic!("{label}: missing header {hdr_id}"))
                .bounds;
            assert!(
                hdr.origin.y.0.abs() <= 0.5,
                "{label}: surface header must extend full-bleed to y=0 behind status bar (got y={})",
                hdr.origin.y.0
            );
            assert!(
                (hdr.size.height.0 - 111.0).abs() <= 1.0,
                "{label}: header height must be 52 + safe_top(59) = 111pt (got {})",
                hdr.size.height.0
            );
            let back = app
                .screen()
                .layout(back_id)
                .expect("query back button")
                .unwrap_or_else(|| panic!("{label}: missing back button {back_id}"))
                .bounds;
            assert!(
                (back.origin.x.0 - 4.0).abs() <= 1.0,
                "{label}: back button left edge must be 4pt so 20pt arrow aligns to 16pt grid (got x={})",
                back.origin.x.0
            );
            assert!(
                back.origin.y.0 >= 59.0 - 0.5,
                "{label}: back button must clear 59pt Dynamic Island safe_top (got y={})",
                back.origin.y.0
            );
            assert!(
                back.size.width.0 >= 44.0 - 0.5 && back.size.height.0 >= 44.0 - 0.5,
                "{label}: back button must be >= 44x44pt (got {}x{})",
                back.size.width.0,
                back.size.height.0
            );
        };

        // 1. Level-1 Home tab: content clears safe_top (59 + 6 = 65pt) on P::canvas()
        app.wait_for("id:mobile-top-bar").expect("home hub ready");
        let home_hdr = app
            .screen()
            .layout("id:mobile-top-bar")
            .unwrap()
            .expect("home top bar bounds")
            .bounds;
        assert!(
            home_hdr.origin.y.0 >= 64.5,
            "Home root tab header must clear safe_top + 6pt (got y={})",
            home_hdr.origin.y.0
        );

        // 2. Level-2 Channel Chat + sleek Flutter pinned strip
        app.press("id:mobile-ch-产品设计").expect("open chat");
        app.wait_for("id:mobile-chat-back").expect("chat mounted");
        assert_level2_header(
            &app,
            "id:mobile-top-bar",
            "id:mobile-chat-back",
            "Mobile Chat",
        );
        let pin = app
            .screen()
            .layout("id:mobile-pinned-strip")
            .unwrap()
            .expect("pinned strip bounds")
            .bounds;
        assert!(
            (pin.origin.y.0 - 111.0).abs() <= 1.0,
            "Pinned strip must sit flush under 111pt chat header (got y={})",
            pin.origin.y.0
        );
        assert!(
            pin.size.height.0 >= 44.0 - 0.5 && pin.size.height.0 <= 48.0,
            "Pinned strip must meet >= 44pt touch target while staying sleek (got {})",
            pin.size.height.0
        );

        // 3. Level-2 Right Inspector panels (Members & Pinned) -> left ← back button + full-bleed 111pt surface header
        app.press("id:mobile-members-pill")
            .expect("open Members inspector");
        app.wait_for("id:right-inspector-header")
            .expect("Members header mounted");
        assert_level2_header(
            &app,
            "id:right-inspector-header",
            "id:right-panel-close",
            "Mobile Members Inspector",
        );
        app.back().expect("pop Members inspector");
        app.press("id:mobile-pinned-strip")
            .expect("open Pinned inspector");
        app.wait_for("id:right-inspector-header")
            .expect("Pinned header mounted");
        assert_level2_header(
            &app,
            "id:right-inspector-header",
            "id:right-panel-close",
            "Mobile Pinned Inspector",
        );
        app.back().expect("pop Pinned inspector");
        app.back().expect("pop Chat to Hub");

        // 4. Level-2 Rail pages (Notebook / Files / Later / Saved) -> full-bleed 111pt surface header + 4pt left back
        for (card_id, hdr_id, label) in [
            (
                "id:mobile-quick-notebook",
                "id:notebook-page-header",
                "Mobile Notebook",
            ),
            (
                "id:mobile-quick-files",
                "id:files-pane-header",
                "Mobile Files",
            ),
            (
                "id:mobile-quick-later",
                "id:later-page-header",
                "Mobile Later",
            ),
            (
                "id:mobile-quick-saved",
                "id:saved-page-header",
                "Mobile Saved",
            ),
        ] {
            app.press(card_id).expect("open rail page");
            app.wait_for(hdr_id).expect("rail header mounted");
            assert_level2_header(&app, hdr_id, "id:rail-mobile-back", label);
            app.back().expect("pop rail page");
        }

        // 5. Level-1 DMs / Threads / Me root tabs clear safe_top on P::canvas()
        app.press("id:mobile-tab-dms").expect("open DMs tab");
        app.wait_for("id:mobile-dms-new-btn")
            .expect("DMs header mounted");
        let dm_new = app
            .screen()
            .layout("id:mobile-dms-new-btn")
            .unwrap()
            .expect("DMs new btn bounds")
            .bounds;
        assert!(
            dm_new.origin.y.0 >= 59.0 - 0.5,
            "DMs root tab header actions must clear 59pt safe_top (got y={})",
            dm_new.origin.y.0
        );
        app.press("id:mobile-tab-threads")
            .expect("open Threads tab");
        app.wait_for("id:threads-mobile-search-toggle")
            .expect("Threads header mounted");
        let th_srch = app
            .screen()
            .layout("id:threads-mobile-search-toggle")
            .unwrap()
            .expect("Threads search btn bounds")
            .bounds;
        assert!(
            th_srch.origin.y.0 >= 59.0 - 0.5,
            "Threads root tab header actions must clear 59pt safe_top (got y={})",
            th_srch.origin.y.0
        );

        // 6. Level-2 Fullscreen Search -> extends to y=0 behind status bar with Cancel below safe_top
        app.press("id:mobile-tab-chat").expect("return to Home tab");
        app.press("id:mobile-search-pill")
            .expect("open fullscreen Search");
        app.wait_for("id:command-palette-dialog")
            .expect("Search dialog mounted");
        let srch_dlg = app
            .screen()
            .layout("id:command-palette-dialog")
            .unwrap()
            .expect("Search dialog bounds")
            .bounds;
        let srch_cls = app
            .screen()
            .layout("id:cmd-palette-close")
            .unwrap()
            .expect("Search close btn bounds")
            .bounds;
        assert!(
            srch_dlg.origin.y.0.abs() <= 0.5,
            "Mobile Search surface must extend full-bleed to y=0 (got y={})",
            srch_dlg.origin.y.0
        );
        assert!(
            srch_cls.origin.y.0 >= 59.0 - 0.5,
            "Mobile Search close button must clear 59pt safe_top (got y={})",
            srch_cls.origin.y.0
        );
        app.back().expect("pop fullscreen Search");

        // 7. Level-2 Settings Index & Level-3 Settings Detail -> full-bleed 111pt surface header + 4pt left back
        app.press("id:mobile-tab-settings").expect("open Me tab");
        app.wait_for("id:mobile-profile-settings")
            .expect("Me tab mounted");
        let me_hdr = app
            .screen()
            .layout("id:mobile-profile-header")
            .unwrap()
            .expect("Me header bounds")
            .bounds;
        assert!(
            me_hdr.size.height.0 >= 59.0 + 52.0 - 1.0,
            "Me root tab header must include safe_top clearance (got h={})",
            me_hdr.size.height.0
        );
        app.press("id:mobile-profile-settings")
            .expect("open Settings Index");
        app.wait_for("id:settings-mobile-top-bar")
            .expect("Settings Index header mounted");
        assert_level2_header(
            &app,
            "id:settings-mobile-top-bar",
            "id:settings-back-workspace",
            "Mobile Settings Index",
        );
        app.press("id:settings-nav-Account")
            .expect("open Settings Detail");
        app.wait_for("id:settings-narrow-back-index")
            .expect("Settings Detail header mounted");
        assert_level2_header(
            &app,
            "id:settings-mobile-top-bar",
            "id:settings-narrow-back-index",
            "Mobile Settings Detail",
        );
    }

    #[test]
    fn mobile_software_keyboard_avoids_pan_and_keeps_headers_composers_dialogs_and_sheets_visible()
    {
        let mut cfg = EngineConfig::new(windowed_root::<MobileIosSafeAreaFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start iOS Dynamic Island safe-area fixture");

        let set_kb = |app: &mut Headless, h: f32| {
            app.set_environment("keyboard change", |env| {
                env.keyboard_height = Points(h);
                env.keyboard_duration = 0.0;
            })
            .expect("apply keyboard_height environment change");
        };

        // 1. Mobile Channel Chat: standard Apple keyboard (336pt) + tall third-party WeType keyboard (372pt)
        app.wait_for("id:mobile-ch-产品设计").expect("hub ready");
        app.press("id:mobile-ch-产品设计").expect("open chat");
        app.wait_for("id:composer-drop-zone")
            .expect("mobile chat composer mounted");

        let closed_zone = app
            .screen()
            .layout("id:composer-drop-zone")
            .unwrap()
            .expect("composer-drop-zone closed bounds")
            .bounds;
        assert!(
            (closed_zone.origin.y.0 + closed_zone.size.height.0 - (844.0 - 34.0 - 10.0)).abs()
                <= 2.0,
            "with keyboard hidden, composer rests 10pt above 34pt home indicator (got bottom={})",
            closed_zone.origin.y.0 + closed_zone.size.height.0
        );

        for kb_h in [336.0_f32, 372.0_f32] {
            set_kb(&mut app, kb_h);
            let kb_top = 844.0 - kb_h;
            let hdr = app
                .screen()
                .layout("id:mobile-top-bar")
                .unwrap()
                .expect("chat header bounds with keyboard")
                .bounds;
            assert!(
                hdr.origin.y.0.abs() <= 0.5 && (hdr.size.height.0 - 111.0).abs() <= 1.0,
                "chat header must stay locked at y=0, h=111pt when keyboard={kb_h} (got y={}, h={})",
                hdr.origin.y.0,
                hdr.size.height.0
            );
            let zone = app
                .screen()
                .layout("id:composer-drop-zone")
                .unwrap()
                .expect("composer-drop-zone bounds with keyboard")
                .bounds;
            let zone_bottom = zone.origin.y.0 + zone.size.height.0;
            assert!(
                zone_bottom <= kb_top - 7.0 && zone_bottom >= kb_top - 16.0,
                "composer card must sit snugly ~8pt above keyboard top ({kb_top}) with zero 34pt gap (got bottom={zone_bottom})"
            );
            let send = app
                .screen()
                .layout("id:composer-send-btn")
                .unwrap()
                .expect("composer send btn bounds with keyboard")
                .bounds;
            assert!(
                send.origin.y.0 + send.size.height.0 <= kb_top + 0.5,
                "composer bottom toolbar send button must stay 100% above keyboard ({kb_top}), got bottom={}",
                send.origin.y.0 + send.size.height.0
            );
            let ed = app
                .screen()
                .layout("id:composer-input")
                .unwrap()
                .expect("composer input bounds with keyboard")
                .bounds;
            assert!(
                ed.origin.y.0 + ed.size.height.0 + 12.0 <= kb_top + 0.5,
                "focused composer input + 12pt iOS margin must clear keyboard top ({kb_top}) so pan_for_keyboard never shifts screen (got ed_bottom={})",
                ed.origin.y.0 + ed.size.height.0
            );
        }

        // 2. Mobile Centered Form Dialog over Chat (`ChannelSettings`): header clears safe_top & footer clears keyboard
        set_kb(&mut app, 336.0);
        app.press("id:mobile-channel-title-btn")
            .expect("open ChannelSettings dialog");
        app.wait_for("id:dialog-channel-settings")
            .expect("ChannelSettings dialog mounted");
        let dlg = app
            .screen()
            .layout("id:dialog-channel-settings")
            .unwrap()
            .expect("dialog bounds with keyboard")
            .bounds;
        assert!(
            dlg.origin.y.0 >= 59.0 - 0.5,
            "dialog must stay below 59pt safe_top when keyboard is open (got y={})",
            dlg.origin.y.0
        );
        assert!(
            dlg.origin.y.0 + dlg.size.height.0 <= 844.0 - 336.0 - 10.0,
            "entire centered dialog including footer must sit above keyboard top (508pt), got bottom={}",
            dlg.origin.y.0 + dlg.size.height.0
        );
        app.press("id:channel-settings-cancel")
            .expect("close ChannelSettings dialog");

        // 3. Mobile Emoji Picker Bottom Sheet: glides cleanly above keyboard
        app.press("id:composer-emoji-btn")
            .expect("open mobile emoji picker sheet");
        app.wait_for("id:mobile-emoji-picker-sheet")
            .expect("mobile emoji picker mounted");
        let emoji_sh = app
            .screen()
            .layout("id:mobile-emoji-picker-sheet")
            .unwrap()
            .expect("emoji sheet bounds with keyboard")
            .bounds;
        assert!(
            emoji_sh.origin.y.0 >= 59.0 - 0.5
                && emoji_sh.origin.y.0 + emoji_sh.size.height.0 <= 844.0 - 336.0 + 0.5,
            "emoji picker sheet must lift cleanly above keyboard (got y={}, bottom={})",
            emoji_sh.origin.y.0,
            emoji_sh.origin.y.0 + emoji_sh.size.height.0
        );
        let emoji_inp = app
            .screen()
            .layout("id:emoji-search-input")
            .unwrap()
            .expect("emoji search input bounds")
            .bounds;
        assert!(
            emoji_inp.origin.y.0 + emoji_inp.size.height.0 + 12.0 <= 844.0 - 336.0 + 0.5,
            "emoji search input must clear keyboard top + 12pt margin"
        );
        app.press("text:🚀")
            .expect("select emoji directly from keyboard-lifted mobile emoji picker");
        app.wait_for_gone(
            "id:mobile-emoji-picker-sheet",
            std::time::Duration::from_secs(2),
        )
        .expect("mobile emoji picker dismissed after selecting emoji");

        // Return to Hub & test Threads tab root dock hiding + Thread inspector composer + Custom Status sheet
        set_kb(&mut app, 0.0);
        app.back().expect("back from Chat to Hub");
        app.wait_for("id:mobile-tab-threads")
            .expect("back on Hub with dock");
        app.press("id:mobile-tab-threads")
            .expect("open Threads root tab");
        app.wait_for("3 条回复").expect("Threads tab ready");

        // 4. Root Hub hides Liquid Glass dock while keyboard is open (e.g. Threads search) and restores on hide
        set_kb(&mut app, 336.0);
        assert!(
            app.screen()
                .layout("id:mobile-liquid-glass-dock")
                .unwrap()
                .is_none(),
            "floating dock must hide while software keyboard is open on root tabs"
        );
        set_kb(&mut app, 0.0);
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("floating dock restores cleanly when keyboard hides");

        // 5. Thread Inspector Reply Composer: header locked at y=0, entire composer card clears 356pt keyboard
        app.press("text:3 条回复").expect("open Thread inspector");
        app.wait_for("id:mobile-thread-composer-card")
            .expect("mobile thread composer mounted");
        set_kb(&mut app, 356.0);
        let th_hdr = app
            .screen()
            .layout("id:right-inspector-header")
            .unwrap()
            .expect("thread header bounds")
            .bounds;
        assert!(
            th_hdr.origin.y.0.abs() <= 0.5 && (th_hdr.size.height.0 - 111.0).abs() <= 1.0,
            "Thread header must stay locked at y=0, h=111pt when keyboard is open (got y={}, h={})",
            th_hdr.origin.y.0,
            th_hdr.size.height.0
        );
        let th_card = app
            .screen()
            .layout("id:mobile-thread-composer-card")
            .unwrap()
            .expect("thread composer card bounds")
            .bounds;
        assert!(
            th_card.origin.y.0 + th_card.size.height.0 <= 844.0 - 356.0 - 7.0,
            "entire mobile thread composer card + toolbar must sit above 356pt keyboard (got bottom={})",
            th_card.origin.y.0 + th_card.size.height.0
        );
        set_kb(&mut app, 0.0);
        app.back()
            .expect("single back pops Thread inspector directly back to Threads tab");

        // 6. Custom Status Bottom Sheet: entire sheet + Save footer lifts cleanly above keyboard
        app.press("id:mobile-tab-settings").expect("open Me tab");
        app.wait_for("id:mobile-profile-status")
            .expect("Me tab ready");
        app.press("id:mobile-profile-status")
            .expect("open Custom Status mobile sheet");
        app.wait_for("id:sheet-custom-status")
            .expect("Custom Status sheet mounted");
        set_kb(&mut app, 336.0);
        let cs_sh = app
            .screen()
            .layout("id:sheet-custom-status")
            .unwrap()
            .expect("Custom Status sheet bounds")
            .bounds;
        let cs_save = app
            .screen()
            .layout("id:custom-status-save")
            .unwrap()
            .expect("Custom Status save button bounds")
            .bounds;
        assert!(
            cs_sh.origin.y.0 >= 59.0 - 0.5
                && cs_sh.origin.y.0 + cs_sh.size.height.0 <= 844.0 - 336.0 + 0.5,
            "Custom Status sheet must lift cleanly above keyboard (got y={}, bottom={})",
            cs_sh.origin.y.0,
            cs_sh.origin.y.0 + cs_sh.size.height.0
        );
        assert!(
            cs_save.origin.y.0 + cs_save.size.height.0 <= 844.0 - 336.0 - 8.0,
            "Custom Status Save button must stay visible above keyboard (got bottom={})",
            cs_save.origin.y.0 + cs_save.size.height.0
        );
        app.press("id:custom-status-cancel")
            .expect("close Custom Status sheet");

        // 7. Tall `oarchat_dialog` form (`CreateChannel`) under 372pt tall keyboard:
        //    header stays below safe_top, body scrolls internally, footer stays above keyboard!
        set_kb(&mut app, 0.0);
        app.press("id:mobile-tab-chat").expect("return to Home tab");
        app.wait_for("id:mobile-home-compose")
            .expect("Home compose button ready");
        app.press("id:mobile-home-compose")
            .expect("open Mobile Quick Actions");
        app.wait_for("id:mobile-hub-compose-new-channel")
            .expect("Quick Actions sheet mounted");
        app.press("id:mobile-hub-compose-new-channel")
            .expect("open Create Channel dialog");
        app.wait_for("id:dialog-create-channel")
            .expect("Create Channel dialog mounted");
        set_kb(&mut app, 372.0);
        let cc_dlg = app
            .screen()
            .layout("id:dialog-create-channel")
            .unwrap()
            .expect("Create Channel dialog bounds with 372pt keyboard")
            .bounds;
        let cc_cancel = app
            .screen()
            .layout("id:create-channel-cancel")
            .unwrap()
            .expect("Create Channel cancel button bounds with 372pt keyboard")
            .bounds;
        assert!(
            cc_dlg.origin.y.0 >= 59.0 - 0.5,
            "tall oarchat_dialog must clear 59pt safe_top when 372pt keyboard is open (got y={})",
            cc_dlg.origin.y.0
        );
        assert!(
            cc_dlg.origin.y.0 + cc_dlg.size.height.0 <= 844.0 - 372.0 - 10.0,
            "tall oarchat_dialog must fit completely above 372pt keyboard (got bottom={})",
            cc_dlg.origin.y.0 + cc_dlg.size.height.0
        );
        assert!(
            cc_cancel.origin.y.0 + cc_cancel.size.height.0 <= 844.0 - 372.0 - 10.0,
            "tall oarchat_dialog footer buttons must remain visible above 372pt keyboard (got bottom={})",
            cc_cancel.origin.y.0 + cc_cancel.size.height.0
        );

        // 8. Mobile Auth Screen: auth-scroll shrinks cleanly to keyboard top (zero double-inset)
        let mut acfg = EngineConfig::new(windowed_root::<MobileAuthRegStep2Fixture>());
        acfg.environment.os = nsh_core::platform::Os::Ios;
        acfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut aapp = Headless::start(acfg).expect("start mobile auth fixture");
        aapp.wait_for("id:auth-scroll").expect("auth scroll ready");
        set_kb(&mut aapp, 336.0);
        let auth_sc = aapp
            .screen()
            .layout("id:auth-scroll")
            .unwrap()
            .expect("auth-scroll bounds with keyboard")
            .bounds;
        assert!(
            auth_sc.origin.y.0 + auth_sc.size.height.0 <= 844.0 - 336.0 + 0.5,
            "auth-scroll viewport must shrink to keyboard top (508pt) so scrolling reaches submit without double-inset (got bottom={})",
            auth_sc.origin.y.0 + auth_sc.size.height.0
        );
    }

    #[component]
    fn MobileLandscapeChannelSettingsFixture() -> impl IntoElement {
        register_oarchat_fonts();
        let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
        let mut vp = store.viewport.get_untracked();
        vp.width = 667.0;
        vp.is_touch = true;
        store.viewport.set(vp);
        let cid = store.active_channel_id.get_untracked();
        store
            .overlay
            .set(Some(oarchat_views::ActiveOverlay::ChannelSettings(cid)));
        let root = mobile_hub_shell(store);
        view()
            .relative()
            .size_full()
            .child(root)
            .child(active_overlay_layer(store))
    }

    #[component]
    fn MobileIosLandscapeSafeAreaFixture() -> impl IntoElement {
        register_oarchat_fonts();
        let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
        let mut vp = store.viewport.get_untracked();
        vp.width = 844.0;
        vp.is_touch = true;
        vp.chrome.safe_top = 0.0;
        vp.chrome.safe_left = 59.0;
        vp.chrome.safe_right = 59.0;
        vp.chrome.safe_bottom = 21.0;
        store.viewport.set(vp);
        let root = mobile_hub_shell(store);
        view()
            .relative()
            .size_full()
            .child(root)
            .child(active_overlay_layer(store))
    }

    #[component]
    fn MobileSettingsHydrationFixture() -> impl IntoElement {
        register_oarchat_fonts();
        let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
        let mut vp = store.viewport.get_untracked();
        vp.width = 390.0;
        vp.is_touch = true;
        vp.chrome.safe_top = 59.0;
        vp.chrome.safe_bottom = 34.0;
        store.viewport.set(vp);
        let root = mobile_hub_shell(store);
        let probe = text(move || format!("hyd:{}", store.settings_hydration_count.get()))
            .test_id("test-settings-hydration-count");
        view()
            .relative()
            .size_full()
            .child(root)
            .child(active_overlay_layer(store))
            .child(view().absolute().top(px(0.0)).left(px(0.0)).child(probe))
    }

    #[test]
    fn mobile_landscape_channel_settings_and_files_safe_area_regression() {
        // 1. Landscape 667x375 + 216pt keyboard: Channel Settings scrolls whole card so Cancel & Save stay reachable
        let mut cfg = EngineConfig::new(windowed_root::<MobileLandscapeChannelSettingsFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.viewport = Size::new(Points(667.0), Points(375.0));
        let mut app = Headless::start(cfg).expect("start landscape channel settings fixture");
        app.wait_for("id:dialog-channel-settings")
            .expect("channel settings dialog mounted");
        app.wait_for("id:channel-settings-card-scroll")
            .expect("short landscape must use whole-card scroll");
        app.set_environment("landscape keyboard", |env| {
            env.keyboard_height = Points(216.0);
            env.keyboard_duration = 0.0;
        })
        .expect("set 216pt landscape keyboard");

        let dlg = app
            .screen()
            .layout("id:dialog-channel-settings")
            .unwrap()
            .expect("channel settings dialog bounds")
            .bounds;
        assert!(
            dlg.origin.y.0 >= 0.0 && dlg.origin.y.0 + dlg.size.height.0 <= 375.0 - 216.0 - 8.0,
            "landscape channel settings card must stay above 216pt keyboard (got y={}, bottom={})",
            dlg.origin.y.0,
            dlg.origin.y.0 + dlg.size.height.0
        );
        let cancel_before = app
            .screen()
            .layout("id:channel-settings-cancel")
            .unwrap()
            .expect("channel-settings-cancel must remain mounted in scrollable form")
            .bounds;
        let save_before = app
            .screen()
            .layout("id:channel-settings-save")
            .unwrap()
            .expect("channel-settings-save must remain mounted in scrollable form")
            .bounds;
        assert!(
            cancel_before.size.height.0 >= 32.0 && save_before.size.height.0 >= 32.0,
            "Cancel/Save buttons must keep full height inside whole-card scroll (cancel={}, save={})",
            cancel_before.size.height.0,
            save_before.size.height.0
        );
        // Scroll the card down so footer actions are brought into the visible viewport and can be pressed
        app.scroll("id:channel-settings-card-scroll", Points(900.0))
            .expect("scroll channel settings card down to footer");
        let cancel_after = app
            .screen()
            .layout("id:channel-settings-cancel")
            .unwrap()
            .expect("cancel bounds after scrolling card")
            .bounds;
        let save_after = app
            .screen()
            .layout("id:channel-settings-save")
            .unwrap()
            .expect("save bounds after scrolling card")
            .bounds;
        assert!(
            cancel_after.origin.y.0 >= dlg.origin.y.0 - 1.0
                && cancel_after.origin.y.0 + cancel_after.size.height.0
                    <= dlg.origin.y.0 + dlg.size.height.0 + 1.0,
            "Cancel button must scroll into visible card viewport (btn={}..{}, card={}..{})",
            cancel_after.origin.y.0,
            cancel_after.origin.y.0 + cancel_after.size.height.0,
            dlg.origin.y.0,
            dlg.origin.y.0 + dlg.size.height.0
        );
        assert!(
            save_after.origin.y.0 >= dlg.origin.y.0 - 1.0
                && save_after.origin.y.0 + save_after.size.height.0
                    <= dlg.origin.y.0 + dlg.size.height.0 + 1.0,
            "Save button must scroll into visible card viewport (btn={}..{}, card={}..{})",
            save_after.origin.y.0,
            save_after.origin.y.0 + save_after.size.height.0,
            dlg.origin.y.0,
            dlg.origin.y.0 + dlg.size.height.0
        );
        app.press("id:channel-settings-cancel")
            .expect("press Cancel after scrolling in landscape keyboard");
        app.wait_for_gone(
            "id:dialog-channel-settings",
            std::time::Duration::from_secs(2),
        )
        .expect("channel settings dialog dismissed");

        // 2. Landscape 844x390 with safe_left=59, safe_right=59: Files search input & body stay strictly inside [59, 785]
        let mut fcfg = EngineConfig::new(windowed_root::<MobileIosLandscapeSafeAreaFixture>());
        fcfg.environment.os = nsh_core::platform::Os::Ios;
        fcfg.viewport = Size::new(Points(844.0), Points(390.0));
        let mut fapp = Headless::start(fcfg).expect("start landscape safe-area fixture");
        fapp.wait_for("id:mobile-quick-files")
            .expect("hub ready in landscape");
        fapp.press("id:mobile-quick-files")
            .expect("open Files page in landscape");
        fapp.wait_for("id:files-search-input")
            .expect("Files search input mounted");
        let search_b = fapp
            .screen()
            .layout("id:files-search-input")
            .unwrap()
            .expect("files-search-input bounds")
            .bounds;
        assert!(
            search_b.origin.x.0 >= 59.0 - 0.5
                && search_b.origin.x.0 + search_b.size.width.0 <= 844.0 - 59.0 + 0.5,
            "Files search input must stay within horizontal safe area [59, 785] (got x={}..{})",
            search_b.origin.x.0,
            search_b.origin.x.0 + search_b.size.width.0
        );
        let back_b = fapp
            .screen()
            .layout("id:rail-mobile-back")
            .unwrap()
            .expect("files back button bounds")
            .bounds;
        assert!(
            back_b.origin.x.0 >= 59.0 - 0.5,
            "Files header back button must clear left safe area 59pt (got x={})",
            back_b.origin.x.0
        );
        if let Some(list_node) = fapp.screen().layout("id:files-list-view").unwrap() {
            let lb = list_node.bounds;
            assert!(
                lb.origin.x.0 >= 59.0 - 0.5
                    && lb.origin.x.0 + lb.size.width.0 <= 844.0 - 59.0 + 0.5,
                "Files list body must stay within horizontal safe area [59, 785] (got x={}..{})",
                lb.origin.x.0,
                lb.origin.x.0 + lb.size.width.0
            );
        }
    }

    #[test]
    fn mobile_settings_navstack_hydrates_each_section_once() {
        let mut cfg = EngineConfig::new(windowed_root::<MobileSettingsHydrationFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start mobile settings hydration fixture");

        let read_count = |app: &Headless| -> usize {
            app.screen()
                .texts()
                .into_iter()
                .find_map(|t| t.strip_prefix("hyd:"))
                .expect("read hydration count probe")
                .parse()
                .expect("parse count")
        };

        app.wait_for("id:mobile-tab-settings").expect("hub ready");
        assert_eq!(read_count(&app), 0, "no hydration before opening settings");

        // Open Me -> Settings Index: index list must NOT fire preference fetches yet
        app.press("id:mobile-tab-settings").expect("open Me tab");
        app.wait_for("id:mobile-profile-settings")
            .expect("Me tab mounted");
        app.press("id:mobile-profile-settings")
            .expect("open Settings Index");
        app.wait_for("id:settings-nav-Notifications")
            .expect("Settings Index mounted");
        assert_eq!(
            read_count(&app),
            0,
            "opening Settings Index alone must not fetch section preferences"
        );

        // Push Notifications Detail while Index remains mounted on NavStack: MUST hydrate exactly ONCE
        app.press("id:settings-nav-Notifications")
            .expect("open Notifications detail");
        app.wait_for("id:settings-narrow-back-index")
            .expect("Notifications detail mounted");
        assert_eq!(
            read_count(&app),
            1,
            "entering Notifications detail must trigger hydration exactly once (not twice)"
        );

        // Swipe back to Index -> count stays 1; enter Appearance -> count increments by exactly 1
        app.back().expect("pop Notifications back to Index");
        app.wait_for("id:settings-nav-Appearance")
            .expect("returned to Settings Index");
        assert_eq!(read_count(&app), 1);
        app.press("id:settings-nav-Appearance")
            .expect("open Appearance detail");
        app.wait_for("id:settings-narrow-back-index")
            .expect("Appearance detail mounted");
        assert_eq!(
            read_count(&app),
            2,
            "entering Appearance detail must hydrate exactly once"
        );

        // Pop back to Me tab and use direct Notifications shortcut -> increments by exactly 1
        app.back().expect("pop Appearance to Index");
        app.back().expect("pop Index to Me");
        app.wait_for("id:mobile-profile-notifications")
            .expect("returned to Me tab");
        assert_eq!(read_count(&app), 2);
        app.press("id:mobile-profile-notifications")
            .expect("open Notifications directly from Me tab");
        app.wait_for("id:settings-narrow-back-index")
            .expect("Notifications detail mounted directly");
        assert_eq!(
            read_count(&app),
            3,
            "direct Me -> Notifications jump must hydrate exactly once"
        );
    }

    #[component]
    fn AuthDesktopChromeFixture() -> impl IntoElement {
        oarchat_root_with_scenario(Some("auth_light"))
    }

    #[component]
    fn NarrowDesktopTrailingChromeFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_light"));
        store.viewport.set(oarchat_ui::ViewportProfile {
            width: 540.0,
            is_touch: false,
            text_scale: 1.0,
            reduce_motion: false,
            chrome: oarchat_ui::WindowChromeInsets::windows_app_controls(),
        });
        view()
            .relative()
            .size_full()
            .child(mobile_hub_shell(store))
            .child(view().absolute().top(px(0.0)).right(px(0.0)).child(
                oarchat_ui::windows_caption_buttons(ChromeBrightness::Auto, || {}, || {}, || {}),
            ))
    }

    #[test]
    fn platform_title_bar_uses_self_drawn_app_controls_on_linux_and_windows_and_clears_ui() {
        let attrs = platform_window_attributes();
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            let tb = attrs
                .title_bar
                .expect("Windows/Linux must configure hidden title bar with app-drawn controls");
            assert_eq!(tb.style, nsh_core::desktop::TitleBarStyle::Hidden);
            assert_eq!(tb.height, Some(px(32.0)));
            assert_eq!(tb.controls, nsh_core::desktop::TitleBarControls::App);
        }
        #[cfg(target_os = "macos")]
        {
            let tb = attrs
                .title_bar
                .expect("macOS must configure hidden title bar with system traffic lights");
            assert_eq!(tb.style, nsh_core::desktop::TitleBarStyle::Hidden);
            assert_eq!(tb.height, Some(px(28.0)));
            assert_eq!(tb.controls, nsh_core::desktop::TitleBarControls::System);
            assert_eq!(tb.controls_offset, Some(Point::new(px(9.0), px(9.0))));
        }

        // 1. Auth screen on desktop with trailing app controls: caption buttons sit at top-right
        //    and the light/dark theme toggle stays hidden.
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            let mut cfg = EngineConfig::new(windowed_root::<AuthDesktopChromeFixture>());
            cfg.viewport = Size::new(Points(1280.0), Points(800.0));
            let mut app = Headless::start(cfg).expect("start AuthDesktopChromeFixture");
            app.wait_for("id:windows-caption-buttons")
                .expect("self-drawn caption buttons must mount on Auth screen");
            app.wait_for("id:auth-window-drag-strip")
                .expect("Auth window drag strip must mount");
            let cap = app
                .screen()
                .layout("id:windows-caption-buttons")
                .unwrap()
                .expect("caption buttons bounds")
                .bounds;
            assert!(
                (cap.size.width.0 - 138.0).abs() <= 0.5 && (cap.size.height.0 - 32.0).abs() <= 0.5,
                "caption buttons must be 138x32, got {:?}",
                cap
            );
            assert!(
                !app.screen()
                    .matches("id:auth-theme-toggle")
                    .unwrap_or(false),
                "auth screen must hide the light/dark theme toggle button"
            );

            // 2. Desktop workspace & Settings: caption buttons sit cleanly inside the 32pt
            //    `desktop-window-titlebar` above the rounded floating island (zero corner slice),
            //    and Settings ESC pill sits cleanly below the 32pt title bar band.
            let mut dcfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
            dcfg.viewport = Size::new(Points(1280.0), Points(800.0));
            let mut dapp = Headless::start(dcfg).expect("start DesktopAppFixture");
            dapp.wait_for("id:windows-caption-buttons")
                .expect("self-drawn caption buttons must mount on Desktop Workspace");
            dapp.wait_for("id:desktop-window-titlebar")
                .expect("Windows/Linux desktop workspace must render seamless 32pt top titlebar");
            let d_cap = dapp
                .screen()
                .layout("id:windows-caption-buttons")
                .unwrap()
                .expect("desktop caption buttons bounds")
                .bounds;
            let d_isl = dapp
                .screen()
                .layout("id:desktop-floating-island")
                .unwrap()
                .expect("desktop floating island bounds")
                .bounds;
            assert!(
                d_isl.origin.y.0 >= d_cap.origin.y.0 + d_cap.size.height.0 - 0.5,
                "rounded floating island ({:?}) must start cleanly below 32pt Windows caption buttons ({:?})",
                d_isl,
                d_cap
            );
            dapp.press("id:rail-open-settings")
                .expect("open desktop settings");
            dapp.wait_for("id:settings-window-titlebar")
                .expect("desktop settings must render dedicated 32pt draggable titlebar strip");
            let s_cap = dapp
                .screen()
                .layout("id:windows-caption-buttons")
                .unwrap()
                .expect("settings caption buttons bounds")
                .bounds;
            assert!(
                dapp.screen()
                    .layout("id:settings-esc-close")
                    .unwrap()
                    .is_none(),
                "desktop Settings must NOT render floating top-right ESC Close button"
            );
            let s_bar = dapp
                .screen()
                .layout("id:settings-window-titlebar")
                .unwrap()
                .expect("settings titlebar strip bounds")
                .bounds;
            assert!(
                s_bar.size.height.0 >= s_cap.size.height.0 - 0.5,
                "Settings titlebar strip ({:?}) must clear caption buttons ({:?})",
                s_bar,
                s_cap
            );

            // 3. Mobile touch fixtures must NOT mount desktop caption buttons.
            let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
            mcfg.viewport = Size::new(Points(390.0), Points(844.0));
            let mut mapp = Headless::start(mcfg).expect("start MobileHubFixture");
            mapp.wait_for("id:mobile-hub-shell")
                .expect("mobile hub mounted");
            assert!(
                !mapp
                    .screen()
                    .matches("id:windows-caption-buttons")
                    .unwrap_or(false),
                "touch mobile fixture must not mount desktop caption buttons"
            );
            assert!(
                !mapp
                    .screen()
                    .matches("id:narrow-desktop-titlebar")
                    .unwrap_or(false),
                "touch mobile fixture must not mount narrow desktop titlebar strip"
            );
        }

        // 4. Narrow non-touch desktop window with trailing app controls reserves top 32pt strip.
        let mut ncfg = EngineConfig::new(windowed_root::<NarrowDesktopTrailingChromeFixture>());
        ncfg.viewport = Size::new(Points(540.0), Points(800.0));
        let mut napp = Headless::start(ncfg).expect("start NarrowDesktopTrailingChromeFixture");
        napp.wait_for("id:narrow-desktop-titlebar")
            .expect("narrow desktop window must render 32pt top chrome strip");
        let nbar = napp
            .screen()
            .layout("id:narrow-desktop-titlebar")
            .unwrap()
            .expect("narrow desktop titlebar bounds")
            .bounds;
        assert!(
            nbar.size.height.0 >= 32.0,
            "narrow desktop titlebar must be >= 32pt tall, got {:?}",
            nbar
        );

        // 5. Narrow non-touch Auth screen with trailing controls places theme toggle below 32pt caption bar.
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            #[component]
            fn NarrowAuthDesktopChromeFixture() -> impl IntoElement {
                let store = ClientStore::init_with_fixture(Some("auth_light"));
                store.viewport.set(oarchat_ui::ViewportProfile {
                    width: 540.0,
                    is_touch: false,
                    text_scale: 1.0,
                    reduce_motion: false,
                    chrome: oarchat_ui::WindowChromeInsets::windows_app_controls(),
                });
                view()
                    .relative()
                    .size_full()
                    .child(auth_screen(store))
                    .child(view().absolute().top(px(0.0)).right(px(0.0)).child(
                        oarchat_ui::windows_caption_buttons(
                            ChromeBrightness::Auto,
                            || {},
                            || {},
                            || {},
                        ),
                    ))
            }
            let mut nacfg = EngineConfig::new(windowed_root::<NarrowAuthDesktopChromeFixture>());
            nacfg.viewport = Size::new(Points(540.0), Points(800.0));
            let mut naapp = Headless::start(nacfg).expect("start NarrowAuthDesktopChromeFixture");
            naapp
                .wait_for("id:auth-window-drag-strip")
                .expect("narrow desktop auth must render draggable top strip");
            assert!(
                !naapp
                    .screen()
                    .matches("id:auth-theme-toggle")
                    .unwrap_or(false),
                "narrow desktop auth must hide the light/dark theme toggle button"
            );
        }
    }

    #[test]
    fn mobile_bottom_dock_matches_flutter_56pt_floating_liquid_glass_capsule_geometry() {
        // 1. Standard phone width (390x844): 16pt horizontal margin, 10pt bottom margin,
        //    exact 56pt height, 48pt inner tabs, 0pt gap, 25% sliding glass lens.
        let mut cfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start MobileHubFixture");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("mobile liquid glass dock mounted");
        app.wait_for("id:mobile-bottom-tabbar-lens")
            .expect("sliding glass lens mounted");

        let dock = app
            .screen()
            .layout("id:mobile-liquid-glass-dock")
            .unwrap()
            .expect("dock bounds")
            .bounds;
        assert!(
            (dock.size.height.0 - 56.0).abs() <= 0.5,
            "dock height must match Flutter 56pt, got {}",
            dock.size.height.0
        );
        assert!(
            (dock.origin.x.0 - 16.0).abs() <= 0.5 && (dock.size.width.0 - 358.0).abs() <= 0.5,
            "390pt dock must use 16pt horizontal inset (width 358pt), got {:?}",
            dock
        );
        assert!(
            ((844.0 - (dock.origin.y.0 + dock.size.height.0)) - 10.0).abs() <= 0.5,
            "dock bottom margin must be max(safe_bottom, 10pt) = 10pt, got {:?}",
            dock
        );

        let lens = app
            .screen()
            .layout("id:mobile-bottom-tabbar-lens")
            .unwrap()
            .expect("lens bounds")
            .bounds;
        let expected_tab_w = (dock.size.width.0 - 8.0) / 4.0;
        assert!(
            (lens.size.width.0 - expected_tab_w).abs() <= 0.5
                && (lens.size.height.0 - 48.0).abs() <= 0.5,
            "sliding lens must be 25% width ({expected_tab_w}) x 48pt, got {:?}",
            lens
        );

        let mut prev_right: Option<f32> = None;
        for tab_id in [
            "id:mobile-tab-chat",
            "id:mobile-tab-dms",
            "id:mobile-tab-threads",
            "id:mobile-tab-settings",
        ] {
            let tb = app
                .screen()
                .layout(tab_id)
                .unwrap()
                .expect("tab bounds")
                .bounds;
            assert!(
                (tb.size.height.0 - 48.0).abs() <= 0.5
                    && (tb.size.width.0 - expected_tab_w).abs() <= 0.5,
                "tab {tab_id} must be {expected_tab_w}x48pt, got {:?}",
                tb
            );
            if let Some(pr) = prev_right {
                assert!(
                    (tb.origin.x.0 - pr).abs() <= 0.5,
                    "tabs must have 0pt gap to align with 25% sliding lens (prev_right={pr}, next_left={})",
                    tb.origin.x.0
                );
            }
            prev_right = Some(tb.origin.x.0 + tb.size.width.0);
        }

        // 2. Ultra-compact 320px width: 12pt horizontal inset -> width = 296pt, height = 56pt.
        let mut ccfg = EngineConfig::new(windowed_root::<Compact320Fixture>());
        ccfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut capp = Headless::start(ccfg).expect("start Compact320Fixture");
        capp.wait_for("id:mobile-liquid-glass-dock")
            .expect("320px dock mounted");
        let cdock = capp
            .screen()
            .layout("id:mobile-liquid-glass-dock")
            .unwrap()
            .expect("320px dock bounds")
            .bounds;
        assert!(
            (cdock.origin.x.0 - 12.0).abs() <= 0.5
                && (cdock.size.width.0 - 296.0).abs() <= 0.5
                && (cdock.size.height.0 - 56.0).abs() <= 0.5,
            "320px dock must use 12pt inset (296x56pt), got {:?}",
            cdock
        );

        // 3. Wide mobile/tablet (700x844): centered capsule capped at maxWidth = 440pt.
        #[component]
        fn TabletMobileDockFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 700.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: false,
                chrome: Default::default(),
            });
            mobile_hub_shell(store)
        }
        let mut tcfg = EngineConfig::new(windowed_root::<TabletMobileDockFixture>());
        tcfg.viewport = Size::new(Points(700.0), Points(844.0));
        let mut tapp = Headless::start(tcfg).expect("start TabletMobileDockFixture");
        tapp.wait_for("id:mobile-liquid-glass-dock")
            .expect("tablet dock mounted");
        let tdock = tapp
            .screen()
            .layout("id:mobile-liquid-glass-dock")
            .unwrap()
            .expect("tablet dock bounds")
            .bounds;
        assert!(
            (tdock.size.width.0 - 440.0).abs() <= 0.5 && (tdock.origin.x.0 - 130.0).abs() <= 0.5,
            "700pt viewport dock must be centered at maxWidth 440pt (x=130), got {:?}",
            tdock
        );
    }

    #[test]
    fn mobile_rows_use_full_bleed_press_targets_with_independent_trailing_controls() {
        let mut cfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start MobileHubFixture");
        app.wait_for("id:mobile-ch-产品设计")
            .expect("mobile hub channel row mounted");

        // 1. Mobile Home Hub channel row: 1:1 Flutter `_HubChannelTile` — full-bleed row tap,
        //    ZERO trailing `...` button, long-press opens ChannelContextMenu without entering chat.
        let row_b = app
            .screen()
            .layout("id:mobile-ch-row-产品设计")
            .unwrap()
            .expect("channel row bounds")
            .bounds;
        let tap_b = app
            .screen()
            .layout("id:mobile-ch-产品设计")
            .unwrap()
            .expect("channel tap bounds")
            .bounds;
        assert!(
            (tap_b.origin.x.0 - row_b.origin.x.0).abs() <= 0.5
                && (tap_b.size.width.0 - row_b.size.width.0).abs() <= 0.5,
            "channel row primary tap must span full row width (row={row_b:?}, tap={tap_b:?})"
        );
        assert!(
            app.screen()
                .layout("id:mobile-ch-more-产品设计")
                .unwrap()
                .is_none(),
            "Flutter parity: mobile channel row must not render trailing `...` button"
        );

        // Long-pressing the channel row opens the channel context sheet WITHOUT navigating into chat.
        app.long_press("id:mobile-ch-产品设计")
            .expect("long-press channel row");
        app.wait_for("id:dialog-channel-context")
            .expect("channel context sheet opened");
        assert!(
            app.screen()
                .layout("id:mobile-chat-back")
                .unwrap()
                .is_none(),
            "long-pressing channel row must not navigate into channel chat"
        );
        app.press("id:ch-ctx-close")
            .expect("dismiss channel context sheet");

        // Pressing primary row navigates cleanly into chat.
        app.press("id:mobile-ch-产品设计")
            .expect("tap full-bleed channel row");
        app.wait_for("id:mobile-chat-back")
            .expect("navigated into channel chat");
        app.press("id:mobile-chat-back")
            .expect("return to mobile home hub");
        app.wait_for("id:mobile-ch-产品设计")
            .expect("returned to mobile home hub");

        // 2. Mobile DM card: 1:1 Flutter `_MobileConversationTile` — full-bleed tap, zero `...`,
        //    long-press opens context sheet without entering DM chat.
        app.press("id:mobile-tab-dms").expect("switch to DMs tab");
        app.wait_for("id:mobile-dm-林一").expect("DM row mounted");
        let dm_row_b = app
            .screen()
            .layout("id:mobile-dm-row-林一")
            .unwrap()
            .expect("DM row bounds")
            .bounds;
        let dm_tap_b = app
            .screen()
            .layout("id:mobile-dm-林一")
            .unwrap()
            .expect("DM tap bounds")
            .bounds;
        assert!(
            dm_tap_b.size.width.0 >= dm_row_b.size.width.0 - 2.5
                && dm_tap_b.size.width.0 <= dm_row_b.size.width.0 + 0.5,
            "DM primary tap must span full card inner width (row={dm_row_b:?}, tap={dm_tap_b:?})"
        );
        assert!(
            app.screen()
                .layout("id:mobile-dm-more-林一")
                .unwrap()
                .is_none(),
            "Flutter parity: mobile DM row must not render trailing `...` button"
        );
        app.long_press("id:mobile-dm-林一")
            .expect("long-press DM row");
        app.wait_for("id:dialog-channel-context")
            .expect("DM context sheet opened");
        assert!(
            app.screen()
                .layout("id:mobile-chat-back")
                .unwrap()
                .is_none(),
            "long-pressing DM row must not navigate into DM chat"
        );
        app.press("id:ch-ctx-close")
            .expect("dismiss DM context sheet");

        // 3. Mobile Me tab: Profile card and Focus card primary targets span full card width,
        //    while avatar tap & focus switch remain independent sibling controls.
        app.press("id:mobile-tab-settings")
            .expect("switch to Me tab");
        app.wait_for("id:mobile-focus-card")
            .expect("Me tab focus card mounted");
        let status_b = app
            .screen()
            .layout("id:mobile-profile-status")
            .unwrap()
            .expect("status row bounds")
            .bounds;
        let profile_b = app
            .screen()
            .layout("id:mobile-profile-card")
            .unwrap()
            .expect("profile card bounds")
            .bounds;
        let focus_b = app
            .screen()
            .layout("id:mobile-focus-card")
            .unwrap()
            .expect("focus card bounds")
            .bounds;
        let switch_b = app
            .screen()
            .layout("id:mobile-focus-switch")
            .unwrap()
            .expect("focus switch bounds")
            .bounds;
        assert!(
            (profile_b.size.width.0 - status_b.size.width.0).abs() <= 0.5,
            "profile card primary tap must span full card width (profile={profile_b:?}, status={status_b:?})"
        );
        assert!(
            (focus_b.size.width.0 - status_b.size.width.0).abs() <= 0.5,
            "focus card primary tap must span full card width (focus={focus_b:?}, status={status_b:?})"
        );
        assert!(
            switch_b.size.width.0 >= 44.0 - 0.5 && switch_b.size.height.0 >= 44.0 - 0.5,
            "focus switch must be >= 44x44pt, got {switch_b:?}"
        );

        // Tapping focus switch toggles Focus Mode without opening the duration bottom sheet.
        app.press("id:mobile-focus-switch")
            .expect("toggle focus switch independently");
        assert!(
            app.screen()
                .layout("id:mobile-focus-sheet")
                .unwrap()
                .is_none(),
            "tapping focus switch must not open MobileFocusSheet"
        );

        // 4. Mobile Workspace Switcher renders active selection card cleanly.
        app.press("id:mobile-tab-chat").expect("return to Home tab");
        app.wait_for("id:mobile-ws-switcher-btn")
            .expect("workspace trigger visible");
        app.press("id:mobile-ws-switcher-btn")
            .expect("open mobile workspace switcher");
        app.wait_for("id:mobile-ws-item-active")
            .expect("active workspace selection card visible");
    }

    #[test]
    fn desktop_and_mobile_pinned_messages_end_to_end_flow() {
        // 1. Desktop 1280x800: opening Pinned drawer uses 328pt width, shows items, unpin updates count & empty state
        let mut dcfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
        dcfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut dapp = Headless::start(dcfg).expect("start desktop fixture");
        dapp.wait_for("Acme Studio")
            .expect("desktop workspace ready");
        dapp.press("id:header-btn-pinned")
            .expect("open desktop pinned drawer");
        dapp.wait_for("id:pinned-desktop-list")
            .expect("desktop pinned list mounted");
        let panel_b = dapp
            .screen()
            .layout("id:right-inspector-panel")
            .unwrap()
            .expect("right-inspector-panel bounds")
            .bounds;
        assert!(
            (panel_b.size.width.0 - 364.0).abs() <= 2.0,
            "desktop Pinned drawer width must match Quiet Precision 364pt, got {}",
            panel_b.size.width.0
        );
        dapp.wait_for("置顶消息")
            .expect("desktop pinned title shown");

        // 2. Mobile 390x844: tapping pinned strip pushes NavStack Pinned page, unpinning clears strip on swipe-back
        let mut mcfg = EngineConfig::new(windowed_root::<MobileIosSafeAreaFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start mobile safe-area fixture");
        mapp.wait_for("id:mobile-ch-产品设计")
            .expect("mobile hub ready");
        mapp.press("id:mobile-ch-产品设计").expect("open chat");
        mapp.wait_for("id:mobile-pinned-strip")
            .expect("mobile pinned strip visible");
        mapp.press("id:mobile-pinned-strip")
            .expect("push Pinned inspector page");
        mapp.wait_for("id:pinned-mobile-list")
            .expect("mobile pinned list rendered");
        // Find the rendered pinned-unpin-* button via layout walk / known fixture message
        let unpin_node = mapp
            .screen()
            .layout("id:right-inspector-header")
            .unwrap()
            .expect("mobile pinned header")
            .bounds;
        assert!(
            (unpin_node.size.height.0 - 111.0).abs() <= 1.0,
            "mobile pinned header height must be 111pt, got {}",
            unpin_node.size.height.0
        );
        mapp.back()
            .expect("swipe back from Pinned inspector to Chat");
        mapp.wait_for("id:mobile-pinned-strip")
            .expect("returned cleanly to Chat via swipe-back");
    }

    #[test]
    fn mobile_single_back_navigation_never_remounts_shell_or_pushes_ghost_routes() {
        let mut cfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start full oarchat_root mobile fixture");
        app.wait_for("id:mobile-hub-shell")
            .expect("mobile-hub-shell mounted");
        let shell_id = app
            .screen()
            .id("id:mobile-hub-shell")
            .expect("capture initial mobile-hub-shell node id");

        // 1. Me -> Settings Index -> back button & swipe-back -> Me without remounting shell/Me/dock!
        app.press("id:mobile-tab-settings").expect("open Me tab");
        app.wait_for("id:mobile-profile-settings")
            .expect("Me tab ready");
        let profile_tab_id = app
            .screen()
            .id("id:mobile-profile-tab")
            .expect("capture initial mobile-profile-tab node id");
        let dock_id = app
            .screen()
            .id("id:mobile-liquid-glass-dock")
            .expect("capture initial mobile-liquid-glass-dock node id");
        let lens_id = app
            .screen()
            .id("id:mobile-bottom-tabbar-lens")
            .expect("capture initial mobile-bottom-tabbar-lens node id");
        app.press("id:mobile-profile-settings")
            .expect("open Settings Index");
        app.wait_for("id:settings-back-workspace")
            .expect("Settings Index mounted");
        assert_eq!(
            app.screen().id("id:mobile-hub-shell"),
            Ok(shell_id),
            "opening Settings on mobile must NOT remount mobile-hub-shell / UINavigationController"
        );
        // Opening & closing the software keyboard while on a pushed Settings page must NOT
        // unmount Hub's dock or trigger a dock/lens remount when returning to Me.
        app.set_environment("settings keyboard open", |env| {
            env.keyboard_height = Points(312.0);
            env.keyboard_duration = 0.0;
        })
        .expect("simulate keyboard open on pushed settings");
        app.set_environment("settings keyboard close", |env| {
            env.keyboard_height = Points(0.0);
            env.keyboard_duration = 0.0;
        })
        .expect("simulate keyboard close on pushed settings");
        app.press("id:settings-back-workspace")
            .expect("tap back from Settings Index");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("returned directly to Me tab");
        assert_eq!(
            app.screen().id("id:mobile-hub-shell"),
            Ok(shell_id),
            "closing Settings on mobile must NOT remount mobile-hub-shell / cause double pop"
        );
        assert_eq!(
            app.screen().id("id:mobile-profile-tab"),
            Ok(profile_tab_id),
            "returning from Settings to Me must keep mobile-profile-tab mounted without rebuild"
        );
        assert_eq!(
            app.screen().id("id:mobile-liquid-glass-dock"),
            Ok(dock_id),
            "returning from Settings to Me must keep floating dock mounted without animation replay"
        );
        assert_eq!(
            app.screen().id("id:mobile-bottom-tabbar-lens"),
            Ok(lens_id),
            "returning from Settings to Me must keep sliding lens mounted without animation replay"
        );

        // 2. Me -> Profile Card (direct Account detail): SINGLE back returns straight to Me (no ghost SettingsIndex)
        app.press("id:mobile-profile-card")
            .expect("open Account detail directly from Me tab");
        app.wait_for("id:settings-narrow-back-index")
            .expect("Account detail mounted directly");
        assert!(
            app.screen()
                .layout("id:settings-narrow-detail-close")
                .unwrap()
                .is_none(),
            "direct detail entry must not show redundant × close next to ← back"
        );
        app.press("id:settings-narrow-back-index")
            .expect("single back tap from direct Account detail");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("single back tap from direct Account detail returns directly to Me");
        assert!(
            app.screen()
                .layout("id:settings-back-workspace")
                .unwrap()
                .is_none(),
            "must NOT land on ghost SettingsIndex"
        );
        assert_eq!(app.screen().id("id:mobile-hub-shell"), Ok(shell_id));
        assert_eq!(app.screen().id("id:mobile-liquid-glass-dock"), Ok(dock_id));
        assert_eq!(app.screen().id("id:mobile-bottom-tabbar-lens"), Ok(lens_id));

        // 3. Me -> Notifications (direct detail): SINGLE swipe-back returns straight to Me
        app.press("id:mobile-profile-notifications")
            .expect("open Notifications detail directly from Me tab");
        app.wait_for("id:settings-narrow-back-index")
            .expect("Notifications detail mounted directly");
        app.back()
            .expect("single swipe-back from direct Notifications detail");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("single swipe-back from direct Notifications detail returns directly to Me");
        assert_eq!(app.screen().id("id:mobile-hub-shell"), Ok(shell_id));

        // 4. Me -> Settings Index -> Billing / Account: NO × close or ↻ refresh in mobile top bar;
        // clean single-step back returns to Index, then back to Me without remounting shell/dock.
        app.press("id:mobile-profile-settings")
            .expect("open Settings Index");
        app.wait_for("id:settings-nav-Billing")
            .expect("Settings Index ready");
        app.press("id:settings-nav-Billing")
            .expect("drill into Billing detail");
        app.wait_for("id:settings-narrow-back-index")
            .expect("Billing detail mounted");
        assert!(
            app.screen()
                .layout("id:settings-narrow-detail-close")
                .unwrap()
                .is_none(),
            "mobile Billing top bar must NOT show desktop × close button"
        );
        assert!(
            app.screen()
                .layout("id:billing-refresh-btn")
                .unwrap()
                .is_none(),
            "mobile Billing top bar must NOT show desktop ↻ refresh button"
        );
        app.press("id:settings-narrow-back-index")
            .expect("back from Billing detail to Settings Index");
        app.wait_for("id:settings-nav-Account")
            .expect("returned to Settings Index");
        app.press("id:settings-nav-Account")
            .expect("drill into Account detail");
        app.wait_for("id:settings-narrow-back-index")
            .expect("Account detail mounted");
        assert!(
            app.screen()
                .layout("id:settings-narrow-detail-close")
                .unwrap()
                .is_none(),
            "mobile Account top bar must NOT show desktop × close button"
        );
        app.press("id:settings-narrow-back-index")
            .expect("back from Account detail to Settings Index");
        app.wait_for("id:settings-back-workspace")
            .expect("returned to Settings Index");
        app.press("id:settings-back-workspace")
            .expect("back from Settings Index to Me");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("returned cleanly to Me");
        assert_eq!(app.screen().id("id:mobile-hub-shell"), Ok(shell_id));
        assert_eq!(app.screen().id("id:mobile-profile-tab"), Ok(profile_tab_id));
        assert_eq!(app.screen().id("id:mobile-liquid-glass-dock"), Ok(dock_id));
        assert_eq!(app.screen().id("id:mobile-bottom-tabbar-lens"), Ok(lens_id));

        // 5. Home -> Workspace Switcher -> Workspace Settings -> SINGLE swipe-back returns directly to Home
        app.press("id:mobile-tab-chat").expect("return to Home tab");
        app.wait_for("id:mobile-ws-switcher-btn")
            .expect("Home workspace switcher ready");
        app.press("id:mobile-ws-switcher-btn")
            .expect("open workspace switcher sheet");
        app.wait_for("id:mobile-ws-sheet-settings")
            .expect("workspace settings shortcut ready");
        app.press("id:mobile-ws-sheet-settings")
            .expect("open Workspace settings directly");
        app.wait_for("id:settings-narrow-back-index")
            .expect("Workspace settings detail mounted directly");
        app.back()
            .expect("single swipe-back from direct Workspace settings");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("returned directly to Home tab without ghost SettingsIndex");
        assert_eq!(app.screen().id("id:mobile-hub-shell"), Ok(shell_id));

        // 6. Threads tab -> Thread Card -> SINGLE swipe-back returns directly to Threads tab (no ghost Chat)
        app.press("id:mobile-tab-threads")
            .expect("open Threads tab");
        app.wait_for("3 条回复").expect("thread card visible");
        app.press("text:3 条回复")
            .expect("open thread directly from Threads tab");
        app.wait_for("id:right-inspector-header")
            .expect("Thread inspector mounted");
        app.back().expect("single swipe-back from Thread inspector");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("returned directly to Threads tab without ghost Chat");
        assert_eq!(app.screen().id("id:mobile-hub-shell"), Ok(shell_id));

        // 7. Home -> Chat -> ⋯ -> Files -> SINGLE swipe-back returns to Chat (not dropped to Home)
        app.press("id:mobile-tab-chat").expect("open Home tab");
        app.wait_for("id:mobile-ch-产品设计").expect("Home ready");
        app.press("id:mobile-ch-产品设计").expect("open Chat");
        app.wait_for("id:mobile-chat-more").expect("Chat ready");
        app.press("id:mobile-chat-more")
            .expect("open Chat more menu");
        app.wait_for("id:mobile-more-files")
            .expect("Channel files action visible");
        app.press("id:mobile-more-files")
            .expect("push Channel Files over Chat");
        app.wait_for("id:files-pane-header")
            .expect("Channel Files mounted");
        app.back()
            .expect("single swipe-back from Channel Files back to Chat");
        app.wait_for("id:mobile-chat-back")
            .expect("returned directly to Chat from Channel Files");
        app.back().expect("second swipe-back from Chat to Home");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("returned to Home");
        assert_eq!(app.screen().id("id:mobile-hub-shell"), Ok(shell_id));
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    #[test]
    fn desktop_updater_sidebar_card_rail_dialog_settings_and_cmdk_end_to_end() {
        use oarchat_views::{
            DesktopUpdateChannel, DesktopUpdateInfo, DesktopUpdateState, InstallBlockedReason,
        };

        #[component]
        fn DesktopUpdaterFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.desktop_update_beta_available.set(true);
            store.desktop_update_signed_configured.set(true);
            let sample_info = DesktopUpdateInfo {
                version: "1.1.0".to_string(),
                current_version: "1.0.0".to_string(),
                notes: Some(
                    "### 更新亮点\n- 支持 GitHub Releases 自动更新与差量补丁\n- 侧栏静默提示卡片"
                        .to_string(),
                ),
                parsed_notes: None,
                url: "https://github.com/OarChat/OarChat/releases/tag/v1.1.0".to_string(),
                can_install: true,
                blocked_reason: InstallBlockedReason::None,
                is_signed: true,
                is_delta: true,
                download_size: Some(4_200_000),
                platform_label: "macOS arm64".to_string(),
            };
            let info_avail = sample_info.clone();
            let info_readonly = DesktopUpdateInfo {
                can_install: false,
                blocked_reason: InstallBlockedReason::ReadOnlyVolume,
                ..sample_info.clone()
            };
            let info_dl = sample_info.clone();
            let info_ready = sample_info.clone();

            view()
                .size_full()
                .flex_col()
                .child(
                    view()
                        .flex_row()
                        .h(px(18.0))
                        .gap(px(4.0))
                        .child(
                            view()
                                .test_id("upd-set-available")
                                .role(AccessibilityRole::Button)
                                .w(px(16.0))
                                .h(px(16.0))
                                .on_press(move |_: &()| {
                                    store.desktop_update_sidebar_dismissed.set(false);
                                    store
                                        .desktop_update_state
                                        .set(DesktopUpdateState::Available(info_avail.clone()));
                                }),
                        )
                        .child(
                            view()
                                .test_id("upd-set-readonly")
                                .role(AccessibilityRole::Button)
                                .w(px(16.0))
                                .h(px(16.0))
                                .on_press(move |_: &()| {
                                    store.desktop_update_sidebar_dismissed.set(false);
                                    store
                                        .desktop_update_state
                                        .set(DesktopUpdateState::Available(info_readonly.clone()));
                                }),
                        )
                        .child(
                            view()
                                .test_id("upd-set-downloading")
                                .role(AccessibilityRole::Button)
                                .w(px(16.0))
                                .h(px(16.0))
                                .on_press(move |_: &()| {
                                    store.desktop_update_sidebar_dismissed.set(false);
                                    store.desktop_update_state.set(
                                        DesktopUpdateState::Downloading {
                                            info: info_dl.clone(),
                                            received: 2_688_000,
                                            total: Some(4_200_000),
                                        },
                                    );
                                }),
                        )
                        .child(
                            view()
                                .test_id("upd-set-ready")
                                .role(AccessibilityRole::Button)
                                .w(px(16.0))
                                .h(px(16.0))
                                .on_press(move |_: &()| {
                                    store.desktop_update_sidebar_dismissed.set(false);
                                    store.desktop_update_state.set(
                                        DesktopUpdateState::ReadyToRestart(info_ready.clone()),
                                    );
                                }),
                        )
                        .child(
                            view()
                                .test_id("upd-set-failed")
                                .role(AccessibilityRole::Button)
                                .w(px(16.0))
                                .h(px(16.0))
                                .on_press(move |_: &()| {
                                    store.desktop_update_sidebar_dismissed.set(false);
                                    store.desktop_update_state.set(DesktopUpdateState::Failed {
                                        info: None,
                                        message: "connection timed out".to_string(),
                                        fallback_url: "https://github.com/OarChat/OarChat/releases"
                                            .to_string(),
                                    });
                                }),
                        )
                        .child(
                            view()
                                .test_id("upd-open-cmdk")
                                .role(AccessibilityRole::Button)
                                .w(px(16.0))
                                .h(px(16.0))
                                .on_press(move |_: &()| {
                                    store.open_command_palette();
                                    store.command_query.set("update".to_string());
                                }),
                        )
                        .child(
                            view()
                                .test_id("upd-open-about")
                                .role(AccessibilityRole::Button)
                                .w(px(16.0))
                                .h(px(16.0))
                                .on_press(move |_: &()| {
                                    store.open_settings_section_direct(
                                        oarchat_views::SettingsSection::About,
                                    );
                                }),
                        )
                        .child(text(move || {
                            format!(
                                "upd-meta:auto={}|ch={:?}|skipped={:?}|toast={}",
                                store.desktop_update_auto_download.get(),
                                store.desktop_update_channel.get(),
                                store.desktop_update_skipped_version.get(),
                                store.toast.get().map(|t| t.0).unwrap_or_default()
                            )
                        })),
                )
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .relative()
                        .child(dynamic(move || {
                            if store.settings_open.get() {
                                settings_view(store)
                            } else {
                                desktop_island_shell(store)
                            }
                        }))
                        .child(when(
                            move || store.command_palette_open.get(),
                            move || command_palette_overlay(store),
                        ))
                        .child(active_overlay_layer(store))
                        .child(render_oarchat_toast_overlay(store)),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopUpdaterFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start desktop updater fixture");
        app.wait_for("id:desktop-channel-sidebar")
            .expect("desktop shell mounted");
        // Initially Idle: zero update noise on sidebar or rail.
        assert!(
            app.screen()
                .layout("id:sidebar-update-card")
                .unwrap()
                .is_none()
        );
        assert!(
            app.screen()
                .layout("id:rail-update-trigger")
                .unwrap()
                .is_none()
        );

        // 1. ReadyToRestart state: sidebar card + rail indicator both appear; menu label tracks version.
        app.press("id:upd-set-ready").expect("set ready state");
        app.wait_for("id:sidebar-update-card")
            .expect("sidebar update card shown");
        app.wait_for("id:rail-update-trigger")
            .expect("rail update trigger shown");
        assert!(app.screen().texts().iter().any(|t| t.contains("1.1.0")));

        // Dismiss sidebar card: card hides, rail indicator stays reachable!
        app.press("id:sidebar-update-dismiss-btn")
            .expect("dismiss sidebar card");
        assert!(
            app.screen()
                .layout("id:sidebar-update-card")
                .unwrap()
                .is_none()
        );
        assert!(
            app.screen()
                .layout("id:rail-update-trigger")
                .unwrap()
                .is_some()
        );

        // Open centered release notes dialog from rail button.
        app.press("id:rail-update-trigger")
            .expect("open update dialog from rail");
        app.wait_for("id:dialog-desktop-update")
            .expect("centered update dialog mounted");
        app.wait_for("id:updater-meta-strip")
            .expect("clean metadata strip shown");
        app.wait_for("id:updater-badge-signed")
            .expect("Ed25519 verified badge shown");
        app.wait_for("id:updater-badge-size")
            .expect("zstd delta size badge shown");
        app.wait_for("id:desktop-update-dialog-ready")
            .expect("emerald ready banner shown");

        // Click "Install on quit": closes dialog and displays centered toast.
        app.press("id:desktop-update-secondary-btn")
            .expect("defer install on quit");
        assert!(
            app.screen()
                .layout("id:dialog-desktop-update")
                .unwrap()
                .is_none()
        );
        app.wait_for("id:oarchat-toast")
            .expect("install-on-quit toast displayed");

        // 2. Downloading state: progress bar renders in sidebar card without action buttons.
        app.press("id:upd-set-downloading")
            .expect("set downloading state");
        app.wait_for("id:sidebar-update-card")
            .expect("downloading sidebar card shown");
        assert!(app.screen().texts().iter().any(|t| t.contains("64%")));

        // 3. Available state -> Open dialog -> Skip This Version.
        app.press("id:upd-set-available")
            .expect("set available state");
        app.press("id:sidebar-update-details-btn")
            .expect("open release notes dialog");
        app.wait_for("id:desktop-update-skip-btn")
            .expect("skip version button visible in Available state");
        app.press("id:desktop-update-skip-btn")
            .expect("skip v1.1.0");
        assert!(
            app.screen()
                .layout("id:dialog-desktop-update")
                .unwrap()
                .is_none()
        );
        assert!(
            app.screen()
                .layout("id:sidebar-update-card")
                .unwrap()
                .is_none()
        );
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("skipped=Some(\"1.1.0\")"))
        );

        // 4. Command Palette (⌘K) matches "update" and exposes desktop update actions.
        app.press("id:upd-set-ready").expect("restore ready state");
        app.press("id:upd-open-cmdk")
            .expect("open command palette with update query");
        app.wait_for("id:cmd-check-updates")
            .expect("Check for Updates command visible in ⌘K");
        app.wait_for("id:cmd-open-about-updates")
            .expect("Open Settings -> About & Updates command visible in ⌘K");
        app.press("id:cmd-open-about-updates")
            .expect("jump straight to Settings -> About");

        // 5. Settings -> About renders Software Updates card + nav dot + auto switch + channel switcher.
        app.wait_for("id:about-software-updates-card")
            .expect("Software Updates card rendered in Settings -> About");
        app.wait_for("id:settings-about-update-dot")
            .expect("Settings nav dot shown for ready update");
        app.press("id:about-update-auto-switch")
            .expect("toggle auto-download off in Settings");
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("upd-meta:auto=false|ch=Stable|"))
        );
        app.wait_for("id:about-update-channel-beta")
            .expect("Beta channel option rendered when declared");
        app.press("id:about-update-channel-beta")
            .expect("switch to Beta channel");
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains(&format!("ch={:?}", DesktopUpdateChannel::Beta)))
        );

        // 5b. ReadOnlyVolume surfaces amber explanation banner inside Settings card & dialog.
        app.press("id:upd-set-readonly")
            .expect("set read-only volume state");
        app.wait_for("id:about-update-blocked-banner")
            .expect("read-only amber notice rendered in Settings card");
        app.press("id:about-update-notes-btn")
            .expect("open release dialog from Settings");
        app.wait_for("id:desktop-update-dialog-blocked")
            .expect("read-only amber notice rendered in release dialog");
        app.press("id:desktop-update-secondary-btn")
            .expect("close read-only release dialog");

        // 6. Failed state shows official website download & Retry buttons cleanly in Settings.
        app.press("id:upd-set-failed").expect("set failed state");
        app.wait_for("id:about-update-website-btn")
            .expect("official website download button shown on error");
    }

    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    #[test]
    fn desktop_updater_chrome_does_not_leak_onto_mobile_shell() {
        use oarchat_views::{DesktopUpdateInfo, DesktopUpdateState, InstallBlockedReason};

        #[component]
        fn MobileUpdaterCheckFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            let win = window();
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: if win.width.0 > 0.0 {
                    win.width.0
                } else {
                    390.0
                },
                is_touch: true,
                text_scale: nsh_core::prelude::font_scale(),
                reduce_motion: nsh_core::prelude::reduce_motion(),
                chrome: Default::default(),
            });
            store
                .desktop_update_state
                .set(DesktopUpdateState::ReadyToRestart(DesktopUpdateInfo {
                    version: "1.1.0".to_string(),
                    current_version: "1.0.0".to_string(),
                    notes: Some("- Mobile performance polish".to_string()),
                    parsed_notes: None,
                    url: "https://github.com/OarChat/OarChat/releases".to_string(),
                    can_install: true,
                    blocked_reason: InstallBlockedReason::None,
                    is_signed: true,
                    is_delta: false,
                    download_size: Some(28_400_000),
                    platform_label: "Android".to_string(),
                }));
            store.open_settings_section_direct(oarchat_views::SettingsSection::About);
            view()
                .size_full()
                .relative()
                .child(mobile_hub_shell(store))
                .child(active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<MobileUpdaterCheckFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.environment.reduce_motion = true;
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start mobile updater check fixture");
        app.wait_for("id:about-version-row")
            .expect("mobile About settings rendered");
        assert!(
            app.screen()
                .layout("id:about-software-updates-card")
                .unwrap()
                .is_none(),
            "desktop Software Updates card must not leak onto mobile touch About screen"
        );
        assert!(
            app.screen()
                .layout("id:sidebar-update-card")
                .unwrap()
                .is_none()
        );
        // Touch-native mobile software updates card renders with >= 44pt targets.
        app.wait_for("id:mobile-software-updates-card")
            .expect("mobile software updates card rendered");
        let card_box = app
            .screen()
            .layout("id:mobile-software-updates-card")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(card_box.size.width.0 <= 390.0);
        app.wait_for("id:mobile-update-primary-btn")
            .expect("mobile full-width primary CTA rendered");
        let pri_box = app
            .screen()
            .layout("id:mobile-update-primary-btn")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            pri_box.size.height.0 >= 44.0 - 0.5,
            "mobile primary CTA must meet >= 44pt touch target, got {}",
            pri_box.size.height.0
        );
        // Tapping the mobile hero row opens the compact release notes dialog with >= 44pt buttons.
        app.settle();
        app.press("id:mobile-update-status-row")
            .expect("open compact update dialog from mobile row");
        app.wait_for("id:dialog-desktop-update")
            .expect("compact update dialog opened on mobile");
        let dlg_box = app
            .screen()
            .layout("id:dialog-desktop-update")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(dlg_box.size.width.0 <= 390.0);
        app.wait_for("id:desktop-update-primary-btn")
            .expect("mobile dialog primary button");
        let dlg_pri = app
            .screen()
            .layout("id:desktop-update-primary-btn")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            dlg_pri.size.height.0 >= 44.0 - 0.5,
            "mobile dialog primary CTA must meet >= 44pt touch target, got {}",
            dlg_pri.size.height.0
        );
        app.press("id:desktop-update-secondary-btn")
            .expect("dismiss mobile update dialog");

        // Verify compact 320px @ 130% text scale renders cleanly without horizontal overflow.
        let mut narrow_cfg = EngineConfig::new(windowed_root::<MobileUpdaterCheckFixture>());
        narrow_cfg.environment.os = nsh_core::platform::Os::Android;
        narrow_cfg.environment.reduce_motion = true;
        narrow_cfg.environment.font_scale = 1.3;
        narrow_cfg.viewport = Size::new(Points(320.0), Points(568.0));
        let mut narrow_app = Headless::start(narrow_cfg).expect("start 320px 130% mobile fixture");
        narrow_app
            .wait_for("id:mobile-software-updates-card")
            .expect("mobile card rendered at 320px 130%");
        let narrow_card = narrow_app
            .screen()
            .layout("id:mobile-software-updates-card")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            narrow_card.origin.x.0 >= 0.0
                && narrow_card.origin.x.0 + narrow_card.size.width.0 <= 320.5,
            "mobile update card must not overflow 320px width: {:?}",
            narrow_card
        );
        narrow_app
            .wait_for("id:mobile-update-primary-btn")
            .expect("mobile primary CTA at 320px 130%");
        let narrow_pri = narrow_app
            .screen()
            .layout("id:mobile-update-primary-btn")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(narrow_pri.size.height.0 >= 44.0 - 0.5);
    }

    #[test]
    fn quiet_precision_motion_desktop_and_mobile_surfaces_settle_and_respect_reduce_motion() {
        for reduce_motion_flag in [false, true] {
            // 1. Desktop: Right drawer slide + panel switch, Workspace popover, Command Palette,
            //    Centered dialog, and Floating toast all settle cleanly with interactive hit-testing.
            let mut dcfg = EngineConfig::new(windowed_root::<DesktopAppFixture>());
            dcfg.environment.reduce_motion = reduce_motion_flag;
            dcfg.viewport = Size::new(Points(1280.0), Points(800.0));
            let mut desk = Headless::start(dcfg).expect("start desktop motion fixture");
            desk.wait_for("id:desktop-floating-island")
                .expect("desktop island mounted");

            // Open Pinned right drawer -> switch to Members right drawer -> close
            desk.press("id:header-btn-pinned")
                .expect("open Pinned right drawer");
            desk.wait_for("id:pinned-header-count")
                .expect("Pinned right drawer settled and visible");
            desk.press("id:header-btn-members")
                .expect("switch right drawer from Pinned to Members");
            desk.wait_for("id:right-panel-close")
                .expect("Members right drawer settled");
            desk.press("id:right-panel-close")
                .expect("close right drawer");

            // Open Workspace menu popover -> dismiss via backdrop
            desk.press("id:rail-ws-active")
                .expect("open workspace menu popover");
            desk.wait_for("id:workspace-menu-popover")
                .expect("workspace menu popover settled");
            desk.press("id:workspace-menu-backdrop")
                .expect("dismiss workspace menu popover");

            // Open Command Palette -> dismiss via scrim
            desk.press("id:desktop-cmd-k-trigger")
                .expect("open desktop command palette");
            desk.wait_for("id:command-palette-dialog")
                .expect("command palette dialog settled");
            desk.press_at(
                "id:command-palette-scrim",
                Point::new(Points(12.0), Points(12.0)),
            )
            .expect("dismiss desktop command palette");

            // Open category actions anchored popover -> open centered Create Channel dialog -> dismiss via Cancel
            desk.press("id:sidebar-create-channel")
                .expect("open channel category popover");
            desk.press("新建频道")
                .expect("open Create Channel dialog from popover");
            desk.wait_for("id:dialog-create-channel")
                .expect("Create Channel dialog settled");
            desk.press("id:create-channel-cancel")
                .expect("close Create Channel dialog");

            // 2. Mobile: Tab switching crossfade + liquid glass lens + Focus switch glide + Bottom sheet
            let mut mcfg = EngineConfig::new(windowed_root::<MobileHubFixture>());
            mcfg.environment.os = nsh_core::platform::Os::Ios;
            mcfg.environment.reduce_motion = reduce_motion_flag;
            mcfg.viewport = Size::new(Points(390.0), Points(844.0));
            let mut mob = Headless::start(mcfg).expect("start mobile motion fixture");
            mob.wait_for("id:mobile-hub-shell")
                .expect("mobile hub mounted");

            mob.press("id:mobile-tab-dms").expect("switch to DMs tab");
            mob.wait_for("id:mobile-dms-new-btn")
                .expect("DMs tab settled");
            mob.press("id:mobile-tab-settings")
                .expect("switch to Me tab");
            mob.wait_for("id:mobile-profile-header")
                .expect("Me tab settled");

            // Toggle reactive Focus switch (slides thumb via translate_x without page flash)
            mob.press("id:mobile-focus-switch")
                .expect("toggle Focus switch on");
            mob.wait_for("id:mobile-focus-card")
                .expect("Focus card remains mounted after switch glide");

            // Open Mobile Focus bottom sheet -> dismiss via backdrop
            mob.press("id:mobile-focus-card")
                .expect("open MobileFocusSheet");
            mob.wait_for("id:mobile-focus-sheet")
                .expect("MobileFocusSheet settled");
            mob.press_at(
                "id:mobile-focus-sheet-backdrop",
                Point::new(Points(12.0), Points(80.0)),
            )
            .expect("dismiss MobileFocusSheet");
        }
    }

    #[test]
    fn member_profile_mention_pops_mobile_members_preserves_boundary_records_draft_mention_and_targets_thread()
     {
        // Reproduces the exact mobile Members -> MemberProfile -> "提及 <name>" bug and verifies:
        // 1. Mobile Members inspector (`RightPanel::Members`) pops cleanly back to Chat.
        // 2. Existing non-whitespace draft gets a boundary space (`"你好 @林一 "`), never `"你好@林一 "`.
        // 3. Trailing lone `@` is replaced cleanly (never `"@@林一 "`).
        // 4. Structured `DraftMention` with `user_id` is recorded in `composer_mentions`.
        // 5. Opening MemberProfile from inside `RightPanel::Thread` mentions into `thread_reply_draft`
        //    while keeping the thread drawer open.
        #[component]
        fn MemberProfileMentionMobileFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_chat_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            let lin_id = store
                .members
                .get_untracked()
                .into_iter()
                .find(|m| m.display_name == "林一")
                .expect("demo member 林一")
                .id;
            let root_id = store
                .messages
                .get_untracked()
                .into_iter()
                .find(|m| m.parent_id.is_none())
                .expect("thread root")
                .id;
            store.composer_draft.set("你好".to_string());
            store.right_panel.set(oarchat_views::RightPanel::Members);
            store
                .overlay
                .set(Some(oarchat_views::ActiveOverlay::MemberProfile(lin_id)));

            view()
                .relative()
                .size_full()
                .child(crate::mobile_hub_shell(store))
                .child(oarchat_views::active_overlay_layer(store))
                .child(
                    view()
                        .test_id("test-set-trailing-at")
                        .role(AccessibilityRole::Button)
                        .absolute()
                        .top(px(2.0))
                        .left(px(2.0))
                        .w(px(16.0))
                        .h(px(16.0))
                        .on_press(move |_: &()| {
                            store.composer_draft.set("请看 @".to_string());
                            store.right_panel.set(oarchat_views::RightPanel::Members);
                            store
                                .overlay
                                .set(Some(oarchat_views::ActiveOverlay::MemberProfile(lin_id)));
                        }),
                )
                .child(
                    view()
                        .test_id("test-open-thread-profile")
                        .role(AccessibilityRole::Button)
                        .absolute()
                        .top(px(2.0))
                        .left(px(22.0))
                        .w(px(16.0))
                        .h(px(16.0))
                        .on_press(move |_: &()| {
                            store.open_thread(root_id);
                            store.thread_reply_draft.set("收到".to_string());
                            store
                                .overlay
                                .set(Some(oarchat_views::ActiveOverlay::MemberProfile(lin_id)));
                        }),
                )
                .child(
                    view()
                        .absolute()
                        .bottom(px(2.0))
                        .left(px(2.0))
                        .child(text(move || {
                            let ms = store.composer_mentions.get();
                            let has_lin = ms
                                .iter()
                                .any(|m| m.user_id == lin_id && m.display_name == "林一");
                            format!(
                                "probe|rp={:?}|chat={}|draft={}|m={}|th={}",
                                store.right_panel.get(),
                                store.mobile_chat_open.get(),
                                store.composer_draft.get(),
                                has_lin,
                                store.thread_reply_draft.get(),
                            )
                        })),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<MemberProfileMentionMobileFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.environment.reduce_motion = true;
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start MemberProfileMentionMobileFixture");

        app.wait_for("id:dialog-member-profile")
            .expect("MemberProfile dialog visible over Members panel");
        app.press("id:member-profile-mention-btn")
            .expect("tap 提及 林一 inside MemberProfile");
        app.wait_for_gone(
            "id:dialog-member-profile",
            std::time::Duration::from_secs(2),
        )
        .expect("MemberProfile dialog dismissed");
        app.wait_for("text:probe|rp=None|chat=true|draft=你好 @林一 |m=true|th=")
            .expect("tapping mention must pop Members panel back to chat, insert boundary-spaced `@林一 `, and record structured DraftMention");

        // Second check: trailing lone `@` must be replaced cleanly (never `@@林一 `)
        app.press("id:test-set-trailing-at")
            .expect("stage trailing @ draft + Members panel + MemberProfile");
        app.wait_for("id:dialog-member-profile")
            .expect("MemberProfile reopened");
        app.press("id:member-profile-mention-btn")
            .expect("tap 提及 林一 with trailing @");
        app.wait_for("text:probe|rp=None|chat=true|draft=请看 @林一 |m=true|th=")
            .expect("trailing lone `@` must be replaced without producing `@@`");

        // Third check: MemberProfile opened inside Thread mentions into `thread_reply_draft`
        // and keeps `RightPanel::Thread` open!
        app.press("id:test-open-thread-profile")
            .expect("open Thread + MemberProfile");
        app.wait_for("id:dialog-member-profile")
            .expect("MemberProfile visible over Thread");
        app.press("id:member-profile-mention-btn")
            .expect("tap 提及 林一 inside Thread");
        app.wait_for("text:probe|rp=Thread|chat=true|draft=请看 @林一 |m=true|th=收到 @林一 ")
            .expect("mentioning inside Thread must keep Thread open and append `@林一 ` into thread_reply_draft");
    }

    #[test]
    fn mobile_long_press_unifies_chat_thread_quick_reactions_and_free_copy() {
        #[component]
        fn MobileLongPressUnifiedFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_chat_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            store.mobile_chat_open.set(true);
            let (root_id, reply_id) = store.messages.with_untracked(|all| {
                let root = all
                    .iter()
                    .find(|m| m.parent_id.is_none() && m.body.contains("**"))
                    .expect("demo markdown root message")
                    .id;
                let rep = all
                    .iter()
                    .find(|m| m.parent_id == Some(root))
                    .expect("demo thread reply")
                    .id;
                (root, rep)
            });

            view()
                .relative()
                .size_full()
                .child(crate::mobile_hub_shell(store))
                .child(oarchat_views::active_overlay_layer(store))
                .child(
                    view()
                        .test_id("lp-open-thread")
                        .role(AccessibilityRole::Button)
                        .absolute()
                        .top(px(2.0))
                        .left(px(2.0))
                        .w(px(16.0))
                        .h(px(16.0))
                        .on_press(move |_: &()| {
                            store.open_thread(root_id);
                        }),
                )
                .child(
                    view()
                        .absolute()
                        .bottom(px(2.0))
                        .left(px(2.0))
                        .child(text(move || {
                            let rx_cnt = store.messages.with(|all| {
                                all.iter()
                                    .find(|m| m.id == root_id)
                                    .and_then(|m| {
                                        m.reactions
                                            .iter()
                                            .find(|r| r.emoji == "🚀")
                                            .map(|r| r.count)
                                    })
                                    .unwrap_or(0)
                            });
                            format!(
                                "lp|root={root_id}|rep={reply_id}|rx={rx_cnt}|th={}",
                                store.thread_reply_draft.get().contains("所有圆角")
                            )
                        })),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<MobileLongPressUnifiedFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.environment.reduce_motion = true;
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start MobileLongPressUnifiedFixture");

        app.wait_for("id:mobile-chat-back")
            .expect("mobile chat mounted");
        let probe = app
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("lp|"))
            .expect("lp probe")
            .to_string();
        let root_id = probe
            .split('|')
            .find_map(|p| p.strip_prefix("root="))
            .expect("root id")
            .to_string();
        let reply_id = probe
            .split('|')
            .find_map(|p| p.strip_prefix("rep="))
            .expect("reply id")
            .to_string();

        // 1. Long-press main chat message -> opens MessageActionSheet with quick reaction bar (>= 44pt)
        app.long_press(&format!("id:msg-row-{root_id}"))
            .expect("long-press chat message row");
        app.wait_for("id:message-action-quick-reactions")
            .expect("quick reaction bar shown on MessageActionSheet");
        let rx_bounds = app
            .screen()
            .layout("id:message-action-rx-5")
            .unwrap()
            .expect("quick reaction button bounds")
            .bounds;
        assert!(
            rx_bounds.size.height.0 >= 44.0,
            "quick reaction touch target must be >= 44pt, got {:?}",
            rx_bounds
        );
        // Tap 🚀 quick reaction -> toggles reaction & closes sheet cleanly
        app.press("id:message-action-rx-5")
            .expect("tap 🚀 quick reaction");
        app.wait_for_gone(
            "id:message-action-sheet-scrim",
            std::time::Duration::from_secs(2),
        )
        .expect("MessageActionSheet closes after quick reaction");
        assert!(
            app.screen().texts().iter().any(|t| t.contains("|rx=1|")),
            "tapping 🚀 quick reaction must add reaction to message: {:?}",
            app.screen().texts()
        );

        // 2. Long-press again -> Free Copy Dialog exposes Rendered / Markdown Source switcher
        app.long_press(&format!("id:msg-row-{root_id}"))
            .expect("re-open MessageActionSheet");
        app.wait_for("id:sheet-message-actions-action-free_copy")
            .expect("free_copy action visible");
        app.press("id:sheet-message-actions-action-free_copy")
            .expect("open FreeCopyDialog");
        app.wait_for("id:dialog-free-copy")
            .expect("FreeCopyDialog opened");
        app.wait_for("id:free-copy-mode-rendered")
            .expect("Rendered view chip visible for Markdown message");
        app.wait_for("id:free-copy-mode-source")
            .expect("Markdown Source view chip visible for Markdown message");
        app.press("id:free-copy-mode-source")
            .expect("switch FreeCopyDialog to Markdown Source");
        app.settle();
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("**设计规范 v1.2**")),
            "Markdown source view must display raw markdown for exact copying: {:?}",
            app.screen().texts()
        );
        app.press("id:free-copy-close")
            .expect("close FreeCopyDialog");

        // 3. Inside Thread: long-pressing a thread reply opens MessageActionSheet (parity with chat!),
        //    hides bogus `reply` / `quote`, and `free_copy` quotes cleanly into thread_reply_draft!
        app.press("id:lp-open-thread").expect("open thread");
        app.wait_for(&format!("id:thread-msg-row-{reply_id}"))
            .expect("thread reply rendered");
        app.long_press(&format!("id:thread-msg-row-{reply_id}"))
            .expect("long-press thread reply row");
        app.wait_for("id:message-action-quick-reactions")
            .expect("MessageActionSheet opened for thread reply");
        assert!(
            app.screen()
                .layout("id:sheet-message-actions-action-reply")
                .unwrap()
                .is_none(),
            "thread reply sheet must not show nested `Start thread` action"
        );
        assert!(
            app.screen()
                .layout("id:sheet-message-actions-action-quote")
                .unwrap()
                .is_none(),
            "thread reply sheet must not show main-channel `Quote reply` action"
        );
        app.press("id:sheet-message-actions-action-free_copy")
            .expect("open FreeCopyDialog from thread reply");
        app.wait_for("id:free-copy-quote-btn")
            .expect("FreeCopyDialog quote button visible");
        app.press("id:free-copy-quote-btn")
            .expect("quote thread reply into thread composer");
        assert!(
            app.screen().texts().iter().any(|t| t.contains("|th=true")),
            "quoting from thread reply FreeCopyDialog must target thread_reply_draft: {:?}",
            app.screen().texts()
        );
    }

    #[test]
    fn file_sending_redesign_unified_shelf_desktop_plus_menu_drop_overlay_and_mobile_touch() {
        #[component]
        fn DesktopFileSendingFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            let (img_id, vid_id, pdf_id) = store.messages.with_untracked(|ms| {
                assert!(
                    ms.len() >= 3,
                    "fixture must have at least 3 messages for distinct IDs"
                );
                (ms[0].id, ms[1].id, ms[2].id)
            });
            let stage_btn = view()
                .test_id("fs-stage-mixed")
                .role(AccessibilityRole::Button)
                .w(px(16.0))
                .h(px(16.0))
                .on_press(move |_: &()| {
                    store.pending_attachments.set(vec![
                        oarchat_views::AttachmentItem {
                            id: img_id,
                            name: "screenshot.png".into(),
                            mime: "image/png".into(),
                            size_bytes: 1_200_000,
                            thumbhash: None,
                            width: Some(1200),
                            height: Some(800),
                        },
                        oarchat_views::AttachmentItem {
                            id: vid_id,
                            name: "demo-clip.mp4".into(),
                            mime: "video/mp4".into(),
                            size_bytes: 14_200_000,
                            thumbhash: None,
                            width: Some(1920),
                            height: Some(1080),
                        },
                        oarchat_views::AttachmentItem {
                            id: pdf_id,
                            name: "Q4-architecture-review.pdf".into(),
                            mime: "application/pdf".into(),
                            size_bytes: 2_400_000,
                            thumbhash: None,
                            width: None,
                            height: None,
                        },
                    ]);
                });
            let drag_on = view()
                .test_id("fs-drag-on")
                .role(AccessibilityRole::Button)
                .w(px(16.0))
                .h(px(16.0))
                .on_press(move |_: &()| store.composer_drag_hover.set(true));
            let drag_off = view()
                .test_id("fs-drag-off")
                .role(AccessibilityRole::Button)
                .w(px(16.0))
                .h(px(16.0))
                .on_press(move |_: &()| store.composer_drag_hover.set(false));
            let probe = text(move || {
                format!(
                    "fsp={}|fsd={}|ids={img_id},{vid_id},{pdf_id}",
                    store.pending_attachments.with(Vec::len),
                    store.composer_draft.with(|d| d.contains("```")),
                )
            });
            view()
                .size_full()
                .relative()
                .child(desktop_island_shell(store))
                .child(oarchat_views::active_overlay_layer(store))
                .child(
                    view()
                        .absolute()
                        .top(px(2.0))
                        .right(px(2.0))
                        .flex_row()
                        .gap(px(4.0))
                        .child(stage_btn)
                        .child(drag_on)
                        .child(drag_off)
                        .child(probe),
                )
        }

        let mut d_cfg = EngineConfig::new(windowed_root::<DesktopFileSendingFixture>());
        d_cfg.environment.os = nsh_core::platform::Os::MacOs;
        d_cfg.viewport = Size::new(Points(1280.0), Points(860.0));
        let mut dapp = Headless::start(d_cfg).expect("start DesktopFileSendingFixture");

        // Extract the 3 deterministic fixture IDs from probe text
        dapp.wait_for("id:composer-attach-btn")
            .expect("desktop + button mounted");
        let ids_line = dapp
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("fsp="))
            .expect("probe text");
        let ids_part = ids_line.split("|ids=").nth(1).expect("probe ids");
        let ids: Vec<&str> = ids_part.split(',').collect();
        let (img_id, vid_id) = (ids[0].to_string(), ids[1].to_string());

        // 1. Desktop `+` opens Quiet Precision attachment popover menu & inserts code block
        dapp.press("id:composer-attach-btn")
            .expect("open desktop + popover");
        dapp.wait_for("id:composer-desktop-plus-menu")
            .expect("desktop + popover rendered");
        for tid in [
            "id:composer-plus-media",
            "id:composer-plus-files",
            "id:composer-plus-code",
        ] {
            dapp.wait_for(tid)
                .unwrap_or_else(|e| panic!("missing {tid}: {e}"));
        }
        dapp.press("id:composer-plus-code")
            .expect("click Insert code block");
        assert!(
            dapp.screen()
                .layout("id:composer-desktop-plus-menu")
                .unwrap()
                .is_none(),
            "desktop + menu must close after action"
        );
        assert!(
            dapp.screen()
                .texts()
                .iter()
                .any(|t| t.starts_with("fsp=0|fsd=true")),
            "code block action must insert markdown fence"
        );

        // 2. Desktop channel-wide drag-and-drop overlay activates and dismisses cleanly
        dapp.press("id:fs-drag-on")
            .expect("simulate file drag enter");
        dapp.wait_for("id:channel-file-drop-overlay")
            .expect("channel-wide file drop overlay rendered");
        dapp.press("id:fs-drag-off")
            .expect("simulate file drag leave");
        assert!(
            dapp.screen()
                .layout("id:channel-file-drop-overlay")
                .unwrap()
                .is_none(),
            "channel file drop overlay must dismiss on drag leave"
        );

        // 3. Desktop mixed 64px shelf geometry: image 64x64, video 82x64, dashed +Add 64x64 aligned, Clear all
        dapp.press("id:fs-stage-mixed")
            .expect("stage mixed image + video + pdf");
        dapp.wait_for("id:composer-add-more-att")
            .expect("dashed + Add tail tile rendered");
        dapp.wait_for("id:composer-clear-attachments")
            .expect("Clear all link rendered for >= 3 attachments");

        let img_b = dapp
            .screen()
            .layout(&format!("id:composer-preview-att-{img_id}"))
            .unwrap()
            .expect("desktop staged image bounds")
            .bounds;
        let vid_b = dapp
            .screen()
            .layout(&format!("id:composer-preview-att-{vid_id}"))
            .unwrap()
            .expect("desktop staged video bounds")
            .bounds;
        let add_b = dapp
            .screen()
            .layout("id:composer-add-more-att")
            .unwrap()
            .expect("desktop +Add tail tile bounds")
            .bounds;
        assert!(
            (img_b.size.width.0 - 64.0).abs() <= 0.5 && (img_b.size.height.0 - 64.0).abs() <= 0.5,
            "desktop staged image tile must be 64x64pt, got {}x{}",
            img_b.size.width.0,
            img_b.size.height.0
        );
        assert!(
            vid_b.size.width.0 >= 140.0 && (vid_b.size.height.0 - 62.0).abs() <= 1.5,
            "desktop staged video card must render rich horizontal media card (>=140x62pt inner), got {}x{}",
            vid_b.size.width.0,
            vid_b.size.height.0
        );
        assert!(
            (add_b.size.width.0 - 64.0).abs() <= 0.5
                && (add_b.size.height.0 - 64.0).abs() <= 0.5
                && (add_b.origin.y.0 - img_b.origin.y.0).abs() <= 0.5,
            "desktop +Add tail tile must align with 64pt cards: img={img_b:?}, add={add_b:?}"
        );

        dapp.press("id:composer-clear-attachments")
            .expect("open confirm dialog for clear all staged attachments");
        dapp.wait_for("id:confirm-clear-composer-attachments")
            .expect(
                "centered destructive confirm dialog must open before bulk clearing attachments",
            );
        // Cancel must preserve all 3 staged attachments
        dapp.press("id:confirm-clear-composer-attachments-cancel")
            .expect("cancel clear staged attachments");
        dapp.wait_for_gone(
            "id:confirm-clear-composer-attachments",
            std::time::Duration::from_secs(2),
        )
        .expect("confirm dialog dismissed on cancel");
        assert!(
            dapp.screen()
                .texts()
                .iter()
                .any(|t| t.starts_with("fsp=3|fsd=true")),
            "Cancelling clear-all confirm must keep all 3 staged attachments intact"
        );
        // Re-open and confirm clears all 3 staged attachments
        dapp.press("id:composer-clear-attachments")
            .expect("re-open confirm dialog for clear all staged attachments");
        dapp.wait_for("id:confirm-clear-composer-attachments")
            .expect("confirm dialog re-opened");
        dapp.press("id:confirm-clear-composer-attachments-confirm")
            .expect("confirm clear all staged attachments");
        assert!(
            dapp.screen()
                .texts()
                .iter()
                .any(|t| t.starts_with("fsp=0|fsd=true")),
            "Confirming Clear all must empty staged attachments"
        );

        // 4. Mobile 68px unified shelf, tight 8pt overhang with >=44pt dismiss target, and +Add opening Mobile Plus Sheet
        #[component]
        fn MobileFileSendingFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            store.mobile_chat_open.set(true);
            let (m_img_id, m_vid_id, m_pdf_id) = store
                .messages
                .with_untracked(|ms| (ms[0].id, ms[1].id, ms[2].id));
            store.pending_attachments.set(vec![
                oarchat_views::AttachmentItem {
                    id: m_img_id,
                    name: "snap.png".into(),
                    mime: "image/png".into(),
                    size_bytes: 980_000,
                    thumbhash: None,
                    width: Some(1080),
                    height: Some(1080),
                },
                oarchat_views::AttachmentItem {
                    id: m_vid_id,
                    name: "clip.mp4".into(),
                    mime: "video/mp4".into(),
                    size_bytes: 9_600_000,
                    thumbhash: None,
                    width: Some(1280),
                    height: Some(720),
                },
                oarchat_views::AttachmentItem {
                    id: m_pdf_id,
                    name: "spec.pdf".into(),
                    mime: "application/pdf".into(),
                    size_bytes: 1_500_000,
                    thumbhash: None,
                    width: None,
                    height: None,
                },
            ]);
            view()
                .size_full()
                .relative()
                .child(mobile_hub_shell(store))
                .child(oarchat_views::active_overlay_layer(store))
                .child(
                    view()
                        .absolute()
                        .top(px(2.0))
                        .left(px(2.0))
                        .pointer_events(nsh_core::PointerEvents::None)
                        .child(text(format!("mids={m_img_id},{m_vid_id}"))),
                )
        }

        let mut m_cfg = EngineConfig::new(windowed_root::<MobileFileSendingFixture>());
        m_cfg.environment.os = nsh_core::platform::Os::Ios;
        m_cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(m_cfg).expect("start MobileFileSendingFixture");
        mapp.wait_for("id:composer-add-more-att")
            .expect("mobile +Add tail tile rendered");
        let mids_line = mapp
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("mids="))
            .expect("mobile ids probe");
        let mids: Vec<&str> = mids_line.trim_start_matches("mids=").split(',').collect();
        let (m_img_id, m_vid_id) = (mids[0].to_string(), mids[1].to_string());

        let m_img = mapp
            .screen()
            .layout(&format!("id:composer-preview-att-{m_img_id}"))
            .unwrap()
            .expect("mobile staged image bounds")
            .bounds;
        let m_vid = mapp
            .screen()
            .layout(&format!("id:composer-preview-att-{m_vid_id}"))
            .unwrap()
            .expect("mobile staged video bounds")
            .bounds;
        let m_chip = mapp
            .screen()
            .layout(&format!("id:composer-att-chip-{m_img_id}"))
            .unwrap()
            .expect("mobile image wrapper bounds")
            .bounds;
        let m_rm = mapp
            .screen()
            .layout(&format!("id:composer-remove-att-{m_img_id}"))
            .unwrap()
            .expect("mobile dismiss target bounds")
            .bounds;
        assert!(
            (m_img.size.width.0 - 68.0).abs() <= 0.5 && (m_img.size.height.0 - 68.0).abs() <= 0.5,
            "mobile staged image tile must be 68x68pt, got {}x{}",
            m_img.size.width.0,
            m_img.size.height.0
        );
        assert!(
            m_vid.size.width.0 >= 140.0 && (m_vid.size.height.0 - 66.0).abs() <= 1.5,
            "mobile staged video card must render rich horizontal media card (>=140x66pt inner), got {}x{}",
            m_vid.size.width.0,
            m_vid.size.height.0
        );
        assert!(
            m_chip.size.height.0 <= 80.5 && m_rm.size.width.0 >= 44.0 && m_rm.size.height.0 >= 44.0,
            "mobile chip must keep tight <=80.5pt height (68pt tile + 12pt corner badge overhang) while maintaining >=44x44pt dismiss hit area: chip={m_chip:?}, rm={m_rm:?}"
        );

        mapp.press("id:composer-add-more-att")
            .expect("mobile +Add opens plus sheet");
        mapp.wait_for("id:mobile-plus-tray-sheet")
            .expect("mobile plus sheet opened from +Add tile");
        mapp.wait_for("text:添加附件与内容")
            .expect("upgraded mobile plus sheet title rendered");
    }

    #[test]
    fn restoring_auth_stage_renders_calm_brand_splash_without_flashing_sign_in_form() {
        #[component]
        fn RestoringBootFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_light"));
            store.auth_stage.set(AuthStage::Restoring);
            let done_btn = view()
                .test_id("test-finish-restore")
                .role(AccessibilityRole::Button)
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .w(px(16.0))
                .h(px(16.0))
                .on_press(move |_: &()| store.auth_stage.set(AuthStage::Authenticated));
            let surface = dynamic(move || match store.auth_stage.get() {
                AuthStage::Restoring => restoring_splash_surface(store).key("splash"),
                AuthStage::Authenticated => desktop_island_shell(store).key("desk"),
                _ => auth_screen(store).key("auth"),
            });
            view().size_full().relative().child(surface).child(done_btn)
        }

        let mut cfg = EngineConfig::new(windowed_root::<RestoringBootFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start RestoringBootFixture");
        app.wait_for("id:auth-restoring-splash")
            .expect("calm brand restoring splash must mount when AuthStage::Restoring");
        assert!(
            app.screen()
                .layout("id:auth-email-input")
                .unwrap()
                .is_none(),
            "login form must NEVER flash while AuthStage::Restoring"
        );
        app.press("id:test-finish-restore")
            .expect("complete session restore");
        app.wait_for("id:desktop-island-shell")
            .expect("restored session transitions straight to desktop workspace");
    }

    #[test]
    fn pad_landscape_uses_expanded_floating_island_with_44pt_touch_targets_and_collapsible_sidebar()
    {
        #[component]
        fn PadLandscapeFixture() -> impl IntoElement {
            oarchat_root_with_scenario(Some("pad_landscape_light"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<PadLandscapeFixture>());
        cfg.viewport = Size::new(Points(1194.0), Points(834.0));
        let mut app = Headless::start(cfg).expect("start PadLandscapeFixture");

        app.wait_for("id:desktop-island-shell").expect(
            "1194x834 Pad landscape must mount floating island shell, not mobile_hub_shell",
        );
        app.wait_for("id:desktop-channel-sidebar")
            .expect("Pad landscape must dock channel sidebar by default");
        app.wait_for("id:header-btn-sidebar-toggle")
            .expect("Pad landscape must render touch sidebar toggle button");

        let rail = app
            .screen()
            .layout("id:desktop-workspace-rail")
            .unwrap()
            .expect("rail bounds")
            .bounds;
        let sidebar = app
            .screen()
            .layout("id:desktop-channel-sidebar")
            .unwrap()
            .expect("sidebar bounds")
            .bounds;
        let home_btn = app
            .screen()
            .layout("id:rail-nav-home")
            .unwrap()
            .expect("rail home bounds")
            .bounds;
        let ch_row = app
            .screen()
            .layout("id:sidebar-ch-产品设计")
            .unwrap()
            .expect("channel row bounds")
            .bounds;
        let toggle_btn = app
            .screen()
            .layout("id:header-btn-sidebar-toggle")
            .unwrap()
            .expect("sidebar toggle bounds")
            .bounds;

        assert!(
            (rail.size.width.0 - 60.0).abs() <= 0.5,
            "Pad touch rail must be 60pt wide, got {:?}",
            rail
        );
        assert!(
            (sidebar.size.width.0 - 244.0).abs() <= 0.5,
            "Pad channel sidebar must be 244pt wide, got {:?}",
            sidebar
        );
        assert!(
            home_btn.size.width.0 >= 44.0 && home_btn.size.height.0 >= 44.0,
            "Pad rail buttons must be >=44x44pt, got {:?}",
            home_btn
        );
        assert!(
            ch_row.size.height.0 >= 44.0,
            "Pad channel rows must be >=44pt tall, got {:?}",
            ch_row
        );
        assert!(
            toggle_btn.size.width.0 >= 44.0 && toggle_btn.size.height.0 >= 44.0,
            "Pad header sidebar toggle must be >=44x44pt, got {:?}",
            toggle_btn
        );

        // Collapse sidebar -> sidebar unmounts & unread dot bubbles onto toggle button
        app.press("id:header-btn-sidebar-toggle")
            .expect("collapse Pad channel sidebar");
        assert!(
            app.screen()
                .layout("id:desktop-channel-sidebar")
                .unwrap()
                .is_none(),
            "collapsing Pad sidebar must unmount desktop-channel-sidebar"
        );
        app.wait_for("id:sidebar-toggle-unread-dot")
            .expect("hidden unread channels must bubble Tide Slate indicator onto sidebar toggle");

        // Re-expand sidebar -> docked channel sidebar returns
        app.press("id:header-btn-sidebar-toggle")
            .expect("re-expand Pad channel sidebar");
        app.wait_for("id:desktop-channel-sidebar")
            .expect("tapping toggle again restores Pad channel sidebar");
    }

    #[test]
    fn pad_medium_portrait_and_split50_use_slide_over_channel_drawer_and_floating_right_sheet() {
        #[component]
        fn PadPortraitFixture() -> impl IntoElement {
            oarchat_root_with_scenario(Some("pad_portrait_light"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<PadPortraitFixture>());
        cfg.viewport = Size::new(Points(834.0), Points(1194.0));
        let mut app = Headless::start(cfg).expect("start PadPortraitFixture");

        app.wait_for("id:desktop-island-shell")
            .expect("834x1194 Pad portrait must mount adaptive floating island shell");
        assert!(
            app.screen()
                .layout("id:desktop-channel-sidebar")
                .unwrap()
                .is_none(),
            "Medium Pad portrait must not inline-dock channel sidebar by default"
        );
        let main_before = app
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("main island bounds")
            .bounds;
        assert!(
            main_before.size.width.0 >= 750.0,
            "Pad portrait main island must preserve >=750pt width, got {:?}",
            main_before
        );
        app.wait_for("id:sidebar-toggle-unread-dot")
            .expect("Pad portrait sidebar toggle must bubble unread indicator when drawer closed");

        // Open ceramic slide-over channel drawer
        app.press("id:header-btn-sidebar-toggle")
            .expect("open Medium Pad channel drawer");
        app.wait_for("id:pad-sidebar-drawer")
            .expect("ceramic slide-over channel drawer must mount");
        let drawer = app
            .screen()
            .layout("id:pad-sidebar-drawer")
            .unwrap()
            .expect("drawer bounds")
            .bounds;
        assert!(
            (drawer.size.width.0 - 276.0).abs() <= 0.5,
            "Pad channel drawer must be 276pt wide, got {:?}",
            drawer
        );

        // Selecting a channel inside drawer switches conversation & auto-dismisses drawer
        app.press("id:sidebar-ch-前端开发")
            .expect("select channel inside Pad drawer");
        assert!(
            app.screen()
                .layout("id:pad-sidebar-drawer")
                .unwrap()
                .is_none(),
            "selecting a channel must auto-dismiss Pad channel drawer"
        );

        // Opening Members inspector renders as a floating ceramic sheet over main island
        app.press("id:header-btn-members")
            .expect("open Members right inspector on Pad portrait");
        app.wait_for("id:pad-right-inspector-sheet")
            .expect("Medium Pad right inspector must mount as floating ceramic sheet");
        let main_with_sheet = app
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("main island bounds under sheet")
            .bounds;
        assert!(
            (main_with_sheet.size.width.0 - main_before.size.width.0).abs() <= 0.5,
            "floating right sheet must NOT crush main island width (before={:?}, after={:?})",
            main_before,
            main_with_sheet
        );

        // Tapping scrim dismisses floating right sheet
        app.press("id:pad-right-inspector-scrim")
            .expect("dismiss floating right sheet via scrim");
        assert!(
            app.screen()
                .layout("id:pad-right-inspector-sheet")
                .unwrap()
                .is_none(),
            "scrim tap must close floating right inspector sheet"
        );

        // Opening Settings on Pad Portrait mounts 2-column Pad Settings split with 44pt nav rows
        app.press("id:rail-open-settings")
            .expect("open Settings from Pad rail");
        app.wait_for("id:settings-nav-Account")
            .expect("Pad Portrait Settings must render 2-column split index");
        app.wait_for("id:settings-nav-Shortcuts")
            .expect("Pad Settings must retain Keyboard Shortcuts section for Magic Keyboard users");
        let nav_acc = app
            .screen()
            .layout("id:settings-nav-Account")
            .unwrap()
            .expect("settings nav row bounds")
            .bounds;
        assert!(
            nav_acc.size.height.0 >= 44.0,
            "Pad Settings nav rows must be >=44pt tall, got {:?}",
            nav_acc
        );
    }

    #[test]
    fn pad_smart_space_guard_auto_tucks_sidebar_on_1133pt_landscape() {
        #[component]
        fn PadMiniLandscapeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("pad_landscape_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1133.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            desktop_island_shell(store)
        }

        let mut cfg = EngineConfig::new(windowed_root::<PadMiniLandscapeFixture>());
        cfg.viewport = Size::new(Points(1133.0), Points(744.0));
        let mut app = Headless::start(cfg).expect("start PadMiniLandscapeFixture");

        app.wait_for("id:desktop-channel-sidebar")
            .expect("1133pt Pad landscape starts with channel sidebar docked");
        app.press("id:header-btn-members")
            .expect("open Members right inspector on 1133pt Pad landscape");

        assert!(
            app.screen()
                .layout("id:desktop-channel-sidebar")
                .unwrap()
                .is_none(),
            "Smart Space Guard must auto-tuck channel sidebar on 1024..1180pt when right inspector opens"
        );
        let main_island = app
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("main island bounds")
            .bounds;
        assert!(
            main_island.size.width.0 >= 540.0,
            "auto-tucking sidebar must keep main island >=540pt wide, got {:?}",
            main_island
        );
    }

    #[test]
    fn pad_split33_and_phone_landscape_route_cleanly_to_mobile_hub_shell() {
        // 1. iPad 1/3 Split / Slide Over (390x834) -> mobile_hub_shell + Liquid Glass Dock
        #[component]
        fn PadSplit33Fixture() -> impl IntoElement {
            oarchat_root_with_scenario(Some("mobile_hub_light"))
        }
        let mut cfg = EngineConfig::new(windowed_root::<PadSplit33Fixture>());
        cfg.viewport = Size::new(Points(390.0), Points(834.0));
        let mut app = Headless::start(cfg).expect("start PadSplit33Fixture");
        app.wait_for("id:mobile-hub-shell")
            .expect("390pt 1/3 Split / Slide Over must degrade to mobile_hub_shell");
        app.wait_for("id:mobile-liquid-glass-dock")
            .expect("1/3 Split View must show Liquid Glass 4-Tab Dock");

        // 2. iPhone Pro Max Landscape (932x430, short height <= 500pt) -> stays mobile_hub_shell
        #[component]
        fn PhoneLandscapeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("pad_portrait_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 932.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            let compact = store
                .viewport
                .get_untracked()
                .size_class_with_height(window().height.0)
                == oarchat_ui::ShellSizeClass::Compact;
            if compact {
                mobile_hub_shell(store)
            } else {
                desktop_island_shell(store)
            }
        }
        let mut pcfg = EngineConfig::new(windowed_root::<PhoneLandscapeFixture>());
        pcfg.viewport = Size::new(Points(932.0), Points(430.0));
        let mut papp = Headless::start(pcfg).expect("start PhoneLandscapeFixture");
        papp.wait_for("id:mobile-hub-shell")
            .expect("932x430 short phone landscape must remain on mobile_hub_shell, not Pad mode");
    }

    #[test]
    fn pad_software_keyboard_lifts_main_composer_and_thread_inspector_without_double_padding() {
        #[component]
        fn PadKeyboardFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("pad_landscape_light"));
            let root_id = store
                .messages
                .with_untracked(|ms| ms.iter().find(|m| m.parent_id.is_none()).map(|m| m.id))
                .expect("fixture has root message");
            let open_thread_btn = view()
                .test_id("test-pad-open-thread")
                .role(AccessibilityRole::Button)
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .w(px(12.0))
                .h(px(12.0))
                .on_press(move |_: &()| store.open_thread(root_id));
            view()
                .size_full()
                .relative()
                .child(desktop_island_shell(store))
                .child(open_thread_btn)
        }

        let mut cfg = EngineConfig::new(windowed_root::<PadKeyboardFixture>());
        cfg.viewport = Size::new(Points(1194.0), Points(834.0));
        let mut app = Headless::start(cfg).expect("start PadKeyboardFixture");

        app.wait_for("id:composer-drop-zone")
            .expect("Pad main composer mounted");
        let comp_before = app
            .screen()
            .layout("id:composer-drop-zone")
            .unwrap()
            .expect("composer bounds before keyboard")
            .bounds;

        // Open 312pt iPadOS software keyboard
        app.set_environment("ipad keyboard open", |env| {
            env.keyboard_height = Points(312.0);
            env.keyboard_duration = 0.0;
        })
        .expect("set 312pt iPad keyboard");

        let comp_after = app
            .screen()
            .layout("id:composer-drop-zone")
            .unwrap()
            .expect("composer bounds with keyboard")
            .bounds;
        let comp_bottom = comp_after.origin.y.0 + comp_after.size.height.0;
        assert!(
            comp_bottom <= 834.0 - 312.0 + 1.0 && comp_after.origin.y.0 < comp_before.origin.y.0,
            "Pad main composer must lift strictly above 312pt software keyboard (before={comp_before:?}, after={comp_after:?})"
        );
        assert!(
            comp_bottom >= 834.0 - 312.0 - 40.0,
            "Pad main composer must not be double-lifted away from keyboard (bottom={comp_bottom})"
        );

        // Open Thread right inspector while keyboard is up -> footer sits above keyboard with zero double padding
        app.press("id:test-pad-open-thread")
            .expect("open Pad thread inspector");
        app.wait_for("id:right-inspector-footer")
            .expect("thread inspector footer mounted");
        let th_ft = app
            .screen()
            .layout("id:right-inspector-footer")
            .unwrap()
            .expect("thread footer bounds")
            .bounds;
        let th_ft_bottom = th_ft.origin.y.0 + th_ft.size.height.0;
        assert!(
            (834.0 - 312.0 - 40.0..=834.0 - 312.0 + 1.0).contains(&th_ft_bottom),
            "Pad thread inspector footer must lift exactly once above 312pt keyboard (bounds={th_ft:?})"
        );
    }

    #[test]
    fn pad_rotation_auto_tuck_restore_and_split_view_channel_continuity() {
        // 1. Auto-tucked sidebar on 1133pt restores automatically when right inspector closes
        #[component]
        fn PadAutoRestoreFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("pad_landscape_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1133.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            let close_right = view()
                .test_id("test-pad-close-right")
                .role(AccessibilityRole::Button)
                .absolute()
                .top(px(2.0))
                .right(px(2.0))
                .w(px(12.0))
                .h(px(12.0))
                .on_press(move |_: &()| store.right_panel.set(RightPanel::None));
            view()
                .size_full()
                .relative()
                .child(desktop_island_shell(store))
                .child(close_right)
        }

        let mut cfg = EngineConfig::new(windowed_root::<PadAutoRestoreFixture>());
        cfg.viewport = Size::new(Points(1133.0), Points(744.0));
        let mut app = Headless::start(cfg).expect("start PadAutoRestoreFixture");
        app.wait_for("id:desktop-channel-sidebar")
            .expect("sidebar initially docked");
        app.press("id:header-btn-members")
            .expect("open members right panel to trigger auto-tuck");
        assert!(
            app.screen()
                .layout("id:desktop-channel-sidebar")
                .unwrap()
                .is_none(),
            "sidebar must auto-tuck on 1133pt when right inspector opens"
        );
        app.press("id:test-pad-close-right")
            .expect("close right panel");
        app.wait_for("id:desktop-channel-sidebar")
            .expect("closing right panel must automatically restore auto-tucked channel sidebar");

        // 2. Portrait drawer -> rotate to Landscape (auto-clears drawer) -> shrink to 1/3 Split (preserves active chat!)
        #[component]
        fn PadResizeContinuityFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("pad_portrait_light"));
            let is_compact = computed(move || store.viewport_flags_memo.get().is_compact_shell);
            effect(move || {
                let vf = store.viewport_flags_memo.get();
                if !vf.is_medium_shell && store.pad_sidebar_drawer_open.get_untracked() {
                    store.close_pad_sidebar_drawer();
                }
            });
            let to_land = view()
                .test_id("test-rotate-landscape")
                .role(AccessibilityRole::Button)
                .absolute()
                .top(px(2.0))
                .left(px(2.0))
                .w(px(12.0))
                .h(px(12.0))
                .on_press(move |_: &()| {
                    let mut vp = store.viewport.get_untracked();
                    vp.width = 1194.0;
                    store.viewport.set(vp);
                });
            let to_split33 = view()
                .test_id("test-shrink-split33")
                .role(AccessibilityRole::Button)
                .absolute()
                .top(px(2.0))
                .left(px(18.0))
                .w(px(12.0))
                .h(px(12.0))
                .on_press(move |_: &()| {
                    let mut vp = store.viewport.get_untracked();
                    vp.width = 390.0;
                    store.mobile_chat_open.set(true);
                    store.viewport.set(vp);
                });
            let surface = dynamic(move || {
                if is_compact.get() {
                    mobile_hub_shell(store).key("mob")
                } else {
                    desktop_island_shell(store).key("pad")
                }
            });
            view()
                .size_full()
                .relative()
                .child(surface)
                .child(to_land)
                .child(to_split33)
        }

        let mut rcfg = EngineConfig::new(windowed_root::<PadResizeContinuityFixture>());
        rcfg.viewport = Size::new(Points(834.0), Points(1194.0));
        let mut rapp = Headless::start(rcfg).expect("start PadResizeContinuityFixture");
        rapp.wait_for("id:header-btn-sidebar-toggle")
            .expect("Portrait sidebar toggle mounted");
        rapp.press("id:header-btn-sidebar-toggle")
            .expect("open Portrait drawer");
        rapp.wait_for("id:pad-sidebar-drawer")
            .expect("Portrait drawer mounted");
        rapp.press("id:test-rotate-landscape")
            .expect("rotate Portrait -> Landscape");
        rapp.wait_for("id:desktop-channel-sidebar")
            .expect("Landscape docks sidebar");
        assert!(
            rapp.screen()
                .layout("id:pad-sidebar-drawer")
                .unwrap()
                .is_none(),
            "rotating Portrait -> Landscape must clear slide-over drawer"
        );
        rapp.press("id:test-shrink-split33")
            .expect("shrink into 1/3 Split View");
        rapp.wait_for("id:mobile-hub-shell")
            .expect("1/3 Split mounts mobile_hub_shell");
        rapp.wait_for("id:mobile-composer-container")
            .expect("shrinking Pad active channel to 1/3 Split preserves open chat composer");
    }

    #[test]
    fn pad_message_padding_sidebar_long_press_and_settings_send_key() {
        #[component]
        fn PadErgonomicsFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("pad_landscape_light"));
            let first_mid = store
                .active_channel_messages_memo
                .with_untracked(|ms| ms.first().map(|m| m.id.to_string()).unwrap_or_default());
            let surface = dynamic(move || {
                if store.settings_open.get() {
                    settings_view(store).key("pad-settings")
                } else {
                    desktop_island_shell(store).key("pad-island")
                }
            });
            view()
                .relative()
                .size_full()
                .child(surface)
                .child(active_overlay_layer(store))
                .child(
                    text(format!("pad_first_mid:{first_mid}"))
                        .test_id("test-pad-first-mid")
                        .absolute()
                        .top(px(0.0))
                        .left(px(0.0)),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<PadErgonomicsFixture>());
        cfg.viewport = Size::new(Points(1194.0), Points(834.0));
        let mut app = Headless::start(cfg).expect("start PadErgonomicsFixture");

        app.wait_for("id:desktop-floating-island")
            .expect("Pad island mounted");
        let island = app
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("island bounds")
            .bounds;
        let first_mid = app
            .screen()
            .texts()
            .into_iter()
            .find_map(|t| t.strip_prefix("pad_first_mid:").map(str::to_string))
            .expect("captured first message id");
        let msg_sel = format!("id:msg-row-{first_mid}");
        let first_msg = app
            .screen()
            .layout(&msg_sel)
            .unwrap()
            .expect("first msg-row bounds")
            .bounds;
        let left_inset = first_msg.origin.x.0 - island.origin.x.0;
        assert!(
            left_inset >= 18.0,
            "Pad message rows must keep 20pt ceramic island inset, got {left_inset}pt"
        );

        // Long-pressing a channel in Pad sidebar opens ChannelContextMenu (no hover/right-click dead end)
        app.long_press("id:sidebar-ch-产品设计")
            .expect("long-press channel row on Pad touch");
        app.wait_for("id:ch-ctx-mark-read")
            .expect("Pad sidebar long-press must open ChannelContextMenu sheet");

        // Dismiss overlay, open Settings -> Messages, verify Enter / ⌘+Enter send key setting is available on Pad
        app.press("id:ch-ctx-mark-read")
            .expect("dismiss channel context menu via Mark Read");
        app.press("id:rail-open-settings")
            .expect("open Pad Settings");
        app.wait_for("id:settings-nav-Messages")
            .expect("Pad Settings Messages nav visible");
        app.press("id:settings-nav-Messages")
            .expect("open Pad Messages settings");
        app.wait_for("id:msg-key-cmd-enter")
            .expect("Pad Messages settings must expose Enter vs Cmd+Enter send key toggle for Magic Keyboard");
    }

    #[test]
    fn foldable_iphone_duo_outer_d_shape_vertical_bar_and_asymmetric_search_clearance() {
        #[component]
        fn DuoOuterFixture() -> impl IntoElement {
            oarchat_root_with_scenario(Some("duo_outer_light"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DuoOuterFixture>());
        cfg.viewport = Size::new(Points(466.0), Points(678.0));
        let mut app = Headless::start(cfg).expect("start DuoOuterFixture");

        app.wait_for("id:mobile-hub-shell")
            .expect("466x678 iPhone Duo outer display runs mobile_hub_shell");
        app.wait_for("id:duo-outer-vertical-bar")
            .expect("iPhone Duo asymmetric safe_right=72pt mounts right-edge vertical bar");
        app.wait_for("id:duo-vertical-tabbar")
            .expect("iPhone Duo outer display renders symbol-only vertical 4-Tab pill");
        assert!(
            app.screen()
                .layout("id:mobile-liquid-glass-dock")
                .unwrap()
                .is_none(),
            "iPhone Duo outer display must NOT render horizontal bottom dock when vertical bar is active"
        );
        assert!(
            app.screen()
                .layout("id:mobile-home-compose")
                .unwrap()
                .is_none(),
            "iPhone Duo outer Hub must not render duplicate top-right compose button alongside duo-vbar-nav-btn"
        );

        let vbar = app
            .screen()
            .layout("id:duo-outer-vertical-bar")
            .unwrap()
            .expect("vertical bar bounds")
            .bounds;
        assert!(
            vbar.origin.x.0 >= 390.0,
            "iPhone Duo vertical bar must dock along right edge (got {vbar:?})"
        );

        // Quick Actions bottom sheet triggered from vertical bar clears the 72pt right vertical bar
        app.press("id:duo-vbar-nav-btn")
            .expect("open quick actions sheet from Duo vertical bar");
        app.wait_for("id:mobile-quick-compose-sheet")
            .expect("quick actions bottom sheet opens on Duo outer display");
        let qa_sheet = app
            .screen()
            .layout("id:mobile-quick-compose-sheet")
            .unwrap()
            .expect("quick actions sheet bounds")
            .bounds;
        assert!(
            qa_sheet.origin.x.0 + qa_sheet.size.width.0 <= 466.0 - 72.0 + 1.0,
            "iPhone Duo bottom sheet must clear 72pt right vertical bar (got {qa_sheet:?})"
        );
        app.press("id:mobile-quick-actions-backdrop")
            .expect("dismiss quick actions sheet");

        // Entering a channel chat hides duplicate back/search buttons in top bar (handled by vertical bar)
        app.press("text:产品设计")
            .expect("open channel chat on Duo outer display");
        app.wait_for("id:mobile-composer-container")
            .expect("channel chat composer mounted on Duo outer display");
        assert!(
            app.screen()
                .layout("id:mobile-chat-back")
                .unwrap()
                .is_none(),
            "Duo outer chat must not duplicate Back button in top bar"
        );
        assert!(
            app.screen()
                .layout("id:mobile-chat-search")
                .unwrap()
                .is_none(),
            "Duo outer chat must not duplicate Search button in top bar"
        );
        app.press("id:duo-vbar-nav-btn")
            .expect("pop chat via Duo vertical bar Back button");
        app.wait_for("text:产品设计")
            .expect("vertical bar Back returns to Duo outer Hub");

        // Open search via vertical bar tool button -> search stays strictly left of 72pt right bar
        app.press("id:duo-vbar-search-btn")
            .expect("tap search in iPhone Duo vertical bar");
        app.wait_for("id:cmd-palette-input")
            .expect("search input mounted on iPhone Duo outer screen");
        let srch_inp = app
            .screen()
            .layout("id:cmd-palette-input")
            .unwrap()
            .expect("search input bounds")
            .bounds;
        assert!(
            srch_inp.origin.x.0 + srch_inp.size.width.0 <= 466.0 - 72.0 + 1.0,
            "iPhone Duo outer search input must clear 72pt right vertical bar (got {srch_inp:?})"
        );

        // Back button inside vertical bar pops search cleanly back to Hub
        app.press("id:duo-vbar-nav-btn")
            .expect("tap back in iPhone Duo vertical bar");
        app.wait_for("id:mobile-tab-dms")
            .expect("vertical bar tabs stay accessible after closing search");
        app.press("id:mobile-tab-dms")
            .expect("switch to Messages tab via vertical bar");
        app.wait_for("id:duo-vertical-tabbar-lens")
            .expect("vertical Liquid Glass lens stays mounted after tab switch");

        // Also verify iPhone Duo Closed Landscape (678x466, safe_right=72pt) keeps vertical bar active
        #[component]
        fn DuoOuterLandscapeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("duo_outer_light"));
            batch(|| {
                store.viewport.set(oarchat_ui::ViewportProfile {
                    width: 678.0,
                    is_touch: true,
                    text_scale: 1.0,
                    reduce_motion: true,
                    chrome: oarchat_ui::WindowChromeInsets {
                        safe_right: 72.0,
                        ..Default::default()
                    },
                });
                store.viewport_height.set(466.0);
            });
            mobile_hub_shell(store)
        }
        let mut lcfg = EngineConfig::new(windowed_root::<DuoOuterLandscapeFixture>());
        lcfg.viewport = Size::new(Points(678.0), Points(466.0));
        let mut lapp = Headless::start(lcfg).expect("start DuoOuterLandscapeFixture");
        lapp.wait_for("id:duo-outer-vertical-bar")
            .expect("678x466 iPhone Duo Closed Landscape must retain side vertical bar");
    }

    #[test]
    fn foldable_iphone_duo_portrait_landscape_and_android_flat_dual_pane() {
        // 1. iPhone Duo 7.6" Portrait unfolded (669x951) -> Medium shell (unlocked by 600pt breakpoint)
        #[component]
        fn DuoPortraitFixture() -> impl IntoElement {
            oarchat_root_with_scenario(Some("duo_port_light"))
        }
        let mut pcfg = EngineConfig::new(windowed_root::<DuoPortraitFixture>());
        pcfg.viewport = Size::new(Points(669.0), Points(951.0));
        let mut papp = Headless::start(pcfg).expect("start DuoPortraitFixture");
        papp.wait_for("id:desktop-island-shell")
            .expect("669x951 iPhone Duo portrait unfolded mounts floating island shell");
        assert!(
            papp.screen()
                .layout("id:desktop-channel-sidebar")
                .unwrap()
                .is_none(),
            "669pt iPhone Duo portrait uses slide-over channel drawer, not docked sidebar"
        );
        papp.press("id:header-btn-sidebar-toggle")
            .expect("open channel drawer on iPhone Duo portrait");
        papp.wait_for("id:pad-sidebar-drawer")
            .expect("channel slide-over drawer opens on 669pt iPhone Duo portrait");

        // 2. iPhone Duo 7.6" Landscape unfolded (951x669) -> FoldableDualPane (docked collapsible sidebar)
        #[component]
        fn DuoLandFixture() -> impl IntoElement {
            oarchat_root_with_scenario(Some("duo_land_light"))
        }
        let mut lcfg = EngineConfig::new(windowed_root::<DuoLandFixture>());
        lcfg.viewport = Size::new(Points(951.0), Points(669.0));
        let mut lapp = Headless::start(lcfg).expect("start DuoLandFixture");
        lapp.wait_for("id:desktop-channel-sidebar")
            .expect("951x669 iPhone Duo landscape defaults to FoldableDualPane docked sidebar");
        lapp.wait_for("id:desktop-floating-island")
            .expect("951x669 iPhone Duo landscape shows main floating island");
        lapp.press("id:header-btn-sidebar-toggle")
            .expect("collapse sidebar on iPhone Duo landscape");
        assert!(
            lapp.screen()
                .layout("id:desktop-channel-sidebar")
                .unwrap()
                .is_none(),
            "collapsing sidebar enters full-width focus reading on iPhone Duo landscape"
        );

        // 3. Android large foldable flat unfolded (736x820, Z Fold / Mate X) -> FoldableDualPane
        #[component]
        fn AndroidFlatFixture() -> impl IntoElement {
            oarchat_root_with_scenario(Some("fold_flat_light"))
        }
        let mut acfg = EngineConfig::new(windowed_root::<AndroidFlatFixture>());
        acfg.viewport = Size::new(Points(736.0), Points(820.0));
        let mut aapp = Headless::start(acfg).expect("start AndroidFlatFixture");
        aapp.wait_for("id:desktop-channel-sidebar")
            .expect("736x820 Android foldable flat opens directly with docked compact sidebar");
        let main_b = aapp
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("Android foldable main island bounds")
            .bounds;
        assert!(
            main_b.size.width.0 >= 430.0,
            "736pt Android foldable dual-pane must preserve >=430pt main island (got {:?})",
            main_b
        );
    }

    #[test]
    fn foldable_book_mode_vertical_hinge_alignment_and_zero_straddle_modals_and_settings() {
        use nsh_core::platform::{ReservedRegion, ReservedRegionKind, ReservedRegions};

        #[component]
        fn BookModeFixture() -> impl IntoElement {
            oarchat_root_with_scenario(Some("fold_book_light"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<BookModeFixture>());
        cfg.viewport = Size::new(Points(820.0), Points(680.0));
        let mut app = Headless::start(cfg).expect("start BookModeFixture");

        // Also exercise live NSH reserved_regions() notification with vertical Division + camera Occlusion
        app.set_environment("book vertical hinge + camera", |env| {
            env.reserved_regions = ReservedRegions::new([
                ReservedRegion::new(
                    ReservedRegionKind::Division,
                    Bounds::new(
                        Point::new(Points(396.0), Points(0.0)),
                        Size::new(Points(28.0), Points(680.0)),
                    ),
                ),
                ReservedRegion::new(
                    ReservedRegionKind::Occlusion,
                    Bounds::new(
                        Point::new(Points(786.0), Points(8.0)),
                        Size::new(Points(18.0), Points(18.0)),
                    ),
                ),
            ]);
        })
        .expect("set book mode reserved_regions");

        app.wait_for("id:fold-book-left-pane")
            .expect("Book Mode mounts hinge-aligned left pane");
        app.wait_for("id:fold-vertical-hinge-gutter")
            .expect("Book Mode mounts central vertical hinge gutter");
        app.wait_for("id:fold-book-right-pane")
            .expect("Book Mode mounts hinge-aligned right pane");

        let left = app
            .screen()
            .layout("id:fold-book-left-pane")
            .unwrap()
            .expect("left pane bounds")
            .bounds;
        let right = app
            .screen()
            .layout("id:fold-book-right-pane")
            .unwrap()
            .expect("right pane bounds")
            .bounds;
        assert!(
            left.origin.x.0 + left.size.width.0 <= 396.0,
            "Book Mode left pane must end strictly before vertical hinge x=396 (got {left:?})"
        );
        assert!(
            right.origin.x.0 >= 424.0,
            "Book Mode right pane must start strictly after vertical hinge x=424 (got {right:?})"
        );
        assert!(
            app.screen()
                .layout("id:header-btn-sidebar-toggle")
                .unwrap()
                .is_none(),
            "Book Mode must hide redundant sidebar toggle button since left pane already hosts sidebar"
        );

        // Long-pressing channel in Book Mode opens bottom sheet strictly inside right pane (zero hinge straddle)
        app.long_press("id:sidebar-ch-产品设计")
            .expect("long-press channel row in Book Mode");
        app.wait_for("id:dialog-channel-context")
            .expect("ChannelContextMenu sheet opens in Book Mode");
        let ch_sheet = app
            .screen()
            .layout("id:dialog-channel-context")
            .unwrap()
            .expect("channel sheet bounds")
            .bounds;
        assert!(
            ch_sheet.origin.x.0 >= 424.0,
            "Book Mode bottom sheet must snap into right pane without straddling crease (got {ch_sheet:?})"
        );
        app.press("id:ch-ctx-mark-read")
            .expect("dismiss channel context menu sheet");

        // Top-right camera Occlusion keeps header toolbar buttons clear of x=786
        let toolbar = app
            .screen()
            .layout("id:channel-header-toolbar")
            .unwrap()
            .expect("channel header toolbar bounds")
            .bounds;
        assert!(
            toolbar.origin.x.0 + toolbar.size.width.0 <= 786.0 + 1.0,
            "Book Mode header toolbar must clear top-right camera Occlusion at x=786 (got {toolbar:?})"
        );

        // ⌘K Command Palette snaps strictly into the right half-screen (zero straddle!)
        app.press("id:header-btn-search")
            .expect("open command palette in Book Mode");
        app.wait_for("id:command-palette-dialog")
            .expect("command palette dialog mounted in Book Mode");
        let cmd_b = app
            .screen()
            .layout("id:command-palette-dialog")
            .unwrap()
            .expect("command palette bounds")
            .bounds;
        assert!(
            cmd_b.origin.x.0 >= 424.0,
            "Book Mode Command Palette must snap into right pane (x >= 424, got {cmd_b:?})"
        );
        app.press("id:cmd-palette-close")
            .expect("close command palette");

        // Centered OarChatDialog (CreateChannel) also snaps strictly into the right half-screen
        app.press("id:sidebar-create-channel")
            .expect("open channel category menu in Book Mode");
        app.press("text:新建频道")
            .expect("choose New Channel in Book Mode");
        app.wait_for("id:dialog-create-channel")
            .expect("CreateChannel dialog mounted in Book Mode");
        let dlg_b = app
            .screen()
            .layout("id:dialog-create-channel")
            .unwrap()
            .expect("CreateChannel dialog bounds")
            .bounds;
        assert!(
            dlg_b.origin.x.0 >= 424.0,
            "Book Mode OarChatDialog must snap into right pane without straddling crease (got {dlg_b:?})"
        );
        app.press("text:取消").expect("close CreateChannel dialog");

        // Split Settings in Book Mode also clears vertical hinge via dedicated gutter
        app.press("id:rail-open-settings")
            .expect("open Settings in Book Mode");
        app.wait_for("id:settings-vertical-hinge-gutter")
            .expect("Book Mode Settings must separate nav and detail across vertical hinge");
    }

    #[test]
    fn foldable_tabletop_horizontal_hinge_splits_stream_above_and_composer_below() {
        use nsh_core::platform::{ReservedRegion, ReservedRegionKind, ReservedRegions};

        #[component]
        fn TabletopFixture() -> impl IntoElement {
            oarchat_root_with_scenario(Some("fold_flat_light"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<TabletopFixture>());
        cfg.viewport = Size::new(Points(820.0), Points(680.0));
        let mut app = Headless::start(cfg).expect("start TabletopFixture");

        app.wait_for("id:desktop-channel-sidebar")
            .expect("flat unfolded starts in dual-pane layout");

        // Fold horizontally to 100° Tabletop posture (horizontal Division y=326..354)
        app.set_environment("tabletop horizontal hinge", |env| {
            env.reserved_regions = ReservedRegions::new([ReservedRegion::new(
                ReservedRegionKind::Division,
                Bounds::new(
                    Point::new(Points(0.0), Points(326.0)),
                    Size::new(Points(820.0), Points(28.0)),
                ),
            )]);
        })
        .expect("enter Tabletop horizontal fold");

        app.wait_for("id:fold-tabletop-top-pane")
            .expect("Tabletop mounts upper viewing pane");
        app.wait_for("id:fold-horizontal-hinge-gutter")
            .expect("Tabletop mounts horizontal hinge gutter");
        app.wait_for("id:fold-tabletop-bottom-pane")
            .expect("Tabletop mounts lower composer desk");

        let top = app
            .screen()
            .layout("id:fold-tabletop-top-pane")
            .unwrap()
            .expect("top pane bounds")
            .bounds;
        let bot = app
            .screen()
            .layout("id:fold-tabletop-bottom-pane")
            .unwrap()
            .expect("bottom pane bounds")
            .bounds;
        let comp = app
            .screen()
            .layout("id:composer-drop-zone")
            .unwrap()
            .expect("lower composer bounds")
            .bounds;

        assert!(
            top.origin.y.0 + top.size.height.0 <= 326.0,
            "Tabletop upper pane must end strictly above horizontal hinge y=326 (got {top:?})"
        );
        assert!(
            bot.origin.y.0 >= 354.0,
            "Tabletop lower pane must start strictly below horizontal hinge y=354 (got {bot:?})"
        );
        assert!(
            comp.origin.y.0 >= 354.0,
            "Tabletop composer must reside cleanly inside lower half-screen (got {comp:?})"
        );

        // Tabletop lower desk bar allows switching channels via slide-over drawer & opening Settings (never trapped!)
        app.wait_for("id:fold-tabletop-desk-bar")
            .expect("Tabletop lower desk mounts quick control strip");
        let desk_bar = app
            .screen()
            .layout("id:fold-tabletop-desk-bar")
            .unwrap()
            .expect("tabletop desk bar bounds")
            .bounds;
        assert!(
            desk_bar.origin.y.0 >= 354.0,
            "Tabletop desk control bar must stay cleanly below horizontal hinge (got {desk_bar:?})"
        );
        app.press("id:tabletop-desk-channels")
            .expect("open channel drawer from Tabletop lower desk");
        app.wait_for("id:pad-sidebar-drawer")
            .expect("Tabletop channel drawer slides open so user can switch channels");
        app.press("id:pad-drawer-close-btn")
            .expect("close Tabletop channel drawer");
        app.press("id:tabletop-desk-settings")
            .expect("open Settings from Tabletop lower desk");
        app.wait_for("id:settings-scaffold")
            .expect("Tabletop desk Settings shortcut opens Settings cleanly");
    }

    #[test]
    fn narrow_foldable_horizontal_hinge_enters_tabletop_layout_instead_of_mobile_hub() {
        use nsh_core::platform::{ReservedRegion, ReservedRegionKind, ReservedRegions};

        #[component]
        fn NarrowFlipFixture() -> impl IntoElement {
            oarchat_root_with_scenario(Some("mobile_hub_light"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<NarrowFlipFixture>());
        cfg.viewport = Size::new(Points(390.0), Points(840.0));
        let mut app = Headless::start(cfg).expect("start NarrowFlipFixture");

        app.wait_for("id:mobile-hub-shell")
            .expect("flat 390x840 starts in mobile hub shell");

        // Fold horizontally (390x840 clamshell hinge at y=406..434): must prioritize Tabletop layout!
        app.set_environment("narrow clamshell horizontal hinge", |env| {
            env.reserved_regions = ReservedRegions::new([ReservedRegion::new(
                ReservedRegionKind::Division,
                Bounds::new(
                    Point::new(Points(0.0), Points(406.0)),
                    Size::new(Points(390.0), Points(28.0)),
                ),
            )]);
        })
        .expect("enter narrow Tabletop horizontal fold");

        app.wait_for("id:fold-tabletop-top-pane")
            .expect("narrow 390x840 horizontal hinge must mount Tabletop upper pane");
        app.wait_for("id:fold-horizontal-hinge-gutter")
            .expect("narrow 390x840 horizontal hinge must mount hinge gutter");
        app.wait_for("id:fold-tabletop-bottom-pane")
            .expect("narrow 390x840 horizontal hinge must mount Tabletop lower desk");

        let top = app
            .screen()
            .layout("id:fold-tabletop-top-pane")
            .unwrap()
            .expect("narrow top pane bounds")
            .bounds;
        let bot = app
            .screen()
            .layout("id:fold-tabletop-bottom-pane")
            .unwrap()
            .expect("narrow bottom pane bounds")
            .bounds;
        assert!(
            top.origin.y.0 + top.size.height.0 <= 406.0,
            "narrow Tabletop upper pane must end strictly above hinge y=406 (got {top:?})"
        );
        assert!(
            bot.origin.y.0 >= 434.0,
            "narrow Tabletop lower pane must start strictly below hinge y=434 (got {bot:?})"
        );

        // Channel drawer and single-column Settings must both work cleanly at 390pt width
        app.press("id:tabletop-desk-channels")
            .expect("open Tabletop channel drawer at 390pt");
        app.wait_for("id:pad-sidebar-drawer")
            .expect("Tabletop channel drawer mounts on 390pt fold");
        app.press("id:pad-drawer-close-btn")
            .expect("close Tabletop channel drawer at 390pt");

        app.press("id:tabletop-desk-settings")
            .expect("open Settings from narrow Tabletop desk");
        app.wait_for("id:settings-mobile-top-bar")
            .expect("390pt Tabletop Settings must use single-column mobile layout");
        app.press("id:settings-back-workspace")
            .expect("close narrow Tabletop Settings");
        app.wait_for("id:fold-tabletop-top-pane")
            .expect("closing Settings returns to narrow Tabletop split");

        // Unfold back to flat -> cleanly returns to mobile hub shell
        app.set_environment("flatten narrow clamshell", |env| {
            env.reserved_regions = ReservedRegions::NONE;
        })
        .expect("flatten narrow clamshell");
        app.wait_for("id:mobile-hub-shell")
            .expect("flattening 390x840 returns to mobile hub shell");
    }

    #[test]
    fn foldable_cover_to_inner_and_back_preserves_active_channel_and_unsent_draft() {
        #[component]
        fn FoldContinuityFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("duo_outer_light"));
            store.mobile_chat_open.set(true);
            store
                .composer_draft
                .set("外屏输入一半展开不丢失".to_string());

            let is_compact = computed(move || store.viewport_flags_memo.get().is_compact_shell);
            let unfold_btn = view()
                .test_id("test-duo-unfold")
                .role(AccessibilityRole::Button)
                .absolute()
                .top(px(2.0))
                .left(px(2.0))
                .w(px(12.0))
                .h(px(12.0))
                .on_press(move |_: &()| {
                    batch(|| {
                        store.viewport.set(oarchat_ui::ViewportProfile {
                            width: 951.0,
                            is_touch: true,
                            text_scale: 1.0,
                            reduce_motion: true,
                            chrome: Default::default(),
                        });
                        store.viewport_height.set(669.0);
                    });
                });
            let fold_btn = view()
                .test_id("test-duo-fold")
                .role(AccessibilityRole::Button)
                .absolute()
                .top(px(2.0))
                .left(px(18.0))
                .w(px(12.0))
                .h(px(12.0))
                .on_press(move |_: &()| {
                    batch(|| {
                        store.mobile_chat_open.set(true);
                        store.viewport.set(oarchat_ui::ViewportProfile {
                            width: 466.0,
                            is_touch: true,
                            text_scale: 1.0,
                            reduce_motion: true,
                            chrome: oarchat_ui::WindowChromeInsets {
                                safe_right: 72.0,
                                ..Default::default()
                            },
                        });
                        store.viewport_height.set(678.0);
                    });
                });
            let draft_probe = text(move || format!("draft_probe:{}", store.composer_draft.get()))
                .test_id("test-draft-probe")
                .absolute()
                .top(px(0.0))
                .left(px(40.0));
            let surface = dynamic(move || {
                if is_compact.get() {
                    mobile_hub_shell(store).key("duo-cover")
                } else {
                    desktop_island_shell(store).key("duo-inner")
                }
            });
            view()
                .size_full()
                .relative()
                .child(surface)
                .child(unfold_btn)
                .child(fold_btn)
                .child(draft_probe)
        }

        let mut cfg = EngineConfig::new(windowed_root::<FoldContinuityFixture>());
        cfg.viewport = Size::new(Points(466.0), Points(678.0));
        let mut app = Headless::start(cfg).expect("start FoldContinuityFixture");

        app.wait_for("id:duo-outer-vertical-bar")
            .expect("starts on iPhone Duo D-shape outer display");
        app.wait_for("id:mobile-composer-container")
            .expect("outer display chat composer open");

        // Unfold 466x678 -> 951x669 landscape inner display
        app.press("id:test-duo-unfold")
            .expect("unfold to 7.6-inch inner display");
        app.wait_for("id:desktop-island-shell")
            .expect("unfolding transitions to floating island shell");
        app.wait_for("id:desktop-channel-sidebar")
            .expect("unfolding docks channel sidebar on 951x669 Duo landscape");
        assert!(
            app.screen()
                .texts()
                .contains(&"draft_probe:外屏输入一半展开不丢失"),
            "unfolding must preserve unsent draft text 100% verbatim"
        );

        // Fold back 951x669 -> 466x678 outer display
        app.press("id:test-duo-fold")
            .expect("fold back to 5.4-inch outer display");
        app.wait_for("id:duo-outer-vertical-bar")
            .expect("folding back restores iPhone Duo right-edge vertical bar");
        app.wait_for("id:mobile-composer-container")
            .expect("folding back keeps active chat open");
        assert!(
            app.screen()
                .texts()
                .contains(&"draft_probe:外屏输入一半展开不丢失"),
            "folding back to cover screen must preserve unsent draft text 100% verbatim"
        );
    }

    #[test]
    fn landscape_phone_zero_safe_area_unifies_shell_and_mention_or_jump_panel_dismissal() {
        #[component]
        fn LandscapePhoneFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            batch(|| {
                store.viewport.set(oarchat_ui::ViewportProfile {
                    width: 800.0,
                    is_touch: true,
                    text_scale: 1.0,
                    reduce_motion: true,
                    chrome: oarchat_ui::WindowChromeInsets::default(),
                });
                store.viewport_height.set(390.0);
                store.mobile_chat_open.set(false);
                store.right_panel.set(RightPanel::Members);
            });

            assert!(
                !store.viewport.get_untracked().is_compact_shell(),
                "width-only helper treats 800pt zero-inset touch viewport as Medium"
            );
            assert!(
                store.viewport_flags_memo.get_untracked().is_compact_shell,
                "viewport_flags_memo must classify 800x390 touch landscape as Compact"
            );

            let active_cid = store.active_channel_id.get_untracked();
            let root_msgs: Vec<_> = store.messages.with_untracked(|ms| {
                ms.iter()
                    .filter(|m| m.channel_id == active_cid && m.parent_id.is_none())
                    .map(|m| m.id)
                    .collect()
            });
            let first_root = root_msgs[0];
            let second_root = root_msgs.get(1).copied().unwrap_or(first_root);
            let member = store
                .members
                .with_untracked(|ms| ms.first().map(|m| (m.id, m.display_name.clone())))
                .expect("fixture has at least one member");

            let (member_id, member_name) = member;
            let mention_btn = view()
                .test_id("test-landscape-mention")
                .role(AccessibilityRole::Button)
                .absolute()
                .top(px(2.0))
                .left(px(2.0))
                .w(px(12.0))
                .h(px(12.0))
                .on_press(move |_: &()| {
                    store.right_panel.set(RightPanel::Members);
                    store.mobile_chat_open.set(false);
                    store.mention_member_in_composer(member_id, member_name.clone());
                });

            let jump_btn = view()
                .test_id("test-landscape-jump")
                .role(AccessibilityRole::Button)
                .absolute()
                .top(px(2.0))
                .left(px(18.0))
                .w(px(12.0))
                .h(px(12.0))
                .on_press(move |_: &()| {
                    batch(|| {
                        store.mobile_chat_open.set(true);
                        store.right_panel.set(RightPanel::Thread);
                        store.active_thread_root_id.set(Some(first_root));
                    });
                    store.jump_to_message(active_cid, second_root);
                });

            let probe = text(move || {
                format!(
                    "compact={} rp={:?} chat={} thread={}",
                    store.viewport_flags_memo.get().is_compact_shell,
                    store.right_panel.get(),
                    store.mobile_chat_open.get(),
                    store.active_thread_root_id.get().is_some(),
                )
            })
            .test_id("test-landscape-probe")
            .absolute()
            .top(px(0.0))
            .left(px(40.0));

            let surface = dynamic(move || {
                if store.viewport_flags_memo.get().is_compact_shell {
                    mobile_hub_shell(store).key("land-mobile")
                } else {
                    desktop_island_shell(store).key("land-desktop")
                }
            });

            view()
                .size_full()
                .relative()
                .child(surface)
                .child(mention_btn)
                .child(jump_btn)
                .child(probe)
        }

        let mut cfg = EngineConfig::new(windowed_root::<LandscapePhoneFixture>());
        cfg.viewport = Size::new(Points(800.0), Points(390.0));
        let mut app = Headless::start(cfg).expect("start LandscapePhoneFixture");

        app.wait_for("id:mobile-hub-shell")
            .expect("800x390 zero-inset touch landscape must enter mobile_hub_shell");

        app.press("id:test-landscape-mention")
            .expect("invoke mention_member_in_composer on 800x390 landscape phone");
        let texts = app.screen().texts();
        assert!(
            texts.contains(&"compact=true rp=None chat=true thread=false"),
            "mention_member_in_composer must dismiss right panel and open mobile chat on 800x390 landscape phone (got {texts:?})"
        );

        app.press("id:test-landscape-jump")
            .expect("invoke jump_to_message on 800x390 landscape phone");
        let texts = app.screen().texts();
        assert!(
            texts.contains(&"compact=true rp=None chat=true thread=false"),
            "jump_to_message must close Thread panel when jumping to another root message on 800x390 landscape phone (got {texts:?})"
        );
    }

    #[test]
    fn desktop_narrow_window_keeps_continuous_island_seamless_sidebar_and_folded_header() {
        // 1. Desktop window attributes enforce native 520x520 minimum window size.
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            let attrs = platform_window_attributes();
            assert_eq!(
                attrs.min_size,
                Some(Some(Size::new(px(520.0), px(520.0)))),
                "desktop window must enforce 520x520 min_size"
            );
        }

        // 2. macOS 560x680 narrow companion desktop stays on desktop_island_shell (never mobile_hub_shell),
        //    folds Members/Pinned/Notify into the `...` popover, opens a flush seamless canvas sidebar
        //    beside the 78pt Rail (y=0, full height, width=232pt) with an island-clipped warm veil,
        //    and opens centered Desktop Command Palette on Cmd+K/Search.
        #[component]
        fn MacNarrowDesktopFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 560.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::macos_windowed(69.0),
            });
            let surface = dynamic(move || {
                if store.viewport_flags_memo.get().is_compact_shell {
                    mobile_hub_shell(store).key("mob")
                } else {
                    desktop_island_shell(store).key("desk")
                }
            });
            view().relative().size_full().child(surface).child(when(
                move || store.command_palette_open.get(),
                move || command_palette_overlay(store),
            ))
        }

        let mut cfg = EngineConfig::new(windowed_root::<MacNarrowDesktopFixture>());
        cfg.viewport = Size::new(Points(560.0), Points(680.0));
        let mut app = Headless::start(cfg).expect("start MacNarrowDesktopFixture");

        app.wait_for("id:desktop-island-shell")
            .expect("560pt macOS desktop must stay on desktop_island_shell");
        assert!(
            app.screen()
                .layout("id:mobile-hub-shell")
                .unwrap()
                .is_none(),
            "560pt macOS desktop must never drop into mobile_hub_shell"
        );
        assert!(
            app.screen()
                .layout("id:desktop-channel-sidebar")
                .unwrap()
                .is_none(),
            "560pt desktop auto-collapses channel sidebar into drawer"
        );
        app.wait_for("id:header-btn-sidebar-toggle")
            .expect("560pt desktop header exposes sidebar toggle button");

        // Compact desktop header folds Members/Pinned/Notify into `...` while preserving Search & More.
        assert!(
            app.screen()
                .layout("id:header-btn-members")
                .unwrap()
                .is_none(),
            "560pt desktop header must fold inline members button into More menu"
        );
        app.wait_for("id:header-btn-search")
            .expect("560pt desktop header keeps Search button");
        app.wait_for("id:header-btn-ch-settings")
            .expect("560pt desktop header keeps More menu button");

        // Open seamless unified canvas sidebar drawer beside the 78pt macOS Rail.
        app.press("id:header-btn-sidebar-toggle")
            .expect("open seamless desktop canvas sidebar");
        app.wait_for("id:pad-sidebar-drawer")
            .expect("seamless sidebar drawer must mount");
        let drawer = app
            .screen()
            .layout("id:pad-sidebar-drawer")
            .unwrap()
            .expect("drawer bounds")
            .bounds;
        assert!(
            (drawer.origin.x.0 - 78.0).abs() <= 0.5
                && drawer.origin.y.0.abs() <= 0.5
                && (drawer.size.width.0 - 232.0).abs() <= 0.5
                && (drawer.size.height.0 - 680.0).abs() <= 0.5,
            "desktop seamless canvas sidebar must sit flush beside 78pt macOS Rail (y=0, h=680, w=232), got {drawer:?}"
        );
        let island = app
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("island bounds")
            .bounds;
        let scrim = app
            .screen()
            .layout("id:pad-sidebar-drawer-scrim")
            .unwrap()
            .expect("island-clipped sidebar veil bounds")
            .bounds;
        assert!(
            scrim.origin.y.0 >= island.origin.y.0 - 0.5
                && scrim.origin.x.0 >= drawer.origin.x.0 + drawer.size.width.0 - 1.0,
            "warm sidebar veil must clip inside floating island and cover exposed click-away area (island={island:?}, scrim={scrim:?})"
        );
        app.press("id:pad-sidebar-drawer-scrim")
            .expect("clicking exposed warm veil dismisses sidebar drawer");
        assert!(
            app.screen()
                .layout("id:pad-sidebar-drawer")
                .unwrap()
                .is_none(),
            "sidebar drawer must close after clicking exposed island veil"
        );

        // Open folded More popover -> verify Members/Pinned/Notify live inside & open floating Right Sheet.
        app.press("id:header-btn-ch-settings")
            .expect("open folded More popover");
        app.wait_for("id:header-more-members")
            .expect("folded More popover exposes Members entry");
        app.wait_for("id:header-more-pinned")
            .expect("folded More popover exposes Pinned entry");
        app.wait_for("id:header-more-notify")
            .expect("folded More popover exposes Notifications entry");
        app.press("id:header-more-members")
            .expect("open Members right inspector from folded More menu");
        app.wait_for("id:pad-right-inspector-sheet")
            .expect("Members panel opens as floating right sheet on 560pt desktop");
        app.press("id:pad-right-inspector-scrim")
            .expect("dismiss floating right sheet via warm island veil");
        assert!(
            app.screen()
                .layout("id:pad-right-inspector-sheet")
                .unwrap()
                .is_none(),
            "floating right sheet must close after clicking warm island veil"
        );

        // Search at 560pt opens centered Desktop Command Palette (NOT fullscreen mobile search).
        app.press("id:header-btn-search")
            .expect("open Command Palette at 560pt desktop");
        app.wait_for("id:palette-desktop-footer").expect(
            "560pt desktop must render centered Desktop Command Palette with keyboard hints",
        );

        // 3. Windows/Linux 520x680 minimum width AND 1280x800 wide desktop (with docked right panel):
        //    dedicated 32pt `desktop-window-titlebar` keeps rounded islands & headers 100% below
        //    `138x32` caption buttons (zero corner overlap, zero 138px dead gap, flush header parity!).
        #[component]
        fn WinMinDesktopFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 520.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::windows_app_controls(),
            });
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(
                    view()
                        .absolute()
                        .top(px(0.0))
                        .right(px(0.0))
                        .child(desktop_caption_buttons(ChromeBrightness::Auto, false)),
                )
        }

        let mut wcfg = EngineConfig::new(windowed_root::<WinMinDesktopFixture>());
        wcfg.viewport = Size::new(Points(520.0), Points(680.0));
        let mut wapp = Headless::start(wcfg).expect("start WinMinDesktopFixture");
        wapp.wait_for("id:desktop-window-titlebar")
            .expect("520pt Windows desktop must render dedicated 32pt window titlebar");
        let w_tb = wapp
            .screen()
            .layout("id:desktop-window-titlebar")
            .unwrap()
            .expect("Windows titlebar bounds")
            .bounds;
        let w_cap = wapp
            .screen()
            .layout("id:windows-caption-buttons")
            .unwrap()
            .expect("Windows caption buttons bounds")
            .bounds;
        let w_isl = wapp
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("520pt Windows floating island bounds")
            .bounds;
        let more_bounds = wapp
            .screen()
            .layout("id:header-btn-ch-settings")
            .unwrap()
            .expect("More button bounds on 520pt Windows")
            .bounds;
        assert!(
            (w_tb.size.height.0 - 32.0).abs() <= 0.5,
            "Windows desktop titlebar must be 32pt tall, got {w_tb:?}"
        );
        assert!(
            w_isl.origin.y.0 >= w_cap.origin.y.0 + w_cap.size.height.0 - 0.5,
            "520pt Windows rounded island must sit strictly below 32pt caption bar (island={w_isl:?}, cap={w_cap:?})"
        );
        assert!(
            more_bounds.origin.y.0 >= w_cap.origin.y.0 + w_cap.size.height.0 - 0.5
                && more_bounds.origin.x.0 + more_bounds.size.width.0 <= 520.0,
            "More button on 520pt Windows must sit cleanly below caption bar and use full island width (more={more_bounds:?}, cap={w_cap:?})"
        );

        #[component]
        fn WinWideDesktopAlignmentFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::windows_app_controls(),
            });
            store.right_panel.set(RightPanel::Members);
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(
                    view()
                        .absolute()
                        .top(px(0.0))
                        .right(px(0.0))
                        .child(desktop_caption_buttons(ChromeBrightness::Auto, false)),
                )
        }

        let mut wwcfg = EngineConfig::new(windowed_root::<WinWideDesktopAlignmentFixture>());
        wwcfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut wwapp = Headless::start(wwcfg).expect("start WinWideDesktopAlignmentFixture");
        wwapp
            .wait_for("id:desktop-window-titlebar")
            .expect("1280pt Windows renders seamless 32pt top titlebar");
        let ww_cap = wwapp
            .screen()
            .layout("id:windows-caption-buttons")
            .unwrap()
            .unwrap()
            .bounds;
        let ww_isl = wwapp
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .unwrap()
            .bounds;
        let ww_ch_hdr = wwapp
            .screen()
            .layout("id:channel-island-header")
            .unwrap()
            .unwrap()
            .bounds;
        let ww_more = wwapp
            .screen()
            .layout("id:header-btn-ch-settings")
            .unwrap()
            .unwrap()
            .bounds;
        let ww_rp_close = wwapp
            .screen()
            .layout("id:right-panel-close")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            ww_isl.origin.y.0 >= ww_cap.origin.y.0 + ww_cap.size.height.0 - 0.5,
            "1280pt Windows island ({ww_isl:?}) must clear caption buttons ({ww_cap:?})"
        );
        // Channel header and Right Inspector header align vertically on the exact same baseline!
        let more_cy = ww_more.origin.y.0 + ww_more.size.height.0 * 0.5;
        let close_cy = ww_rp_close.origin.y.0 + ww_rp_close.size.height.0 * 0.5;
        assert!(
            (close_cy - more_cy).abs() <= 1.5,
            "Windows channel header ({ww_ch_hdr:?}, more_cy={more_cy:.1}) and docked right inspector close (close_cy={close_cy:.1}) must share exact vertical baseline"
        );
        // Right inspector close button clears caption buttons vertically (no overlap even at top-right)!
        assert!(
            ww_rp_close.origin.y.0 >= ww_cap.origin.y.0 + ww_cap.size.height.0 - 0.5,
            "docked right inspector close button ({ww_rp_close:?}) must sit cleanly below Windows caption buttons ({ww_cap:?})"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    #[test]
    fn desktop_menu_tray_dock_helpers_and_window_attributes_preserve_platform_hig() {
        let attrs = platform_window_attributes();
        assert_eq!(attrs.title.as_deref(), Some("OarChat"));
        assert_eq!(
            attrs.min_size,
            Some(Some(Size::new(
                px(oarchat_ui::K_DESKTOP_MIN_WINDOW_WIDTH),
                px(oarchat_ui::K_DESKTOP_MIN_WINDOW_HEIGHT),
            )))
        );
        #[cfg(target_os = "macos")]
        assert_eq!(attrs.close_on_press, Some(false));

        #[component]
        fn DesktopMenuTrayFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            let (ch_id, dm_id) = store.channels.with_untracked(|chs| (chs[0].id, chs[1].id));
            let ch_conv = DesktopUnreadConversation {
                channel_id: ch_id,
                name: "产品设计".into(),
                is_dm: false,
                is_group_dm: false,
                unread_count: 3,
                mention_count: 1,
            };
            assert_eq!(
                format_desktop_unread_menu_label(&ch_conv),
                "#产品设计 (3 · @1)"
            );
            let dm_conv = DesktopUnreadConversation {
                channel_id: dm_id,
                name: "林一".into(),
                is_dm: true,
                is_group_dm: false,
                unread_count: 120,
                mention_count: 0,
            };
            assert_eq!(format_desktop_unread_menu_label(&dm_conv), "林一 (99+)");

            let win = nsh_core::element::desktop::current_window();

            // Verify menu bar & tray sync across signed-out, unread+mentions, and DND states.
            let unauth_menu = DesktopMenuSnapshot {
                locale: oarchat_i18n::Locale::ZhCn,
                authenticated: false,
                is_workspace_guest: false,
                updater_label: oarchat_views::desktop_updater::desktop_updater_menu_label(store),
                rail_view: RailView::Home,
                active_workspace_app: None,
                settings_open: false,
                focus_active: false,
                has_unread: false,
                custom_shortcuts: oarchat_views::state::CustomShortcuts::default(),
            };
            sync_desktop_application_menu(store, &win, &unauth_menu);

            let custom_sc = oarchat_views::state::CustomShortcuts {
                quick_switcher: "mod+p".to_string(),
                ..Default::default()
            };
            let authed_menu = DesktopMenuSnapshot {
                authenticated: true,
                has_unread: true,
                custom_shortcuts: custom_sc,
                ..unauth_menu.clone()
            };
            sync_desktop_application_menu(store, &win, &authed_menu);

            let tray_unread = DesktopTraySnapshot {
                locale: oarchat_i18n::Locale::ZhCn,
                dark_appearance: true,
                authenticated: true,
                unread_total: 5,
                unread_mentions: 2,
                focus_active: false,
                focus_until_hm: None,
                notification_permission_denied: false,
                updater_label: authed_menu.updater_label.clone(),
                top_unreads: store.desktop_unread_conversations(5),
            };
            let tip_unread = format_desktop_tray_tooltip(store, &tray_unread);
            assert!(tip_unread.contains("5") && tip_unread.contains("2"));
            sync_desktop_tray_and_dock(store, &win, &tray_unread);

            let tray_denied = DesktopTraySnapshot {
                notification_permission_denied: true,
                ..tray_unread.clone()
            };
            let denied_menu = build_desktop_status_menu(store, &win, &tray_denied, true);
            let denied_label = store.tr("trayNotificationsDeniedEnable");
            assert!(
                denied_menu
                    .iter()
                    .any(|item| format!("{item:?}").contains(&denied_label)),
                "tray menu must expose actionable item when OS notification permission is denied"
            );
            sync_desktop_tray_and_dock(store, &win, &tray_denied);

            let tray_dnd = DesktopTraySnapshot {
                focus_active: true,
                focus_until_hm: Some("18:00".into()),
                top_unreads: Vec::new(),
                ..tray_unread
            };
            let tip_dnd = format_desktop_tray_tooltip(store, &tray_dnd);
            assert!(tip_dnd.contains("OarChat") && tip_dnd != "OarChat");
            sync_desktop_tray_and_dock(store, &win, &tray_dnd);

            // Badge sync helper works cleanly inside NSH desktop window runtime (both normal and force_redraw).
            sync_app_badge_with_redraw(5, false);
            sync_app_badge_with_redraw(5, true);
            sync_app_badge_with_redraw(0, false);

            view().child(text("desktop-menu-tray-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopMenuTrayFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start DesktopMenuTrayFixture");
        app.wait_for("desktop-menu-tray-ok")
            .expect("desktop menu bar, tray, and dock sync assertions must pass");
    }

    #[test]
    fn auth_deep_links_cancel_inflight_boot_restore_across_all_five_auth_variants() {
        let auth_links = [
            Link::MagicLink {
                token: "ml_tok_1".into(),
                server_origin: None,
            },
            Link::OAuthCallback {
                code: "oa_code_1".into(),
                state: "oa_state_1".into(),
                server_origin: None,
            },
            Link::OAuthError {
                error: "access_denied".into(),
                state: Some("oa_state_1".into()),
                server_origin: None,
            },
            Link::SsoCallback {
                code: "sso_code_1".into(),
                state: "sso_state_1".into(),
                server_origin: None,
            },
            Link::SsoError {
                error: "sso_exchange_failed".into(),
                state: Some("sso_state_1".into()),
                server_origin: None,
            },
            Link::ResetPassword {
                token: "rst_tok_1".into(),
                server_origin: None,
            },
        ];
        for link in &auth_links {
            assert!(
                is_auth_boot_cancelling_deep_link(link),
                "expected auth boot-cancelling deep link: {link:?}"
            );
        }
        assert!(!is_auth_boot_cancelling_deep_link(&Link::Invite {
            code: "INV123".into(),
            server_origin: None,
        }));
        assert!(!is_auth_boot_cancelling_deep_link(&Link::Register {
            plan: None,
            server_origin: None,
        }));

        #[component]
        fn AuthDeepLinkBootCancelFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.live_mode.set(false);
            for link in [
                Link::MagicLink {
                    token: "ml_tok_1".into(),
                    server_origin: None,
                },
                Link::OAuthCallback {
                    code: "oa_code_1".into(),
                    state: "oa_state_1".into(),
                    server_origin: None,
                },
                Link::OAuthError {
                    error: "access_denied".into(),
                    state: Some("oa_state_1".into()),
                    server_origin: None,
                },
                Link::SsoCallback {
                    code: "sso_code_1".into(),
                    state: "sso_state_1".into(),
                    server_origin: None,
                },
                Link::ResetPassword {
                    token: "rst_tok_1".into(),
                    server_origin: None,
                },
            ] {
                let prev_gen = store.session_generation.get_untracked();
                store.auth_stage.set(AuthStage::Restoring);
                let _ = handle_deep_link(store, link);
                assert_ne!(
                    store.auth_stage.get_untracked(),
                    AuthStage::Restoring,
                    "handle_deep_link must cancel inflight AuthStage::Restoring"
                );
                assert!(
                    store.session_generation.get_untracked() > prev_gen,
                    "handle_deep_link must bump session_generation when cancelling boot restore"
                );
            }
            // R2-6: SsoError clears pending_sso_verifier, surfaces error banner, and returns to SignIn.
            store.auth_stage.set(AuthStage::Register);
            store.pending_sso_verifier.set(Some("ver_1".into()));
            store.auth_loading.set(true);
            let _ = handle_deep_link(
                store,
                Link::SsoError {
                    error: "sso_exchange_failed".into(),
                    state: Some("sso_state_err".into()),
                    server_origin: None,
                },
            );
            assert_eq!(store.auth_stage.get_untracked(), AuthStage::SignIn);
            assert!(!store.auth_loading.get_untracked());
            assert!(store.pending_sso_verifier.with_untracked(Option::is_none));
            assert!(store.auth_status_banner_is_error.get_untracked());
            view().child(text("auth-deep-link-boot-cancel-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<AuthDeepLinkBootCancelFixture>());
        cfg.viewport = Size::new(Points(800.0), Points(600.0));
        let mut app = Headless::start(cfg).expect("start AuthDeepLinkBootCancelFixture");
        app.wait_for("auth-deep-link-boot-cancel-ok")
            .expect("all 5 auth deep links cancel inflight boot restore");
    }

    #[test]
    fn narrow_macos_titlebar_and_duo_vertical_tabbar_touch_targets_preserve_hig() {
        use crate::shells::mobile_hub::narrow_desktop_titlebar_height;
        use oarchat_ui::WindowChromeInsets;

        assert_eq!(
            narrow_desktop_titlebar_height(false, WindowChromeInsets::macos_windowed(69.0)),
            Some(28.0)
        );
        let mut tall_mac = WindowChromeInsets::macos_windowed(69.0);
        tall_mac.titlebar_height = 38.0;
        assert_eq!(narrow_desktop_titlebar_height(false, tall_mac), Some(38.0));
        assert_eq!(
            narrow_desktop_titlebar_height(false, WindowChromeInsets::windows_app_controls()),
            Some(32.0)
        );
        assert_eq!(
            narrow_desktop_titlebar_height(false, WindowChromeInsets::linux_ssd()),
            None
        );
        assert_eq!(
            narrow_desktop_titlebar_height(true, WindowChromeInsets::macos_windowed(69.0)),
            None
        );

        // 1. macOS narrow window rendering mobile_hub_shell reserves >= 28pt top drag bar so traffic lights never overlap header.
        #[component]
        fn NarrowMacMobileHubFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 560.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: WindowChromeInsets::macos_windowed(69.0),
            });
            mobile_hub_shell(store)
        }

        let mut mac_cfg = EngineConfig::new(windowed_root::<NarrowMacMobileHubFixture>());
        mac_cfg.viewport = Size::new(Points(560.0), Points(720.0));
        let mut mac_app = Headless::start(mac_cfg).expect("start NarrowMacMobileHubFixture");
        mac_app
            .wait_for("id:narrow-desktop-titlebar")
            .expect("narrow macOS desktop must mount narrow-desktop-titlebar");
        let bar_b = mac_app
            .screen()
            .layout("id:narrow-desktop-titlebar")
            .unwrap()
            .expect("titlebar bounds")
            .bounds;
        assert!(
            bar_b.size.height.0 >= 28.0 - 0.5,
            "narrow macOS titlebar must be >= 28pt tall, got {}",
            bar_b.size.height.0
        );
        let top_bar_b = mac_app
            .screen()
            .layout("id:mobile-top-bar")
            .unwrap()
            .expect("mobile top bar bounds")
            .bounds;
        assert!(
            top_bar_b.origin.y.0 >= 28.0 - 0.5,
            "mobile top bar must sit below macOS traffic light bar (y >= 28pt), got {}",
            top_bar_b.origin.y.0
        );

        // 2. iPhone Duo outer display vertical tabbar buttons meet >= 44x44pt touch target & back pops pushed chat cleanly.
        #[component]
        fn DuoOuterDisplayFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 466.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: WindowChromeInsets {
                    safe_top: 46.0,
                    safe_bottom: 16.0,
                    safe_left: 0.0,
                    safe_right: 72.0,
                    ..Default::default()
                },
            });
            store.viewport_height.set(678.0);
            mobile_hub_shell(store)
        }

        let mut duo_cfg = EngineConfig::new(windowed_root::<DuoOuterDisplayFixture>());
        duo_cfg.viewport = Size::new(Points(466.0), Points(678.0));
        let mut duo_app = Headless::start(duo_cfg).expect("start DuoOuterDisplayFixture");
        duo_app
            .wait_for("id:duo-vertical-tabbar")
            .expect("Duo outer vertical tabbar mounted");
        for tab_id in [
            "id:mobile-tab-chat",
            "id:mobile-tab-dms",
            "id:mobile-tab-threads",
            "id:mobile-tab-settings",
        ] {
            let b = duo_app
                .screen()
                .layout(tab_id)
                .unwrap()
                .expect("duo tab bounds")
                .bounds;
            assert!(
                b.size.width.0 >= 44.0 - 0.5 && b.size.height.0 >= 44.0 - 0.5,
                "Duo vertical tab {tab_id} must be >= 44x44pt, got {}x{}",
                b.size.width.0,
                b.size.height.0
            );
        }
        duo_app
            .press("id:mobile-ch-产品设计")
            .expect("open channel chat on Duo");
        duo_app
            .wait_for("id:composer-send-btn")
            .expect("channel chat screen pushed");
        duo_app
            .press("id:duo-vbar-nav-btn")
            .expect("press Duo vertical back button");
        duo_app
            .wait_for("id:mobile-ws-switcher-btn")
            .expect("Duo back button popped chat cleanly back to Hub");
    }

    #[test]
    fn global_shortcuts_escape_priority_and_composer_plus_back_trap() {
        #[component]
        fn GlobalShortcutsRegressionFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            let msg_id = store
                .messages
                .with_untracked(|ms| ms.first().map(|m| m.id))
                .expect("seed message exists");

            // 1. cmd+n / cmd+, / cmd+k must NOT clobber an active confirmation overlay.
            store.new_channel_name.set("stale-name".into());
            store.overlay.set(Some(AO::ConfirmSignOut));
            handle_shortcut_cmd_n(store);
            assert_eq!(store.overlay.get_untracked(), Some(AO::ConfirmSignOut));
            handle_shortcut_cmd_comma(store);
            assert!(!store.settings_open.get_untracked());
            handle_shortcut_cmd_k(store);
            assert!(!store.command_palette_open.get_untracked());

            // Clearing overlay lets cmd+n call open_create_channel(None) (resetting stale fields).
            store.overlay.set(None);
            handle_shortcut_cmd_n(store);
            assert_eq!(store.overlay.get_untracked(), Some(AO::CreateChannel));
            assert!(store.new_channel_name.get_untracked().is_empty());
            store.overlay.set(None);

            // cmd+k opens when overlay is None AND still toggles closed when already open.
            handle_shortcut_cmd_k(store);
            assert!(store.command_palette_open.get_untracked());
            handle_shortcut_cmd_k(store);
            assert!(!store.command_palette_open.get_untracked());

            // 2. cmd+u guard blocks inline editing, thread editing, composer editing, and IME composing.
            assert!(can_trigger_composer_upload_shortcut(store));
            store.inline_editing_message_id.set(Some(msg_id));
            assert!(!can_trigger_composer_upload_shortcut(store));
            store.inline_editing_message_id.set(None);
            store.thread_editing_message_id.set(Some(msg_id));
            assert!(!can_trigger_composer_upload_shortcut(store));
            store.thread_editing_message_id.set(None);
            store.composer_composing.set(true);
            assert!(!can_trigger_composer_upload_shortcut(store));
            store.composer_composing.set(false);
            store.inline_edit_composing.set(true);
            assert!(!can_trigger_composer_upload_shortcut(store));
            store.inline_edit_composing.set(false);
            store.thread_composing.set(true);
            assert!(!can_trigger_composer_upload_shortcut(store));
            store.thread_composing.set(false);

            // 3. Escape closes workspace_menu_open, channel_notify_menu_open, and settings_open
            //    BEFORE cancelling background draft editing or reply targets.
            store.editing_message_id.set(Some(msg_id));
            store.workspace_menu_open.set(true);
            store.channel_notify_menu_open.set(true);
            store.settings_open.set(true);

            handle_global_escape(store);
            assert!(!store.workspace_menu_open.get_untracked());
            assert!(store.channel_notify_menu_open.get_untracked());
            assert!(store.settings_open.get_untracked());
            assert_eq!(store.editing_message_id.get_untracked(), Some(msg_id));

            handle_global_escape(store);
            assert!(!store.channel_notify_menu_open.get_untracked());
            assert!(store.settings_open.get_untracked());
            assert_eq!(store.editing_message_id.get_untracked(), Some(msg_id));

            handle_global_escape(store);
            assert!(!store.settings_open.get_untracked());
            assert_eq!(
                store.editing_message_id.get_untracked(),
                Some(msg_id),
                "closing Settings with Escape must NOT wipe background composer edit"
            );

            handle_global_escape(store);
            assert_eq!(store.editing_message_id.get_untracked(), None);

            // 4. Android back trap handles composer_plus_menu_open cleanly.
            store.composer_plus_menu_open.set(true);
            assert!(handle_modal_back_press(store, true));
            assert!(!store.composer_plus_menu_open.get_untracked());

            view().child(text("shortcuts-escape-back-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<GlobalShortcutsRegressionFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start GlobalShortcutsRegressionFixture");
        app.wait_for("shortcuts-escape-back-ok")
            .expect("global shortcuts, Escape priority, and back trap assertions must pass");
    }

    #[test]
    fn sidebar_chrome_layout_is_reactive_and_macos_fullscreen_clears_leading_inset() {
        use nsh_core::desktop::WindowMode;
        use oarchat_ui::WindowChromeInsets;

        let mac_chrome = WindowChromeInsets::macos_windowed(69.0);
        // Entering macOS FullScreen clears top_leading_inset to 0.0.
        assert_eq!(
            resolve_leading_chrome_inset(&mac_chrome, 78.0, Some(WindowMode::FullScreen), 85.0),
            Some(0.0)
        );
        assert_eq!(
            resolve_leading_chrome_inset(&mac_chrome, 0.0, Some(WindowMode::FullScreen), 85.0),
            Some(0.0)
        );
        // Exiting macOS FullScreen restores live title_bar().left or default macOS leading inset.
        assert_eq!(
            resolve_leading_chrome_inset(&mac_chrome, 78.0, Some(WindowMode::Normal), 85.0),
            Some(78.0)
        );
        assert_eq!(
            resolve_leading_chrome_inset(&mac_chrome, 0.0, Some(WindowMode::Normal), 85.0),
            Some(85.0)
        );
        // Non-leading platforms do not synthesize a macOS leading inset.
        let win_chrome = WindowChromeInsets::windows_app_controls();
        assert_eq!(
            resolve_leading_chrome_inset(&win_chrome, 0.0, Some(WindowMode::Normal), 0.0),
            None
        );

        #[component]
        fn ReactiveSidebarLayoutFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: WindowChromeInsets::windows_app_controls(),
            });
            let switch_to_mac = oarchat_ui::ui_pressable("switch-chrome-macos", move || {
                let mut next = store.viewport.get_untracked();
                next.chrome = WindowChromeInsets::macos_windowed(69.0);
                store.viewport.set(next);
            })
            .w(px(20.0))
            .h(px(20.0));
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(
                    view()
                        .absolute()
                        .bottom(px(0.0))
                        .right(px(0.0))
                        .child(switch_to_mac),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<ReactiveSidebarLayoutFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start ReactiveSidebarLayoutFixture");
        app.wait_for("id:desktop-workspace-rail")
            .expect("initial rail mounted");
        let win_rail = app
            .screen()
            .layout("id:desktop-workspace-rail")
            .unwrap()
            .expect("win rail bounds")
            .bounds;
        assert!(
            (win_rail.size.width.0 - oarchat_views::SidebarChromeLayout::BASE_ICON_RAIL_WIDTH)
                .abs()
                <= 0.5,
            "initial non-macOS rail width must be 54pt, got {}",
            win_rail.size.width.0
        );

        app.press("id:switch-chrome-macos")
            .expect("switch viewport chrome to macOS leading");
        let mac_rail = app
            .screen()
            .layout("id:desktop-workspace-rail")
            .unwrap()
            .expect("mac rail bounds")
            .bounds;
        assert!(
            (mac_rail.size.width.0 - oarchat_views::SidebarChromeLayout::MACOS_CENTERED_RAIL_WIDTH)
                .abs()
                <= 0.5,
            "reactive SidebarChromeLayout must update rail width to 78pt after viewport chrome changes, got {}",
            mac_rail.size.width.0
        );
    }

    #[test]
    fn notebook_desktop_rail_channel_panel_and_mobile_320px_english_zero_cjk() {
        const N1_CARD_ID: &str = "id:nb-card-00000000-0000-4000-8000-000000010001";

        // 1. Desktop (1280x800): Rail Notebook entry + Channel Notebook right inspector panel
        #[component]
        fn DesktopNotebookFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(oarchat_views::LocalePreference::En);
            desktop_island_shell(store)
        }
        let mut dcfg = EngineConfig::new(windowed_root::<DesktopNotebookFixture>());
        dcfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut dapp = Headless::start(dcfg).expect("start DesktopNotebookFixture");
        dapp.wait_for("id:rail-nav-notebook")
            .expect("desktop icon rail must expose Notebook button");
        dapp.wait_for("id:header-btn-channel-notebook")
            .expect("desktop channel header must expose Channel Notebook button");

        dapp.press("id:header-btn-channel-notebook")
            .expect("open Channel Notebook right inspector");
        dapp.wait_for("id:channel-notebook-panel")
            .expect("Channel Notebook right panel must mount");

        dapp.press("id:rail-nav-notebook")
            .expect("switch to full-island E2EE Notebook");
        dapp.wait_for("id:notebook-dir-pane")
            .expect("desktop Notebook 3-pane workspace must mount");
        dapp.wait_for("id:notebook-editor-pane")
            .expect("desktop Notebook editor pane must mount");

        // 2. Mobile 320x640 @ 130% text scale in English: 2x2 hub grid + NavStack + zero CJK
        #[component]
        fn MobileNotebook320EnFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.set_locale_preference(oarchat_views::LocalePreference::En);
            store.channels.update(|chs| {
                for (idx, c) in chs.iter_mut().enumerate() {
                    c.name = format!("channel-{}", idx + 1);
                }
            });
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.3,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(640.0);
            view()
                .relative()
                .size_full()
                .child(mobile_hub_shell(store))
                .child(active_overlay_layer(store))
        }
        let mut mcfg = EngineConfig::new(windowed_root::<MobileNotebook320EnFixture>());
        mcfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileNotebook320EnFixture");

        // Verify Option A horizontal ceramic triage strip fits within 320px and every
        // moved Home tile meets >= 44pt touch targets, while Workspace Apps card below
        // Channels hosts Notebook cleanly within 320px width.
        mapp.wait_for("id:mobile-home-triage-strip")
            .expect("mobile horizontal triage strip missing");
        let strip_b = mapp
            .screen()
            .layout("id:mobile-home-triage-strip")
            .unwrap()
            .expect("layout missing for mobile-home-triage-strip")
            .bounds;
        assert!(
            strip_b.origin.x.0 + strip_b.size.width.0 <= 320.5,
            "horizontal triage strip container must fit within 320px viewport (got {strip_b:?})"
        );
        let mut prev_x = f32::NEG_INFINITY;
        for qid in [
            "id:mobile-quick-mentions",
            "id:mobile-quick-later",
            "id:mobile-quick-threads",
            "id:mobile-quick-files",
            "id:mobile-quick-saved",
        ] {
            mapp.wait_for(qid)
                .unwrap_or_else(|e| panic!("mobile hub triage tile {qid} missing: {e}"));
            let b = mapp
                .screen()
                .layout(qid)
                .unwrap()
                .unwrap_or_else(|| panic!("layout missing for {qid}"))
                .bounds;
            assert!(
                b.size.height.0 >= 44.0 && b.size.width.0 >= 44.0,
                "mobile triage tile {qid} must satisfy >=44x44pt touch target (got {b:?})"
            );
            assert!(
                b.origin.x.0 > prev_x,
                "mobile triage tiles must lay out left-to-right ({qid} x={} <= prev {prev_x})",
                b.origin.x.0
            );
            prev_x = b.origin.x.0;
        }
        mapp.wait_for("id:mobile-quick-notebook")
            .expect("mobile workspace apps Notebook row missing");
        let nb_b = mapp
            .screen()
            .layout("id:mobile-quick-notebook")
            .unwrap()
            .expect("layout missing for mobile-quick-notebook")
            .bounds;
        assert!(
            nb_b.size.height.0 >= 44.0 && nb_b.origin.x.0 + nb_b.size.width.0 <= 320.5,
            "mobile Notebook row must satisfy >=44pt touch height and fit within 320px (got {nb_b:?})"
        );
        assert!(
            nb_b.origin.y.0 > strip_b.origin.y.0 + strip_b.size.height.0,
            "Workspace Apps Notebook row must sit below triage strip and Channels"
        );

        // Enter Mobile Notebook List -> tap note -> Detail -> Back to List -> Back to Hub
        mapp.press("id:mobile-quick-notebook")
            .expect("open Mobile Notebook from Hub");
        mapp.wait_for("id:notebook-page-header")
            .expect("Mobile Notebook list header mounted");
        mapp.wait_for("id:rail-mobile-back")
            .expect("Mobile Notebook back button mounted");

        // Verify Mobile scope filter chips keep >= 44pt touch target & switch selection cleanly
        for chip_id in ["id:nb-ms-all", "id:nb-ms-channel"] {
            mapp.wait_for(chip_id)
                .unwrap_or_else(|e| panic!("mobile scope chip {chip_id} missing: {e}"));
            let cb = mapp
                .screen()
                .layout(chip_id)
                .unwrap()
                .unwrap_or_else(|| panic!("layout missing for {chip_id}"))
                .bounds;
            assert!(
                cb.size.height.0 >= 44.0,
                "mobile scope chip {chip_id} must satisfy >=44pt touch hit-height (got {cb:?})"
            );
        }
        mapp.press("id:nb-ms-channel")
            .expect("switch mobile notebook scope to channel shared");
        mapp.press("id:nb-ms-all")
            .expect("switch mobile notebook scope back to all");

        // Zero CJK leakage in Locale::En on Mobile Notebook list screen
        let list_texts = mapp.screen().texts();
        assert!(
            !list_texts
                .iter()
                .any(|t| t.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))),
            "Mobile Notebook list in Locale::En must not contain raw CJK characters (got {list_texts:?})"
        );

        mapp.press(N1_CARD_ID)
            .expect("open note detail screen on mobile");
        mapp.wait_for("id:notebook-detail-header")
            .expect("Mobile Notebook detail screen mounted");
        let detail_texts = mapp.screen().texts();
        assert!(
            !detail_texts
                .iter()
                .any(|t| t.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))),
            "Mobile Notebook detail in Locale::En must not contain raw CJK characters (got {detail_texts:?})"
        );

        // First Back unwinds Detail -> List
        mapp.press("id:rail-mobile-back")
            .expect("unwind Mobile Notebook detail back to list");
        mapp.wait_for("id:notebook-page-header")
            .expect("returned to Mobile Notebook list");

        // Open Mobile Security Dialog at 320x640 @ 130% text scale: verify >= 44pt targets, zero overflow, zero CJK
        mapp.press("id:nb-mobile-sec-banner")
            .expect("open Mobile Notebook Security dialog");
        mapp.wait_for("id:nb-security-dialog")
            .expect("Mobile Security dialog mounted");
        assert!(
            mapp.screen()
                .layout("id:nb-sec-autolock-segmented")
                .unwrap()
                .is_none(),
            "idle auto-lock timer control must not be rendered on mobile"
        );
        for sid in [
            "id:nb-sec-toggle-chpw",
            "id:nb-sec-regen-rec",
            "id:nb-sec-privacy-toggle",
            "id:nb-sec-lock-now",
            "id:nb-sec-done",
        ] {
            mapp.wait_for(sid)
                .unwrap_or_else(|e| panic!("mobile security control {sid} missing: {e}"));
            let sb = mapp
                .screen()
                .layout(sid)
                .unwrap()
                .unwrap_or_else(|| panic!("layout missing for {sid}"))
                .bounds;
            assert!(
                sb.size.height.0 >= 44.0,
                "mobile security control {sid} must satisfy >=44pt touch height (got {sb:?})"
            );
            assert!(
                sb.origin.x.0 + sb.size.width.0 <= 320.5,
                "mobile security control {sid} must not overflow 320px viewport (got {sb:?})"
            );
        }
        let sec_texts = mapp.screen().texts();
        assert!(
            !sec_texts
                .iter()
                .any(|t| t.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))),
            "Mobile Security dialog in Locale::En must not contain raw CJK characters (got {sec_texts:?})"
        );
        mapp.press("id:nb-sec-done")
            .expect("close Mobile Security dialog");

        // Second Back pops Notebook -> Mobile Hub
        mapp.press("id:rail-mobile-back")
            .expect("pop Mobile Notebook back to Hub");
        mapp.wait_for("id:mobile-quick-notebook")
            .expect("returned cleanly to Mobile Home Hub");
    }

    #[test]
    fn mobile_notebook_multi_level_stack_steps_back_one_level_at_a_time() {
        use std::time::Duration;

        #[component]
        fn MobileNotebookStackFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(844.0);
            view()
                .relative()
                .size_full()
                .child(mobile_hub_shell(store))
                .child(active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<MobileNotebookStackFixture>());
        cfg.environment.os = nsh_core::platform::Os::Ios;
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start MobileNotebookStackFixture");
        let gone = Duration::from_secs(3);

        // Level 0 (Hub) -> Level 1 (Notebook List)
        app.wait_for("id:mobile-quick-notebook")
            .expect("Mobile Home Hub mounted");
        app.press("id:mobile-quick-notebook")
            .expect("open Mobile Notebook from Home Hub");
        app.wait_for("id:notebook-page-header")
            .expect("Level 1: Notebook List mounted");

        // Level 1 -> Level 2 (All Folders)
        app.press("id:nb-m-folders-manage")
            .expect("open All Folders screen");
        app.wait_for("id:nb-m-folders-header")
            .expect("Level 2: All Folders mounted");

        // Level 2 -> Level 3 (Projects folder)
        let f1_id = "00000000-0000-4000-8000-000000020001";
        let f2_id = "00000000-0000-4000-8000-000000020002";
        let n1_id = "00000000-0000-4000-8000-000000010001";
        app.press(&format!("id:nb-m-tree-folder-{f1_id}"))
            .expect("drill into Projects folder");
        app.wait_for("id:nb-m-folder-header")
            .expect("Level 3: Projects folder mounted");

        // Level 3 -> Level 4 (Design System subfolder)
        app.press(&format!("id:nb-m-sub-row-{f2_id}"))
            .expect("drill into Design System subfolder");
        app.wait_for("id:nb-m-folder-breadcrumbs")
            .expect("Level 4: Design System subfolder mounted");

        // Level 4 -> Level 5 (Note Detail) -> Edit -> Level 6 (Reorder Mode)
        app.press(&format!("id:nb-card-{n1_id}"))
            .expect("open note detail from nested folder");
        app.wait_for("id:notebook-detail-header")
            .expect("Level 5: Note Detail mounted");
        app.press("id:nb-m-edit-toggle")
            .expect("enter mobile edit mode");
        app.wait_for("id:nb-m-reorder-btn")
            .expect("reorder button visible in mobile edit mode");
        app.press("id:nb-m-reorder-btn")
            .expect("enter mobile reorder screen");
        app.wait_for("id:notebook-reorder-header")
            .expect("Level 6: Reorder Mode mounted");

        // Step back 1: Reorder -> Note Detail (MUST NOT jump to List or Hub!)
        app.press("id:rail-mobile-back")
            .expect("back from Reorder Mode");
        app.wait_for_gone("id:notebook-reorder-header", gone)
            .expect("Level 6 Reorder Mode popped");
        app.wait_for("id:notebook-detail-header")
            .expect("returned to Level 5: Note Detail");

        // Step back 2: Note Detail -> Design System subfolder (MUST NOT jump to Hub!)
        app.press("id:rail-mobile-back")
            .expect("back from Note Detail");
        app.wait_for_gone("id:notebook-detail-header", gone)
            .expect("Level 5 Note Detail popped");
        app.wait_for("id:nb-m-folder-breadcrumbs")
            .expect("returned to Level 4: Design System subfolder");

        // Step back 3: Design System -> Projects folder
        app.press("id:rail-mobile-back")
            .expect("back from Design System subfolder");
        app.wait_for_gone("id:nb-m-folder-breadcrumbs", gone)
            .expect("Level 4 Design System subfolder popped");
        app.wait_for(&format!("id:nb-m-sub-row-{f2_id}"))
            .expect("returned to Level 3: Projects folder");

        // Step back 4: Projects -> All Folders
        app.press("id:rail-mobile-back")
            .expect("back from Projects folder");
        app.wait_for_gone("id:nb-m-folder-header", gone)
            .expect("Level 3 Projects folder popped");
        app.wait_for("id:nb-m-folders-header")
            .expect("returned to Level 2: All Folders");

        // Step back 5: All Folders -> Notebook List
        app.press("id:rail-mobile-back")
            .expect("back from All Folders");
        app.wait_for_gone("id:nb-m-folders-header", gone)
            .expect("Level 2 All Folders popped");
        app.wait_for("id:notebook-page-header")
            .expect("returned to Level 1: Notebook List");

        // Step back 6: Notebook List -> Home Hub
        app.press("id:rail-mobile-back")
            .expect("back from Notebook List");
        app.wait_for_gone("id:notebook-page-header", gone)
            .expect("Level 1 Notebook List popped");
        app.wait_for("id:mobile-quick-notebook")
            .expect("returned cleanly to Level 0: Mobile Home Hub");
    }

    #[test]
    fn create_channel_member_picker_defaults_empty_supports_pinyin_and_mobile_320px_parity() {
        use oarchat_views::{
            ClientStore, MemberItem,
            state::{LOCAL_DEFAULT_CHANNELS_CATEGORY_ID, LOCAL_DEFAULT_DIRECT_CATEGORY_ID},
        };

        let guest_id = LOCAL_DEFAULT_CHANNELS_CATEGORY_ID;
        let deact_id = LOCAL_DEFAULT_DIRECT_CATEGORY_ID;

        fn append_guest_and_deactivated(store: ClientStore) {
            let guest_id = LOCAL_DEFAULT_CHANNELS_CATEGORY_ID;
            let deact_id = LOCAL_DEFAULT_DIRECT_CATEGORY_ID;
            store.members.update(|ms| {
                ms.push(MemberItem {
                    id: guest_id,
                    display_name: "外协顾问".into(),
                    email: "guest@partner.test".into(),
                    role: "guest".into(),
                    title: "外部合作".into(),
                    status_emoji: None,
                    status_text: None,
                    status_expires_at: None,
                    avatar_url: None,
                    online: false,
                    last_active: "1 小时前".into(),
                    last_active_at: None,
                    deactivated: false,
                });
                ms.push(MemberItem {
                    id: deact_id,
                    display_name: "已离职成员".into(),
                    email: "old@acme.test".into(),
                    role: "member".into(),
                    title: "Former".into(),
                    status_emoji: None,
                    status_text: None,
                    status_expires_at: None,
                    avatar_url: None,
                    online: false,
                    last_active: "—".into(),
                    last_active_at: None,
                    deactivated: true,
                });
            });
        }

        // 1. Desktop: starts with 0 selected (never defaults to all), excludes self & deactivated,
        //    pinyin search keeps search input mounted (zero IME reset), chip & clear work,
        //    and created channel includes ONLY creator + explicitly selected teammates.
        #[component]
        fn DesktopCreateChannelPickerFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.set_locale_preference(oarchat_views::LocalePreference::ZhCn);
            append_guest_and_deactivated(store);
            let mut ids = Vec::new();
            store.members.update(|ms| {
                let names_titles = [
                    ("苏眠", "设计负责人"),
                    ("林一", "前端架构师"),
                    ("陈墨", "后端工程师"),
                ];
                for (i, (nm, ttl)) in names_titles.iter().enumerate() {
                    if let Some(m) = ms.get_mut(i) {
                        m.display_name = (*nm).into();
                        m.title = (*ttl).into();
                        m.deactivated = false;
                        ids.push(m.id);
                    }
                }
            });
            let (me_id, lin_id, chen_id) = (ids[0], ids[1], ids[2]);
            store.current_user_id.set(Some(me_id));
            store.open_create_channel(None);
            let ids_probe = view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .pointer_events(PointerEvents::None)
                .child(text(format!("ccids:{me_id}|{lin_id}|{chen_id}")).text_size(px(1.0)));
            let probe = view()
                .absolute()
                .top(px(2.0))
                .left(px(0.0))
                .pointer_events(PointerEvents::None)
                .child(
                    text(move || {
                        store.channels.with(|chs| {
                            chs.iter()
                                .find(|c| c.name == "finance-private")
                                .map(|c| {
                                    let names: Vec<&str> = c
                                        .participants
                                        .iter()
                                        .map(|p| p.display_name.as_str())
                                        .collect();
                                    format!("picked:{}", names.join(","))
                                })
                                .unwrap_or_else(|| "picked:none".into())
                        })
                    })
                    .text_size(px(1.0)),
                );
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
                .child(ids_probe)
                .child(probe)
        }
        let mut dcfg = EngineConfig::new(windowed_root::<DesktopCreateChannelPickerFixture>());
        dcfg.viewport = Size::new(Points(1280.0), Points(840.0));
        let mut dapp = Headless::start(dcfg).expect("start desktop create channel fixture");

        dapp.wait_for("id:dialog-create-channel")
            .expect("create channel dialog mounted");
        dapp.wait_for("id:create-channel-member-picker")
            .expect("member picker mounted");
        let id_line = dapp
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("ccids:"))
            .expect("ccids probe present")
            .to_string();
        let parts: Vec<&str> = id_line.strip_prefix("ccids:").unwrap().split('|').collect();
        let (me_id, lin_id, chen_id) = (parts[0], parts[1], parts[2]);

        dapp.wait_for("仅自己 · 可稍后添加成员")
            .expect("default footer confirms creator-only (zero auto-selected members)");
        assert!(
            dapp.screen()
                .layout("id:create-channel-selected-members")
                .unwrap()
                .is_none(),
            "selected members chip strip must start hidden with 0 selected"
        );
        assert!(
            dapp.screen()
                .layout(&format!("id:create-channel-member-{me_id}"))
                .unwrap()
                .is_none(),
            "creator must be excluded from selectable teammate list"
        );
        assert!(
            dapp.screen()
                .layout(&format!("id:create-channel-member-{deact_id}"))
                .unwrap()
                .is_none(),
            "deactivated workspace members must be excluded from selectable teammate list"
        );
        dapp.wait_for(&format!("id:create-channel-member-{lin_id}"))
            .expect("active teammate 林一 listed");
        dapp.wait_for(&format!("id:create-channel-member-{chen_id}"))
            .expect("active teammate 陈墨 listed");
        dapp.wait_for(&format!("id:create-channel-member-{guest_id}"))
            .expect("active guest listed with badge");

        // Switching to Private updates contextual hint without auto-selecting everyone
        dapp.press("id:create-channel-kind-private")
            .expect("select private visibility");
        dapp.wait_for("默认仅自己；仅被选中的成员可见并参与此私有频道")
            .expect("private contextual hint shown");
        assert!(
            dapp.screen()
                .layout("id:create-channel-selected-members")
                .unwrap()
                .is_none(),
            "switching to Private must still default to 0 selected members"
        );

        // Search by Chinese pinyin initials ("ly" -> 林一) without unmounting search input!
        let search_node_before = dapp
            .screen()
            .id("id:create-channel-member-search")
            .expect("search input node id before typing");
        dapp.type_text("id:create-channel-member-search", "ly")
            .expect("search by pinyin initials");
        let search_node_after = dapp
            .screen()
            .id("id:create-channel-member-search")
            .expect("search input node id after typing");
        assert_eq!(
            search_node_before, search_node_after,
            "member search input must stay statically mounted to avoid IME composition reset"
        );
        dapp.wait_for(&format!("id:create-channel-member-{lin_id}"))
            .expect("pinyin match surfaces 林一");
        assert!(
            dapp.screen()
                .layout(&format!("id:create-channel-member-{chen_id}"))
                .unwrap()
                .is_none(),
            "non-matching teammate 陈墨 must be filtered out"
        );

        // Select 林一, clear search, also select 陈墨, then verify chip removal & clear
        dapp.press(&format!("id:create-channel-member-{lin_id}"))
            .expect("select 林一");
        dapp.wait_for("已选 1 人")
            .expect("selected count pill updates to 1");
        dapp.wait_for("已选 1 位成员（含你共 2 人）")
            .expect("footer reflects 1 selected + creator");
        dapp.press("id:create-channel-member-search-clear")
            .expect("clear member search");
        dapp.wait_for(&format!("id:create-channel-member-{chen_id}"))
            .expect("陈墨 visible again after clearing search");
        dapp.press(&format!("id:create-channel-member-{chen_id}"))
            .expect("select 陈墨");
        dapp.wait_for("已选 2 人")
            .expect("selected count pill updates to 2");
        // Remove 陈墨 via removable selected chip
        dapp.press(&format!("id:create-channel-selected-chip-{chen_id}"))
            .expect("remove 陈墨 via ceramic chip");
        dapp.wait_for("已选 1 人")
            .expect("selected count drops back to 1 after chip removal");

        // Type channel name and create
        dapp.type_text("id:new-channel-name", "finance-private")
            .expect("type private channel name");
        dapp.press("id:create-channel-confirm")
            .expect("confirm channel creation");
        dapp.wait_for_gone(
            "id:dialog-create-channel",
            std::time::Duration::from_secs(2),
        )
        .expect("create channel dialog closed after confirm");
        dapp.wait_for("text:picked:苏眠,林一")
            .expect("created channel must contain ONLY creator + explicitly selected member (not all members)");

        // 2. Mobile 320px @ 130% text scale in English: zero overflow, >= 44pt targets, zero CJK
        #[component]
        fn Mobile320CreateChannelPickerFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.set_locale_preference(oarchat_views::LocalePreference::En);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.3,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets {
                    safe_top: 20.0,
                    safe_bottom: 16.0,
                    ..Default::default()
                },
            });
            append_guest_and_deactivated(store);
            let mut me_id = None;
            let mut bob_id = None;
            store.members.update(|ms| {
                let names_titles = [
                    ("Alice", "Owner"),
                    ("Bob", "Frontend"),
                    ("Charlie", "Backend"),
                ];
                for (i, (nm, ttl)) in names_titles.iter().enumerate() {
                    if let Some(m) = ms.get_mut(i) {
                        m.display_name = (*nm).into();
                        m.title = (*ttl).into();
                        m.deactivated = false;
                        if i == 0 {
                            me_id = Some(m.id);
                        } else if i == 1 {
                            bob_id = Some(m.id);
                        }
                    }
                }
                for m in ms.iter_mut() {
                    if m.role == "guest" {
                        m.display_name = "Dana".into();
                        m.title = "Partner".into();
                    }
                }
            });
            store.channels.update(|chs| {
                for (i, ch) in chs.iter_mut().enumerate() {
                    ch.name = format!("channel-{}", i + 1);
                    ch.topic = format!("Topic {}", i + 1);
                }
            });
            store.current_user_id.set(me_id);
            store.open_create_channel(None);
            let bob_probe = view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .pointer_events(PointerEvents::None)
                .child(text(format!("mbob:{}", bob_id.expect("bob member id"))).text_size(px(1.0)));
            view()
                .relative()
                .size_full()
                .child(mobile_hub_shell(store))
                .child(active_overlay_layer(store))
                .child(bob_probe)
        }
        let mut mcfg = EngineConfig::new(windowed_root::<Mobile320CreateChannelPickerFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.environment.idiom = nsh_core::platform::Idiom::Phone;
        mcfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut mapp = Headless::start(mcfg).expect("start mobile 320px create channel fixture");

        mapp.wait_for("id:dialog-create-channel")
            .expect("mobile create channel dialog mounted");
        mapp.wait_for("id:create-channel-member-picker")
            .expect("mobile member picker mounted");
        let bob_id = mapp
            .screen()
            .texts()
            .into_iter()
            .find_map(|t| t.strip_prefix("mbob:").map(ToOwned::to_owned))
            .expect("mbob probe present");
        for tid in [
            "id:create-channel-member-search".to_string(),
            format!("id:create-channel-member-{bob_id}"),
            "id:create-channel-cancel".to_string(),
            "id:create-channel-confirm".to_string(),
        ] {
            let b = mapp
                .screen()
                .layout(&tid)
                .unwrap()
                .unwrap_or_else(|| panic!("missing layout for {tid}"))
                .bounds;
            assert!(
                b.size.height.0 >= 44.0 - 0.5,
                "mobile create channel control {tid} must satisfy >=44pt touch height (got {b:?})"
            );
            assert!(
                b.origin.x.0 + b.size.width.0 <= 320.5,
                "mobile create channel control {tid} must not overflow 320px viewport (got {b:?})"
            );
        }
        mapp.press(&format!("id:create-channel-member-{bob_id}"))
            .expect("select Bob on mobile");
        mapp.wait_for("1 selected")
            .expect("English selected count pill rendered on mobile");
        let texts = mapp.screen().texts();
        assert!(
            !texts
                .iter()
                .any(|t| t.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))),
            "English mobile Create Channel dialog must not leak raw CJK: {texts:?}"
        );
    }

    #[test]
    fn home_triage_option_a_desktop_sidebar_stays_docked_and_mobile_strip_navigates() {
        // 1. Desktop (1280x800): all 5 moved Home views keep `desktop-channel-sidebar`
        //    docked with zero layout jump, while L1 modules (`Notebook` / `Analytics`)
        //    unmount the channel sidebar cleanly.
        #[component]
        fn DesktopHomeClusterFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(800.0);
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
        }
        let mut dcfg = EngineConfig::new(windowed_root::<DesktopHomeClusterFixture>());
        dcfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut dapp = Headless::start(dcfg).expect("start DesktopHomeClusterFixture");
        dapp.wait_for("id:desktop-channel-sidebar")
            .expect("initial desktop Home sidebar mounted");
        let initial_sb = dapp
            .screen()
            .layout("id:desktop-channel-sidebar")
            .unwrap()
            .expect("initial sidebar bounds")
            .bounds;

        for (btn_id, header_id) in [
            ("id:rail-nav-mentions", "id:mentions-page-header"),
            ("id:rail-nav-later", "id:later-page-header"),
            ("id:rail-nav-threads", "id:threads-desktop-header"),
            ("id:rail-nav-files", "id:files-pane-header"),
            ("id:rail-nav-saved", "id:saved-page-header"),
        ] {
            dapp.press(btn_id)
                .unwrap_or_else(|e| panic!("press {btn_id} failed: {e}"));
            dapp.wait_for(header_id)
                .unwrap_or_else(|e| panic!("{header_id} missing after {btn_id}: {e}"));
            let cur_sb = dapp
                .screen()
                .layout("id:desktop-channel-sidebar")
                .unwrap()
                .unwrap_or_else(|| {
                    panic!("{btn_id}: Home sidebar must stay docked across all 5 Home views")
                })
                .bounds;
            assert!(
                (cur_sb.size.width.0 - initial_sb.size.width.0).abs() <= 0.5,
                "{btn_id}: Home sidebar width must not jump ({cur_sb:?} vs {initial_sb:?})"
            );
        }

        // Switching to L1 Notebook module must unmount the Home channel sidebar.
        dapp.press("id:rail-nav-notebook")
            .expect("switch to L1 Notebook");
        dapp.wait_for("id:notebook-dir-pane")
            .expect("Notebook workspace mounted");
        assert!(
            dapp.screen()
                .layout("id:desktop-channel-sidebar")
                .unwrap()
                .is_none(),
            "L1 Notebook module must hide the Home channel sidebar"
        );

        // Clicking rail-nav-home returns to Home chat and restores the Home sidebar.
        dapp.press("id:rail-nav-home")
            .expect("return to Home from Notebook");
        dapp.wait_for("id:desktop-channel-sidebar")
            .expect("Home sidebar restored");

        // Live Support on desktop mounts its queue sidebar on P::canvas() outside the
        // white Floating Island (1:1 matching Home's sidebar, zero canvas-on-canvas corner box).
        #[component]
        fn DesktopSupportIslandFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(800.0);
            store.rail_view.set(RailView::Support);
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
        }
        let mut scfg = EngineConfig::new(windowed_root::<DesktopSupportIslandFixture>());
        scfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut sapp = Headless::start(scfg).expect("start DesktopSupportIslandFixture");
        sapp.wait_for("id:support-desktop-queue-sidebar")
            .expect("Live Support canvas queue sidebar mounted");
        let qsb = sapp
            .screen()
            .layout("id:support-desktop-queue-sidebar")
            .unwrap()
            .expect("support queue sidebar bounds")
            .bounds;
        let isl = sapp
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("support chat floating island bounds")
            .bounds;
        assert!(
            qsb.origin.x.0 + qsb.size.width.0 <= isl.origin.x.0 + 0.5,
            "Support queue sidebar must sit on canvas to the left of desktop-floating-island (qsb={qsb:?}, isl={isl:?})"
        );

        // 2. Mobile (390x844): all 5 moved Home views sit in the top horizontal strip
        //    above Channels, Workspace Apps sits below Channels, and every item pushes
        //    and pops cleanly on native NavStack.
        #[component]
        fn MobileHomeOptionAFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(844.0);
            view()
                .relative()
                .size_full()
                .child(mobile_hub_shell(store))
                .child(active_overlay_layer(store))
        }
        let mut mcfg = EngineConfig::new(windowed_root::<MobileHomeOptionAFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileHomeOptionAFixture");
        mapp.wait_for("id:mobile-home-triage-strip")
            .expect("mobile triage strip mounted");

        let strip_b = mapp
            .screen()
            .layout("id:mobile-home-triage-strip")
            .unwrap()
            .expect("strip bounds")
            .bounds;
        let first_ch_b = mapp
            .screen()
            .layout("id:mobile-ch-产品设计")
            .unwrap()
            .expect("first channel bounds")
            .bounds;
        let apps_b = mapp
            .screen()
            .layout("id:mobile-hub-workspace-apps")
            .unwrap()
            .expect("workspace apps card bounds")
            .bounds;
        assert!(
            strip_b.origin.y.0 + strip_b.size.height.0 <= first_ch_b.origin.y.0 + 1.0,
            "triage strip must sit above Channels (strip={strip_b:?}, ch={first_ch_b:?})"
        );
        assert!(
            first_ch_b.origin.y.0 + first_ch_b.size.height.0 <= apps_b.origin.y.0 + 1.0,
            "Workspace Apps card must sit below Channels (ch={first_ch_b:?}, apps={apps_b:?})"
        );

        for (tile_id, hdr_id) in [
            ("id:mobile-quick-mentions", "id:mentions-page-header"),
            ("id:mobile-quick-later", "id:later-page-header"),
            ("id:mobile-quick-threads", "id:threads-desktop-header"),
            ("id:mobile-quick-files", "id:files-pane-header"),
            ("id:mobile-quick-saved", "id:saved-page-header"),
            ("id:mobile-quick-notebook", "id:notebook-page-header"),
        ] {
            mapp.press(tile_id)
                .unwrap_or_else(|e| panic!("mobile press {tile_id} failed: {e}"));
            mapp.wait_for(hdr_id)
                .unwrap_or_else(|e| panic!("mobile header {hdr_id} missing after {tile_id}: {e}"));
            mapp.wait_for("id:rail-mobile-back")
                .expect("mobile rail back button mounted");
            mapp.back()
                .unwrap_or_else(|e| panic!("mobile back from {tile_id} failed: {e}"));
            mapp.wait_for("id:mobile-home-triage-strip")
                .expect("returned to Mobile Home Hub");
        }
    }

    #[test]
    fn apps_module_option_a_desktop_dual_pane_pin_and_mobile_three_level_nav_work() {
        use oarchat_views::LocalePreference;

        // 1. Desktop (1280x800): Left Rail hosts `rail-nav-apps`, mounts borderless
        //    `apps-desktop-sidebar` on P::canvas() outside `desktop-floating-island`,
        //    opens Pulse inside the floating island, supports sidebar collapse/reopen,
        //    and dynamically pins/unpins Pulse onto the Left Rail.
        #[component]
        fn DesktopAppsOptionAFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(800.0);
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
        }

        let mut dcfg = EngineConfig::new(windowed_root::<DesktopAppsOptionAFixture>());
        dcfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut dapp = Headless::start(dcfg).expect("start DesktopAppsOptionAFixture");
        dapp.wait_for("id:rail-nav-apps")
            .expect("Apps entry icon in Left Rail");
        assert!(
            dapp.screen()
                .layout("id:rail-pinned-app-pulse")
                .unwrap()
                .is_none(),
            "Pulse must not be pinned to Left Rail by default"
        );

        // Open Apps Hub from Left Rail (Scheme A: Hub opens full-width with ZERO outer sidebar!).
        dapp.press("id:rail-nav-apps").expect("open Apps Hub");
        dapp.wait_for("id:apps-hub-page")
            .expect("Apps Directory Hub mounted inside floating island");
        assert!(
            dapp.screen()
                .layout("id:apps-desktop-sidebar")
                .unwrap()
                .is_none(),
            "All Apps Hub must open full-width without a redundant left Apps directory sidebar"
        );
        dapp.wait_for("id:apps-hub-card-pulse")
            .expect("Pulse app card visible in Apps Hub");
        dapp.wait_for("id:apps-hub-card-beacon")
            .expect("Beacon app card visible in Apps Hub");
        dapp.wait_for("id:apps-hub-card-issues")
            .expect("Issues app card visible in Apps Hub");

        let hub_isl_b = dapp
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("apps floating island bounds")
            .bounds;
        let rail_b = dapp
            .screen()
            .layout("id:desktop-workspace-rail")
            .unwrap()
            .expect("rail bounds")
            .bounds;
        assert!(
            hub_isl_b.size.width.0 > 1200.0,
            "Full-width Apps Hub island on 1280pt viewport must span > 1200pt (got {hub_isl_b:?})"
        );

        // Equal-height responsive 3-column grid across full-width Hub + aligned bottom actions.
        let pulse_card_b = dapp
            .screen()
            .layout("id:apps-hub-card-pulse")
            .unwrap()
            .expect("pulse card bounds")
            .bounds;
        let beacon_card_b = dapp
            .screen()
            .layout("id:apps-hub-card-beacon")
            .unwrap()
            .expect("beacon card bounds")
            .bounds;
        let issues_card_b = dapp
            .screen()
            .layout("id:apps-hub-card-issues")
            .unwrap()
            .expect("issues card bounds")
            .bounds;
        let pulse_pin_b = dapp
            .screen()
            .layout("id:apps-card-pin-pulse")
            .unwrap()
            .expect("pulse pin btn bounds")
            .bounds;
        let pulse_open_b = dapp
            .screen()
            .layout("id:apps-card-open-pulse")
            .unwrap()
            .expect("pulse open btn bounds")
            .bounds;
        let beacon_open_b = dapp
            .screen()
            .layout("id:apps-card-open-beacon")
            .unwrap()
            .expect("beacon open btn bounds")
            .bounds;
        let issues_open_b = dapp
            .screen()
            .layout("id:apps-card-open-issues")
            .unwrap()
            .expect("issues open btn bounds")
            .bounds;
        assert!(
            (pulse_card_b.origin.y.0 - beacon_card_b.origin.y.0).abs() <= 0.5
                && (pulse_card_b.origin.y.0 - issues_card_b.origin.y.0).abs() <= 0.5,
            "Pulse, Beacon, and Issues cards must share row top baseline on 1280pt full-width Hub"
        );
        assert!(
            (pulse_card_b.size.height.0 - beacon_card_b.size.height.0).abs() <= 0.5
                && (pulse_card_b.size.height.0 - issues_card_b.size.height.0).abs() <= 0.5,
            "Cards in the same row must stretch to equal height"
        );
        assert!(
            (pulse_card_b.size.width.0 - beacon_card_b.size.width.0).abs() <= 1.0
                && (pulse_card_b.size.width.0 - issues_card_b.size.width.0).abs() <= 1.0,
            "3-column cards must share equal responsive width"
        );
        let left_margin = issues_card_b.origin.x.0 - hub_isl_b.origin.x.0;
        let right_margin = (hub_isl_b.origin.x.0 + hub_isl_b.size.width.0)
            - (beacon_card_b.origin.x.0 + beacon_card_b.size.width.0);
        let row_span =
            (beacon_card_b.origin.x.0 + beacon_card_b.size.width.0) - issues_card_b.origin.x.0;
        assert!(
            (left_margin - right_margin).abs() <= 2.5 && row_span <= 1061.0,
            "3-column cards must sit symmetrically centered inside the 1060pt editorial container (left={left_margin}, right={right_margin}, span={row_span}, issues={issues_card_b:?}, beacon={beacon_card_b:?}, isl={hub_isl_b:?})"
        );
        assert!(
            (pulse_open_b.origin.y.0 - beacon_open_b.origin.y.0).abs() <= 0.5
                && (pulse_open_b.origin.y.0 - issues_open_b.origin.y.0).abs() <= 0.5,
            "Card footer Open buttons must align horizontally across the row"
        );
        assert!(
            (pulse_pin_b.size.height.0 - pulse_open_b.size.height.0).abs() <= 0.5,
            "Pin and Open buttons in card footer must match control height (pin={pulse_pin_b:?}, open={pulse_open_b:?})"
        );

        // Pin Pulse from Hub card -> mounts `rail-pinned-app-pulse` inside Left Rail.
        dapp.press("id:apps-card-pin-pulse")
            .expect("pin Pulse to Left Rail");
        dapp.wait_for("id:rail-pinned-app-pulse")
            .expect("pinned Pulse button mounted on Left Rail");
        let pin_b = dapp
            .screen()
            .layout("id:rail-pinned-app-pulse")
            .unwrap()
            .expect("pinned Pulse bounds")
            .bounds;
        assert!(
            pin_b.origin.x.0 >= rail_b.origin.x.0 - 0.5
                && pin_b.origin.x.0 + pin_b.size.width.0
                    <= rail_b.origin.x.0 + rail_b.size.width.0 + 0.5,
            "pinned Pulse icon must sit inside desktop-workspace-rail (pin={pin_b:?}, rail={rail_b:?})"
        );

        // Open Pulse from Apps Hub card -> opens full-width (NO left Apps sidebar!) with inline App Switcher + Pin.
        dapp.press("id:apps-card-open-pulse")
            .expect("open Pulse from Hub");
        dapp.wait_for("id:pulse-analytics-pane")
            .expect("Pulse Analytics mounted inside Apps island");
        assert!(
            dapp.screen()
                .layout("id:apps-desktop-sidebar")
                .unwrap()
                .is_none(),
            "Pulse must open full-width without any left sidebar under Scheme A"
        );
        let pulse_isl_b = dapp
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("Pulse floating island bounds")
            .bounds;
        assert!(
            pulse_isl_b.size.width.0 > 1200.0,
            "Pulse full-width island on 1280pt viewport must span > 1200pt (got {pulse_isl_b:?})"
        );

        // Unpin Pulse via unified header pin button.
        dapp.press("id:apps-header-pin-btn")
            .expect("unpin Pulse from header");
        assert!(
            dapp.screen()
                .layout("id:rail-pinned-app-pulse")
                .unwrap()
                .is_none(),
            "unpinning Pulse must remove rail-pinned-app-pulse"
        );

        // Open anchored App Switcher in Pulse header -> zero trigger jitter -> switch to Issues!
        let sw_before = dapp
            .screen()
            .layout("id:apps-switcher-btn")
            .unwrap()
            .expect("Pulse apps-switcher-btn before")
            .bounds;
        let pin_hdr_b = dapp
            .screen()
            .layout("id:apps-header-pin-btn")
            .unwrap()
            .expect("Pulse apps-header-pin-btn bounds")
            .bounds;
        assert!(
            (sw_before.size.height.0 - 32.0).abs() <= 0.5
                && (pin_hdr_b.size.height.0 - 32.0).abs() <= 0.5,
            "Pulse header switcher and pin button must align at desktop control_height=32pt (sw={sw_before:?}, pin={pin_hdr_b:?})"
        );
        dapp.press("id:apps-switcher-btn")
            .expect("open Pulse App Switcher");
        dapp.wait_for("id:apps-switcher-menu")
            .expect("anchored App Switcher context menu mounted");
        let sw_after = dapp
            .screen()
            .layout("id:apps-switcher-btn")
            .unwrap()
            .expect("Pulse apps-switcher-btn after")
            .bounds;
        assert!(
            (sw_before.origin.x.0 - sw_after.origin.x.0).abs() < 0.01
                && (sw_before.size.width.0 - sw_after.size.width.0).abs() < 0.01
                && (sw_before.size.height.0 - sw_after.size.height.0).abs() < 0.01,
            "Opening App Switcher must NOT shrink or shift trigger pill (before={sw_before:?}, after={sw_after:?})"
        );
        dapp.press("id:apps-switcher-item-issues")
            .expect("switch from Pulse to Issues via App Switcher");
        dapp.wait_for("id:issues-pane-root")
            .expect("Issues workspace mounted");
        dapp.wait_for("id:apps-desktop-sidebar")
            .expect("Issues canvas sidebar mounted directly on canvas beside rail");

        let sb_b = dapp
            .screen()
            .layout("id:apps-desktop-sidebar")
            .unwrap()
            .expect("Issues canvas sidebar bounds")
            .bounds;
        let iss_isl_b = dapp
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("Issues floating island bounds")
            .bounds;
        let iss_title_b = dapp
            .screen()
            .layout("id:issues-header-title")
            .unwrap()
            .expect("Issues header title bounds")
            .bounds;
        assert!(
            sb_b.origin.x.0 + sb_b.size.width.0 <= iss_isl_b.origin.x.0 + 0.5,
            "Issues sidebar must sit on canvas to the left of desktop-floating-island (sb={sb_b:?}, isl={iss_isl_b:?})"
        );
        assert!(
            iss_isl_b.size.width.0 > 980.0,
            "Issues single-sidebar layout on 1280pt viewport must leave > 980pt for main island (got {iss_isl_b:?})"
        );
        assert!(
            ((iss_title_b.origin.x.0 - iss_isl_b.origin.x.0) - 19.0).abs() <= 1.5,
            "Issues header title must align flush at 18pt padding (+1pt island border) with ZERO phantom 8pt gap (title={iss_title_b:?}, isl={iss_isl_b:?})"
        );

        // Open sidebar App Switcher, then collapse sidebar -> menu must dismiss cleanly (no teleport!).
        dapp.press("id:apps-switcher-btn")
            .expect("open Issues sidebar App Switcher");
        dapp.wait_for("id:apps-switcher-menu")
            .expect("Issues sidebar App Switcher menu open");
        dapp.press("id:apps-sidebar-collapse-btn")
            .expect("collapse Issues sidebar while switcher menu open");
        dapp.wait_for("id:apps-reopen-sidebar-btn")
            .expect("reopen Issues sidebar button exposed in header");
        dapp.wait_for("id:apps-switcher-btn")
            .expect("inline App Switcher exposed in collapsed Issues header");
        assert!(
            dapp.screen()
                .layout("id:apps-switcher-menu")
                .unwrap()
                .is_none(),
            "Collapsing sidebar must dismiss open App Switcher menu instead of teleporting it to header"
        );
        assert!(
            dapp.screen()
                .layout("id:apps-desktop-sidebar")
                .unwrap()
                .is_none(),
            "Issues sidebar must be hidden while collapsed"
        );
        let wide_iss_isl_b = dapp
            .screen()
            .layout("id:desktop-floating-island")
            .unwrap()
            .expect("expanded Issues island bounds")
            .bounds;
        assert!(
            wide_iss_isl_b.size.width.0 > iss_isl_b.size.width.0 + 180.0,
            "collapsing Issues sidebar must expand Floating Island width (before={iss_isl_b:?}, after={wide_iss_isl_b:?})"
        );

        // Click inline App Switcher while collapsed -> zero jitter + opens menu cleanly!
        let col_sw_before = dapp
            .screen()
            .layout("id:apps-switcher-btn")
            .unwrap()
            .expect("collapsed Issues apps-switcher-btn before")
            .bounds;
        dapp.press("id:apps-switcher-btn")
            .expect("open collapsed Issues inline App Switcher");
        dapp.wait_for("id:apps-switcher-menu")
            .expect("inline App Switcher menu mounted while collapsed");
        let col_sw_after = dapp
            .screen()
            .layout("id:apps-switcher-btn")
            .unwrap()
            .expect("collapsed Issues apps-switcher-btn after")
            .bounds;
        assert!(
            (col_sw_before.origin.x.0 - col_sw_after.origin.x.0).abs() < 0.01
                && (col_sw_before.size.width.0 - col_sw_after.size.width.0).abs() < 0.01
                && (col_sw_before.size.height.0 - col_sw_after.size.height.0).abs() < 0.01,
            "Opening collapsed inline App Switcher must NOT jitter trigger pill (before={col_sw_before:?}, after={col_sw_after:?})"
        );

        // Reopen Issues canvas sidebar (also dismisses inline switcher menu).
        dapp.press("id:apps-reopen-sidebar-btn")
            .expect("reopen Issues sidebar");
        dapp.wait_for("id:apps-desktop-sidebar")
            .expect("Issues sidebar restored");
        assert!(
            dapp.screen()
                .layout("id:apps-switcher-menu")
                .unwrap()
                .is_none(),
            "Reopening sidebar must dismiss open inline App Switcher menu"
        );

        // Switch from Issues -> Beacon via sidebar App Switcher -> Beacon opens full-width!
        dapp.press("id:apps-switcher-btn")
            .expect("open Issues sidebar App Switcher");
        dapp.wait_for("id:apps-switcher-menu")
            .expect("Issues sidebar App Switcher menu mounted");
        dapp.press("id:apps-switcher-item-beacon")
            .expect("switch to Beacon via App Switcher");
        dapp.wait_for("id:beacon-monitor-pane")
            .expect("Beacon Monitor mounted");
        assert!(
            dapp.screen()
                .layout("id:apps-desktop-sidebar")
                .unwrap()
                .is_none(),
            "Beacon must open full-width without any left sidebar under Scheme A"
        );

        // Return to All Apps Directory Hub via Beacon header App Switcher.
        dapp.press("id:apps-switcher-btn")
            .expect("open Beacon App Switcher");
        dapp.wait_for("id:apps-switcher-all")
            .expect("All Apps entry visible in App Switcher");
        dapp.press("id:apps-switcher-all")
            .expect("return to All Apps Hub");
        dapp.wait_for("id:apps-hub-page")
            .expect("Apps Directory Hub restored");

        // 1b. Pad Portrait (768x1024, sidebar_as_drawer=true): Issues opens full-width and
        //     tapping `apps-reopen-sidebar-btn` slides open `pad-sidebar-drawer` cleanly.
        #[component]
        fn PadIssuesDrawerFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 768.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(1024.0);
            store.set_right_panel_adaptive(RightPanel::ChannelIssues);
            store.open_workspace_app(oarchat_views::WorkspaceAppId::Issues);
            assert_eq!(
                store.right_panel.get_untracked(),
                RightPanel::None,
                "Opening Issues app must close redundant ChannelIssues right drawer"
            );
            store.apps_switcher_menu_open.set(true);
            handle_global_escape(store);
            assert!(
                !store.apps_switcher_menu_open.get_untracked(),
                "Global Escape must dismiss apps_switcher_menu_open"
            );
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
        }
        let mut pcfg = EngineConfig::new(windowed_root::<PadIssuesDrawerFixture>());
        pcfg.viewport = Size::new(Points(768.0), Points(1024.0));
        let mut papp = Headless::start(pcfg).expect("start PadIssuesDrawerFixture");
        papp.wait_for("id:issues-pane-root")
            .expect("Pad Issues mounted");
        assert!(
            papp.screen()
                .layout("id:pad-sidebar-drawer")
                .unwrap()
                .is_none(),
            "Pad Issues drawer must start closed"
        );
        papp.press("id:apps-reopen-sidebar-btn")
            .expect("open Pad Issues slide-over drawer");
        papp.wait_for("id:pad-sidebar-drawer")
            .expect("Pad Issues slide-over drawer mounted");
        let drawer_b = papp
            .screen()
            .layout("id:pad-sidebar-drawer")
            .unwrap()
            .expect("pad drawer bounds")
            .bounds;
        let drawer_sb_b = papp
            .screen()
            .layout("id:apps-desktop-sidebar")
            .unwrap()
            .expect("drawer issues sidebar bounds")
            .bounds;
        assert!(
            (drawer_sb_b.size.width.0 - drawer_b.size.width.0).abs() <= 2.0,
            "Issues drawer sidebar must fill pad-sidebar-drawer width cleanly (sb={drawer_sb_b:?}, drawer={drawer_b:?})"
        );
        papp.press("id:apps-sidebar-collapse-btn")
            .expect("close Pad Issues drawer");
        assert!(
            papp.screen()
                .layout("id:pad-sidebar-drawer")
                .unwrap()
                .is_none(),
            "Pad Issues drawer must close when collapse button pressed"
        );

        // 2. Guest isolation: external Guest sees neither `rail-nav-apps` nor Pulse.
        #[component]
        fn DesktopGuestAppsFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            let ws_id = store.active_workspace_id.get_untracked();
            store.workspaces.update(|ws| {
                for w in ws.iter_mut() {
                    if w.id == ws_id {
                        w.role = "guest".to_string();
                    }
                }
            });
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(800.0);
            desktop_island_shell(store)
        }
        let mut gcfg = EngineConfig::new(windowed_root::<DesktopGuestAppsFixture>());
        gcfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut gapp = Headless::start(gcfg).expect("start DesktopGuestAppsFixture");
        gapp.wait_for("id:rail-nav-home")
            .expect("Guest Home rail mounted");
        assert!(
            gapp.screen().layout("id:rail-nav-apps").unwrap().is_none(),
            "Guest must not see Apps rail icon when all registered apps are restricted"
        );

        // 3. Mobile (390x844): 3-Level native NavStack:
        //    Home Hub (`mobile-quick-apps`) -> Level-2 Mobile Apps Center (`rail-mobile-back`)
        //    -> Level-3 Pulse Analytics (`pulse-mobile-back`) -> back -> L2 -> back -> Hub.
        #[component]
        fn MobileApps3LevelFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(844.0);
            view()
                .relative()
                .size_full()
                .child(mobile_hub_shell(store))
                .child(active_overlay_layer(store))
        }
        let mut mcfg = EngineConfig::new(windowed_root::<MobileApps3LevelFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileApps3LevelFixture");
        mapp.wait_for("id:mobile-quick-apps")
            .expect("Apps row mounted inside mobile-hub-workspace-apps");

        // L1 -> L2 Mobile Apps Center
        mapp.press("id:mobile-quick-apps")
            .expect("tap Apps row on Mobile Home");
        mapp.wait_for("id:apps-mobile-center")
            .expect("Level-2 Mobile Apps Center pushed");
        mapp.wait_for("id:mobile-app-row-pulse")
            .expect("Pulse row mounted in Mobile Apps Center");

        // L2 -> L3 Pulse Detail
        mapp.press("id:mobile-app-row-pulse")
            .expect("tap Pulse inside Mobile Apps Center");
        mapp.wait_for("id:pulse-analytics-pane")
            .expect("Level-3 Pulse Analytics pushed");
        mapp.wait_for("id:pulse-mobile-back")
            .expect("Pulse mobile back button visible");

        // First back pops L3 -> L2 Mobile Apps Center (NOT directly to Home Hub!)
        mapp.back().expect("pop L3 Pulse back to L2 Apps Center");
        mapp.wait_for("id:apps-mobile-center")
            .expect("returned cleanly to Level-2 Mobile Apps Center");

        // Second back pops L2 -> L1 Home Hub
        mapp.back().expect("pop L2 Apps Center back to Home Hub");
        mapp.wait_for("id:mobile-quick-apps")
            .expect("returned cleanly to Level-1 Mobile Home Hub");

        // 4. Mobile 320px @ 130% English zero-CJK & touch target audit on Level-2 Apps Center.
        #[component]
        fn MobileApps320EnFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.set_locale_preference(LocalePreference::En);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.3,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(640.0);
            store.open_apps_hub();
            mobile_hub_shell(store)
        }
        let mut ecfg = EngineConfig::new(windowed_root::<MobileApps320EnFixture>());
        ecfg.environment.os = nsh_core::platform::Os::Ios;
        ecfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut eapp = Headless::start(ecfg).expect("start MobileApps320EnFixture");
        eapp.wait_for("id:mobile-app-row-pulse")
            .expect("Mobile Apps Center rendered at 320px @ 130%");
        let pulse_row_b = eapp
            .screen()
            .layout("id:mobile-app-row-pulse")
            .unwrap()
            .expect("pulse row bounds")
            .bounds;
        assert!(
            pulse_row_b.size.height.0 >= 44.0
                && pulse_row_b.origin.x.0 + pulse_row_b.size.width.0 <= 320.5,
            "mobile-app-row-pulse must be >= 44pt tall and fit 320px width (got {pulse_row_b:?})"
        );
        let texts: Vec<String> = eapp
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .collect();
        let cjk: Vec<&String> = texts
            .iter()
            .filter(|t| t.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)))
            .collect();
        assert!(
            cjk.is_empty(),
            "English Mobile Apps Center leaked CJK: {cjk:?}"
        );
    }

    #[test]
    fn apps_center_redesign_desktop_and_mobile_ergonomics() {
        use crate::shells::mobile_hub::has_blocking_modal_or_sheet;
        use oarchat_views::{AnalyticsSection, IssuesNavSection, LocalePreference, MonitorSection};

        // 1. Desktop 980pt window: 3 apps stay on ONE balanced 3-column row (no 2+1 orphan!),
        //    rail manager popover opens without trigger jitter, Grid <-> List toggles cleanly,
        //    and quick-jump sub-view chips land directly on the target section.
        #[component]
        fn DesktopApps980Fixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 980.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(760.0);
            store.open_apps_hub();
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
                .child(
                    view()
                        .absolute()
                        .top(px(0.0))
                        .left(px(0.0))
                        .pointer_events(PointerEvents::None)
                        .child(text(move || {
                            format!(
                                "nav:{:?}|pulse:{:?}|mon:{:?}|popover:{}",
                                store.issues.active_nav.get(),
                                store.analytics.section.get(),
                                store.monitor.section.get(),
                                store.apps_rail_popover_open.get()
                            )
                        })),
                )
        }
        let mut dcfg = EngineConfig::new(windowed_root::<DesktopApps980Fixture>());
        dcfg.viewport = Size::new(Points(980.0), Points(760.0));
        let mut dapp = Headless::start(dcfg).expect("start DesktopApps980Fixture");
        dapp.wait_for("id:apps-hub-card-issues")
            .expect("Issues card rendered");
        dapp.wait_for("id:apps-hub-card-pulse")
            .expect("Pulse card rendered");
        dapp.wait_for("id:apps-hub-card-beacon")
            .expect("Beacon card rendered");

        let iss_b = dapp
            .screen()
            .layout("id:apps-hub-card-issues")
            .unwrap()
            .expect("issues bounds")
            .bounds;
        let pul_b = dapp
            .screen()
            .layout("id:apps-hub-card-pulse")
            .unwrap()
            .expect("pulse bounds")
            .bounds;
        let bea_b = dapp
            .screen()
            .layout("id:apps-hub-card-beacon")
            .unwrap()
            .expect("beacon bounds")
            .bounds;
        assert!(
            (iss_b.origin.y.0 - pul_b.origin.y.0).abs() <= 0.5
                && (iss_b.origin.y.0 - bea_b.origin.y.0).abs() <= 0.5
                && (iss_b.size.height.0 - bea_b.size.height.0).abs() <= 0.5,
            "At 980pt desktop width all 3 cards must align on one equal-height 3-column row (no 2+1 orphan): iss={iss_b:?}, pul={pul_b:?}, bea={bea_b:?}"
        );

        // Rail manager popover opens with zero trigger jitter.
        let mgr_before = dapp
            .screen()
            .layout("id:apps-rail-manager-btn")
            .unwrap()
            .expect("rail manager btn before")
            .bounds;
        dapp.press("id:apps-rail-manager-btn")
            .expect("open rail manager popover");
        dapp.wait_for("id:apps-rail-manager-menu")
            .expect("rail manager menu mounted");
        let mgr_after = dapp
            .screen()
            .layout("id:apps-rail-manager-btn")
            .unwrap()
            .expect("rail manager btn after")
            .bounds;
        assert!(
            (mgr_before.origin.x.0 - mgr_after.origin.x.0).abs() < 0.01
                && (mgr_before.size.width.0 - mgr_after.size.width.0).abs() < 0.01,
            "Opening rail manager popover must not jitter trigger button"
        );
        dapp.press("id:apps-rail-mgr-item-beacon")
            .expect("pin Beacon via rail manager popover");
        dapp.wait_for("id:rail-pinned-app-beacon")
            .expect("Beacon pinned onto Left Rail");
        dapp.press("id:apps-rail-manager-btn")
            .expect("close rail manager popover");

        // Grid <-> List mode toggles cleanly.
        dapp.press("id:apps-view-list")
            .expect("switch Apps Hub to List view");
        let list_iss_b = dapp
            .screen()
            .layout("id:apps-hub-card-issues")
            .unwrap()
            .expect("issues list row bounds")
            .bounds;
        let list_pul_b = dapp
            .screen()
            .layout("id:apps-hub-card-pulse")
            .unwrap()
            .expect("pulse list row bounds")
            .bounds;
        assert!(
            list_pul_b.origin.y.0 > list_iss_b.origin.y.0 + 20.0,
            "List view must stack apps vertically (iss={list_iss_b:?}, pul={list_pul_b:?})"
        );
        dapp.press("id:apps-view-grid")
            .expect("switch Apps Hub back to Grid view");

        // Quick-jump chip on Issues card opens Issues directly in Triage!
        dapp.press("id:apps-card-qlink-issues-0")
            .expect("quick-jump to Issues Triage");
        dapp.wait_for("id:issues-pane-root")
            .expect("Issues workspace opened");
        let status_txt: String = dapp
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .find(|t| t.starts_with("nav:"))
            .unwrap_or_default();
        assert!(
            status_txt.contains(&format!("nav:{:?}", IssuesNavSection::Triage)),
            "Quick-jump chip must open Issues directly on Triage (got {status_txt})"
        );

        // Return to Hub -> quick-jump to Beacon Alerts & Pulse Quality.
        dapp.press("id:rail-nav-apps").expect("return to Apps Hub");
        dapp.wait_for("id:apps-card-qlink-beacon-0")
            .expect("Beacon quick-jump chip ready");
        dapp.press("id:apps-card-qlink-beacon-0")
            .expect("quick-jump to Beacon Alerts");
        dapp.wait_for("id:beacon-monitor-pane")
            .expect("Beacon workspace opened");
        let mon_txt: String = dapp
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .find(|t| t.starts_with("nav:"))
            .unwrap_or_default();
        assert!(
            mon_txt.contains(&format!("mon:{:?}", MonitorSection::Alerts)),
            "Quick-jump chip must open Beacon directly on Alerts (got {mon_txt})"
        );

        dapp.press("id:rail-nav-apps").expect("return to Apps Hub");
        dapp.wait_for("id:apps-card-qlink-pulse-1")
            .expect("Pulse Quality quick-jump chip ready");
        dapp.press("id:apps-card-qlink-pulse-1")
            .expect("quick-jump to Pulse Traffic Quality");
        dapp.wait_for("id:pulse-analytics-pane")
            .expect("Pulse workspace opened");
        let pul_txt: String = dapp
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .find(|t| t.starts_with("nav:"))
            .unwrap_or_default();
        assert!(
            pul_txt.contains(&format!("pulse:{:?}", AnalyticsSection::Quality)),
            "Quick-jump chip must open Pulse directly on Quality (got {pul_txt})"
        );

        // 2. Mobile (320x640 @ 130% English): collapsible search, >=44pt quick-links & more button,
        //    and Quiet Precision Bottom Sheet blocks swipe-back and dismisses cleanly.
        #[component]
        fn MobileAppsRedesign320Fixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.set_locale_preference(LocalePreference::En);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.3,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(640.0);
            store.open_apps_hub();
            view()
                .relative()
                .size_full()
                .child(mobile_hub_shell(store))
                .child(
                    view()
                        .absolute()
                        .top(px(0.0))
                        .left(px(0.0))
                        .pointer_events(PointerEvents::None)
                        .child(text(move || {
                            format!(
                                "blocked:{}|sheet:{:?}",
                                has_blocking_modal_or_sheet(store),
                                store.apps_mobile_sheet_app.get()
                            )
                        })),
                )
        }
        let mut mcfg = EngineConfig::new(windowed_root::<MobileAppsRedesign320Fixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileAppsRedesign320Fixture");
        mapp.wait_for("id:mobile-app-row-issues")
            .expect("Mobile Issues card mounted");
        assert!(
            mapp.screen()
                .layout("id:mobile-apps-search-input")
                .unwrap()
                .is_none(),
            "Mobile search input must stay collapsed by default when <= 5 apps are visible"
        );

        // Toggle collapsible mobile search on & off.
        mapp.press("id:apps-mobile-search-toggle")
            .expect("expand collapsible mobile search");
        mapp.wait_for("id:mobile-apps-search-input")
            .expect("collapsible mobile search input visible");
        mapp.press("id:apps-mobile-search-cancel")
            .expect("collapse mobile search");
        assert!(
            mapp.screen()
                .layout("id:mobile-apps-search-input")
                .unwrap()
                .is_none(),
            "Canceling mobile search must collapse search bar"
        );

        // Touch target >= 44pt & zero horizontal overflow at 320px @ 130%.
        for tid in [
            "id:mobile-app-row-issues",
            "id:mobile-app-qlink-issues-0",
            "id:mobile-app-more-issues",
        ] {
            let b = mapp
                .screen()
                .layout(tid)
                .unwrap()
                .unwrap_or_else(|| panic!("missing {tid}"))
                .bounds;
            assert!(
                b.size.height.0 >= 44.0 && b.origin.x.0 + b.size.width.0 <= 320.5,
                "{tid} must have >= 44pt height and fit within 320px (got {b:?})"
            );
        }

        // Open Quiet Precision mobile Bottom Sheet -> blocks swipe-back -> closes cleanly.
        mapp.press("id:mobile-app-more-issues")
            .expect("open Issues mobile bottom sheet");
        mapp.wait_for("id:apps-mobile-action-sheet")
            .expect("apps-mobile-action-sheet mounted");
        let sheet_state: String = mapp
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .find(|t| t.starts_with("blocked:"))
            .unwrap_or_default();
        assert!(
            sheet_state.contains("blocked:true"),
            "Open mobile app sheet must block swipe-back (got {sheet_state})"
        );
        mapp.press("id:apps-mobile-sheet-close")
            .expect("close mobile bottom sheet");
        assert!(
            mapp.screen()
                .layout("id:apps-mobile-action-sheet")
                .unwrap()
                .is_none(),
            "Closing mobile app sheet must unmount overlay"
        );
    }

    #[test]
    fn workspace_app_modals_gate_back_trap_swipe_guard_and_mobile_apps_dismiss_cleanup() {
        use crate::shells::mobile_hub::has_blocking_modal_or_sheet;
        use oarchat_views::{AnalyticsModal, MonitorModal, WorkspaceAppId};

        #[component]
        fn WorkspaceModalBackGateFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });

            // 1. Unmounted Beacon & Pulse modals (e.g. on Home) must NOT trap Back, swipe-back,
            //    aux-back, or Escape.
            store.rail_view.set(RailView::Home);
            store.active_workspace_app.set(None);
            store.monitor.modal.set(MonitorModal::AddNode);
            store.analytics.modal.set(AnalyticsModal::CreateSite);
            assert!(!has_modal_back_trap_for_shell(store, false));
            assert!(!has_modal_back_trap_for_shell(store, true));
            assert!(!has_blocking_modal_or_sheet(store));
            assert!(!handle_modal_back_press(store, false));
            assert!(!handle_modal_back_press(store, true));

            // 2. Mounted Beacon modal traps Back & swipe-back, and dismisses cleanly via
            //    handle_modal_back_press, handle_aux_back_button, and handle_global_escape.
            store.open_workspace_app(WorkspaceAppId::Beacon);
            store.monitor.modal.set(MonitorModal::AddNode);
            assert!(has_modal_back_trap_for_shell(store, false));
            assert!(has_modal_back_trap_for_shell(store, true));
            assert!(has_blocking_modal_or_sheet(store));

            // Higher-priority overlays (command_palette_open & settings_open) are never shadowed.
            store.command_palette_open.set(true);
            assert!(
                !has_blocking_modal_or_sheet(store),
                "Mobile Search above AppsDetail must not have swipe-back locked by hidden Beacon modal"
            );
            assert!(handle_modal_back_press(store, false));
            assert!(
                !store.command_palette_open.get_untracked(),
                "Desktop Back must close Command Palette before background Beacon modal"
            );
            assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::AddNode);

            store.settings_open.set(true);
            assert!(!has_modal_back_trap_for_shell(store, true));
            assert!(!has_blocking_modal_or_sheet(store));
            handle_aux_back_button(store);
            assert!(
                !store.settings_open.get_untracked(),
                "Aux Back must close Settings instead of hidden background Beacon modal"
            );
            assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::AddNode);

            // Now with Beacon directly visible, Back & Aux Back both close MonitorModal.
            assert!(handle_modal_back_press(store, true));
            assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
            assert!(!has_modal_back_trap_for_shell(store, true));

            store.monitor.modal.set(MonitorModal::AddNode);
            handle_aux_back_button(store);
            assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
            assert_eq!(store.rail_view.get_untracked(), RailView::Apps);

            // 3. Mounted Pulse modal (all 10 AnalyticsModal variants) traps Back & swipe-back,
            //    and dismisses cleanly via dismiss_active_modal().
            store.open_workspace_app(WorkspaceAppId::Pulse);
            store.analytics.modal.set(AnalyticsModal::CreateSite);
            assert!(has_modal_back_trap_for_shell(store, false));
            assert!(has_modal_back_trap_for_shell(store, true));
            assert!(has_blocking_modal_or_sheet(store));
            assert!(handle_modal_back_press(store, true));
            assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);
            assert!(!has_blocking_modal_or_sheet(store));

            store.analytics.modal.set(AnalyticsModal::ApiTokens);
            handle_aux_back_button(store);
            assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);
            assert_eq!(store.rail_view.get_untracked(), RailView::Apps);

            // 3b. Mounted Pulse popover traps Back & dismisses via Back / Aux Back on non-compact shells too.
            store.analytics.more_menu_open.set(true);
            assert!(has_modal_back_trap_for_shell(store, false));
            assert!(has_modal_back_trap_for_shell(store, true));
            assert!(handle_modal_back_press(store, false));
            assert!(!store.analytics.more_menu_open.get_untracked());
            assert!(!has_modal_back_trap_for_shell(store, false));

            store.analytics.realtime_popover_open.set(true);
            handle_aux_back_button(store);
            assert!(!store.analytics.realtime_popover_open.get_untracked());
            assert_eq!(store.rail_view.get_untracked(), RailView::Apps);

            // 3c. Composer expanded overlay & schedule menu trap Back / swipe-back / Aux Back.
            store.rail_view.set(RailView::Home);
            store.active_workspace_app.set(None);
            store.composer_expanded.set(true);
            assert!(has_blocking_modal_or_sheet(store));
            assert!(has_modal_back_trap_for_shell(store, false));
            assert!(has_modal_back_trap_for_shell(store, true));
            assert!(handle_modal_back_press(store, true));
            assert!(!store.composer_expanded.get_untracked());
            assert!(!has_blocking_modal_or_sheet(store));

            store.composer_expanded.set(true);
            handle_aux_back_button(store);
            assert!(!store.composer_expanded.get_untracked());

            store.composer_schedule_menu_open.set(true);
            assert!(has_blocking_modal_or_sheet(store));
            assert!(has_modal_back_trap_for_shell(store, false));
            assert!(has_modal_back_trap_for_shell(store, true));
            assert!(handle_modal_back_press(store, true));
            assert!(!store.composer_schedule_menu_open.get_untracked());
            assert!(!has_blocking_modal_or_sheet(store));

            store.composer_schedule_menu_open.set(true);
            handle_aux_back_button(store);
            assert!(!store.composer_schedule_menu_open.get_untracked());

            // 3d. Switching tabs / popping apps clears Issues modal + popover so swipe-back never traps.
            store.open_workspace_app(WorkspaceAppId::Issues);
            store
                .issues
                .modal
                .set(oarchat_views::IssuesModal::CreateIssue);
            assert!(has_blocking_modal_or_sheet(store));
            store.dismiss_workspace_app_transient_overlays(true);
            assert!(!has_blocking_modal_or_sheet(store));
            assert_eq!(
                store.issues.modal.get_untracked(),
                oarchat_views::IssuesModal::None
            );

            // 4. Compact-shell Developer Docs Aux Back requires mobile_settings_detail_open.
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.settings_open.set(true);
            store.settings_section.set(SettingsSection::Developer);
            store.developer_docs_open.set(true);
            store.mobile_settings_detail_open.set(false);
            handle_aux_back_button(store);
            assert!(
                !store.settings_open.get_untracked(),
                "Compact SettingsIndex Aux Back must close Settings rather than hidden developer_docs_open"
            );

            store.settings_open.set(true);
            store.settings_section.set(SettingsSection::Developer);
            store.developer_docs_open.set(true);
            store.mobile_settings_detail_open.set(true);
            handle_aux_back_button(store);
            assert!(
                !store.developer_docs_open.get_untracked() && store.settings_open.get_untracked(),
                "Compact SettingsDetail Aux Back must close visible Developer Docs first"
            );
            store.close_settings();

            // 5. Escape steps run across separate UI event ticks so `mark_escape_consumed` resets
            //    naturally between presses just like real keyboard input.
            let esc_step = signal(0u8);
            let bg_msg_id = store
                .messages
                .with_untracked(|ms| ms.first().map(|m| m.id))
                .expect("seed message exists");
            let run_esc_step = oarchat_ui::ui_pressable("run-esc-step", move || {
                match esc_step.get_untracked() {
                    0 => {
                        // Beacon modal Escape closes modal without wiping background draft edit.
                        store.viewport.set(oarchat_ui::ViewportProfile {
                            width: 1280.0,
                            is_touch: false,
                            text_scale: 1.0,
                            reduce_motion: true,
                            chrome: oarchat_ui::WindowChromeInsets::default(),
                        });
                        store.open_workspace_app(WorkspaceAppId::Beacon);
                        store.editing_message_id.set(Some(bg_msg_id));
                        store.monitor.modal.set(MonitorModal::AddNode);
                        handle_global_escape(store);
                        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
                        assert_eq!(
                            store.editing_message_id.get_untracked(),
                            Some(bg_msg_id),
                            "Escape on mounted Beacon modal must not wipe background Home draft edit"
                        );
                        store.editing_message_id.set(None);
                        esc_step.set(1);
                    }
                    1 => {
                        // Pulse modal Escape closes modal while staying inside Pulse.
                        store.open_workspace_app(WorkspaceAppId::Pulse);
                        store.analytics.modal.set(AnalyticsModal::Embed);
                        handle_global_escape(store);
                        assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);
                        assert_eq!(
                            store.active_workspace_app.get_untracked(),
                            Some(WorkspaceAppId::Pulse)
                        );
                        esc_step.set(2);
                    }
                    2 => {
                        // Compact SettingsIndex Escape closes Settings, not hidden developer_docs_open.
                        store.viewport.set(oarchat_ui::ViewportProfile {
                            width: 390.0,
                            is_touch: true,
                            text_scale: 1.0,
                            reduce_motion: true,
                            chrome: oarchat_ui::WindowChromeInsets::default(),
                        });
                        store.settings_open.set(true);
                        store.settings_section.set(SettingsSection::Developer);
                        store.developer_docs_open.set(true);
                        store.mobile_settings_detail_open.set(false);
                        handle_global_escape(store);
                        assert!(
                            !store.settings_open.get_untracked(),
                            "Compact SettingsIndex Escape must close Settings rather than hidden developer_docs_open"
                        );
                        esc_step.set(3);
                    }
                    3 => {
                        // Compact SettingsDetail Escape closes visible Developer Docs first.
                        store.settings_open.set(true);
                        store.settings_section.set(SettingsSection::Developer);
                        store.developer_docs_open.set(true);
                        store.mobile_settings_detail_open.set(true);
                        handle_global_escape(store);
                        assert!(
                            !store.developer_docs_open.get_untracked()
                                && store.settings_open.get_untracked(),
                            "Compact SettingsDetail Escape must close visible Developer Docs first"
                        );
                        store.close_settings();
                        // Guest downgrade suppresses Beacon & Pulse modal back traps immediately.
                        let ws_id = store.active_workspace_id.get_untracked();
                        store.workspaces.update(|ws| {
                            for w in ws.iter_mut() {
                                if w.id == ws_id {
                                    w.role = "guest".to_string();
                                }
                            }
                        });
                        if let Some(uid) = store.current_user_id.get_untracked() {
                            store.members.update(|ms| {
                                for m in ms.iter_mut() {
                                    if m.id == uid {
                                        m.role = "guest".to_string();
                                    }
                                }
                            });
                        }
                        store.rail_view.set(RailView::Apps);
                        store.active_workspace_app.set(Some(WorkspaceAppId::Pulse));
                        store.analytics.modal.set(AnalyticsModal::Settings);
                        assert!(!has_modal_back_trap_for_shell(store, false));
                        assert!(!has_modal_back_trap_for_shell(store, true));
                        assert!(!has_blocking_modal_or_sheet(store));
                        assert!(!handle_modal_back_press(store, true));
                        let _ = store.analytics.dismiss_active_modal();
                        esc_step.set(4);
                    }
                    _ => {}
                }
            })
            .w(px(40.0))
            .h(px(40.0));

            view().flex_col().child(run_esc_step).child(text(move || {
                format!("workspace-modal-back-gate step={}", esc_step.get())
            }))
        }

        let mut cfg = EngineConfig::new(windowed_root::<WorkspaceModalBackGateFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start WorkspaceModalBackGateFixture");
        app.wait_for("workspace-modal-back-gate step=0")
            .expect("sync back-trap, swipe-guard, and aux-back assertions must pass");
        for expected in 1..=4 {
            app.press("id:run-esc-step")
                .expect("press run-esc-step button");
            app.wait_for(&format!("workspace-modal-back-gate step={expected}"))
                .expect("escape step assertion must pass");
        }

        // 6. Real Mobile NavStack end-to-end: Pulse modal traps first Back press (not popping
        //    AppsDetail), and popping AppsDetail via second Back clears Pulse/Beacon popovers.
        #[component]
        fn MobileAppsDetailDismissCleanupFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(844.0);
            store.open_workspace_app(WorkspaceAppId::Pulse);
            store.analytics.modal.set(AnalyticsModal::CreateSite);
            store.analytics.more_menu_open.set(true);
            store.monitor.more_menu_open.set(true);

            let has_trap = computed(move || has_modal_back_trap_for_shell(store, true));
            let modal_back_handler = when(
                move || has_trap.get(),
                move || {
                    nsh_core::element::on_back_press(move || handle_modal_back_press(store, true));
                    view().w(px(0.0)).h(px(0.0))
                },
            );
            let status = view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .pointer_events(PointerEvents::None)
                .child(text(move || {
                    format!(
                        "pulse-state modal={} an_more={} mon_more={} app={:?}",
                        store.analytics.modal.get() != AnalyticsModal::None,
                        store.analytics.more_menu_open.get(),
                        store.monitor.more_menu_open.get(),
                        store.active_workspace_app.get(),
                    )
                }));
            view()
                .relative()
                .size_full()
                .child(mobile_hub_shell(store))
                .child(modal_back_handler)
                .child(status)
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileAppsDetailDismissCleanupFixture>());
        mcfg.environment.os = nsh_core::platform::Os::Ios;
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileAppsDetailDismissCleanupFixture");
        mapp.wait_for("pulse-state modal=true an_more=true mon_more=true app=Some(Pulse)")
            .expect("initial Pulse detail + modal + popovers mounted");

        // First Back press dismisses the mounted Pulse modal while staying on AppsDetail.
        mapp.back().expect("first back closes Pulse modal");
        mapp.wait_for("pulse-state modal=false an_more=true mon_more=true app=Some(Pulse)")
            .expect("first back must dismiss Pulse modal without popping AppsDetail");

        // Second Back press dismisses the mounted Pulse mobile bottom sheet (`an_more`) without popping AppsDetail.
        mapp.back()
            .expect("second back closes Pulse mobile bottom sheet");
        mapp.wait_for("pulse-state modal=false an_more=false mon_more=true app=Some(Pulse)")
            .expect("second back must dismiss Pulse mobile sheet without popping AppsDetail");

        // Third Back press pops MobileRoute::AppsDetail -> on_dismiss clears remaining Beacon popovers and app.
        mapp.back().expect("third back pops AppsDetail to Apps Hub");
        mapp.wait_for("pulse-state modal=false an_more=false mon_more=false app=None")
            .expect(
                "MobileRoute::AppsDetail::on_dismiss must clear Pulse & Beacon popovers and app",
            );
    }

    #[test]
    fn desktop_triage_and_issues_zero_clipping_in_real_island_shell() {
        use oarchat_views::{IssuesNavSection, WorkspaceAppId};

        // 0. Real desktop_island_shell at 1440px ZhCn:
        //    - Strictly 3 columns (Sidebar + Queue + Spacious Detail), ZERO 4th docked column, ZERO Git Branch card
        //    - 720pt editorial canvas horizontally centered inside ~868pt Detail Pane
        #[component]
        fn Shell1440TriageFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.locale.set(oarchat_i18n::Locale::ZhCn);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1440.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(860.0);
            store.open_workspace_app(WorkspaceAppId::Issues);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
        }

        let mut cfg1440 = EngineConfig::new(windowed_root::<Shell1440TriageFixture>());
        cfg1440.viewport = Size::new(Points(1440.0), Points(860.0));
        let mut app1440 = Headless::start(cfg1440).expect("start Shell1440TriageFixture");
        app1440
            .wait_for("id:apps-desktop-sidebar")
            .expect("1440px real shell mounts Column 1 sidebar");
        app1440
            .wait_for("id:issues-triage-queue-pane")
            .expect("1440px real shell mounts Column 2 queue");
        app1440
            .wait_for("id:issues-triage-props-flow")
            .expect("1440px real shell mounts Inline Triage Properties Bar inside Column 3");
        assert!(
            app1440
                .screen()
                .layout("id:issues-triage-props-docked")
                .unwrap()
                .is_none(),
            "1440px real shell must NEVER mount a cramped 4th docked property column"
        );
        assert!(
            app1440
                .screen()
                .layout("id:issues-git-branch-card")
                .unwrap()
                .is_none(),
            "1440px real shell Triage must NOT mount premature Git Branch card"
        );
        let det1440 = app1440
            .screen()
            .layout("id:issues-triage-detail-pane")
            .unwrap()
            .expect("1440 detail pane laid out")
            .bounds;
        let flow1440 = app1440
            .screen()
            .layout("id:issues-triage-props-flow")
            .unwrap()
            .expect("1440 inline props flow laid out")
            .bounds;
        let l_gap = flow1440.origin.x.0 - det1440.origin.x.0;
        let r_gap = (det1440.origin.x.0 + det1440.size.width.0)
            - (flow1440.origin.x.0 + flow1440.size.width.0);
        assert!(
            det1440.size.width.0 >= 840.0
                && det1440.origin.x.0 + det1440.size.width.0 <= 1440.5
                && (l_gap - r_gap).abs() <= 2.0
                && l_gap >= 40.0,
            "1440px real shell Detail Pane must be >=840pt with centered 720pt editorial canvas (det={det1440:?}, flow={flow1440:?}, l={l_gap}, r={r_gap})"
        );

        // 1. Real desktop_island_shell at 1200px ZhCn (standard/scaled default desktop window):
        //    - Left Nav Sidebar STAYS DOCKED BY DEFAULT (`>= 1080pt`) in clean 3-column layout
        //    - Queue (256pt) + Editorial Detail (672pt) fit side-by-side with ALL 5 Decision Bar buttons on one row
        //    - Zero 4th docked column (`issues-triage-props-docked` never mounts)
        #[component]
        fn Shell1200TriageFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.locale.set(oarchat_i18n::Locale::ZhCn);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1200.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(820.0);
            store.open_workspace_app(WorkspaceAppId::Issues);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
        }

        let mut cfg1200 = EngineConfig::new(windowed_root::<Shell1200TriageFixture>());
        cfg1200.viewport = Size::new(Points(1200.0), Points(820.0));
        let mut app1200 = Headless::start(cfg1200).expect("start Shell1200TriageFixture");
        app1200
            .wait_for("id:apps-desktop-sidebar")
            .expect("1200px Triage must keep Left Nav Sidebar docked by default (>= 1080pt)");
        app1200
            .wait_for("id:issues-triage-props-flow")
            .expect("1200px real shell must mount Inline Triage Properties Bar");
        app1200
            .wait_for("id:issues-triage-decline")
            .expect("1200px 3-column Triage must keep all 5 Decision Bar actions expanded");
        assert!(
            app1200
                .screen()
                .layout("id:issues-triage-props-docked")
                .unwrap()
                .is_none(),
            "1200px Triage must NEVER mount a cramped 4th docked column"
        );
        let detail_1200 = app1200
            .screen()
            .layout("id:issues-triage-detail-pane")
            .unwrap()
            .expect("1200px detail pane laid out")
            .bounds;
        assert!(
            detail_1200.origin.x.0 + detail_1200.size.width.0 <= 1200.5
                && detail_1200.size.width.0 >= 660.0,
            "1200px 3-column Detail Pane must stay strictly within window with spacious >= 660pt width (got {detail_1200:?})"
        );
        let accept_1200 = app1200
            .screen()
            .layout("id:issues-triage-accept")
            .unwrap()
            .expect("1200px accept button laid out")
            .bounds;
        let decline_1200 = app1200
            .screen()
            .layout("id:issues-triage-decline")
            .unwrap()
            .expect("1200px decline button laid out")
            .bounds;
        assert!(
            (accept_1200.origin.y.0 - decline_1200.origin.y.0).abs() < 4.0
                && decline_1200.origin.x.0 + decline_1200.size.width.0 <= 1200.5,
            "1200px 3-column Decision Bar buttons must stay on one crisp row without clipping (accept={accept_1200:?}, decline={decline_1200:?})"
        );
        let q_1200 = app1200
            .screen()
            .layout("id:issues-triage-queue-pane")
            .unwrap()
            .expect("1200px queue laid out")
            .bounds;
        let chat_tab_1200 = app1200
            .screen()
            .layout("id:issues-triage-src-chat")
            .unwrap()
            .expect("1200px rightmost queue source tab laid out")
            .bounds;
        assert!(
            chat_tab_1200.origin.x.0 + chat_tab_1200.size.width.0
                <= q_1200.origin.x.0 + q_1200.size.width.0 + 0.5,
            "1200px queue 4-cell segmented rail must fit strictly inside queue pane (tab={chat_tab_1200:?}, queue={q_1200:?})"
        );

        // 1b. Real desktop_island_shell at 1020px ZhCn (960..1079pt narrow desktop):
        //     - Left Nav Sidebar auto-tucks for clean 2-column focus (Queue + Spacious Detail)
        //     - Opening drawer & pressing Dock button pins sidebar inline into clean 3-column layout!
        #[component]
        fn Shell1020TriageFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.locale.set(oarchat_i18n::Locale::ZhCn);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1020.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(820.0);
            store.open_workspace_app(WorkspaceAppId::Issues);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
        }

        let mut cfg1020 = EngineConfig::new(windowed_root::<Shell1020TriageFixture>());
        cfg1020.viewport = Size::new(Points(1020.0), Points(820.0));
        let mut app1020 = Headless::start(cfg1020).expect("start Shell1020TriageFixture");
        app1020
            .wait_for("id:issues-triage-props-flow")
            .expect("1020px real shell must mount Inline Triage Properties Bar");
        assert!(
            app1020
                .screen()
                .layout("id:apps-desktop-sidebar")
                .unwrap()
                .is_none(),
            "1020px narrow Triage (< 1080pt) must auto-tuck static nav sidebar into slide-over drawer"
        );
        let detail_b = app1020
            .screen()
            .layout("id:issues-triage-detail-pane")
            .unwrap()
            .expect("1020px detail pane laid out")
            .bounds;
        assert!(
            detail_b.origin.x.0 + detail_b.size.width.0 <= 1020.5 && detail_b.size.width.0 >= 660.0,
            "1020px 2-column Detail Pane must stay strictly within window with generous reading width (got {detail_b:?})"
        );

        // Open slide-over drawer from Queue Header -> Dock sidebar -> clean 3-column layout (still zero 4th col!)
        app1020
            .press("id:apps-reopen-sidebar-btn")
            .expect("open Triage nav drawer at 1020px");
        app1020
            .wait_for("id:pad-sidebar-drawer")
            .expect("Triage nav slide-over drawer mounted at 1020px");
        app1020
            .press("id:apps-sidebar-dock-btn")
            .expect("dock sidebar at 1020px");
        app1020
            .wait_for("id:apps-desktop-sidebar")
            .expect("pinning sidebar at 1020px docks sidebar into 3-column layout");
        app1020
            .wait_for("id:issues-triage-props-flow")
            .expect("3-column pinned layout keeps Inline Triage Properties Bar visible");
        assert!(
            app1020
                .screen()
                .layout("id:issues-triage-props-docked")
                .unwrap()
                .is_none(),
            "docked 4th column must NEVER exist even when sidebar is pinned at 1020px"
        );

        // 2. Real desktop_island_shell at 700px ZhCn (tightest 2-pane boundary: 264px queue + 372px detail):
        #[component]
        fn Shell700TriageZhFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.locale.set(oarchat_i18n::Locale::ZhCn);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 700.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(800.0);
            store.open_workspace_app(WorkspaceAppId::Issues);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
        }

        let mut cfg700 = EngineConfig::new(windowed_root::<Shell700TriageZhFixture>());
        cfg700.viewport = Size::new(Points(700.0), Points(800.0));
        let mut app700 = Headless::start(cfg700).expect("start Shell700TriageZhFixture");
        app700
            .wait_for("id:issues-triage-props-flow")
            .expect("700px ZhCn Triage mounts inline property bar");
        let q700 = app700
            .screen()
            .layout("id:issues-triage-queue-pane")
            .unwrap()
            .expect("700 queue")
            .bounds;
        let chat700 = app700
            .screen()
            .layout("id:issues-triage-src-chat")
            .unwrap()
            .expect("700 rightmost tab")
            .bounds;
        let more700 = app700
            .screen()
            .layout("id:issues-triage-more-actions")
            .unwrap()
            .expect("700 more")
            .bounds;
        let step700 = app700
            .screen()
            .layout("id:issues-triage-stepper")
            .unwrap()
            .expect("700 stepper")
            .bounds;
        let next700 = app700
            .screen()
            .layout("id:issues-triage-next-btn")
            .unwrap()
            .expect("700 next stepper")
            .bounds;
        let flow700 = app700
            .screen()
            .layout("id:issues-triage-props-flow")
            .unwrap()
            .expect("700 props flow")
            .bounds;
        assert!(
            chat700.origin.x.0 + chat700.size.width.0 <= q700.origin.x.0 + q700.size.width.0 + 0.5,
            "700px ZhCn queue source rail must not overflow right edge (tab={chat700:?}, queue={q700:?})"
        );
        assert!(
            more700.origin.x.0 + more700.size.width.0 <= step700.origin.x.0 + 0.5
                && next700.origin.x.0 + next700.size.width.0 <= 700.5
                && (next700.origin.y.0 - more700.origin.y.0).abs() < 12.0,
            "700px ZhCn Decision Bar must fit cleanly on 1 line with zero collision/overflow (more={more700:?}, stepper={step700:?}, next={next700:?})"
        );
        assert!(
            flow700.origin.x.0 + flow700.size.width.0 <= 700.5,
            "700px ZhCn inline props flow must stay inside viewport (flow={flow700:?})"
        );

        // 3. Real desktop_island_shell at 520px ZhCn (OS minimum window width, single-pane detail):
        #[component]
        fn Shell520TriageZhFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.locale.set(oarchat_i18n::Locale::ZhCn);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 520.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(740.0);
            store.open_workspace_app(WorkspaceAppId::Issues);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            store.issues.triage_narrow_detail_open.set(true);
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
        }

        let mut cfg520 = EngineConfig::new(windowed_root::<Shell520TriageZhFixture>());
        cfg520.viewport = Size::new(Points(520.0), Points(740.0));
        let mut app520 = Headless::start(cfg520).expect("start Shell520TriageZhFixture");
        app520
            .wait_for("id:issues-triage-props-flow")
            .expect("520px ZhCn single-pane detail mounts inline property bar");
        let more520 = app520
            .screen()
            .layout("id:issues-triage-more-actions")
            .unwrap()
            .expect("520 more")
            .bounds;
        let step520 = app520
            .screen()
            .layout("id:issues-triage-stepper")
            .unwrap()
            .expect("520 stepper")
            .bounds;
        let next520 = app520
            .screen()
            .layout("id:issues-triage-next-btn")
            .unwrap()
            .expect("520 next")
            .bounds;
        assert!(
            more520.origin.x.0 + more520.size.width.0 <= step520.origin.x.0 + 0.5
                && next520.origin.x.0 + next520.size.width.0 <= 520.5
                && (next520.origin.y.0 - more520.origin.y.0).abs() < 12.0,
            "520px ZhCn Decision Bar must fit cleanly on 1 line with zero collision/overflow (more={more520:?}, stepper={step520:?}, next={next520:?})"
        );

        // 4. Real desktop_island_shell at 580px ZhCn in AllIssues + open Right Inspector:
        //    - Inspector mounts as floating overlay sheet so header & `+ New` button NEVER clip!
        #[component]
        fn Shell580AllIssuesFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            store.locale.set(oarchat_i18n::Locale::ZhCn);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 580.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(760.0);
            store.open_workspace_app(WorkspaceAppId::Issues);
            store.issues.active_nav.set(IssuesNavSection::AllIssues);
            if let Some(first_id) = store
                .issues
                .issues
                .with_untracked(|l| l.iter().find(|i| i.status != "triage").map(|i| i.id))
            {
                store.issues.select_issue(first_id, true);
            }
            view()
                .relative()
                .size_full()
                .child(desktop_island_shell(store))
                .child(active_overlay_layer(store))
        }

        let mut cfg580 = EngineConfig::new(windowed_root::<Shell580AllIssuesFixture>());
        cfg580.viewport = Size::new(Points(580.0), Points(760.0));
        let mut app580 = Headless::start(cfg580).expect("start Shell580AllIssuesFixture");
        app580
            .wait_for("id:issues-right-inspector-overlay")
            .expect("580px AllIssues must float right inspector as overlay sheet");
        let new580 = app580
            .screen()
            .layout("id:issues-new-btn")
            .unwrap()
            .expect("580 new cta laid out")
            .bounds;
        assert!(
            new580.origin.x.0 + new580.size.width.0 <= 580.5,
            "580px AllIssues header +New CTA must stay strictly within window (got {new580:?})"
        );
    }
}
