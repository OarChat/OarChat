//! 1:1 Quiet Precision v5.0 Settings Suite (Desktop 12-section split + Mobile 2-level drilldown).

use crate::state::{
    ActiveOverlay as Ov, AuditLogItem, ClientStore, ExportJobItem, ImportJobItem,
    LocalePreference as LP, MessageDensity as MD, MobileTab, SettingsSection as S,
    ThemePreference as TP, reactive_avatar,
};
use crate::{
    danger_row_press_wash, live_api, live_api_ext, row_hover_wash, row_press_wash,
    with_icon_btn_feedback, with_icon_btn_feedback_store, with_row_press_feedback_touch,
    with_sheet_row_feedback,
};
use nsh_core::element::{Composition, ElementRef, ImageSrc, input};
use nsh_core::prelude::*;
use oarchat_core::{FocusModeState, QuietHours};
use oarchat_i18n::formatters::format_local_short_datetime;
use oarchat_theme::{TideFontFamilies as F, TidePalette, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, K_COMPACT_VERTICAL_FADE_PT, K_MOBILE_TOP_BAR_HEIGHT, K_VERTICAL_FEED_FADE_PT,
    OarChatButtonVariant as BVar, OarChatDialogBannerTone as BTone, OarChatDialogIconTone as ITone,
    OarChatScrollExt, SheetBadgeTone, SheetHeader, SheetRow, SheetSurfaceTone,
    TideAdaptivePalette as P, TideIcon as I, ViewportProfile, enter_surface_fade,
    oarchat_action_button, oarchat_bottom_sheet_overlay, oarchat_brand_mark, oarchat_button,
    oarchat_dialog_banner, oarchat_dialog_field, oarchat_icon_badge, oarchat_rich_dialog,
    oarchat_sheet_inset_card, oarchat_sheet_inset_divider, oarchat_sheet_row_view,
    oarchat_switch_visual, oarchat_tooltip, tide_icon, ui_col, ui_divider, ui_pressable, ui_row,
    ui_txt, vertical_feed_fade,
};
use std::sync::OnceLock;

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::MEDIUM, c)
}
fn tsb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::SEMIBOLD, c)
}
fn tb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::BOLD, c)
}
fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    text(s).text_size(px(sz)).text_color(c)
}
fn center_v(v: View) -> View {
    v.items_center().justify_center()
}

fn card_box() -> View {
    let v = view().w_full().rounded(px(R::LG)).bg(P::surface());
    let v = v.border_1().border_color(P::line());
    v.overflow_hidden().flex_col()
}

fn tmono(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::NORMAL, c).font_family(oarchat_theme::TideFontFamilies::MONO)
}

fn between_row(px_v: f32, py_v: f32, l: impl IntoElement, r: impl IntoElement) -> View {
    let v = ui_row(12.0).w_full().px(px(px_v)).py(px(py_v));
    v.justify_between().child(l).child(r)
}

fn pill_tag(lbl: impl IntoReactive<SharedString>, px_v: f32, py_v: f32) -> View {
    let v = view().px(px(px_v)).py(px(py_v)).rounded(px(R::FULL));
    v.bg(P::subtle()).child(tc(lbl, T::MICRO, P::ink3()))
}
fn surf_btn(id: &str, h: f32, px_v: f32, rad: f32, cb: impl Fn() + 'static) -> View {
    let b = ui_pressable(id, cb).h(px(h)).px(px(px_v));
    let b = b.rounded(px(rad)).bg(P::surface()).border_1();
    let b = b
        .border_color(P::line())
        .hover(|s| s.bg(row_hover_wash()).border_color(P::line_strong()))
        .active(|s| s.opacity(1.0).bg(row_press_wash()));
    center_v(b)
}

fn nav_ic_btn(
    store: ClientStore,
    id: &str,
    ic: I,
    isz: f32,
    fg: AdaptiveColor,
    cb: impl Fn() + 'static,
) -> View {
    let b = ui_pressable(id, cb).flex_shrink_0().w(px(44.0));
    let b = with_icon_btn_feedback_store(b.h(px(44.0)).rounded(px(R::MD)), store);
    center_v(b).child(tide_icon(ic, isz, fg))
}

fn icon_tile(ic: I, sz: f32, bordered: bool) -> View {
    let v = view().flex_shrink_0().w(px(sz)).h(px(sz));
    let v = center_v(v.rounded(px(R::SM)).bg(P::subtle()));
    let v = v.child(tide_icon(ic, 15.0, P::ink2()));
    if bordered {
        v.border_1().border_color(P::line())
    } else {
        v
    }
}

fn role_label(st: ClientStore, role: &str) -> &'static str {
    match role {
        "owner" => st.t("settingsRoleOwner"),
        "admin" => st.t("settingsRoleAdmin"),
        "member" => st.t("settingsRoleMember"),
        _ => "—",
    }
}

fn my_ws_role_opt(st: ClientStore) -> Option<String> {
    let by_me = st.current_user_id.get().and_then(|id| {
        st.member_index_memo
            .with(|idx| idx.by_id(id).map(|m| m.role.clone()))
    });
    by_me.or_else(|| {
        let wid = st.active_workspace_id.get();
        st.workspaces
            .with(|ws| ws.iter().find(|w| w.id == wid).map(|w| w.role.clone()))
    })
}

fn my_ws_role(st: ClientStore) -> String {
    my_ws_role_opt(st).unwrap_or_else(|| "member".to_string())
}

fn can_see_workspace_settings(st: ClientStore) -> bool {
    matches!(my_ws_role(st).as_str(), "owner" | "admin")
}

fn copy_clip(st: ClientStore, val: String, ok_key: &'static str) {
    st.copy_text_with_toast(val, st.tr(ok_key));
}

fn anchored_menu(
    store: ClientStore,
    anchor: &ElementRef,
    spec: (Align, f32, f32, &str),
    close: impl Fn() + Copy + 'static,
    body: View,
) -> Overlay {
    let (align, w, rad, tid) = spec;
    let m = if tid.is_empty() {
        view()
    } else {
        view().test_id(tid)
    };
    let m = m.w(px(w)).p(px(5.0)).rounded(px(rad));
    let m = m.bg(P::menu_surface()).border_1().shadow_lg();
    let m = m.border_color(P::menu_border()).flex_col();
    let m = m.on_press(|_: &()| {}).child(body);
    let ov = overlay().anchor(anchor).placement(Placement::Bottom);
    let ov = ov.align(align).offset(Points(4.0)).margin(Points(8.0));
    let ov = ov.on_press_outside(move |_: &Point<Points>| close());
    ov.on_cancel(move |_: &()| {
        store.mark_escape_consumed();
        close();
    })
    .child(m)
}

fn menu_choice_row(
    icon: Option<(I, f32)>,
    lbl: String,
    sel: bool,
    touch: bool,
    cb: impl Fn() + 'static,
) -> View {
    let t = touch as usize;
    let b = ui_pressable("", cb).w_full().min_h(px([34.0, 44.0][t]));
    let b = b.px(px([9.0, 11.0][t])).py(px([5.0, 8.0][t]));
    let b = b.rounded(px([R::XS, R::SM][t])).bg(P::transparent());
    let b = b.hover(|s| s.bg(P::subtle())).flex_row().items_center();
    let fw = [FontWeight::NORMAL, FontWeight::SEMIBOLD][sel as usize];
    let txt = ui_txt(lbl, [13.0, 14.0][t], fw, P::ink()).truncate();
    let left = match icon {
        Some((ic, isz)) => ui_row(9.0).child(tide_icon(ic, isz, P::ink2())).child(txt),
        None => view().flex_1().min_w(px(0.0)).child(txt),
    };
    let chk = if sel {
        tide_icon(I::Check, [15.0, 16.0][t], P::ink())
    } else {
        view()
    };
    b.justify_between().gap(px(8.0)).child(left).child(chk)
}

pub fn export_audit_logs_csv(logs: &[AuditLogItem]) -> String {
    crate::audit_view::build_audit_logs_csv(logs)
}

fn settings_section(title: &str, rows: Vec<View>) -> View {
    settings_section_inset(title, rows, 16.0)
}

fn settings_row(
    ids: (&str, &str),
    meta: (Option<String>, Option<String>, bool),
    vp: ViewportProfile,
    widget: Option<View>,
    cb: impl Fn() + 'static,
) -> View {
    let (sub, val, chev) = meta;
    let mut l = ui_col(2.0).flex_1();
    l = l.child(tm(ids.1.to_string(), vp.ui_body_size(), P::ink()));
    if let Some(s) = sub {
        l = l.child(tc(s, T::CAPTION, P::ink3()));
    }
    let mut r = ui_row(8.0);
    if let Some(v) = val
        && !v.is_empty()
    {
        r = r.child(tc(v, T::SUBHEAD, P::ink3()));
    }
    if let Some(w) = widget {
        r = r.child(w);
    }
    if chev {
        r = r.child(tide_icon(I::ChevronRight, 15.0, P::ink3()));
    }
    let mh = [46.0, 48.0][vp.is_touch as usize];
    let v = ui_pressable(ids.0, cb).w_full().min_h(px(mh));
    let v = with_row_press_feedback_touch(v.px(px(16.0)).py(px(11.0)), vp.is_touch);
    v.flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(l)
        .child(r)
}

fn settings_section_inset(title: &str, rows: Vec<View>, inset_l: f32) -> View {
    let card = rows
        .into_iter()
        .enumerate()
        .fold(card_box(), |col, (i, r)| {
            if i > 0 {
                let d = view().w_full().pl(px(inset_l)).pr(px(16.0));
                col.child(d.child(ui_divider())).child(r)
            } else {
                col.child(r)
            }
        });
    let hdr = tsb(title.to_string(), T::CAPTION, P::ink3());
    ui_col(8.0).w_full().child(hdr).child(card)
}

const PERSONAL_SECTIONS: &[(S, I, &str)] = &[
    (S::Account, I::User, "settingsNavAccount"),
    (S::Notifications, I::Bell, "settingsNavNotifications"),
    (S::Appearance, I::Palette, "settingsNavAppearance"),
    (S::Messages, I::Chat, "settingsNavMessages"),
    (S::Privacy, I::Lock, "settingsNavPrivacy"),
    (S::Language, I::Globe, "settingsNavLanguage"),
    (S::Shortcuts, I::Keyboard, "settingsNavKeyboard"),
    (S::About, I::Sliders, "settingsNavAdvanced"),
];

const WORKSPACE_SECTIONS: &[(S, I, &str)] = &[
    (S::Workspace, I::Building, "settingsNavWorkspace"),
    (S::Billing, I::CreditCard, "settingsNavBilling"),
    (S::Members, I::Users, "settingsNavMembers"),
    (S::DataExport, I::Download, "settingsNavDataExport"),
    (S::AuditLogs, I::FileText, "settingsNavAudit"),
];

fn section_heading(sec: S, mobile: bool) -> (&'static str, &'static str) {
    match sec {
        S::Account => ("settingsNavAccount", "settingsAccountHint"),
        S::Notifications => ("settingsNavNotifications", "settingsNotificationsHint"),
        S::Appearance => ("settingsNavAppearance", "settingsAppearanceHint"),
        S::Messages => (
            "settingsNavMessages",
            if mobile {
                "settingsMessagesMobileHint"
            } else {
                "settingsMessagesHint"
            },
        ),
        S::Privacy => ("settingsNavPrivacy", "settingsPrivacyHint"),
        S::Language => ("settingsNavLanguage", "settingsLanguageHint"),
        S::Shortcuts => ("settingsNavKeyboard", "settingsKeyboardHint"),
        S::About => ("settingsNavAdvanced", "settingsAdvancedHint"),
        S::Workspace => (
            "settingsNavWorkspace",
            "settingsWorkspaceOverviewDescription",
        ),
        S::Billing => ("settingsNavBilling", "settingsBillingSubtitle"),
        S::Members => ("settingsNavMembers", "settingsMembersDescription"),
        S::DataExport => ("settingsNavDataExport", "settingsDataExportHint"),
        S::AuditLogs => ("settingsNavAudit", "settingsAuditDescription"),
    }
}

fn effective_settings_section(sec: S, hide_shortcuts: bool, billing_hidden: bool) -> S {
    if (hide_shortcuts && sec == S::Shortcuts) || (billing_hidden && sec == S::Billing) {
        S::Account
    } else {
        sec
    }
}

fn render_section_body(store: ClientStore, sec: S) -> View {
    match sec {
        S::Account => account_section(store),
        S::Notifications => notifications_section(store),
        S::Appearance => appearance_section(store),
        S::Messages => messages_section(store),
        S::Privacy => privacy_section(store),
        S::Language => language_section(store),
        S::Shortcuts => shortcuts_section(store),
        S::About => about_section(store),
        S::Workspace => workspace_section(store),
        S::Billing => crate::billing_view::billing_section(store),
        S::Members => crate::members_view::members_invites_section(store),
        S::DataExport => data_export_section(store),
        S::AuditLogs => crate::audit_view::audit_section(store),
    }
}

fn settings_uses_single_column(store: ClientStore) -> bool {
    let vf = store.viewport_flags_memo.get();
    vf.is_compact_shell
        || (vf.is_touch
            && vf.fold_kind != oarchat_ui::FoldPostureKind::BookVertical
            && store.viewport.get().width < oarchat_ui::K_COMPACT_SHELL_BREAKPOINT)
}

pub fn wire_settings_hydration(store: ClientStore) {
    effect(move || {
        let _wid = store.active_workspace_id.get();
        if store.settings_open.get() {
            let compact = settings_uses_single_column(store);
            if compact && !store.mobile_settings_detail_open.get() {
                return;
            }
            let sec = store.settings_section.get();
            store
                .settings_hydration_count
                .set(store.settings_hydration_count.get_untracked() + 1);
            live_api::ensure_settings_section_hydrated(store, sec);
            if sec == S::Notifications {
                store.refresh_notification_permission();
                live_api_ext::fetch_community_push_state(store);
            }
        }
    });
}

pub fn settings_view(store: ClientStore) -> View {
    wire_settings_hydration(store);
    view().size_full().child(dynamic(move || {
        let compact = settings_uses_single_column(store);
        if !compact {
            render_desktop_settings(store).key("settings-desktop-shell")
        } else {
            let vp = store.viewport.get_untracked();
            render_mobile_settings(store, vp).key("settings-mobile-shell")
        }
    }))
}

/// Mobile Level-2 Settings Index page (`mobile_hub_shell` native `NavStack` route).
/// Hydration is wired once by `mobile_hub_shell` so mounted Index + Detail stack
/// routes never issue duplicate preference fetches.
pub fn mobile_settings_index_view(store: ClientStore) -> View {
    let body = dynamic(move || {
        let vp = store.viewport.get();
        render_mobile_index(store, vp).key("settings-mobile-index")
    });
    view()
        .test_id("settings-scaffold")
        .size_full()
        .bg(P::canvas())
        .flex_col()
        .child(body)
}

/// Mobile Level-3 Settings Detail page (`mobile_hub_shell` native `NavStack` route).
pub fn mobile_settings_detail_view(store: ClientStore) -> View {
    view()
        .test_id("settings-scaffold")
        .size_full()
        .bg(P::canvas())
        .flex_col()
        .child(render_mobile_detail(store))
}

fn render_desktop_settings(store: ClientStore) -> View {
    let vp_init = store.viewport.get_untracked();
    let touch_init = vp_init.is_touch;
    let nav_row_h = if touch_init { 44.0 } else { 36.0 };
    let nav_act_h = if touch_init { 44.0 } else { 34.0 };
    let nav_item = move |sec: S, ic: I, lbl: &'static str| {
        let act = move || (store.settings_section.get() == sec) as usize;
        let b = ui_pressable(&format!("settings-nav-{sec:?}"), move || {
            batch(|| {
                store.settings_section.set(sec);
                store.mobile_settings_direct_detail.set(false);
                store.mobile_settings_detail_open.set(true);
            });
        });
        let b = b.w_full().h(px(nav_row_h)).px(px(10.0)).rounded(px(R::MD));
        let b = b.bg(move || [P::transparent(), P::active_pill()][act()]);
        let b = b.border_1();
        let b = b.border_color(move || [P::transparent(), P::line()][act()]);
        let b = b.hover(move |s| s.bg(move || [P::subtle(), P::active_pill()][act()]));
        let b = b.active(|s| s.opacity(0.86)).flex_row();
        let b = b.items_center().gap(px(9.0));
        let fg = move || [P::ink2(), P::ink()][act()];
        let t = tm(move || store.tr(lbl), T::SUBHEAD, P::ink2())
            .text_color(fg)
            .flex_1()
            .min_w(px(0.0))
            .truncate();
        let dot = if sec == S::About {
            crate::desktop_updater::desktop_updater_nav_dot(store)
        } else {
            view()
        };
        b.child(tide_icon(ic, 15.0, fg)).child(t).child(dot)
    };
    let nav_group = move |hk: &'static str, items: &[(S, I, &'static str)]| {
        let h = tm(move || store.tr(hk), T::MICRO, P::ink3());
        let h = h.px(px(10.0)).py(px(6.0));
        items.iter().fold(ui_col(2.0).child(h), |c, &(s, ic, l)| {
            c.child(nav_item(s, ic, l))
        })
    };

    let back = ui_pressable("settings-back-workspace", move || {
        store.close_settings();
    });
    let back = back.h(px(nav_act_h)).px(px(10.0)).mb(px(10.0));
    let back = back.rounded(px(R::SM)).hover(|s| s.bg(P::subtle()));
    let back = back.active(|s| s.opacity(0.82)).flex_row();
    let back = back.items_center().gap(px(8.0));
    let back = back.child(tide_icon(I::ArrowLeft, 15.0, P::ink()));
    let back = back.child(tsb(
        move || store.tr("nshSettingsBackWorkspace"),
        T::SUBHEAD,
        P::ink(),
    ));

    let out = ui_pressable("settings-sign-out-btn", move || {
        store.overlay.set(Some(Ov::ConfirmSignOut));
    });
    let out = out
        .w_full()
        .h(px(nav_act_h))
        .px(px(10.0))
        .rounded(px(R::MD));
    let out = out
        .hover(|s| s.bg(P::red_soft()))
        .active(|s| s.opacity(0.82));
    let out = out.flex_row().items_center().gap(px(8.0));
    let out = out.child(tide_icon(I::LogOut, 15.0, P::red()));
    let out = out.child(tm(move || store.tr("logoutTooltip"), T::SUBHEAD, P::red()));
    let foot = view().w_full().pt(px(10.0)).border_t_1();
    let foot = foot.border_color(P::line()).child(out);

    let g1 = dynamic(move || {
        let vf = store.viewport_flags_memo.get();
        let hide_shortcuts = vf.is_touch && vf.is_compact_shell;
        let visible: Vec<(S, I, &'static str)> = PERSONAL_SECTIONS
            .iter()
            .copied()
            .filter(|&(s, _, _)| !hide_shortcuts || s != S::Shortcuts)
            .collect();
        nav_group("settingsGroupPersonal", &visible)
    });
    let g2 = when(
        move || can_see_workspace_settings(store),
        move || {
            dynamic(move || {
                let billing_hidden = store.is_mobile_store_billing_hidden();
                let visible: Vec<(S, I, &'static str)> = WORKSPACE_SECTIONS
                    .iter()
                    .copied()
                    .filter(|&(s, _, _)| !(billing_hidden && s == S::Billing))
                    .collect();
                nav_group("settingsGroupWorkspace", &visible).mt(px(14.0))
            })
        },
    );
    let nav_sc = scroll()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .fading_edge_length(|| vertical_feed_fade(K_COMPACT_VERTICAL_FADE_PT))
        .child(view().flex_col().child(g1).child(g2));
    let nav_drag = view()
        .w_full()
        .h(move || {
            px(if store.viewport_flags_memo.get().is_touch {
                store.viewport_chrome_memo.get().safe_top.max(12.0)
            } else {
                34.0
            })
        })
        .flex_shrink_0()
        .window_drag(true);
    let nav_inner = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .px(px(12.0))
        .pb(move || {
            px(if store.viewport_flags_memo.get().is_touch {
                16.0 + store.viewport_chrome_memo.get().safe_bottom
            } else {
                16.0
            })
        })
        .flex_col()
        .child(back)
        .child(nav_sc)
        .child(foot);
    let left_nav_w = computed(move || {
        let fg = store.fold_geometry.get();
        if let oarchat_ui::FoldPosture::BookVertical { hinge_left, .. } = fg.posture {
            return (hinge_left - store.viewport_chrome_memo.get().safe_left - 6.0).max(204.0);
        }
        let w = store.viewport.get().width;
        if w < 640.0 {
            176.0
        } else if w < 760.0 {
            196.0
        } else if w < 960.0 {
            216.0
        } else {
            228.0
        }
    });
    let left_nav = view()
        .w(move || px(left_nav_w.get()))
        .h_full()
        .pl(move || {
            px(if store.viewport_flags_memo.get().is_touch {
                store.viewport_chrome_memo.get().safe_left
            } else {
                0.0
            })
        })
        .bg(P::canvas())
        .border_r_1()
        .border_color(P::line())
        .flex_col()
        .child(nav_drag)
        .child(nav_inner);

    let prev_sec: Stored<Option<S>> = stored(None);
    let content = dynamic(move || {
        let vp = store.viewport.get_untracked();
        let vf = store.viewport_flags_memo.get();
        let sec = effective_settings_section(
            store.settings_section.get(),
            vf.is_touch && vf.is_compact_shell,
            store.is_mobile_store_billing_hidden(),
        );
        let switched = prev_sec.with(|p| {
            let changed = p.is_some_and(|old| old != sec);
            *p = Some(sec);
            changed
        });
        let (tk, sk) = section_heading(sec, vf.is_compact_shell);
        let action = match sec {
            S::Billing => {
                let vp_c = ViewportProfile {
                    is_touch: false,
                    ..vp
                };
                view().child(dynamic(move || {
                    let loading = store.billing_loading.get();
                    oarchat_action_button(
                        "billing-refresh-btn",
                        Some(I::RefreshCw),
                        store.t("settingsBillingRefresh"),
                        BVar::Secondary,
                        vp_c,
                        !loading,
                        false,
                        false,
                        move || live_api::fetch_workspace_billing(store),
                    )
                }))
            }
            S::DataExport => view().child(dynamic(move || {
                let role = my_ws_role(store);
                if !matches!(role.as_str(), "owner" | "admin") {
                    view()
                } else {
                    let vp_c = store.viewport.get_untracked();
                    let overlay_open = store.overlay.get().is_some();
                    let btn_var = if overlay_open {
                        BVar::Secondary
                    } else {
                        BVar::Primary
                    };
                    let is_owner = role == "owner";
                    let subtab = store.migration_subtab.get();
                    if subtab == "import" {
                        let lbl = store.t("importHeaderBtn");
                        let cb = move || {
                            let src = store.import_selected_source.get_untracked();
                            let eff = if !is_owner && src == "oarchat" {
                                "slack".to_string()
                            } else {
                                src
                            };
                            live_api_ext::open_import_wizard(store, eff);
                        };
                        oarchat_button("settings-header-new-import", lbl, btn_var, vp_c, cb)
                    } else {
                        let lbl = store.t("exportNewBtn");
                        let cb = move || {
                            let is_pub = !is_owner
                                || store.export_mode_selected.get_untracked() == "workspace_public";
                            store.overlay.set(Some(Ov::CreateWorkspaceExport {
                                preset_public: is_pub,
                            }));
                        };
                        oarchat_button("settings-header-new-export", lbl, btn_var, vp_c, cb)
                    }
                }
            })),
            S::Members => {
                if !matches!(my_ws_role(store).as_str(), "owner" | "admin") {
                    view()
                } else {
                    let has_ws = store.active_workspace().is_some();
                    let overlay_open = store.overlay.get().is_some();
                    let vp_c = ViewportProfile {
                        is_touch: false,
                        ..vp
                    };
                    oarchat_action_button(
                        "settings-header-invite",
                        Some(I::Plus),
                        store.t("inviteMembers"),
                        if overlay_open {
                            BVar::Secondary
                        } else {
                            BVar::Primary
                        },
                        vp_c,
                        has_ws,
                        false,
                        false,
                        move || store.open_invite_workspace(),
                    )
                }
            }
            S::AuditLogs => crate::audit_view::desktop_audit_header_actions(store, vp),
            _ => view(),
        };
        let t_col = ui_col(6.0)
            .flex_1()
            .min_w(px(0.0))
            .child(tb(store.tr(tk), T::DISPLAY, P::ink()))
            .child(tc(store.tr(sk), T::BODY_DESKTOP, P::ink3()));
        let hdr = ui_row(12.0).w_full().pb(px(18.0)).border_b_1();
        let hdr = hdr.border_color(P::line()).justify_between();
        let hdr = hdr.child(t_col).child(view().flex_shrink_0().child(action));
        let body = render_section_body(store, sec);
        let col = ui_col(20.0)
            .key(format!("settings-sec-{sec:?}"))
            .w_full()
            .max_w(px(820.0))
            .child(hdr)
            .child(body);
        if switched {
            enter_surface_fade(col, vp.reduce_motion)
        } else {
            col
        }
    });

    let esc = surf_btn(
        "settings-esc-close",
        if touch_init { 40.0 } else { 28.0 },
        if touch_init { 14.0 } else { 10.0 },
        R::SM,
        move || {
            batch(|| {
                store.close_settings();
                store.mobile_tab.set(MobileTab::Home);
            });
        },
    );
    let esc = esc.active(|s| s.opacity(0.82));
    let esc = esc.child(tm(
        move || store.tr("nshSettingsEscClose"),
        T::MICRO,
        P::ink2(),
    ));
    let trailing_bar = when(
        move || store.viewport_flags_memo.get().win_trailing_controls,
        move || {
            view()
                .test_id("settings-window-titlebar")
                .w_full()
                .h(move || px(store.viewport_chrome_memo.get().titlebar_height.max(32.0)))
                .flex_shrink_0()
                .window_drag(true)
        },
    );
    let leading_drag = when(
        move || {
            let chrome = store.viewport_chrome_memo.get();
            !store.viewport_flags_memo.get().is_touch
                && chrome.controls_side != oarchat_ui::WindowControlsSide::Trailing
                && chrome.titlebar_height > 0.0
        },
        move || {
            view()
                .absolute()
                .top(px(0.0))
                .left_0()
                .right(px(120.0))
                .h(move || px(store.viewport_chrome_memo.get().titlebar_height))
                .window_drag(true)
        },
    );
    let esc_wrap = view()
        .absolute()
        .top(move || {
            let vf = store.viewport_flags_memo.get();
            px(if vf.win_trailing_controls {
                8.0
            } else if vf.is_touch {
                store.viewport_chrome_memo.get().safe_top + 14.0
            } else {
                18.0
            })
        })
        .right(move || {
            let occ = store.fold_geometry.get().top_right_occlusion_inset;
            px(24.0
                + occ
                + if store.viewport_flags_memo.get().is_touch {
                    store.viewport_chrome_memo.get().safe_right
                } else {
                    0.0
                })
        })
        .child(esc);

    let pad_px = computed(move || {
        let w = store.viewport.get().width;
        if w < 640.0 {
            16.0
        } else if w < 840.0 {
            24.0
        } else if w < 1024.0 {
            32.0
        } else {
            48.0
        }
    });
    let pad = view()
        .w_full()
        .px(move || px(pad_px.get()))
        .pt(move || {
            let vf = store.viewport_flags_memo.get();
            px(if vf.win_trailing_controls {
                12.0
            } else if vf.is_touch {
                store.viewport_chrome_memo.get().safe_top + 24.0
            } else {
                36.0
            })
        })
        .pb(move || {
            px(48.0
                + if store.viewport_flags_memo.get().is_touch {
                    keyboard_height()
                        .0
                        .max(0.0)
                        .max(store.viewport_chrome_memo.get().safe_bottom)
                } else {
                    0.0
                })
        });
    let sc = scroll()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll(true)
        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
        .child(pad.items_center().child(content));
    let body_wrap = view()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        .child(sc)
        .child(leading_drag)
        .child(esc_wrap);
    let main = view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .pr(move || {
            px(if store.viewport_flags_memo.get().is_touch {
                store.viewport_chrome_memo.get().safe_right
            } else {
                0.0
            })
        })
        .flex_col()
        .child(trailing_bar)
        .child(body_wrap);
    let book_hinge_gutter = when(
        move || {
            store.viewport_flags_memo.get().fold_kind == oarchat_ui::FoldPostureKind::BookVertical
        },
        move || {
            view()
                .test_id("settings-vertical-hinge-gutter")
                .flex_shrink_0()
                .h_full()
                .bg(P::canvas())
                .w(move || {
                    if let oarchat_ui::FoldPosture::BookVertical {
                        hinge_left,
                        hinge_right,
                    } = store.fold_geometry.get().posture
                    {
                        px((hinge_right - hinge_left + 12.0).max(12.0))
                    } else {
                        px(12.0)
                    }
                })
        },
    );
    let root = view().test_id("settings-scaffold").size_full();
    root.bg(P::surface())
        .flex_row()
        .child(left_nav)
        .child(book_hinge_gutter)
        .child(main)
}

fn mobile_top_bar(
    store: ClientStore,
    back_id: &str,
    on_back: impl Fn() + 'static,
    ttl: Text,
    right: Option<View>,
) -> View {
    let back = nav_ic_btn(store, back_id, I::ArrowLeft, 20.0, P::ink2(), on_back);
    let ttl = ttl.flex_1().min_w(px(0.0)).line_height(px(20.0)).truncate();
    let left = ui_row(2.0).flex_1().min_w(px(0.0)).overflow_hidden();
    let left = left.child(back).child(ttl);
    let hdr = ui_row(4.0)
        .test_id("settings-mobile-top-bar")
        .flex_shrink_0()
        .w_full()
        .h(move || px(K_MOBILE_TOP_BAR_HEIGHT + store.viewport_chrome_memo.get().safe_top))
        .pt(move || px(store.viewport_chrome_memo.get().safe_top))
        .pl(move || px(4.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(6.0 + store.viewport_chrome_memo.get().safe_right))
        .overflow_hidden()
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .justify_between()
        .child(left);
    if let Some(r) = right {
        hdr.child(r)
    } else {
        hdr
    }
}

fn render_mobile_index(store: ClientStore, vp: ViewportProfile) -> View {
    let idx_row = |sec: S, ic: I, lbl: &'static str| {
        let b = ui_pressable(&format!("settings-nav-{sec:?}"), move || {
            batch(|| {
                store.settings_section.set(sec);
                store.mobile_settings_direct_detail.set(false);
                store.mobile_settings_detail_open.set(true);
            });
        });
        let b = b.w_full().min_h(px(50.0)).px(px(14.0)).py(px(10.0));
        let b = with_row_press_feedback_touch(b, vp.is_touch);
        let b = b.flex_row().items_center().justify_between();
        let b = b.gap(px(8.0)).overflow_hidden();
        let t = tm(move || store.tr(lbl), vp.ui_body_size(), P::ink());
        let t = t.flex_1().min_w(px(0.0)).truncate();
        let l = ui_row(12.0).flex_1().min_w(px(0.0)).overflow_hidden();
        let l = l.child(icon_tile(ic, 30.0, true)).child(t);
        let mut r = ui_row(0.0).flex_shrink_0().items_center();
        if sec == S::About {
            r = r.child(when(
                move || {
                    store
                        .desktop_update_state
                        .with(|st| st.shows_settings_dot())
                },
                move || {
                    view()
                        .pr(px(8.0))
                        .child(crate::desktop_updater::desktop_updater_nav_dot(store))
                },
            ));
        }
        b.child(l)
            .child(r.child(tide_icon(I::ChevronRight, 15.0, P::ink3())))
    };
    let p_rows = PERSONAL_SECTIONS
        .iter()
        .copied()
        .filter(|&(s, _, _)| !vp.is_touch || s != S::Shortcuts)
        .map(|(s, ic, l)| idx_row(s, ic, l))
        .collect();
    let show_ws_group = can_see_workspace_settings(store);
    let billing_hidden = store.is_mobile_store_billing_hidden();
    let w_rows = if show_ws_group {
        WORKSPACE_SECTIONS
            .iter()
            .copied()
            .filter(|&(s, _, _)| !(billing_hidden && s == S::Billing))
            .map(|(s, ic, l)| idx_row(s, ic, l))
            .collect()
    } else {
        Vec::new()
    };

    let ttl = tb(move || store.tr("settingsTitle"), T::TITLE, P::ink());
    let close_cb = move || {
        store.pop_mobile_screen(move || store.close_settings());
    };
    let hdr = mobile_top_bar(store, "settings-back-workspace", close_cb, ttl, None);

    let out = ui_pressable("settings-narrow-logout", move || {
        store.overlay.set(Some(Ov::ConfirmSignOut));
    });
    let out = out.w_full().min_h(px(50.0)).px(px(16.0)).rounded(px(R::LG));
    let out = out.bg(P::surface()).border_1().border_color(P::line());
    let out = out.hover(|s| s.bg(P::red_soft()).border_color(P::danger_border()));
    let out = out.active(|s| s.opacity(1.0).bg(danger_row_press_wash()));
    let out = center_v(out.flex_row()).gap(px(8.0));
    let out_t = tm(
        move || store.tr("logoutTooltip"),
        vp.ui_body_size(),
        P::red(),
    );
    let out = out.child(tide_icon(I::LogOut, 16.0, P::red())).child(out_t);

    let mut list = ui_col(18.0)
        .w_full()
        .pt(px(16.0))
        .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
        .pb(move || px(24.0 + store.viewport_chrome_memo.get().safe_bottom))
        .child(settings_section_inset(
            &store.tr("settingsGroupPersonal"),
            p_rows,
            56.0,
        ));
    if show_ws_group {
        list = list.child(settings_section_inset(
            &store.tr("settingsGroupWorkspace"),
            w_rows,
            56.0,
        ));
    }
    let sc = scroll()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll(true)
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
        .child(list.child(out));
    view().size_full().flex_col().child(hdr).child(sc)
}

fn render_mobile_detail(store: ClientStore) -> View {
    let detail_hdr = dynamic(move || {
        let sec = effective_settings_section(
            store.settings_section.get(),
            store.viewport_flags_memo.get().is_touch,
            store.is_mobile_store_billing_hidden(),
        );
        let (tk, _) = section_heading(sec, true);
        let right = if sec == S::AuditLogs {
            Some(
                ui_row(0.0)
                    .flex_shrink_0()
                    .child(crate::audit_view::mobile_audit_export_header_btn(store)),
            )
        } else if sec == S::Members {
            Some(
                ui_row(0.0)
                    .flex_shrink_0()
                    .child(crate::members_view::mobile_members_invite_header_btn(store)),
            )
        } else {
            None
        };
        let ttl = tb(store.tr(tk), T::TITLE, P::ink());
        let back_cb = move || {
            store.pop_mobile_screen(move || store.back_from_mobile_settings_detail());
        };
        mobile_top_bar(store, "settings-narrow-back-index", back_cb, ttl, right)
            .key(format!("settings-mobile-hdr-{sec:?}"))
    });
    let detail_body = dynamic(move || {
        let sec = effective_settings_section(
            store.settings_section.get(),
            store.viewport_flags_memo.get().is_touch,
            store.is_mobile_store_billing_hidden(),
        );
        let (_, sk) = section_heading(sec, true);
        let desc = tc(store.tr(sk), T::SUBHEAD, P::ink3()).line_height(px(19.0));
        let desc_wrap = view().w_full().px(px(4.0)).pb(px(14.0)).child(desc);
        ui_col(0.0)
            .key(format!("settings-mobile-sec-{sec:?}"))
            .w_full()
            .child(desc_wrap)
            .child(render_section_body(store, sec))
    });
    let wrap = view()
        .w_full()
        .pt(px(16.0))
        .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
        .pb(move || {
            let kb = keyboard_height().0.max(0.0);
            let sb = store.viewport_chrome_memo.get().safe_bottom.max(0.0);
            px(if kb > 0.0 { 16.0 } else { 24.0 + sb })
        });
    let sc = scroll()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll(true)
        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
        .child(wrap.child(detail_body));
    view()
        .key("settings-mobile-detail")
        .size_full()
        .pb(move || px(keyboard_height().0.max(0.0)))
        .flex_col()
        .child(detail_hdr)
        .child(sc)
}

fn render_mobile_settings(store: ClientStore, _vp: ViewportProfile) -> View {
    let body = dynamic(move || {
        let vp = store.viewport.get();
        if !store.mobile_settings_detail_open.get() {
            return render_mobile_index(store, vp).key("settings-mobile-index");
        }
        render_mobile_detail(store)
    });
    let root = view().test_id("settings-scaffold").size_full();
    root.bg(P::canvas()).flex_col().child(body)
}

fn account_section(store: ClientStore) -> View {
    let vp = store.viewport.get();
    let vf = store.viewport_flags_memo.get();
    let touch = vf.is_touch || vf.is_compact_overlay;
    let narrow_row = vf.is_compact_shell || vp.width < 840.0;
    let card_rad = if narrow_row { R::LG } else { R::MD };
    let ws = store.active_workspace();
    let ws_name = ws.as_ref().map(|w| w.name.clone()).unwrap_or_default();
    let raw_role = my_ws_role_opt(store);
    let ws_role = raw_role.as_deref().map(|r| role_label(store, r));
    let role_display = ws_role.unwrap_or("—");
    let email = store.current_user_email.get();
    let email_cp = email.clone();
    let verified = store.current_user_email_verified.get();
    let pending_refresh = store.pending_email_verify_refresh.get();
    let name = store.current_user_name.get();
    let av_url = store.current_user_avatar_url.get();
    let has_avatar = store.has_custom_avatar();
    let user_title = store.normalized_user_title();
    let active_status = store.active_user_status();
    let locale = store.locale.get();

    // Interactive 64x64 avatar (desktop hover overlay + anchored menu; mobile camera badge + sheet)
    let av_ref = element_ref();
    let av_menu_open = signal(false);
    let av_hovered = signal(false);
    let av_inner = reactive_avatar(store, &name, av_url.as_deref(), 64.0, false, None);
    let av_clip =
        view()
            .relative()
            .w(px(64.0))
            .h(px(64.0))
            .rounded(px(18.0))
            .overflow_hidden()
            .child(av_inner)
            .child(when(
                move || !touch && av_hovered.get(),
                move || {
                    center_v(view().absolute().inset_0().bg(P::avatar_hover_scrim()))
                        .child(tide_icon(I::Camera, 20.0, P::on_brand()))
                },
            ));
    let mut av_stack = view().relative().w(px(64.0)).h(px(64.0)).child(av_clip);
    if touch {
        let cam_badge = center_v(
            view()
                .test_id("account-avatar-camera-badge")
                .absolute()
                .right(px(-3.0))
                .bottom(px(-3.0))
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(R::FULL))
                .bg(P::brand_surface())
                .border_2()
                .border_color(P::surface()),
        )
        .child(tide_icon(I::Camera, 11.0, P::on_brand()));
        av_stack = av_stack.child(cam_badge);
    }
    let mut av_btn = ui_pressable("account-avatar-tap", move || {
        if !store.has_custom_avatar() {
            store.open_avatar_picker();
        } else if touch {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.overlay.set(Some(Ov::AvatarActionSheet));
        } else {
            av_menu_open.set(!av_menu_open.get_untracked());
        }
    })
    .element_ref(&av_ref)
    .flex_shrink_0()
    .rounded(px(18.0))
    .child(av_stack);
    if !touch {
        av_btn = av_btn
            .on_mouse_enter(move |_: &MouseEvent| av_hovered.set(true))
            .on_mouse_leave(move |_: &MouseEvent| av_hovered.set(false))
            .tooltip(oarchat_tooltip(store.t("settingsAccountChangeAvatar")));
    }

    let av_menu = when(
        move || !touch && av_menu_open.get(),
        move || {
            let close = move || av_menu_open.set(false);
            let menu_row =
                |tid: &str, ic: I, lbl: &'static str, danger: bool, cb: Box<dyn Fn()>| {
                    let fg = if danger { P::red() } else { P::ink() };
                    let ic_fg = if danger { P::red() } else { P::ink2() };
                    let hbg = if danger { P::red_soft() } else { P::subtle() };
                    ui_pressable(tid, move || {
                        close();
                        cb();
                    })
                    .w_full()
                    .min_h(px(34.0))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(R::XS))
                    .bg(P::transparent())
                    .hover(move |s| s.bg(hbg))
                    .flex_row()
                    .items_center()
                    .gap(px(9.0))
                    .child(tide_icon(ic, 15.0, ic_fg))
                    .child(tm(store.t(lbl), T::SUBHEAD, fg))
                };
            let body = ui_col(2.0)
                .w_full()
                .child(menu_row(
                    "avatar-menu-view-full",
                    I::Eye,
                    "avatarViewFullAction",
                    false,
                    Box::new(move || store.open_own_avatar_full_preview()),
                ))
                .child(menu_row(
                    "avatar-menu-change",
                    I::Camera,
                    "settingsAccountChangeAvatar",
                    false,
                    Box::new(move || store.open_avatar_picker()),
                ))
                .child(view().w_full().py(px(3.0)).child(ui_divider()))
                .child(menu_row(
                    "avatar-menu-remove",
                    I::Trash,
                    "avatarRemoveAction",
                    true,
                    Box::new(move || store.overlay.set(Some(Ov::ConfirmRemoveAvatar))),
                ));
            anchored_menu(
                store,
                &av_ref,
                (Align::Start, 188.0, R::MD, "account-avatar-menu"),
                close,
                body,
            )
        },
    );

    // Identity column: display name + title badge / role
    let mut meta = ui_col(0.0).flex_1().min_w(px(0.0)).child(
        tb(name, T::TITLE_LG, P::ink())
            .line_height(px(24.0))
            .truncate(),
    );
    if let Some(ref ttl) = user_title {
        let ttl_pill = view()
            .test_id("account-header-title")
            .px(px(8.0))
            .py(px(2.0))
            .rounded(px(R::XS))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(
                tm(ttl.clone(), T::CAPTION, P::ink2())
                    .line_height(px(16.0))
                    .truncate(),
            );
        let mut sub_row = view()
            .w_full()
            .mt(px(6.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(ttl_pill);
        if let Some(rl) = ws_role {
            sub_row =
                sub_row.child(tc(format!("· {rl}"), T::CAPTION, P::ink3()).line_height(px(16.0)));
        }
        meta = meta.child(sub_row);
    } else if let Some(rl) = ws_role
        && !ws_name.is_empty()
    {
        meta = meta.child(
            view().w_full().mt(px(4.0)).child(
                tc(format!("{ws_name} · {rl}"), 12.5, P::ink3())
                    .line_height(px(18.0))
                    .truncate(),
            ),
        );
    }

    // Edit display name button (44x44 touch hit target on mobile; 34x34 on desktop)
    let edit_b = if touch {
        let vis = center_v(
            view()
                .w(px(36.0))
                .h(px(36.0))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line()),
        )
        .child(tide_icon(I::Edit, 16.0, P::ink2()));
        center_v(
            ui_pressable("account-edit-name", move || store.open_edit_profile_name())
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::MD)),
        )
        .child(vis)
    } else {
        center_v(
            ui_pressable("account-edit-name", move || store.open_edit_profile_name())
                .flex_shrink_0()
                .w(px(34.0))
                .h(px(34.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .hover(|s| s.bg(row_press_wash()))
                .active(|s| s.opacity(0.84)),
        )
        .tooltip(oarchat_tooltip(store.t("settingsAccountEditName")))
        .child(tide_icon(I::Edit, 15.0, P::ink2()))
    };
    let top_row = ui_row(12.0)
        .w_full()
        .px(px(16.0))
        .pt(px(16.0))
        .pb(px(12.0))
        .child(av_btn)
        .child(meta)
        .child(edit_b);

    // Status trigger bar
    let (st_icon, st_content): (View, View) = match active_status {
        None => (
            tide_icon(I::Smile, 16.0, P::ink3()),
            view().flex_1().min_w(px(0.0)).child(
                tc(store.t("settingsAccountStatusEmptyPrompt"), 13.5, P::ink3())
                    .line_height(px(18.0))
                    .truncate(),
            ),
        ),
        Some((em, tx, exp_opt)) => {
            let ic = if !em.is_empty() {
                view().flex_shrink_0().child(text(em).text_size(px(18.0)))
            } else {
                tide_icon(I::Smile, 16.0, P::ink3())
            };
            let content = if tx.is_empty() {
                view().flex_1().min_w(px(0.0)).child(
                    tc(store.t("settingsAccountStatusAddTextHint"), 13.5, P::ink3())
                        .line_height(px(18.0))
                        .truncate(),
                )
            } else if let Some(exp) = exp_opt {
                let clr_lbl = store.tr_args(
                    "settingsAccountStatusClearAt",
                    &[("time", &format_local_short_datetime(locale, exp))],
                );
                ui_row(4.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(tm(tx, 13.5, P::ink()).line_height(px(18.0)).truncate())
                    .child(
                        tc(format!("· {clr_lbl}"), T::CAPTION, P::ink3())
                            .flex_shrink_0()
                            .line_height(px(18.0)),
                    )
            } else {
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tm(tx, 13.5, P::ink()).line_height(px(18.0)).truncate())
            };
            (ic, content)
        }
    };
    let st_btn = ui_pressable("account-status-row", move || {
        store.open_custom_status_editor();
    })
    .w_full()
    .min_h(px(if touch { 44.0 } else { 38.0 }))
    .px(px(12.0))
    .py(px(8.0))
    .rounded(px(R::MD))
    .bg(P::subtle())
    .border_1()
    .border_color(P::line())
    .hover(|s| s.bg(row_press_wash()))
    .active(|s| s.opacity(0.86))
    .flex_row()
    .items_center()
    .gap(px(8.0))
    .child(st_icon)
    .child(st_content)
    .child(
        view()
            .flex_shrink_0()
            .child(tide_icon(I::ChevronRight, 16.0, P::ink4())),
    );
    let st_wrap = view().w_full().px(px(16.0)).pb(px(14.0)).child(st_btn);

    // Hero card footer: Change avatar (+ vertical divider + Remove avatar when custom avatar exists)
    let ft_h = if touch { 46.0 } else { 40.0 };
    let ft_fs = if touch { 13.5 } else { 13.0 };
    let chg_av = center_v(
        with_row_press_feedback_touch(
            ui_pressable("account-change-avatar", move || store.open_avatar_picker())
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(ft_h))
                .px(px(12.0))
                .py(px(10.0)),
            touch,
        )
        .flex_row()
        .gap(px(6.0)),
    )
    .child(tide_icon(I::Camera, 15.0, P::ink2()))
    .child(tm(store.t("settingsAccountChangeAvatar"), ft_fs, P::ink()).truncate());
    let mut ft_row = view()
        .w_full()
        .border_t_1()
        .border_color(P::line())
        .flex_row()
        .items_stretch()
        .child(chg_av);
    if has_avatar {
        let vdiv = view()
            .w(px(1.0))
            .my(px(if touch { 11.0 } else { 9.0 }))
            .bg(P::line());
        let rm_av = center_v(
            with_sheet_row_feedback(
                ui_pressable("account-remove-avatar", move || {
                    store.overlay.set(Some(Ov::ConfirmRemoveAvatar));
                })
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(ft_h))
                .px(px(12.0))
                .py(px(10.0)),
                touch,
                false,
                true,
            )
            .flex_row(),
        )
        .child(tm(store.t("avatarRemoveAction"), ft_fs, P::red()).truncate());
        ft_row = ft_row.child(vdiv).child(rm_av);
    }
    let hero = view()
        .w_full()
        .rounded(px(card_rad))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .flex_col()
        .child(top_row)
        .child(st_wrap)
        .child(ft_row);

    // Account Info Group (1:1 Flutter SettingsGroup + SettingsRow geometry)
    let row_title_sz = if narrow_row { 15.0 } else { 13.5 };
    let row_desc_sz = if narrow_row { 13.0 } else { 11.5 };
    let row_min_h = |has_desc: bool| -> f32 {
        match (has_desc, narrow_row) {
            (true, true) => 72.0,
            (true, false) => 64.0,
            (false, true) => 56.0,
            (false, false) => 48.0,
        }
    };
    let avail_w = (vp.width - if narrow_row { 64.0 } else { 320.0 }).max(220.0);
    let max_email_w = (avail_w * 0.45).clamp(96.0, 240.0);
    let max_title_w = (avail_w * 0.42).clamp(84.0, 220.0);

    // Row 1: Email + Copy button (non-interactive row)
    let em_txt = view()
        .max_w(px(max_email_w))
        .overflow_hidden()
        .child(tc(email.clone(), 13.5, P::ink2()).truncate());
    let mut em_r = ui_row(4.0).flex_shrink_0().child(em_txt);
    if !email.is_empty() {
        let cp_sz = if touch { 44.0 } else { 28.0 };
        let cp_btn = center_v(with_icon_btn_feedback(
            ui_pressable("account-copy-email", move || {
                copy_clip(store, email_cp.clone(), "copiedEmailToast");
            })
            .w(px(cp_sz))
            .h(px(cp_sz))
            .rounded(px(R::XS)),
            touch,
        ))
        .tooltip(oarchat_tooltip(store.t("copyEmail")))
        .child(tide_icon(I::Copy, 14.0, P::ink3()));
        em_r = em_r.child(cp_btn);
    }
    let em_row = ui_row(12.0)
        .w_full()
        .min_h(px(row_min_h(false)))
        .px(px(16.0))
        .py(px(if touch { 6.0 } else { 12.0 }))
        .justify_between()
        .child(tm(
            store.t("settingsAccountEmailLabel"),
            row_title_sz,
            P::ink(),
        ))
        .child(em_r);

    // Row 2: Email Verification (amber circle dot when unverified; green check + text when verified)
    let v_desc = if verified {
        view().pt(px(2.0)).child(tc(
            store.t("settingsEmailVerifiedHint"),
            row_desc_sz,
            P::ink3(),
        ))
    } else {
        let dot = view()
            .flex_shrink_0()
            .w(px(6.0))
            .h(px(6.0))
            .rounded(px(R::FULL))
            .bg(P::amber());
        let txt_key = if pending_refresh {
            "emailVerifyRefreshPending"
        } else {
            "settingsAccountEmailUnverified"
        };
        ui_row(6.0)
            .pt(px(2.0))
            .child(dot)
            .child(tc(store.t(txt_key), row_desc_sz, P::amber_text()))
    };
    let v_l = ui_col(0.0)
        .flex_1()
        .min_w(px(0.0))
        .child(tm(store.t("emailVerification"), row_title_sz, P::ink()))
        .child(v_desc);
    let overlay_open = store.overlay.get().is_some();
    let v_r = if verified {
        ui_row(4.0)
            .flex_shrink_0()
            .child(tide_icon(I::CheckCircle, 16.0, P::green()))
            .child(tc(store.t("emailVerified"), T::SUBHEAD, P::ink()))
    } else if pending_refresh {
        view().flex_shrink_0().child(oarchat_button(
            "account-refresh-email-status",
            store.t("retryRefreshStatus"),
            if overlay_open {
                BVar::Secondary
            } else {
                BVar::Primary
            },
            vp,
            move || live_api_ext::refresh_current_user_email_status(store),
        ))
    } else {
        view().flex_shrink_0().child(oarchat_button(
            "account-verify-email",
            store.t("verifyEmail"),
            if overlay_open {
                BVar::Secondary
            } else {
                BVar::Primary
            },
            vp,
            move || store.open_verify_email_dialog(false),
        ))
    };
    let ver_row = ui_row(16.0)
        .w_full()
        .min_h(px(row_min_h(true)))
        .px(px(16.0))
        .py(px(12.0))
        .justify_between()
        .child(v_l)
        .child(v_r);

    // Row 3: Job Title (tappable -> EditProfileTitle)
    let ttl_disp = user_title.unwrap_or_else(|| store.tr("settingsAccountTitleNone"));
    let ttl_row = with_row_press_feedback_touch(
        ui_pressable("account-title-row", move || store.open_edit_profile_title())
            .w_full()
            .min_h(px(row_min_h(false)))
            .px(px(16.0))
            .py(px(12.0)),
        touch,
    )
    .flex_row()
    .items_center()
    .justify_between()
    .gap(px(12.0))
    .child(tm(
        store.t("settingsAccountTitleLabel"),
        row_title_sz,
        P::ink(),
    ))
    .child(
        ui_row(4.0)
            .flex_shrink_0()
            .child(
                view()
                    .max_w(px(max_title_w))
                    .overflow_hidden()
                    .child(tc(ttl_disp, 13.5, P::ink3()).truncate()),
            )
            .child(tide_icon(I::ChevronRight, 16.0, P::ink4())),
    );

    // Row 4: Workspace Role (non-interactive)
    let rl_row = ui_row(12.0)
        .test_id("account-role-row")
        .w_full()
        .min_h(px(row_min_h(false)))
        .px(px(16.0))
        .py(px(12.0))
        .justify_between()
        .child(tm(
            store.t("settingsAccountRoleLabel"),
            row_title_sz,
            P::ink(),
        ))
        .child(tc(role_display, 13.5, P::ink3()));

    let build_group = |title: &str, rows: Vec<View>| {
        let card = rows.into_iter().enumerate().fold(
            view()
                .w_full()
                .rounded(px(card_rad))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .overflow_hidden()
                .flex_col(),
            |col, (i, r)| {
                if i > 0 {
                    let d = view()
                        .w_full()
                        .pl(px(16.0))
                        .pr(px(if narrow_row { 16.0 } else { 0.0 }))
                        .child(ui_divider());
                    col.child(d).child(r)
                } else {
                    col.child(r)
                }
            },
        );
        let hdr = view()
            .w_full()
            .px(px(if narrow_row { 4.0 } else { 0.0 }))
            .child(tsb(title.to_string(), T::CAPTION, P::ink3()));
        ui_col(8.0).w_full().child(hdr).child(card)
    };

    let info_card = build_group(
        store.t("settingsAccountInfoGroup"),
        vec![em_row, ver_row, ttl_row, rl_row],
    );

    // Security & Devices Group
    let sec_row =
        |id: &str, ic: I, title_k: &'static str, desc: Option<String>, cb: Box<dyn Fn()>| {
            let has_desc = desc.is_some();
            let mut txt_col = ui_col(2.0).flex_1().min_w(px(0.0)).child(tm(
                store.t(title_k),
                row_title_sz,
                P::ink(),
            ));
            if let Some(d) = desc {
                txt_col = txt_col.child(tc(d, row_desc_sz, P::ink3()));
            }
            with_row_press_feedback_touch(
                ui_pressable(id, cb)
                    .w_full()
                    .min_h(px(row_min_h(has_desc)))
                    .px(px(16.0))
                    .py(px(12.0)),
                touch,
            )
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                ui_row(12.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(oarchat_icon_badge(ic, 32.0))
                    .child(txt_col),
            )
            .child(view().flex_shrink_0().child(tide_icon(
                I::ChevronRight,
                16.0,
                P::ink4(),
            )))
        };
    let pw_desc = (!verified).then(|| store.tr("settingsAccountChangePasswordNeedVerifyHint"));
    let sr1 = sec_row(
        "account-password-row",
        I::Lock,
        "settingsAccountChangePassword",
        pw_desc,
        Box::new(move || store.open_change_password_dialog()),
    );
    let sr2 = sec_row(
        "account-sessions-row",
        I::Devices,
        "settingsAccountSessionsTitle",
        Some(store.tr("settingsAccountSessionsDescription")),
        Box::new(move || store.open_manage_sessions_dialog()),
    );
    let sec_card = build_group(store.t("settingsAccountSecurityGroup"), vec![sr1, sr2]);
    ui_col(if narrow_row { 18.0 } else { 20.0 })
        .w_full()
        .child(hero)
        .child(info_card)
        .child(sec_card)
        .child(av_menu)
}

fn theme_miniature_group(pal: TidePalette, is_dark: bool) -> String {
    let shell = pal.rail_bg.to_css_rgba();
    let side = if is_dark { pal.sheet_bg } else { pal.paper4 }.to_css_rgba();
    let island = pal.paper.to_css_rgba();
    let hairline = pal.line.over(pal.rail_bg).to_css_rgba();
    let bar1 = pal.ink.to_css_rgba();
    let bar2 = pal.paper4.to_css_rgba();
    let bar3 = pal.accent.to_css_rgba();
    format!(
        r#"<rect x="0" y="0" width="240" height="88" fill="{shell}"/><rect x="8" y="8" width="30" height="72" rx="5" fill="{side}"/><rect x="45" y="8" width="187" height="72" rx="6" fill="{island}" stroke="{hairline}" stroke-width="1"/><rect x="54" y="18" width="105" height="5.5" rx="2.75" fill="{bar1}"/><rect x="54" y="29.5" width="145" height="4.5" rx="2.25" fill="{bar2}"/><rect x="54" y="40" width="81" height="5" rx="2.5" fill="{bar3}"/>"#
    )
}

fn theme_miniature_svg(mode: u8) -> &'static str {
    static CACHE: [OnceLock<String>; 3] = [const { OnceLock::new() }; 3];
    let idx = (mode as usize).min(2);
    CACHE[idx]
        .get_or_init(|| {
            let light = TidePalette::light();
            let dark = TidePalette::dark();
            let body = match idx {
                0 => theme_miniature_group(light, false),
                1 => theme_miniature_group(dark, true),
                _ => {
                    let l_svg = theme_miniature_group(light, false);
                    let d_svg = theme_miniature_group(dark, true);
                    format!(
                        r#"<defs><clipPath id="diag"><polygon points="134.4,0 240,0 240,88 86.4,88"/></clipPath></defs>{l_svg}<g clip-path="url(#diag)">{d_svg}</g>"#
                    )
                }
            };
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 88" preserveAspectRatio="none">{body}</svg>"#
            )
        })
        .as_str()
}

struct SegmentedItem<'a> {
    id: &'a str,
    label: String,
    selected: bool,
    on_press: Box<dyn Fn()>,
}

fn settings_segmented_bar(
    id: &str,
    touch: bool,
    max_w: Option<f32>,
    items: Vec<SegmentedItem<'_>>,
) -> View {
    let mut wrap = view()
        .test_id(id)
        .w_full()
        .min_h(px(if touch { 52.0 } else { 34.0 }))
        .p(px(3.0))
        .rounded(px(R::MD))
        .bg(P::well())
        .border_1()
        .border_color(P::line())
        .flex_row()
        .items_stretch()
        .gap(px(2.0));
    if let Some(mw) = max_w {
        wrap = wrap.max_w(px(mw));
    }
    for SegmentedItem {
        id: bid,
        label: lbl,
        selected: sel,
        on_press: cb,
    } in items
    {
        let mut seg = center_v(
            ui_pressable(bid, cb)
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(if touch { 44.0 } else { 26.0 }))
                .px(px(6.0))
                .rounded(px(R::SM))
                .bg(if sel {
                    P::active_pill()
                } else {
                    P::transparent()
                })
                .border_1()
                .border_color(if sel { P::line() } else { P::transparent() })
                .hover(move |s| s.bg(if sel { P::active_pill() } else { P::subtle() }))
                .active(|s| s.opacity(0.86)),
        )
        .child(
            ui_txt(
                lbl,
                13.0,
                if sel {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if sel { P::ink() } else { P::ink2() },
            )
            .tabular_nums()
            .truncate(),
        );
        if sel {
            seg = seg.shadow_sm();
        }
        wrap = wrap.child(seg);
    }
    wrap
}

fn appearance_section(store: ClientStore) -> View {
    let vp = store.viewport.get();
    let _loc = store.locale.get();
    let cur_theme = store.theme.get();
    let cur_density = store.density.get();
    let scale_pct = ((vp.text_scale * 100.0).round() as i32).clamp(90, 130);

    let vf = store.viewport_flags_memo.get();
    let touch = vf.is_touch || vf.is_compact_overlay;
    let narrow_row = vf.is_compact_shell || vp.width < 840.0;
    let stack_themes = vp.width < 600.0;
    let wrap_scale_pills = vp.width < 380.0;
    let allow_compact_density = !vp.is_touch && vp.width >= 720.0;

    // 1. 3-up Visual Theme Studio Cards (Alabaster Light / Obsidian Dark / System Diagonal)
    let theme_card = |id: &str, lbl_k: &'static str, meta: String, pref: TP, mode: u8| {
        let sel = cur_theme == pref;
        let preview = view().w_full().h(px(88.0)).overflow_hidden().child(
            svg(ImageSrc::svg_markup(theme_miniature_svg(mode)))
                .w_full()
                .h(px(88.0)),
        );
        let trailing = if sel {
            ui_row(5.0)
                .flex_shrink_0()
                .child(
                    view()
                        .w(px(6.5))
                        .h(px(6.5))
                        .rounded(px(R::FULL))
                        .bg(P::brand_surface()),
                )
                .child(
                    ui_txt(
                        store.t("settingsAppearanceThemeActive"),
                        11.0,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    )
                    .truncate(),
                )
        } else {
            view()
                .flex_shrink_0()
                .child(ui_txt(meta, 11.0, FontWeight::MEDIUM, P::ink3()).truncate())
        };
        let foot = ui_row(6.0)
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .bg(P::surface())
            .border_t_1()
            .border_color(P::line())
            .justify_between()
            .child(
                tsb(store.t(lbl_k), 13.0, P::ink())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
            )
            .child(trailing);

        let mut card = ui_pressable(id, move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.set_theme_preference(pref);
        })
        .role(AccessibilityRole::Radio)
        .relative()
        .w_full()
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(if sel {
            P::selection_border()
        } else {
            P::line()
        })
        .overflow_hidden()
        .flex_col()
        .active(|s| s.opacity(0.88))
        .child(preview)
        .child(foot);
        if sel {
            card = card.shadow_sm().child(
                view()
                    .absolute()
                    .inset_0()
                    .rounded(px(R::LG))
                    .border_2()
                    .border_color(P::selection_border()),
            );
        } else {
            card = card.hover(|s| s.border_color(P::line_strong()));
        }
        if stack_themes {
            card
        } else {
            card.flex_1().min_w(px(0.0))
        }
    };

    let c_light = theme_card(
        "theme-light",
        "themeLight",
        store.tr("settingsAppearanceThemeLightMeta"),
        TP::Light,
        0,
    );
    let c_dark = theme_card(
        "theme-dark",
        "themeDark",
        "AAA 14.1:1".to_string(),
        TP::Dark,
        1,
    );
    let c_sys = theme_card(
        "theme-system",
        "themeSystem",
        store.tr("settingsAppearanceThemeSystemMeta"),
        TP::System,
        2,
    );
    let theme_cards = if stack_themes {
        ui_col(10.0)
            .test_id("appearance-theme-col")
            .w_full()
            .child(c_light)
            .child(c_dark)
            .child(c_sys)
    } else {
        ui_row(12.0)
            .test_id("appearance-theme-row")
            .w_full()
            .child(c_light)
            .child(c_dark)
            .child(c_sys)
    };
    let theme_section = ui_col(10.0)
        .w_full()
        .child(tsb(
            store.t("settingsAppearanceThemeSection"),
            13.0,
            P::ink(),
        ))
        .child(theme_cards);

    // 2. Text Scale Group (Description + Conditional Reset 100% + Segmented / Narrow Wrap Pills)
    let scale_values: [(&str, i32, f32); 5] = [
        ("scale-90", 90, 0.9),
        ("scale-100", 100, 1.0),
        ("scale-110", 110, 1.1),
        ("scale-120", 120, 1.2),
        ("scale-130", 130, 1.3),
    ];
    let mut scale_hdr = ui_row(12.0).w_full().justify_between().child(
        tc(store.t("settingsAppearanceTextScaleBody"), 13.5, P::ink3())
            .flex_1()
            .min_w(px(0.0))
            .line_height(px(20.0)),
    );
    if scale_pct != 100 {
        let rst_btn = oarchat_action_button(
            "scale-reset-100",
            None,
            store.t("settingsAppearanceTextScaleReset"),
            BVar::Soft,
            vp,
            true,
            false,
            false,
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                store.set_text_scale(1.0);
            },
        );
        scale_hdr = scale_hdr.child(view().flex_shrink_0().child(rst_btn));
    }
    let scale_ctrl = if wrap_scale_pills {
        let mut wrap = view()
            .test_id("appearance-scale-wrap")
            .w_full()
            .flex_row()
            .flex_wrap()
            .gap(px(8.0));
        for (id, pct, val) in scale_values {
            let sel = scale_pct == pct;
            let lbl = store.tr_args(
                "settingsAppearanceTextScaleValue",
                &[("percent", &pct.to_string())],
            );
            let pill_btn = ui_pressable(id, move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                store.set_text_scale(val);
            })
            .min_h(px(if touch { 44.0 } else { 32.0 }))
            .px(px(14.0))
            .py(px(6.0))
            .rounded(px(R::MD))
            .bg(if sel {
                P::selection_card_bg()
            } else {
                P::subtle()
            })
            .border_color(if sel {
                P::selection_border()
            } else {
                P::line()
            })
            .hover(move |s| {
                s.bg(if sel {
                    P::selection_card_bg()
                } else {
                    P::paper2()
                })
            });
            let pill_btn = if sel {
                pill_btn.border_2()
            } else {
                pill_btn.border_1()
            };
            let pill = center_v(pill_btn).child(ui_txt(
                lbl,
                if touch { 13.5 } else { 12.5 },
                if sel {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if sel { P::accent() } else { P::ink2() },
            ));
            wrap = wrap.child(pill);
        }
        wrap
    } else {
        let seg_items: Vec<SegmentedItem<'_>> = scale_values
            .into_iter()
            .map(|(id, pct, val)| SegmentedItem {
                id,
                label: store.tr_args(
                    "settingsAppearanceTextScaleValue",
                    &[("percent", &pct.to_string())],
                ),
                selected: scale_pct == pct,
                on_press: Box::new(move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.set_text_scale(val);
                }),
            })
            .collect();
        settings_segmented_bar("appearance-scale-segmented", touch, None, seg_items)
    };
    let scale_body = ui_col(12.0)
        .w_full()
        .p(px(16.0))
        .child(scale_hdr)
        .child(scale_ctrl);
    let scale_card = notif_group_card(
        Some(store.t("settingsAppearanceTextScaleTitle")),
        vec![scale_body],
        narrow_row,
    );

    // 3. Message Density Group (Desktop >= 720px shows Cozy/Compact; Mobile/Narrow explains Desktop-only)
    let density_desc = if allow_compact_density {
        store.t("settingsAppearanceDensityBody")
    } else {
        store.t("settingsAppearanceDensityDesktopOnly")
    };
    let mut density_body = ui_col(12.0).w_full().p(px(16.0)).child(
        tc(density_desc, 13.5, P::ink3())
            .test_id("appearance-density-description")
            .line_height(px(20.0)),
    );
    if allow_compact_density {
        let dens_items = vec![
            SegmentedItem {
                id: "density-cozy",
                label: store.tr("settingsAppearanceDensityCozy"),
                selected: cur_density == MD::Cozy,
                on_press: Box::new(move || store.set_message_density(MD::Cozy)),
            },
            SegmentedItem {
                id: "density-compact",
                label: store.tr("settingsAppearanceDensityCompact"),
                selected: cur_density == MD::Compact,
                on_press: Box::new(move || store.set_message_density(MD::Compact)),
            },
        ];
        density_body =
            density_body.child(view().w_full().items_start().child(settings_segmented_bar(
                "appearance-density-segmented",
                false,
                Some(280.0),
                dens_items,
            )));
    }
    let density_card = notif_group_card(
        Some(store.t("settingsAppearanceDensityTitle")),
        vec![density_body],
        narrow_row,
    );

    ui_col(if narrow_row { 18.0 } else { 20.0 })
        .w_full()
        .child(theme_section)
        .child(scale_card)
        .child(density_card)
}

fn notify_level_label(store: ClientStore, level: &str) -> &'static str {
    match level {
        "none" | "mute" | "muted" | "nothing" => store.t("settingsNotificationsLevelNone"),
        "mentions" => store.t("settingsNotificationsLevelMentions"),
        "all" => store.t("settingsNotificationsLevelAll"),
        _ => store.t("settingsNotificationsLevelDefault"),
    }
}

fn weekday_label_key(day: u8) -> &'static str {
    match day {
        1 => "settingsWeekdayMon",
        2 => "settingsWeekdayTue",
        3 => "settingsWeekdayWed",
        4 => "settingsWeekdayThu",
        5 => "settingsWeekdayFri",
        6 => "settingsWeekdaySat",
        _ => "settingsWeekdaySun",
    }
}

fn switch_visual_reactive(id: &str, checked: impl Fn() -> bool + Copy + 'static) -> View {
    let tbg = move || [P::well(), P::brand_surface()][checked() as usize];
    let tml = move || px([2.0, 20.0][checked() as usize]);
    let th = view().w(px(20.0)).h(px(20.0)).ml(tml);
    let th = th.rounded(px(R::FULL)).bg(P::surface()).transition_all();
    let tr = ui_row(0.0).w(px(42.0)).h(px(24.0)).rounded(px(R::FULL));
    let tr = tr.bg(tbg).transition().child(th);
    let w = ui_row(0.0).test_id(id).justify_center();
    w.min_w(px(44.0)).min_h(px(44.0)).child(tr)
}

fn quiet_hour_slots(current: u16) -> Vec<u16> {
    let mut slots: Vec<u16> = (0u16..24).map(|h| h * 60).collect();
    if current < 1440 && !slots.contains(&current) {
        slots.push(current);
        slots.sort_unstable();
    }
    slots
}

fn notif_group_card(title: Option<&str>, rows: Vec<View>, narrow_row: bool) -> View {
    let card_rad = if narrow_row { R::LG } else { R::MD };
    let card = rows.into_iter().enumerate().fold(
        view()
            .w_full()
            .rounded(px(card_rad))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .flex_col(),
        |col, (i, r)| {
            if i > 0 {
                let d = view()
                    .w_full()
                    .pl(px(16.0))
                    .pr(px(if narrow_row { 16.0 } else { 0.0 }))
                    .child(ui_divider());
                col.child(d).child(r)
            } else {
                col.child(r)
            }
        },
    );
    match title {
        Some(t) => {
            let hdr = view()
                .w_full()
                .px(px(if narrow_row { 4.0 } else { 0.0 }))
                .child(tsb(t.to_string(), T::CAPTION, P::ink3()));
            ui_col(8.0).w_full().child(hdr).child(card)
        }
        None => card,
    }
}

fn notif_settings_row(
    id: &str,
    title: String,
    desc: Option<String>,
    trailing: View,
    narrow_row: bool,
    on_press: Option<Box<dyn Fn()>>,
) -> View {
    notif_settings_row_with_leading(id, None, title, desc, trailing, narrow_row, on_press)
}

fn notif_settings_row_with_leading(
    id: &str,
    leading: Option<View>,
    title: String,
    desc: Option<String>,
    trailing: View,
    narrow_row: bool,
    on_press: Option<Box<dyn Fn()>>,
) -> View {
    let has_desc = desc.is_some();
    let min_h = match (has_desc, narrow_row) {
        (true, true) => 72.0,
        (true, false) => 64.0,
        (false, true) => 56.0,
        (false, false) => 48.0,
    };
    let title_sz = if narrow_row { 15.0 } else { 13.5 };
    let desc_sz = if narrow_row { 13.0 } else { 11.5 };
    let mut text_col = ui_col(2.0)
        .flex_1()
        .min_w(px(0.0))
        .child(tm(title, title_sz, P::ink()).line_height(px(22.0)));
    if let Some(d) = desc {
        text_col = text_col.child(tc(d, desc_sz, P::ink3()).line_height(px(if narrow_row {
            19.0
        } else {
            18.0
        })));
    }
    let left = match leading {
        Some(lead) => ui_row(12.0)
            .flex_1()
            .min_w(px(0.0))
            .child(view().flex_shrink_0().child(lead))
            .child(text_col),
        None => text_col,
    };
    let inner = ui_row(16.0)
        .w_full()
        .min_h(px(min_h))
        .px(px(16.0))
        .py(px(12.0))
        .justify_between()
        .child(left)
        .child(view().flex_shrink_0().child(trailing));
    match on_press {
        Some(cb) => {
            with_row_press_feedback_touch(ui_pressable(id, cb).w_full(), narrow_row).child(inner)
        }
        None => {
            if id.is_empty() {
                inner
            } else {
                inner.test_id(id)
            }
        }
    }
}

fn render_quiet_hour_dropdown(
    store: ClientStore,
    vp: ViewportProfile,
    open_picker: Signal<Option<bool>>,
    is_start: bool,
    value: u16,
) -> View {
    let touch = vp.is_touch || vp.is_compact_overlay();
    let tid = if is_start {
        "notif-quiet-start"
    } else {
        "notif-quiet-end"
    };
    let tref = element_ref();
    let trig_btn = ui_pressable(tid, move || {
        if touch {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.overlay.set(Some(Ov::QuietHourPicker { is_start }));
        } else {
            let next = if open_picker.get_untracked() == Some(is_start) {
                None
            } else {
                Some(is_start)
            };
            open_picker.set(next);
        }
    })
    .element_ref(&tref)
    .w_full()
    .min_h(px(if touch { 44.0 } else { 32.0 }))
    .px(px(if touch { 10.0 } else { 8.0 }))
    .py(px(if touch { 8.0 } else { 5.0 }))
    .rounded(px(R::SM))
    .bg(P::surface())
    .border_1()
    .border_color(P::line_strong())
    .hover(|s| s.bg(row_hover_wash()))
    .active(|s| s.opacity(1.0).bg(row_press_wash()))
    .flex_row()
    .items_center()
    .justify_between()
    .gap(px(6.0))
    .child(
        tc(QuietHours::format_minutes(value), 13.0, P::ink())
            .tabular_nums()
            .flex_1()
            .min_w(px(0.0)),
    )
    .child(tide_icon(I::ChevronDown, 16.0, P::ink3()));

    let pop = when(
        move || !touch && open_picker.get() == Some(is_start),
        move || {
            let close = move || {
                if open_picker.get_untracked() == Some(is_start) {
                    open_picker.set(None);
                }
            };
            let pfx = if is_start { "start" } else { "end" };
            let slots = quiet_hour_slots(value);
            let mut grid = ui_col(4.0).w_full().p(px(4.0));
            for chunk in slots.chunks(4) {
                let mut row = ui_row(4.0).w_full();
                for &m in chunk {
                    let sel = m == value;
                    let cell = center_v(
                        ui_pressable(&format!("notif-hour-opt-{pfx}-{m}"), move || {
                            open_picker.set(None);
                            let mut q = store.quiet_hours.get_untracked();
                            if is_start {
                                q.start_minute = m;
                            } else {
                                q.end_minute = m;
                            }
                            store.set_quiet_hours(q);
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(32.0))
                        .rounded(px(R::XS))
                        .bg(if sel { P::ink() } else { P::transparent() })
                        .border_1()
                        .border_color(if sel { P::ink() } else { P::transparent() })
                        .hover(move |s| s.bg(if sel { P::ink() } else { P::subtle() })),
                    )
                    .child(
                        ui_txt(
                            QuietHours::format_minutes(m),
                            12.5,
                            if sel {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            if sel { P::on_ink() } else { P::ink() },
                        )
                        .tabular_nums(),
                    );
                    row = row.child(cell);
                }
                for _ in chunk.len()..4 {
                    row = row.child(view().flex_1().min_w(px(0.0)));
                }
                grid = grid.child(row);
            }
            anchored_menu(
                store,
                &tref,
                (
                    Align::Start,
                    268.0,
                    R::MD,
                    if is_start {
                        "notif-quiet-start-menu"
                    } else {
                        "notif-quiet-end-menu"
                    },
                ),
                close,
                grid,
            )
        },
    );
    view().w_full().child(trig_btn).child(pop)
}

fn render_quiet_hours_editor(
    store: ClientStore,
    vp: ViewportProfile,
    open_picker: Signal<Option<bool>>,
    qh: &QuietHours,
) -> View {
    let touch = vp.is_touch || vp.is_compact_overlay();
    let invalid = !qh.is_valid();

    let days_hdr = tsb(
        store.t("settingsNotificationsScheduleDays"),
        T::CAPTION,
        P::ink3(),
    );
    let mut days_wrap = view().w_full().flex_row().flex_wrap().gap(px(8.0));
    for day in 1u8..=7 {
        let sel = qh.has_day(day);
        let lbl = store.t(weekday_label_key(day));
        let mut pill = ui_pressable(&format!("notif-quiet-day-{day}"), move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let mut next = store.quiet_hours.get_untracked();
            next.toggle_day(day);
            store.set_quiet_hours(next);
        })
        .min_h(px(if touch { 44.0 } else { 32.0 }))
        .px(px(11.0))
        .py(px(6.0))
        .rounded(px(R::SM))
        .bg(if sel { P::ink() } else { P::surface() })
        .border_1()
        .border_color(if sel { P::ink() } else { P::line_strong() })
        .hover(move |s| s.bg(if sel { P::ink() } else { P::subtle() }))
        .active(|s| s.opacity(0.86))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(4.0));
        if sel {
            pill = pill.child(tide_icon(I::Check, 14.0, P::on_ink()));
        }
        pill = pill.child(ui_txt(
            lbl,
            12.5,
            if sel {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if sel { P::on_ink() } else { P::ink() },
        ));
        days_wrap = days_wrap.child(pill);
    }

    let start_col = ui_col(8.0)
        .flex_1()
        .min_w(px(0.0))
        .child(tc(
            store.t("settingsNotificationsScheduleStart"),
            T::CAPTION,
            P::ink3(),
        ))
        .child(render_quiet_hour_dropdown(
            store,
            vp,
            open_picker,
            true,
            qh.start_minute,
        ));
    let end_col = ui_col(8.0)
        .flex_1()
        .min_w(px(0.0))
        .child(tc(
            store.t("settingsNotificationsScheduleEnd"),
            T::CAPTION,
            P::ink3(),
        ))
        .child(render_quiet_hour_dropdown(
            store,
            vp,
            open_picker,
            false,
            qh.end_minute,
        ));
    let range_gap = if vp.width < 360.0 { 10.0 } else { 16.0 };
    let range_row = ui_row(range_gap).w_full().child(start_col).child(end_col);

    let status_row = if invalid {
        ui_row(4.0)
            .test_id("notif-quiet-invalid")
            .w_full()
            .child(
                view()
                    .flex_shrink_0()
                    .child(tide_icon(I::AlertCircle, 14.0, P::red())),
            )
            .child(
                tc(
                    store.t("settingsNotificationsScheduleInvalid"),
                    T::CAPTION,
                    P::ink(),
                )
                .flex_1()
                .min_w(px(0.0))
                .line_height(px(18.0)),
            )
    } else {
        let s_str = QuietHours::format_minutes(qh.start_minute);
        let e_str = QuietHours::format_minutes(qh.end_minute);
        let sum = store.tr_args(
            "settingsNotificationsScheduleSummary",
            &[("start", &s_str), ("end", &e_str)],
        );
        view().test_id("notif-quiet-summary").w_full().child(
            tc(sum, T::CAPTION, P::ink3())
                .tabular_nums()
                .line_height(px(18.0)),
        )
    };

    ui_col(0.0)
        .test_id("notif-quiet-hours-editor")
        .w_full()
        .p(px(16.0))
        .child(days_hdr)
        .child(view().w_full().pt(px(8.0)).child(days_wrap))
        .child(view().w_full().pt(px(16.0)).child(range_row))
        .child(view().w_full().pt(px(12.0)).child(status_row))
}

fn render_notify_exception_row(
    store: ClientStore,
    vp: ViewportProfile,
    narrow_row: bool,
    open_ch: Signal<Option<uuid::Uuid>>,
    ch: &crate::state::ChannelItem,
) -> View {
    let cid = ch.id;
    let is_dm = ch.is_direct();
    let is_group = ch.is_group_direct();
    let is_priv = ch.kind == "private";
    let ch_name = if is_dm && ch.name.trim().is_empty() {
        store.tr("directMessages")
    } else if !is_dm && ch.name.trim().is_empty() {
        store.tr("channelFallback")
    } else {
        ch.name.clone()
    };
    let cur = ch.notify_level.clone();
    let touch = vp.is_touch || vp.is_compact_overlay();
    let lbl = notify_level_label(store, &cur);
    let tref = element_ref();
    let name_for_sheet = ch_name.clone();
    let trig = ui_pressable(&format!("settings-notify-level-{cid}"), move || {
        if touch {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.overlay.set(Some(Ov::ChannelNotifyLevelSheet {
                channel_id: cid,
                title: name_for_sheet.clone(),
            }));
        } else {
            let next = if open_ch.get_untracked() == Some(cid) {
                None
            } else {
                Some(cid)
            };
            open_ch.set(next);
        }
    })
    .element_ref(&tref)
    .min_h(px(if touch { 44.0 } else { 30.0 }))
    .px(px(if touch { 10.0 } else { 8.0 }))
    .py(px(if touch { 7.0 } else { 4.0 }))
    .rounded(px(R::SM))
    .bg(P::surface())
    .border_1()
    .border_color(P::line_strong())
    .hover(|s| s.bg(row_hover_wash()))
    .active(|s| s.opacity(1.0).bg(row_press_wash()))
    .flex_row()
    .items_center()
    .gap(px(4.0))
    .child(tc(lbl, 13.0, P::ink()))
    .child(tide_icon(I::ChevronDown, 16.0, P::ink3()));

    let pop = when(
        move || !touch && open_ch.get() == Some(cid),
        move || {
            let close = move || {
                if open_ch.get_untracked() == Some(cid) {
                    open_ch.set(None);
                }
            };
            let opts = [
                (I::Bell, "settingsNotificationsLevelDefault", "inherit"),
                (I::Bell, "settingsNotificationsLevelAll", "all"),
                (I::Bell, "settingsNotificationsLevelMentions", "mentions"),
                (I::BellOff, "settingsNotificationsLevelNone", "none"),
            ];
            let items = opts
                .into_iter()
                .fold(view().flex_col(), |col, (ic, k, lv)| {
                    let sel = match lv {
                        "inherit" => {
                            !matches!(cur.as_str(), "all" | "mentions" | "none" | "mute" | "muted")
                        }
                        "none" => matches!(cur.as_str(), "none" | "mute" | "muted"),
                        o => cur == o,
                    };
                    let r = menu_choice_row(Some((ic, 15.0)), store.tr(k), sel, false, move || {
                        open_ch.set(None);
                        store.set_channel_notify_level(cid, lv);
                    })
                    .test_id(&format!("notify-level-opt-{cid}-{lv}"));
                    col.child(r)
                });
            anchored_menu(
                store,
                &tref,
                (
                    Align::End,
                    184.0,
                    R::MD,
                    &format!("notify-level-menu-{cid}"),
                ),
                close,
                items,
            )
        },
    );

    let av_sz = if narrow_row { 28.0 } else { 24.0 };
    let leading = if is_group {
        center_v(
            view()
                .w(px(av_sz))
                .h(px(av_sz))
                .rounded(px(R::XS))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line()),
        )
        .child(tide_icon(
            I::Users,
            if narrow_row { 14.0 } else { 13.0 },
            P::ink2(),
        ))
    } else if is_dm {
        let (pid, av) = store.dm_peer_avatar_info(ch);
        view().child(reactive_avatar(
            store,
            &ch_name,
            av.as_deref(),
            av_sz,
            true,
            pid,
        ))
    } else {
        center_v(
            view()
                .w(px(av_sz))
                .h(px(av_sz))
                .rounded(px(R::XS))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line()),
        )
        .child(tide_icon(
            if is_priv { I::Lock } else { I::Hash },
            if narrow_row { 14.0 } else { 13.0 },
            P::ink2(),
        ))
    };

    let trailing = view().child(trig).child(pop);
    notif_settings_row_with_leading(
        &format!("settings-notify-exception-{cid}"),
        Some(leading),
        ch_name,
        None,
        trailing,
        narrow_row,
        None,
    )
}

fn settings_choice_card(
    id: &str,
    title: String,
    desc: String,
    selected: bool,
    compact: bool,
    on_press: Option<Box<dyn Fn()>>,
) -> View {
    let enabled = on_press.is_some();
    let rad = if compact { 12.0 } else { R::MD };
    let pad = if compact { 14.0 } else { 16.0 };
    let mut rd = view()
        .flex_shrink_0()
        .w(px(16.0))
        .h(px(16.0))
        .mt(px(3.0))
        .rounded(px(R::FULL));
    rd = if selected {
        center_v(rd.bg(P::brand_surface())).child(
            view()
                .w(px(5.5))
                .h(px(5.5))
                .rounded(px(R::FULL))
                .bg(P::on_brand()),
        )
    } else {
        rd.bg(P::surface())
            .border_1()
            .border_color(P::line_strong())
    };
    let txt_col = ui_col(2.0)
        .flex_1()
        .min_w(px(0.0))
        .child(
            ui_txt(
                title,
                14.0,
                if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if enabled { P::ink() } else { P::ink3() },
            )
            .line_height(px(22.0)),
        )
        .child(
            tc(
                desc,
                T::CAPTION,
                if selected { P::ink2() } else { P::ink3() },
            )
            .line_height(px(18.0)),
        );
    let inner = view()
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(12.0))
        .opacity(if enabled { 1.0_f32 } else { 0.5_f32 })
        .child(rd)
        .child(txt_col);
    let mut card = view()
        .test_id(id)
        .role(AccessibilityRole::Radio)
        .w_full()
        .min_h(px(60.0))
        .p(px(pad))
        .rounded(px(rad))
        .bg(if selected {
            P::selection_card_bg()
        } else {
            P::sheet_bg()
        })
        .border_1()
        .border_color(if selected {
            P::selection_border()
        } else {
            P::line()
        })
        .transition()
        .child(inner);
    if let Some(cb) = on_press {
        card = card
            .cursor_pointer()
            .hover(move |s| {
                if selected {
                    s.border_color(P::selection_border())
                } else {
                    s.bg(P::subtle()).border_color(P::line_strong())
                }
            })
            .active(|s| s.opacity(0.88))
            .on_press(move |_: &()| cb());
    }
    card
}

fn notifications_section(store: ClientStore) -> View {
    let vp = store.viewport.get();
    let vf = store.viewport_flags_memo.get();
    let _loc = store.locale.get();
    let compact = vf.is_compact_overlay;
    let touch = vf.is_touch || compact;
    let mobile_os = vf.is_touch_or_compact;
    let narrow_row = vf.is_compact_shell || vp.width < 840.0;

    let enabled = store.desktop_notifications_enabled.get();
    let perm_denied = store.notification_permission_denied.get();
    let scope = store.notify_scope.get();
    let focus = store.focus_mode.get();
    let qh = store.quiet_hours.get();

    // 1. Primary Notifications Card (Master switch + Conditional permission denied + Scope radio cards)
    let notify_title = if mobile_os {
        store.tr("settingsNotificationsMobileTitle")
    } else {
        store.tr("desktopNotifications")
    };
    let notify_desc = if mobile_os {
        store.tr("settingsNotificationsMobileBody")
    } else {
        store.tr("notificationsDescription")
    };
    let master_row = notif_settings_row(
        "notif-desktop-row",
        notify_title,
        Some(notify_desc),
        oarchat_switch_visual("notif-desktop-switch", store.desktop_notifications_enabled),
        narrow_row,
        Some(Box::new(move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let next = !store.desktop_notifications_enabled.get_untracked();
            store.set_notifications_enabled(next);
        })),
    )
    .role(AccessibilityRole::Switch);

    let scope_choice =
        |id: &str, val: &'static str, title_k: &'static str, desc_k: &'static str| {
            let sel = if val == "mentions" {
                scope != "all"
            } else {
                scope == "all"
            };
            let on_press: Option<Box<dyn Fn()>> = enabled.then(|| {
                Box::new(move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.notify_scope.set(val.to_string());
                    live_api_ext::sync_preferences(store);
                }) as Box<dyn Fn()>
            });
            settings_choice_card(
                id,
                store.tr(title_k),
                store.tr(desc_k),
                sel,
                compact,
                on_press,
            )
        };

    let scope_block = ui_col(8.0)
        .w_full()
        .pl(px(16.0))
        .pr(px(16.0))
        .pt(px(12.0))
        .pb(px(16.0))
        .child(tsb(store.t("notificationScope"), T::CAPTION, P::ink3()))
        .child(scope_choice(
            "notif-scope-mentions",
            "mentions",
            "mentionsOnly",
            "settingsScopeMentionsDescription",
        ))
        .child(scope_choice(
            "notif-scope-all",
            "all",
            "allMessages",
            "settingsScopeAllDescription",
        ));

    let mut card1_rows = vec![master_row];
    if enabled && perm_denied {
        let open_btn = oarchat_action_button(
            "notif-open-system-settings",
            None,
            store.t("notificationOpenSettings"),
            if touch { BVar::Soft } else { BVar::Secondary },
            vp,
            true,
            false,
            false,
            live_api_ext::open_os_notification_settings,
        );
        card1_rows.push(notif_settings_row(
            "notif-permission-denied-row",
            store.tr("notificationPermissionDenied"),
            None,
            open_btn,
            narrow_row,
            None,
        ));
    }
    card1_rows.push(scope_block);
    let card1 = notif_group_card(None, card1_rows, narrow_row);

    // 2. Focus Mode Card (Active status + End button OR Desktop wrap / Mobile 2x2 grid)
    let focus_content = if focus.active {
        let status_lbl = match focus.until {
            Some(dt) => {
                let hm = FocusModeState::format_until_hm(dt);
                store.tr_args("settingsNotificationsFocusStatus", &[("time", &hm)])
            }
            None => store.tr("settingsAccountStatusPresetFocus"),
        };
        let end_btn = oarchat_action_button(
            "focus-cancel-btn",
            None,
            store.t("settingsNotificationsFocusEnd"),
            if touch { BVar::Soft } else { BVar::Secondary },
            vp,
            true,
            false,
            false,
            move || store.clear_focus(),
        );
        notif_settings_row(
            "notif-focus-active-row",
            status_lbl,
            None,
            end_btn,
            narrow_row,
            None,
        )
    } else {
        let mk_focus_btn = |id: &str, lk: &'static str, full_w: bool, cb: Box<dyn Fn()>| {
            oarchat_action_button(
                id,
                None,
                store.t(lk),
                BVar::Soft,
                vp,
                true,
                full_w,
                false,
                cb,
            )
        };
        if compact {
            let r1 = ui_row(8.0)
                .w_full()
                .child(view().flex_1().min_w(px(0.0)).child(mk_focus_btn(
                    "focus-30m",
                    "settingsNotificationsFocusPause30m",
                    true,
                    Box::new(move || store.set_focus_duration_mins(30)),
                )))
                .child(view().flex_1().min_w(px(0.0)).child(mk_focus_btn(
                    "focus-1h",
                    "settingsNotificationsFocusPause1h",
                    true,
                    Box::new(move || store.set_focus_duration_mins(60)),
                )));
            let r2 = ui_row(8.0)
                .w_full()
                .child(view().flex_1().min_w(px(0.0)).child(mk_focus_btn(
                    "focus-2h",
                    "settingsNotificationsFocusPause2h",
                    true,
                    Box::new(move || store.set_focus_duration_mins(120)),
                )))
                .child(view().flex_1().min_w(px(0.0)).child(mk_focus_btn(
                    "focus-tomorrow",
                    "settingsNotificationsFocusUntilTomorrow",
                    true,
                    Box::new(move || store.set_focus_until_tomorrow()),
                )));
            ui_col(8.0)
                .test_id("notif-focus-grid")
                .w_full()
                .p(px(14.0))
                .child(r1)
                .child(r2)
        } else {
            view()
                .test_id("notif-focus-wrap")
                .w_full()
                .p(px(14.0))
                .flex_row()
                .flex_wrap()
                .gap(px(8.0))
                .child(mk_focus_btn(
                    "focus-30m",
                    "settingsNotificationsFocusPause30m",
                    false,
                    Box::new(move || store.set_focus_duration_mins(30)),
                ))
                .child(mk_focus_btn(
                    "focus-1h",
                    "settingsNotificationsFocusPause1h",
                    false,
                    Box::new(move || store.set_focus_duration_mins(60)),
                ))
                .child(mk_focus_btn(
                    "focus-2h",
                    "settingsNotificationsFocusPause2h",
                    false,
                    Box::new(move || store.set_focus_duration_mins(120)),
                ))
                .child(mk_focus_btn(
                    "focus-tomorrow",
                    "settingsNotificationsFocusUntilTomorrow",
                    false,
                    Box::new(move || store.set_focus_until_tomorrow()),
                ))
        }
    };
    let card2 = notif_group_card(
        Some(store.t("settingsNotificationsFocusTitle")),
        vec![focus_content],
        narrow_row,
    );

    // 3. Scheduled Quiet Hours Card (Switch + Expandable Days / Start / End / Summary Editor)
    let open_hour_picker: Signal<Option<bool>> = signal(None);
    let qh_switch = switch_visual_reactive("notif-qh-switch", move || {
        store.quiet_hours.with(|q| q.enabled)
    });
    let qh_row = notif_settings_row(
        "notif-quiet-hours-row",
        store.tr("settingsNotificationsScheduleEnabled"),
        None,
        qh_switch,
        narrow_row,
        Some(Box::new(move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let mut next = store.quiet_hours.get_untracked();
            next.enabled = !next.enabled;
            store.set_quiet_hours(next);
        })),
    )
    .role(AccessibilityRole::Switch);
    let mut card3_rows = vec![qh_row];
    if qh.enabled {
        card3_rows.push(render_quiet_hours_editor(store, vp, open_hour_picker, &qh));
    }
    let card3 = notif_group_card(
        Some(store.t("settingsNotificationsScheduleTitle")),
        card3_rows,
        narrow_row,
    );

    // 4. Thread Notifications Card
    let th_row = notif_settings_row(
        "notif-auto-follow-row",
        store.tr("settingsNotificationsThreadsAutoFollow"),
        Some(store.tr("settingsNotificationsThreadsAutoFollowBody")),
        oarchat_switch_visual("notif-auto-follow-switch", store.auto_follow_threads),
        narrow_row,
        Some(Box::new(move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let next = !store.auto_follow_threads.get_untracked();
            store.auto_follow_threads.set(next);
            live_api_ext::sync_preferences(store);
        })),
    )
    .role(AccessibilityRole::Switch);
    let card4 = notif_group_card(
        Some(store.t("settingsNotificationsThreadsTitle")),
        vec![th_row],
        narrow_row,
    );

    // 5. Channel & DM Exceptions Card (Channels strictly above DMs, following sidebar order)
    let open_ch: Signal<Option<uuid::Uuid>> = signal(None);
    let is_override = |c: &crate::state::ChannelItem| {
        matches!(
            c.notify_level.as_str(),
            "none" | "mute" | "muted" | "mentions" | "all"
        )
    };
    let (reg_chs, dm_chs) = store.ordered_channels_and_dms();
    let reg_overrides: Vec<crate::state::ChannelItem> =
        reg_chs.into_iter().filter(is_override).collect();
    let dm_overrides: Vec<crate::state::ChannelItem> =
        dm_chs.into_iter().filter(is_override).collect();
    let show_sec_hdrs = !reg_overrides.is_empty() && !dm_overrides.is_empty();
    let mk_exc_sec_hdr = |id: &str, title: String| {
        view()
            .test_id(id)
            .w_full()
            .px(px(16.0))
            .py(px(7.0))
            .bg(P::sheet_bg())
            .child(tsb(title, 11.5, P::ink3()).line_height(px(16.0)))
    };
    let exc_rows = if reg_overrides.is_empty() && dm_overrides.is_empty() {
        vec![
            view().w_full().p(px(16.0)).child(
                tc(
                    store.t("settingsNotificationsExceptionsEmpty"),
                    14.0,
                    P::ink3(),
                )
                .line_height(px(22.0)),
            ),
        ]
    } else {
        let mut rows = Vec::with_capacity(
            reg_overrides.len() + dm_overrides.len() + usize::from(show_sec_hdrs) * 2,
        );
        if !reg_overrides.is_empty() {
            if show_sec_hdrs {
                rows.push(mk_exc_sec_hdr(
                    "settings-notify-exc-sec-channels",
                    store.tr("sectionChannels"),
                ));
            }
            for ch in &reg_overrides {
                rows.push(render_notify_exception_row(
                    store, vp, narrow_row, open_ch, ch,
                ));
            }
        }
        if !dm_overrides.is_empty() {
            if show_sec_hdrs {
                rows.push(mk_exc_sec_hdr(
                    "settings-notify-exc-sec-dms",
                    store.tr("directMessages"),
                ));
            }
            for ch in &dm_overrides {
                rows.push(render_notify_exception_row(
                    store, vp, narrow_row, open_ch, ch,
                ));
            }
        }
        rows
    };
    let card5 = notif_group_card(
        Some(store.t("settingsNotificationsExceptionsTitle")),
        exc_rows,
        narrow_row,
    );

    // 6. Open Push Channels Card (Community Free: Browser VAPID Web Push + Android UnifiedPush ntfy)
    let vapid_ready = store.vapid_push_enabled.get();
    let vapid_badge = view()
        .test_id("notif-vapid-status-badge")
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(R::FULL))
        .bg(if vapid_ready {
            P::green_soft()
        } else {
            P::subtle()
        })
        .border_1()
        .border_color(P::line())
        .child(tsb(
            store.t(if vapid_ready {
                "settingsNotificationsVapidBadgeReady"
            } else {
                "settingsNotificationsVapidBadgeOff"
            }),
            T::MICRO,
            if vapid_ready { P::green() } else { P::ink3() },
        ));
    let vapid_row = notif_settings_row(
        "notif-vapid-status-row",
        store.tr("settingsNotificationsVapidTitle"),
        Some(store.tr(if vapid_ready {
            "settingsNotificationsVapidReady"
        } else {
            "settingsNotificationsVapidDisabled"
        })),
        vapid_badge,
        narrow_row,
        None,
    );

    let up_input = oarchat_ui::oarchat_input(
        "notif-unifiedpush-endpoint-input",
        store.unifiedpush_endpoint_input,
        store.t("settingsNotificationsUnifiedPushPlaceholder"),
        vp,
        false,
    );
    let up_save_btn = oarchat_action_button(
        "notif-unifiedpush-save-btn",
        None,
        store.t("settingsNotificationsUnifiedPushSave"),
        BVar::Secondary,
        vp,
        true,
        compact,
        false,
        move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let ep = store.unifiedpush_endpoint_input.get_untracked();
            live_api_ext::save_unifiedpush_endpoint(store, ep);
        },
    );
    let up_test_btn = oarchat_action_button(
        "notif-unifiedpush-test-btn",
        None,
        store.t("settingsNotificationsUnifiedPushTest"),
        BVar::Soft,
        vp,
        true,
        compact,
        false,
        move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let ep = store.unifiedpush_endpoint_input.get_untracked();
            live_api_ext::test_unifiedpush_endpoint(store, ep);
        },
    );
    let up_actions = if compact {
        ui_col(8.0).w_full().child(up_save_btn).child(up_test_btn)
    } else {
        ui_row(8.0)
            .flex_wrap()
            .child(up_save_btn)
            .child(up_test_btn)
    };
    let up_block = ui_col(10.0)
        .test_id("notif-unifiedpush-block")
        .w_full()
        .p(px(16.0))
        .child(
            ui_col(4.0)
                .w_full()
                .child(
                    tm(
                        store.t("settingsNotificationsUnifiedPushTitle"),
                        if narrow_row {
                            T::BODY_MOBILE
                        } else {
                            T::BODY_DESKTOP
                        },
                        P::ink(),
                    )
                    .line_height(px(if narrow_row { 24.0 } else { 22.0 })),
                )
                .child(
                    tc(
                        store.t("settingsNotificationsUnifiedPushBody"),
                        T::CAPTION,
                        P::ink3(),
                    )
                    .line_height(px(19.0)),
                ),
        )
        .child(view().w_full().child(up_input))
        .child(up_actions);
    let card6 = notif_group_card(
        Some(store.t("settingsNotificationsCommunityPushTitle")),
        vec![vapid_row, up_block],
        narrow_row,
    )
    .test_id("notif-community-push-card");

    ui_col(if narrow_row { 18.0 } else { 20.0 })
        .w_full()
        .child(card1)
        .child(card2)
        .child(card3)
        .child(card4)
        .child(card5)
        .child(card6)
}

pub(crate) fn overlay_quiet_hour_picker(
    store: ClientStore,
    vp: ViewportProfile,
    is_start: bool,
) -> View {
    let title = store.tr(if is_start {
        "settingsNotificationsScheduleStart"
    } else {
        "settingsNotificationsScheduleEnd"
    });
    let close = move || store.overlay.set(None);

    let pfx = if is_start { "start" } else { "end" };
    let pad_x = if vp.width < 360.0 { 10.0 } else { 12.0 };
    let grid = dynamic(move || {
        let qh = store.quiet_hours.get();
        let cur = if is_start {
            qh.start_minute
        } else {
            qh.end_minute
        };
        let mut grid = ui_col(6.0).w_full().px(px(pad_x)).py(px(12.0));
        for chunk in quiet_hour_slots(cur).chunks(4) {
            let mut row = ui_row(6.0).w_full();
            for &m in chunk {
                let sel = m == cur;
                let cell = center_v(
                    ui_pressable(&format!("notif-hour-opt-{pfx}-{m}"), move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        let mut next = store.quiet_hours.get_untracked();
                        if is_start {
                            next.start_minute = m;
                        } else {
                            next.end_minute = m;
                        }
                        store.set_quiet_hours(next);
                        store.overlay.set(None);
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(44.0))
                    .rounded(px(R::SM))
                    .bg(if sel { P::brand_surface() } else { P::subtle() })
                    .border_1()
                    .border_color(if sel { P::brand_surface() } else { P::line() })
                    .hover(move |s| {
                        s.bg(if sel {
                            P::brand_surface()
                        } else {
                            row_press_wash()
                        })
                    })
                    .active(|s| s.opacity(0.86)),
                )
                .child(
                    ui_txt(
                        QuietHours::format_minutes(m),
                        if vp.width < 360.0 { 12.5 } else { 13.5 },
                        if sel {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        if sel { P::on_brand() } else { P::ink() },
                    )
                    .tabular_nums(),
                );
                row = row.child(cell);
            }
            for _ in chunk.len()..4 {
                row = row.child(view().flex_1().min_w(px(0.0)));
            }
            grid = grid.child(row);
        }
        grid
    });

    let spec = BottomSheetSpec::new("sheet-quiet-hour-picker")
        .header(SheetHeader::with_icon(
            I::Clock,
            SheetBadgeTone::Accent,
            title,
            None,
            Some("quiet-hour-sheet-cancel".to_string()),
            store.tr("cancel"),
        ))
        .custom_card(oarchat_sheet_inset_card(SheetSurfaceTone::Ceramic, grid));

    oarchat_bottom_sheet_overlay(
        None,
        Some("quiet-hour-sheet-scrim"),
        spec,
        vp,
        move || {
            let c = store.viewport_chrome_memo.get();
            (c.safe_left, c.safe_right, c.safe_bottom)
        },
        close,
    )
}

pub(crate) fn overlay_channel_notify_level_sheet(
    store: ClientStore,
    vp: ViewportProfile,
    channel_id: uuid::Uuid,
    title: String,
) -> View {
    let cur_memo = computed(move || {
        store.channels.with(|chs| {
            chs.iter()
                .find(|c| c.id == channel_id)
                .map(|c| c.notify_level.clone())
                .unwrap_or_else(|| "inherit".to_string())
        })
    });
    let close = move || store.overlay.set(None);
    let hdr_lbl = if title.trim().is_empty() {
        store.tr("mobileChannelNotifications")
    } else {
        format!(
            "{title} \u{00B7} {}",
            store.t("channelSettingsNotificationsSection")
        )
    };

    let opts = [
        (
            I::Sliders,
            "settingsNotificationsLevelDefault",
            "notifyOptDefaultSub",
            "inherit",
        ),
        (
            I::Bell,
            "settingsNotificationsLevelAll",
            "notifyOptAllSub",
            "all",
        ),
        (
            I::At,
            "settingsNotificationsLevelMentions",
            "notifyOptMentionsSub",
            "mentions",
        ),
        (
            I::BellOff,
            "settingsNotificationsLevelNone",
            "notifyOptNoneSub",
            "none",
        ),
    ];
    let opts_list = dynamic(move || {
        let cur = cur_memo.get();
        let mut col = ui_col(0.0).w_full();
        for (idx, (ic, k, sub_k, lv)) in opts.into_iter().enumerate() {
            if idx > 0 {
                col = col.child(oarchat_sheet_inset_divider(SheetSurfaceTone::Ceramic, 56.0));
            }
            let sel = match lv {
                "inherit" => {
                    !matches!(cur.as_str(), "all" | "mentions" | "none" | "mute" | "muted")
                }
                "none" => matches!(cur.as_str(), "none" | "mute" | "muted"),
                o => cur == o,
            };
            let row = SheetRow::action(
                format!("notify-level-opt-{channel_id}-{lv}"),
                ic,
                store.tr(k),
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.set_channel_notify_level(channel_id, lv);
                    store.overlay.set(None);
                },
            )
            .with_subtitle(store.tr(sub_k))
            .with_selected(sel);
            col = col.child(oarchat_sheet_row_view(row, SheetSurfaceTone::Ceramic, vp));
        }
        col
    });

    let spec = BottomSheetSpec::new("sheet-notify-level-picker")
        .header(SheetHeader::with_icon(
            I::Bell,
            SheetBadgeTone::Accent,
            hdr_lbl,
            None,
            Some("notify-level-sheet-cancel".to_string()),
            store.tr("cancel"),
        ))
        .custom_card(oarchat_sheet_inset_card(
            SheetSurfaceTone::Ceramic,
            opts_list,
        ))
        .footnote(store.tr("settingsNotificationsMuteHint"));

    oarchat_bottom_sheet_overlay(
        None,
        Some("notify-level-sheet-scrim"),
        spec,
        vp,
        move || {
            let c = store.viewport_chrome_memo.get();
            (c.safe_left, c.safe_right, c.safe_bottom)
        },
        close,
    )
}

fn messages_section(store: ClientStore) -> View {
    let vp = store.viewport.get();
    let vf = store.viewport_flags_memo.get();
    let _loc = store.locale.get();
    let enter = store.enter_to_send.get();
    let show_send_key = !vf.is_compact_shell;
    let narrow_row = vf.is_compact_shell || vp.width < 840.0;
    let is_mac = nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"));

    let mut root = ui_col(if narrow_row { 18.0 } else { 20.0 }).w_full();
    if show_send_key {
        let mod_lbl = store.tr(if is_mac {
            "settingsMessagesSendKeyCmdEnter"
        } else {
            "settingsMessagesSendKeyCtrlEnter"
        });
        let seg = settings_segmented_bar(
            "msg-send-key-segmented",
            false,
            Some(280.0),
            vec![
                SegmentedItem {
                    id: "msg-key-enter",
                    label: store.tr("settingsMessagesSendKeyEnter"),
                    selected: enter,
                    on_press: Box::new(move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        store.set_enter_to_send(true);
                    }),
                },
                SegmentedItem {
                    id: "msg-key-cmd-enter",
                    label: mod_lbl,
                    selected: !enter,
                    on_press: Box::new(move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        store.set_enter_to_send(false);
                    }),
                },
            ],
        );
        let body =
            tc(store.tr("settingsMessagesSendKeyBody"), 14.0, P::ink3()).line_height(px(22.0));
        let send_key_body = ui_col(12.0)
            .w_full()
            .p(px(16.0))
            .child(body)
            .child(view().w_full().items_start().child(seg));
        let send_key_card = notif_group_card(
            Some(store.t("settingsMessagesSendKeyTitle")),
            vec![send_key_body],
            narrow_row,
        );
        root = root.child(send_key_card);
    }

    let lp_row = notif_settings_row(
        "msg-link-preview-row",
        store.tr("settingsMessagesLinkPreviewsToggle"),
        Some(store.tr("settingsMessagesLinkPreviewsBody")),
        oarchat_switch_visual("msg-link-preview-switch", store.link_previews_enabled),
        narrow_row,
        Some(Box::new(move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let next = !store.link_previews_enabled.get_untracked();
            store.set_link_previews_enabled(next);
        })),
    )
    .role(AccessibilityRole::Switch);
    let link_preview_card = notif_group_card(
        Some(store.t("settingsMessagesLinkPreviewsTitle")),
        vec![lp_row],
        narrow_row,
    );
    let md_row = notif_settings_row(
        "msg-markdown-source-row",
        store.tr("settingsMessagesMarkdownSourceToggle"),
        Some(store.tr("settingsMessagesMarkdownSourceBody")),
        oarchat_switch_visual("msg-markdown-source-switch", store.markdown_source_mode),
        narrow_row,
        Some(Box::new(move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let next = !store.markdown_source_mode.get_untracked();
            store.markdown_source_mode.set(next);
            live_api_ext::sync_preferences(store);
        })),
    )
    .role(AccessibilityRole::Switch);
    let md_card = notif_group_card(
        Some(store.t("settingsMessagesMarkdownSourceTitle")),
        vec![md_row],
        narrow_row,
    );
    root.child(link_preview_card).child(md_card)
}

fn privacy_section(store: ClientStore) -> View {
    let vp = store.viewport.get();
    let vf = store.viewport_flags_memo.get();
    let _loc = store.locale.get();
    let narrow_row = vf.is_compact_shell || vp.width < 840.0;
    let active_status = store.active_user_status();

    let r_online = notif_settings_row(
        "privacy-online-row",
        store.tr("settingsPrivacyOnlineTitle"),
        Some(store.tr("settingsPrivacyOnlineBody")),
        oarchat_switch_visual("privacy-online-switch", store.privacy_show_online),
        narrow_row,
        Some(Box::new(move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let next = !store.privacy_show_online.get_untracked();
            store.set_privacy_show_online(next);
        })),
    )
    .role(AccessibilityRole::Switch);

    let r_typing = notif_settings_row(
        "privacy-typing-row",
        store.tr("settingsPrivacyTypingTitle"),
        Some(store.tr("settingsPrivacyTypingBody")),
        oarchat_switch_visual("privacy-typing-switch", store.privacy_typing_indicators),
        narrow_row,
        Some(Box::new(move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let next = !store.privacy_typing_indicators.get_untracked();
            store.set_privacy_typing_indicators(next);
        })),
    )
    .role(AccessibilityRole::Switch);

    let r_read = notif_settings_row(
        "privacy-read-row",
        store.tr("settingsPrivacyReadReceiptsTitle"),
        Some(store.tr("settingsPrivacyReadReceiptsBody")),
        tide_icon(I::Lock, 18.0, P::ink3()),
        narrow_row,
        None,
    );

    let mut visibility_rows = vec![r_online, r_typing, r_read];
    // `WindowAttributes::capture = Some(false)` is supported on native macOS and Windows
    // desktop windows (Linux/GTK does not implement window capture protection);
    // omit on Linux, Web, and mobile so users never see an inert switch.
    if !cfg!(target_arch = "wasm32")
        && matches!(
            nsh_core::prelude::os(),
            nsh_core::platform::Os::MacOs | nsh_core::platform::Os::Windows
        )
    {
        let r_capture = notif_settings_row(
            "privacy-screen-capture-row",
            store.tr("settingsPrivacyScreenCaptureTitle"),
            Some(store.tr("settingsPrivacyScreenCaptureBody")),
            oarchat_switch_visual(
                "privacy-screen-capture-switch",
                store.screen_capture_protection,
            ),
            narrow_row,
            Some(Box::new(move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                let next = !store.screen_capture_protection.get_untracked();
                store.set_screen_capture_protection(next);
            })),
        )
        .role(AccessibilityRole::Switch);
        visibility_rows.push(r_capture);
    }

    let visibility_card = notif_group_card(
        Some(store.t("settingsPrivacyVisibilityTitle")),
        visibility_rows,
        narrow_row,
    );

    let status_summary = match active_status {
        Some((em, tx, _)) => {
            let em = em.trim();
            let tx = tx.trim();
            match (em.is_empty(), tx.is_empty()) {
                (false, false) => format!("{em} {tx}"),
                (false, true) => em.to_string(),
                (true, false) => tx.to_string(),
                (true, true) => store.tr("settingsPrivacyStatusEmpty"),
            }
        }
        None => store.tr("settingsPrivacyStatusEmpty"),
    };
    let r_status = notif_settings_row_with_leading(
        "privacy-edit-status-row",
        Some(oarchat_icon_badge(I::Smile, 32.0)),
        store.tr("settingsAccountStatusLabel"),
        Some(status_summary),
        tide_icon(I::ChevronRight, 16.0, P::ink3()),
        narrow_row,
        Some(Box::new(move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.open_custom_status_editor();
        })),
    );
    let status_card = notif_group_card(
        Some(store.t("settingsPrivacyStatusTitle")),
        vec![r_status],
        narrow_row,
    );
    // Zero-Peek DM migration consent (auto-saves silently with quiet inline status — ZERO toast!)
    let consent_sw =
        oarchat_switch_visual("privacy-dm-consent-switch", store.privacy_export_dm_consent);
    let consent_dot = dynamic(move || {
        let on = store.privacy_export_dm_consent.get();
        let dot = view().w(px(6.0)).h(px(6.0)).rounded(px(R::FULL)).bg(if on {
            P::green()
        } else {
            P::ink4()
        });
        let lbl = store.t(if on {
            "privacyDmConsentEnabled"
        } else {
            "privacyDmConsentDisabled"
        });
        let col = if on { P::green() } else { P::ink3() };
        ui_row(5.0).child(dot).child(tm(lbl, T::MICRO, col))
    });
    let consent_l = ui_col(3.0)
        .flex_1()
        .min_w(px(0.0))
        .child(
            ui_row(8.0)
                .flex_wrap()
                .child(tm(
                    store.t("privacyDmConsentTitle"),
                    vp.ui_body_size(),
                    P::ink(),
                ))
                .child(consent_dot),
        )
        .child(tc(store.t("privacyDmConsentSub"), T::CAPTION, P::ink3()));
    let consent_row = with_row_press_feedback_touch(
        ui_pressable("privacy-dm-consent-row", move || {
            let next = !store.privacy_export_dm_consent.get();
            live_api_ext::set_export_dm_consent(store, next);
        })
        .role(AccessibilityRole::Switch)
        .w_full()
        .min_h(px([48.0, 52.0][vp.is_touch as usize]))
        .px(px(16.0))
        .py(px(12.0)),
        vp.is_touch,
    )
    .flex_row()
    .items_center()
    .justify_between()
    .gap(px(16.0))
    .child(consent_l)
    .child(view().flex_shrink_0().child(consent_sw));

    let personal_row = if vf.is_compact_shell {
        settings_row(
            (
                "privacy-personal-export-btn",
                store.t("privacyPersonalTakeoutTitle"),
            ),
            (Some(store.tr("privacyPersonalTakeoutSub")), None, true),
            vp,
            None,
            move || store.overlay.set(Some(Ov::RequestPersonalExport)),
        )
    } else {
        let l = ui_col(2.0)
            .flex_1()
            .min_w(px(0.0))
            .child(tm(
                store.t("privacyPersonalTakeoutTitle"),
                vp.ui_body_size(),
                P::ink(),
            ))
            .child(tc(
                store.t("privacyPersonalTakeoutSub"),
                T::CAPTION,
                P::ink3(),
            ));
        let overlay_open = store.overlay.get().is_some();
        let btn = oarchat_button(
            "privacy-personal-export-btn",
            store.t("privacyPersonalTakeoutBtn"),
            if overlay_open {
                BVar::Secondary
            } else {
                BVar::Primary
            },
            vp,
            move || store.overlay.set(Some(Ov::RequestPersonalExport)),
        )
        .flex_shrink_0();
        between_row(16.0, 12.0, l, btn).gap(px(16.0))
    };

    let personal_jobs_view = dynamic(move || {
        let jobs = store.personal_export_jobs.get();
        if jobs.is_empty() {
            return view();
        }
        let rows: Vec<View> = jobs
            .into_iter()
            .take(3)
            .map(|j| render_export_job_row(store, j, vf.is_compact_shell, signal(None)))
            .collect();
        settings_section(store.t("exportHistorySection"), rows)
    });

    let sec2 = settings_section(
        store.t("privacyDataSection"),
        vec![consent_row, personal_row],
    );
    let note = tc(store.t("privacyDataFootnote"), T::CAPTION, P::ink3());
    ui_col(if narrow_row { 18.0 } else { 20.0 })
        .w_full()
        .child(visibility_card)
        .child(status_card)
        .child(ui_col(8.0).w_full().child(sec2).child(note))
        .child(personal_jobs_view)
}

fn format_export_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{} MB", (bytes / (1024 * 1024)).max(1))
    } else if bytes >= 1024 {
        format!("{} KB", (bytes / 1024).max(1))
    } else if bytes > 0 {
        format!("{bytes} B")
    } else {
        String::new()
    }
}

fn export_scope_label(store: ClientStore, scope: &str) -> &'static str {
    match scope {
        "workspace_migration" => store.t("exportScopeMigration"),
        "workspace_public" => store.t("exportScopePublic"),
        "channel" => store.t("exportScopeChannel"),
        _ => store.t("exportScopePersonal"),
    }
}

fn render_export_job_row(
    store: ClientStore,
    job: ExportJobItem,
    narrow: bool,
    open_cli: Signal<Option<uuid::Uuid>>,
) -> View {
    let vp = store.viewport.get_untracked();
    let jid = job.id;
    let title = job
        .channel_name
        .as_deref()
        .map(|c| format!("{} #{c}", export_scope_label(store, &job.scope)))
        .unwrap_or_else(|| export_scope_label(store, &job.scope).to_string());
    let size_txt = format_export_size(job.size_bytes);
    let is_ready = job.status == "ready";
    let is_active = matches!(job.status.as_str(), "queued" | "running");
    let is_mig = job.scope == "workspace_migration";
    let status_lbl = match job.status.as_str() {
        "queued" => store.tr("exportStatusQueued"),
        "running" => {
            let p = job.progress_pct.to_string();
            store.tr_args("exportStatusRunning", &[("pct", &p)])
        }
        "ready" => store.tr("exportStatusReady"),
        "failed" => store.tr("exportStatusFailed"),
        "canceled" => store.tr("exportStatusCanceled"),
        _ => store.tr("exportStatusExpired"),
    };
    let status_col = match job.status.as_str() {
        "ready" => P::green(),
        "queued" | "running" => P::accent(),
        "failed" => P::red(),
        _ => P::ink3(),
    };

    let is_failed = job.status == "failed";
    if narrow {
        let mut parts: Vec<String> = vec![status_lbl.clone()];
        if is_ready {
            if !size_txt.is_empty() {
                parts.push(size_txt.clone());
            }
            if !job.expires_label.is_empty() {
                parts.push(job.expires_label.clone());
            }
        } else if is_failed
            && let Some(ref em) = job.error_message
            && !em.trim().is_empty()
        {
            parts.push(em.clone());
        } else if !job.created_label.is_empty() {
            parts.push(job.created_label.clone());
        }
        let sub = parts.join(" \u{00B7} ");
        let fname = job.file_name.clone();
        let lbl = title.clone();
        let scope_c = job.scope.clone();
        let ch_id_c = job.channel_id;
        let ch_name_c = job.channel_name.clone().unwrap_or_default();
        let row_title = if size_txt.is_empty() {
            title
        } else {
            format!("{title} \u{00B7} {size_txt}")
        };
        return settings_row(
            (&format!("export-job-row-{jid}"), &row_title),
            (Some(sub), None, is_ready || is_active || is_failed),
            vp,
            None,
            move || {
                if is_ready {
                    live_api_ext::download_export_job(store, jid, fname.clone());
                } else if is_active {
                    store.overlay.set(Some(Ov::ConfirmCancelExport {
                        job_id: jid,
                        label: lbl.clone(),
                    }));
                } else if is_failed {
                    match scope_c.as_str() {
                        "channel" => {
                            if let Some(cid) = ch_id_c {
                                store.overlay.set(Some(Ov::ExportChannel {
                                    channel_id: cid,
                                    name: ch_name_c.clone(),
                                }));
                            }
                        }
                        "personal" => {
                            store.overlay.set(Some(Ov::RequestPersonalExport));
                        }
                        _ => {
                            store.overlay.set(Some(Ov::CreateWorkspaceExport {
                                preset_public: scope_c == "workspace_public",
                            }));
                        }
                    }
                }
            },
        );
    }

    let dot = view()
        .w(px(6.0))
        .h(px(6.0))
        .rounded(px(R::FULL))
        .bg(status_col);
    let st_pill = ui_row(5.0)
        .child(dot)
        .child(tm(status_lbl, T::MICRO, status_col));
    let mut ttl_row = ui_row(8.0)
        .flex_wrap()
        .child(tsb(title.clone(), T::BODY_DESKTOP, P::ink()));
    if !size_txt.is_empty() {
        ttl_row = ttl_row.child(pill_tag(size_txt, 7.0, 2.0));
    }
    if job.format == "slack_zip" {
        ttl_row = ttl_row.child(pill_tag(store.t("exportSlackZipTag"), 7.0, 2.0));
    }
    if job.encrypted {
        ttl_row = ttl_row.child(pill_tag(store.t("exportEncryptedTag"), 7.0, 2.0));
    }
    ttl_row = ttl_row.child(st_pill);

    let (cs, ms, fs) = (
        job.channel_count.to_string(),
        job.message_count.to_string(),
        job.file_count.to_string(),
    );
    let counts = store.tr_args(
        "exportJobMeta",
        &[("channels", &cs), ("messages", &ms), ("files", &fs)],
    );
    let sub_line = if job.expires_label.is_empty() {
        format!("{} \u{00B7} {counts}", job.created_label)
    } else {
        format!(
            "{} \u{00B7} {counts} \u{00B7} {}",
            job.created_label, job.expires_label
        )
    };
    let mut info = ui_col(3.0).flex_1().min_w(px(0.0)).child(ttl_row).child(tc(
        sub_line,
        T::CAPTION,
        P::ink3(),
    ));
    if job.status == "failed"
        && let Some(ref err_msg) = job.error_message
        && !err_msg.trim().is_empty()
    {
        info = info.child(tc(err_msg.clone(), T::MICRO, P::red()));
    }
    if is_active {
        let mut trk = view()
            .w_full()
            .max_w(px(320.0))
            .h(px(5.0))
            .mt(px(4.0))
            .rounded(px(R::FULL))
            .bg(P::well())
            .overflow_hidden();
        if job.progress_pct > 0 {
            let frac = (job.progress_pct.clamp(4, 100) as f32) / 100.0;
            trk = trk.child(
                view()
                    .h_full()
                    .w(relative(frac))
                    .rounded(px(R::FULL))
                    .bg(P::brand_surface()),
            );
        }
        info = info.child(trk);
    }

    let ic = if is_mig { I::Download } else { I::FileArchive };
    let left = ui_row(12.0)
        .flex_1()
        .min_w(px(0.0))
        .child(icon_tile(ic, 34.0, true))
        .child(info);

    let mut acts = ui_row(8.0).flex_shrink_0();
    if is_ready && is_mig {
        let cli_b = surf_btn(
            &format!("export-cli-btn-{jid}"),
            32.0,
            10.0,
            R::SM,
            move || {
                let next = if open_cli.get() == Some(jid) {
                    None
                } else {
                    Some(jid)
                };
                open_cli.set(next);
            },
        )
        .child(tm(store.t("exportCliBtn"), T::CAPTION, P::ink()));
        acts = acts.child(cli_b);
    }
    if is_ready {
        let fname = job.file_name.clone();
        let dl_b = surf_btn(
            &format!("export-dl-btn-{jid}"),
            32.0,
            10.0,
            R::SM,
            move || {
                live_api_ext::download_export_job(store, jid, fname.clone());
            },
        )
        .flex_row()
        .gap(px(5.0))
        .child(tide_icon(I::Download, 13.0, P::ink2()))
        .child(tm(store.t("exportDownloadBtn"), T::CAPTION, P::ink()));
        acts = acts.child(dl_b);
    } else if is_active {
        let lbl = title;
        let cn_b = surf_btn(
            &format!("export-cancel-btn-{jid}"),
            32.0,
            10.0,
            R::SM,
            move || {
                store.overlay.set(Some(Ov::ConfirmCancelExport {
                    job_id: jid,
                    label: lbl.clone(),
                }));
            },
        )
        .child(tm(store.t("cancel"), T::CAPTION, P::ink()));
        acts = acts.child(cn_b);
    } else {
        let scope_c = job.scope.clone();
        let ch_id_c = job.channel_id;
        let ch_name_c = job.channel_name.clone().unwrap_or_default();
        let is_pub = !is_mig;
        let re_b = oarchat_button(
            &format!("export-retry-btn-{jid}"),
            store.t("exportRetryBtn"),
            BVar::Ghost,
            vp,
            move || {
                if scope_c == "personal" {
                    store.overlay.set(Some(Ov::RequestPersonalExport));
                } else if scope_c == "channel"
                    && let Some(cid) = ch_id_c
                {
                    store.overlay.set(Some(Ov::ExportChannel {
                        channel_id: cid,
                        name: ch_name_c.clone(),
                    }));
                } else {
                    store.overlay.set(Some(Ov::CreateWorkspaceExport {
                        preset_public: is_pub,
                    }));
                }
            },
        );
        acts = acts.child(re_b);
    }

    let main_row = between_row(16.0, 13.0, left, acts).gap(px(16.0));
    let fname_cli = sanitize_cli_archive_filename(&job.file_name);
    let cli_cmd = format!(
        "oarchat-server --import-workspace {} --verify",
        shell_quote_arg(&format!("./{fname_cli}"))
    );
    let cli_box = when(
        move || is_ready && is_mig && open_cli.get() == Some(jid),
        move || {
            let cmd_cp = cli_cmd.clone();
            let c_btn = surf_btn(
                &format!("export-cli-copy-{jid}"),
                30.0,
                10.0,
                R::SM,
                move || {
                    copy_clip(store, cmd_cp.clone(), "exportCliCopiedToast");
                },
            )
            .flex_shrink_0()
            .child(tm(store.t("importCliCopyBtn"), T::CAPTION, P::ink()));
            let txt_col = ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(tc(store.t("exportCliHint"), T::MICRO, P::ink3()))
                .child(tmono(cli_cmd.clone(), T::CAPTION, P::ink()).truncate());
            let box_v = ui_row(12.0)
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .justify_between()
                .child(txt_col)
                .child(c_btn);
            view().w_full().px(px(16.0)).pb(px(14.0)).child(box_v)
        },
    );
    let wrap = view().flex_col().w_full().child(main_row).child(cli_box);
    if matches!(job.status.as_str(), "expired" | "canceled") {
        wrap.opacity(0.62)
    } else {
        wrap
    }
}

fn import_source_meta(source: &str) -> (&'static str, &'static str, &'static str, &'static str, I) {
    match source {
        "mattermost" => (
            "importSrcMattermostName",
            "importSrcMattermostBadge",
            "importSrcMattermostFormats",
            "importSrcMattermostDesc",
            I::Building,
        ),
        "zulip" => (
            "importSrcZulipName",
            "importSrcZulipBadge",
            "importSrcZulipFormats",
            "importSrcZulipDesc",
            I::Threads,
        ),
        "rocketchat" => (
            "importSrcRocketChatName",
            "importSrcRocketChatBadge",
            "importSrcRocketChatFormats",
            "importSrcRocketChatDesc",
            I::Chat,
        ),
        "discord" => (
            "importSrcDiscordName",
            "importSrcDiscordBadge",
            "importSrcDiscordFormats",
            "importSrcDiscordDesc",
            I::Compass,
        ),
        "oarchat" => (
            "importSrcOarChatName",
            "importSrcOarChatBadge",
            "importSrcOarChatFormats",
            "importSrcOarChatDesc",
            I::FileArchive,
        ),
        _ => (
            "importSrcSlackName",
            "importSrcSlackBadge",
            "importSrcSlackFormats",
            "importSrcSlackDesc",
            I::Hash,
        ),
    }
}

fn import_stage_label(store: ClientStore, stage: &str) -> String {
    let key = match stage {
        "parsing" | "validating" => "importStageValidating",
        "mapping_users" | "members" => "importStageMembers",
        "creating_channels" | "channels" => "importStageChannels",
        "writing_messages" | "messages" => "importStageMessages",
        "syncing_files" | "files" => "importStageFiles",
        _ => "importStageDone",
    };
    store.tr(key)
}

/// Safely quotes a POSIX shell argument (M46, L35): strips ASCII control characters
/// and leaves strictly safe bare tokens unquoted while wrapping any other value in
/// POSIX single quotes (`'...'` with internal `'` escaped as `'\''`).
pub(crate) fn shell_quote_arg(raw: &str) -> String {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    let is_safe_bare = !clean.is_empty()
        && !clean.starts_with('-')
        && clean
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'));
    if is_safe_bare {
        clean
    } else {
        shell_quote_strict(&clean)
    }
}

/// Unconditionally wraps a sanitized argument in POSIX single quotes (`'...'`) so
/// shell metacharacters (`$`, `` ` ``, `"`, `\`, `!`, `;`, `|`, `&`, newlines) cannot execute.
pub(crate) fn shell_quote_strict(raw: &str) -> String {
    let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
    let mut out = String::with_capacity(clean.len() + 2);
    out.push('\'');
    for ch in clean.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub(crate) fn sanitize_cli_archive_filename(raw: &str) -> String {
    let clean: String = raw.trim().chars().filter(|c| !c.is_control()).collect();
    let base = clean.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if base.is_empty() || base == "." || base == ".." {
        "oarchat-workspace.oar.tar.gz".to_string()
    } else {
        base.to_string()
    }
}

pub(crate) fn build_siem_stream_curl_command(
    base_url: &str,
    ws_id: uuid::Uuid,
    token: &str,
) -> String {
    let safe_base: String = base_url
        .trim()
        .trim_end_matches('/')
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    let safe_tok: String = token
        .trim()
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .collect();
    format!(
        "curl -H {} -- {}",
        shell_quote_strict(&format!("Authorization: Bearer {safe_tok}")),
        shell_quote_strict(&format!(
            "{safe_base}/v1/workspaces/{ws_id}/audit_logs/stream"
        ))
    )
}

fn import_cli_example(source: &str, ws_slug: &str) -> String {
    let slug_raw = if ws_slug.trim().is_empty() {
        "my-workspace"
    } else {
        ws_slug.trim()
    };
    let slug = shell_quote_arg(slug_raw);
    match source {
        "mattermost" => format!(
            "oarchat-server --import-mattermost ./bulk-export.zip --workspace {slug} --dry-run"
        ),
        "zulip" => format!(
            "oarchat-server --import-zulip ./zulip-export.tar.gz --workspace {slug} --topic-mode thread --dry-run"
        ),
        "rocketchat" => format!(
            "oarchat-server --import-rocketchat ./rocketchat-export.zip --workspace {slug} --dry-run"
        ),
        "discord" => format!(
            "oarchat-server --import-discord ./discord-dce.zip --workspace {slug} --dry-run"
        ),
        "oarchat" => "oarchat-server --import-workspace ./backup.oar.tar.gz --verify".to_string(),
        _ => {
            format!("oarchat-server --import-slack ./slack-export.zip --workspace {slug} --dry-run")
        }
    }
}

fn import_source_icon_tile(source: &str, sz: f32) -> View {
    if source == "oarchat" {
        return center_v(
            view()
                .w(px(sz))
                .h(px(sz))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .flex_shrink_0(),
        )
        .child(oarchat_brand_mark(16.0, P::ink()));
    }
    let (_, _, _, _, ic) = import_source_meta(source);
    icon_tile(ic, sz, true)
}

fn render_import_job_row(
    store: ClientStore,
    job: ImportJobItem,
    compact: bool,
    open_report: Signal<Option<uuid::Uuid>>,
) -> View {
    let vp = store.viewport.get_untracked();
    let jid = job.id;
    let (src_name_k, _, _, _, _) = import_source_meta(&job.source);
    let src_name = store.tr(src_name_k);
    let title = format!("{src_name} \u{00B7} {}", job.archive_name);
    let pct_s = job.progress_pct.clamp(0, 100).to_string();
    let (st_lbl, st_fg, st_bg) = match job.status.as_str() {
        "previewed" | "preview_ready" => {
            (store.tr("importStatusPreviewReady"), P::ink2(), P::subtle())
        }
        "queued" => (store.tr("importStatusQueued"), P::ink2(), P::subtle()),
        "running" => (
            store.tr_args("importStatusRunning", &[("pct", &pct_s)]),
            P::accent(),
            P::selection_card_bg(),
        ),
        "completed" => (
            store.tr("importStatusCompleted"),
            P::green(),
            P::green_soft(),
        ),
        "failed" => (store.tr("importStatusFailed"), P::red(), P::red_soft()),
        "canceled" => (store.tr("importStatusCanceled"), P::ink3(), P::subtle()),
        "rolled_back" => (store.tr("importStatusRolledBack"), P::ink3(), P::subtle()),
        _ => (job.status.clone(), P::ink2(), P::subtle()),
    };
    let is_active = matches!(job.status.as_str(), "queued" | "running");
    let is_completed = job.status == "completed";
    let is_preview = matches!(job.status.as_str(), "previewed" | "preview_ready");
    let meta = {
        let mut parts = vec![job.created_label.clone()];
        if job.archive_size_bytes > 0 {
            parts.push(format_export_size(job.archive_size_bytes));
        }
        if job.channels_imported > 0 || job.messages_imported > 0 || job.files_imported > 0 {
            let (c, m, f) = (
                job.channels_imported.to_string(),
                job.messages_imported.to_string(),
                job.files_imported.to_string(),
            );
            parts.push(store.tr_args(
                "importJobMeta",
                &[("channels", &c), ("messages", &m), ("files", &f)],
            ));
        }
        parts.join(" \u{00B7} ")
    };

    if compact {
        let is_failed = job.status == "failed";
        let can_rb = is_completed && job.rollback_available;
        let lbl_c = title.clone();
        let lbl_rb = title.clone();
        let src_retry = job.source.clone();
        let job_c = job.clone();
        let mobile_meta = if is_failed
            && let Some(ref em) = job.error_message
            && !em.trim().is_empty()
        {
            format!("{meta} \u{00B7} {em}")
        } else {
            meta
        };
        let row_v = settings_row(
            (&format!("mobile-import-job-{jid}"), &title),
            (
                Some(mobile_meta),
                Some(st_lbl),
                is_active || is_preview || is_completed || is_failed,
            ),
            vp,
            None,
            move || {
                if is_active {
                    store.overlay.set(Some(Ov::ConfirmCancelImport {
                        job_id: jid,
                        label: lbl_c.clone(),
                    }));
                } else if is_preview {
                    live_api_ext::open_existing_import_preview(store, &job_c);
                } else if is_completed {
                    let next = if open_report.get() == Some(jid) {
                        None
                    } else {
                        live_api_ext::fetch_import_report(store, jid);
                        Some(jid)
                    };
                    open_report.set(next);
                } else if is_failed {
                    live_api_ext::open_import_wizard(store, src_retry.clone());
                }
            },
        );
        let (ch_fb, msg_fb, file_fb, skip_fb) = (
            job.channels_imported,
            job.messages_imported,
            job.files_imported,
            job.skipped_count,
        );
        let mobile_report = when(
            move || is_completed && open_report.get() == Some(jid),
            move || {
                let lbl_rb = lbl_rb.clone();
                dynamic(move || {
                    let cached = store.import_reports_cache.with(|m| m.get(&jid).cloned());
                    let (ch_n, msg_n, file_n, skip_n, warns) = match cached {
                        Some(r) => (
                            r.channels_imported,
                            r.messages_imported,
                            r.files_imported,
                            r.skipped_count,
                            r.warnings,
                        ),
                        None => (ch_fb, msg_fb, file_fb, skip_fb, Vec::new()),
                    };
                    let tile = |lk: &'static str, val: u64, warn_col: bool| {
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .p(px(10.0))
                            .rounded(px(R::SM))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line())
                            .flex_col()
                            .gap(px(2.0))
                            .child(tc(store.t(lk), T::MICRO, P::ink3()))
                            .child(
                                tsb(
                                    val.to_string(),
                                    T::SUBHEAD,
                                    if warn_col && val > 0 {
                                        P::red()
                                    } else {
                                        P::ink()
                                    },
                                )
                                .tabular_nums(),
                            )
                    };
                    let mut col = ui_col(8.0)
                        .test_id(&format!("mobile-import-report-{jid}"))
                        .w_full()
                        .px(px(14.0))
                        .pb(px(12.0))
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .child(tile("importReportChannels", ch_n, false))
                                .child(tile("importReportMessages", msg_n, false)),
                        )
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .child(tile("importReportFiles", file_n, false))
                                .child(tile("importReportSkipped", skip_n, true)),
                        );
                    for w in warns.iter().take(3) {
                        col = col.child(tc(w.clone(), T::MICRO, P::red()));
                    }
                    if can_rb {
                        let lbl_btn = lbl_rb.clone();
                        col = col.child(
                            oarchat_button(
                                &format!("mobile-import-rollback-btn-{jid}"),
                                store.t("importRollbackBtn"),
                                BVar::DangerSoft,
                                vp,
                                move || {
                                    store.overlay.set(Some(Ov::ConfirmRollbackImport {
                                        job_id: jid,
                                        label: lbl_btn.clone(),
                                    }));
                                },
                            )
                            .w_full(),
                        );
                    }
                    col
                })
            },
        );
        return ui_col(0.0).w_full().child(row_v).child(mobile_report);
    }

    let badge = view()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(st_bg)
        .child(tm(st_lbl, T::MICRO, st_fg));
    let mut info = ui_col(3.0)
        .flex_1()
        .min_w(px(0.0))
        .child(
            ui_row(8.0)
                .flex_wrap()
                .child(tsb(title.clone(), T::SUBHEAD, P::ink()))
                .child(badge),
        )
        .child(tc(meta, T::CAPTION, P::ink3()));
    if let Some(ref em) = job.error_message
        && !em.trim().is_empty()
    {
        info = info.child(tc(em.clone(), T::MICRO, P::red()));
    }
    if is_active {
        let stage_s = import_stage_label(store, &job.stage);
        let pct_i = job.progress_pct.clamp(0, 100);
        let mut trk = view()
            .w_full()
            .max_w(px(300.0))
            .h(px(4.0))
            .rounded(px(R::FULL))
            .bg(P::well())
            .overflow_hidden();
        if pct_i > 0 {
            let frac = (pct_i as f32 / 100.0).clamp(0.04, 1.0);
            trk = trk.child(
                view()
                    .h_full()
                    .w(relative(frac))
                    .rounded(px(R::FULL))
                    .bg(P::brand_surface()),
            );
        }
        info = info.child(
            ui_col(4.0)
                .mt(px(3.0))
                .child(tc(stage_s, T::MICRO, P::ink2()))
                .child(trk),
        );
    }

    let left = ui_row(12.0)
        .flex_1()
        .min_w(px(0.0))
        .child(import_source_icon_tile(&job.source, 34.0))
        .child(info);

    let mut acts = ui_row(8.0).flex_shrink_0();
    if is_preview {
        let job_c = job.clone();
        let res_b = surf_btn(
            &format!("import-resume-btn-{jid}"),
            32.0,
            10.0,
            R::SM,
            move || live_api_ext::open_existing_import_preview(store, &job_c),
        )
        .child(tm(store.t("importResumePreviewBtn"), T::CAPTION, P::ink()));
        acts = acts.child(res_b);
    } else if is_active {
        let lbl_c = title.clone();
        let cn_b = surf_btn(
            &format!("import-cancel-btn-{jid}"),
            32.0,
            10.0,
            R::SM,
            move || {
                store.overlay.set(Some(Ov::ConfirmCancelImport {
                    job_id: jid,
                    label: lbl_c.clone(),
                }));
            },
        )
        .child(tm(store.t("importCancelBtn"), T::CAPTION, P::ink()));
        acts = acts.child(cn_b);
    } else if is_completed {
        let rpt_b = surf_btn(
            &format!("import-report-btn-{jid}"),
            32.0,
            10.0,
            R::SM,
            move || {
                let next = if open_report.get() == Some(jid) {
                    None
                } else {
                    live_api_ext::fetch_import_report(store, jid);
                    Some(jid)
                };
                open_report.set(next);
            },
        )
        .child(tm(store.t("importReportToggleBtn"), T::CAPTION, P::ink()));
        acts = acts.child(rpt_b);
        if job.rollback_available {
            let lbl_c = title.clone();
            let rb_b = oarchat_button(
                &format!("import-rollback-btn-{jid}"),
                store.t("importRollbackBtn"),
                BVar::DangerSoft,
                vp,
                move || {
                    store.overlay.set(Some(Ov::ConfirmRollbackImport {
                        job_id: jid,
                        label: lbl_c.clone(),
                    }));
                },
            );
            acts = acts.child(rb_b);
        } else {
            acts = acts.child(tc(
                store.t("importRollbackExpiredLabel"),
                T::MICRO,
                P::ink3(),
            ));
        }
    }

    let main_row = between_row(16.0, 13.0, left, acts).gap(px(16.0));
    let (ch_fb, msg_fb, file_fb, skip_fb) = (
        job.channels_imported,
        job.messages_imported,
        job.files_imported,
        job.skipped_count,
    );
    let report_box = when(
        move || is_completed && open_report.get() == Some(jid),
        move || {
            dynamic(move || {
                let cached = store.import_reports_cache.with(|m| m.get(&jid).cloned());
                let (ch_n, msg_n, file_n, skip_n, warns, skipped) = match cached {
                    Some(r) => (
                        r.channels_imported,
                        r.messages_imported,
                        r.files_imported,
                        r.skipped_count,
                        r.warnings,
                        r.skipped_items,
                    ),
                    None => (ch_fb, msg_fb, file_fb, skip_fb, Vec::new(), Vec::new()),
                };
                let stat_tile = |lk: &'static str, val: u64, accent_warn: bool| {
                    let col = if accent_warn && val > 0 {
                        P::red()
                    } else {
                        P::ink()
                    };
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .p(px(10.0))
                        .rounded(px(R::SM))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .flex_col()
                        .gap(px(2.0))
                        .child(tc(store.t(lk), T::MICRO, P::ink3()))
                        .child(tsb(val.to_string(), T::TITLE, col).tabular_nums())
                };
                let stats_row = ui_row(8.0)
                    .w_full()
                    .child(stat_tile("importReportChannels", ch_n, false))
                    .child(stat_tile("importReportMessages", msg_n, false))
                    .child(stat_tile("importReportFiles", file_n, false))
                    .child(stat_tile("importReportSkipped", skip_n, true));

                let mut detail_col = ui_col(8.0)
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(stats_row);

                if warns.is_empty() && skipped.is_empty() && skip_n == 0 {
                    detail_col = detail_col.child(
                        ui_row(6.0)
                            .child(tide_icon(I::CheckCircle, 13.0, P::green()))
                            .child(tc(
                                store.t("importReportEmptyWarnings"),
                                T::CAPTION,
                                P::green(),
                            )),
                    );
                } else {
                    for w in warns.into_iter().take(4) {
                        detail_col = detail_col.child(tc(w, T::MICRO, P::ink2()));
                    }
                    for sk in skipped.into_iter().take(4) {
                        detail_col = detail_col.child(tc(
                            format!("{} \u{00B7} {}: {}", sk.scope, sk.source_ref, sk.reason),
                            T::MICRO,
                            P::ink2(),
                        ));
                    }
                }
                detail_col = detail_col.child(tc(
                    store.t("importReportIdempotentHint"),
                    T::MICRO,
                    P::ink3(),
                ));
                view().w_full().px(px(16.0)).pb(px(14.0)).child(detail_col)
            })
        },
    );

    let wrap = view().flex_col().w_full().child(main_row).child(report_box);
    if matches!(job.status.as_str(), "canceled" | "rolled_back") {
        wrap.opacity(0.68)
    } else {
        wrap
    }
}

fn migration_segmented_tabs(store: ClientStore, narrow: bool, vp: ViewportProfile) -> AnyElement {
    dynamic(move || {
        let cur = store.migration_subtab.get();
        let tab_min_h = if narrow || vp.is_touch { 44.0 } else { 32.0 };
        let mk_tab = |id: &str, val: &'static str, lk: &'static str| {
            let active = cur == val;
            let mut b = ui_pressable(id, move || store.migration_subtab.set(val.to_string()))
                .min_h(px(tab_min_h))
                .px(px(14.0))
                .rounded(px(R::SM))
                .items_center()
                .justify_center();
            if narrow {
                b = b.flex_1().min_w(px(0.0));
            }
            if active {
                b.bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .child(tsb(store.t(lk), T::CAPTION, P::ink()))
            } else {
                b.hover(|s| s.bg(P::surface()))
                    .child(tm(store.t(lk), T::CAPTION, P::ink2()))
            }
        };
        let mut bar = view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .p(px(3.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line());
        if narrow {
            bar = bar.w_full();
        }
        bar.child(mk_tab(
            "migration-tab-import",
            "import",
            "migrationTabImport",
        ))
        .child(mk_tab(
            "migration-tab-export",
            "export",
            "migrationTabExport",
        ))
    })
}

fn data_import_tab_desktop(store: ClientStore, is_owner: bool) -> View {
    let cli_open = signal(false);
    let open_report: Signal<Option<uuid::Uuid>> = signal(None);
    let ws_slug = store
        .active_workspace()
        .map(|w| w.slug)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "acme-studio".to_string());

    // 1. Silent Lossless Safety Banner + Expandable Large-Archive CLI Box
    let dot = view()
        .w(px(6.0))
        .h(px(6.0))
        .rounded(px(R::FULL))
        .bg(P::green());
    let title_row = ui_row(8.0)
        .flex_wrap()
        .child(tsb(store.t("importSafetyTitle"), T::SUBHEAD, P::ink()))
        .child(ui_row(5.0).child(dot).child(tm(
            store.t("importSafetyBadge"),
            T::MICRO,
            P::green(),
        )));
    let banner_l = ui_row(12.0)
        .flex_1()
        .min_w(px(0.0))
        .child(icon_tile(I::Shield, 34.0, true))
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(title_row)
                .child(tc(store.t("importSafetySub"), T::CAPTION, P::ink3())),
        );
    let cli_btn = surf_btn("import-cli-toggle-btn", 32.0, 12.0, R::SM, move || {
        cli_open.set(!cli_open.get());
    })
    .flex_shrink_0()
    .flex_row()
    .gap(px(5.0))
    .child(tide_icon(I::Code, 13.0, P::ink2()))
    .child(tm(store.t("importCliToggleBtn"), T::CAPTION, P::ink()));

    let slug_c = ws_slug.clone();
    let cli_drawer = when(
        move || cli_open.get(),
        move || {
            let slug_in = slug_c.clone();
            dynamic(move || {
                let src = store.import_selected_source.get();
                let cmd = import_cli_example(&src, &slug_in);
                let cmd_cp = cmd.clone();
                let cp_btn = surf_btn("import-cli-copy-btn", 30.0, 10.0, R::SM, move || {
                    copy_clip(store, cmd_cp.clone(), "importCliCopiedToast");
                })
                .flex_shrink_0()
                .child(tm(store.t("importCliCopyBtn"), T::CAPTION, P::ink()));
                let txt_col = ui_col(4.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tc(store.t("importCliBoxHint"), T::MICRO, P::ink3()))
                    .child(tmono(cmd, T::CAPTION, P::ink()));
                view().w_full().flex_col().child(ui_divider()).child(
                    between_row(16.0, 12.0, txt_col, cp_btn)
                        .gap(px(14.0))
                        .bg(P::subtle()),
                )
            })
        },
    );
    let safety_card = card_box()
        .child(between_row(16.0, 14.0, banner_l, cli_btn).gap(px(16.0)))
        .child(cli_drawer);

    // 2. Six-Platform Source Grid (2x3 Quiet Precision ceramic cards)
    let source_grid_card = dynamic(move || {
        let cur = store.import_selected_source.get();
        let mk_card = |src: &'static str| {
            let (nk, bk, fk, dk, _) = import_source_meta(src);
            let locked = src == "oarchat" && !is_owner;
            let sel = (cur == src && !locked) as usize;
            let id = format!("import-src-{src}");
            let b = ui_pressable(&id, move || {
                if locked {
                    store.toast_info("importOwnerOnlyLockHint");
                } else {
                    store.import_selected_source.set(src.to_string());
                }
            });
            let mut b = b
                .flex_1()
                .min_w(px(0.0))
                .p(px(14.0))
                .rounded(px(R::MD))
                .bg([P::surface(), P::selection_card_bg()][sel])
                .border_1()
                .border_color([P::line(), P::selection_border()][sel])
                .hover(move |s| s.border_color([P::line_strong(), P::selection_border()][sel]))
                .active(|s| s.opacity(0.88))
                .flex_col()
                .gap(px(8.0));
            if locked {
                b = b.opacity(0.62);
            }
            let top = ui_row(8.0)
                .w_full()
                .justify_between()
                .child(import_source_icon_tile(src, 32.0))
                .child(if locked {
                    ui_row(4.0)
                        .child(tide_icon(I::Lock, 12.0, P::ink3()))
                        .child(pill_tag(store.tr(bk), 7.0, 2.0))
                } else {
                    pill_tag(store.tr(bk), 7.0, 2.0)
                });
            let txt_col = ui_col(3.0)
                .w_full()
                .child(tsb(store.t(nk), T::BODY_DESKTOP, P::ink()))
                .child(tmono(store.t(fk), T::MICRO, P::ink3()))
                .child(tc(store.t(dk), T::CAPTION, P::ink3()));
            b.child(top).child(txt_col)
        };

        let r1 = ui_row(10.0)
            .w_full()
            .items_stretch()
            .child(mk_card("slack"))
            .child(mk_card("mattermost"))
            .child(mk_card("zulip"));
        let r2 = ui_row(10.0)
            .w_full()
            .items_stretch()
            .child(mk_card("rocketchat"))
            .child(mk_card("discord"))
            .child(mk_card("oarchat"));

        let eff_src = if cur == "oarchat" && !is_owner {
            "slack"
        } else {
            cur.as_str()
        };
        let (sel_name_k, _, _, _, _) = import_source_meta(eff_src);
        let sel_name = store.tr(sel_name_k);
        let hint_s = store.tr_args("importSourcesSelectedHint", &[("platform", &sel_name)]);
        let src_open = eff_src.to_string();
        let open_btn = surf_btn("import-open-wizard-btn", 32.0, 12.0, R::SM, move || {
            live_api_ext::open_import_wizard(store, src_open.clone());
        })
        .flex_shrink_0()
        .child(tm(store.t("importOpenWizardBtn"), T::CAPTION, P::ink()));

        card_box()
            .child(ui_col(10.0).p(px(16.0)).child(r1).child(r2))
            .child(ui_divider())
            .child(
                between_row(16.0, 12.0, tc(hint_s, T::CAPTION, P::ink2()), open_btn)
                    .gap(px(16.0))
                    .bg(P::subtle()),
            )
    });

    let sources_sec = ui_col(8.0)
        .w_full()
        .child(tsb(store.t("importSourcesSection"), T::CAPTION, P::ink3()))
        .child(source_grid_card);

    // 3. Import History & Verification Reports
    let history_sec = dynamic(move || {
        let jobs = store.import_jobs.get();
        let hdr_l = ui_row(7.0)
            .child(tsb(store.t("importHistorySection"), T::CAPTION, P::ink3()))
            .child(pill_tag(jobs.len().to_string(), 7.0, 2.0));
        let hdr = view()
            .w_full()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(hdr_l)
            .child(tc(
                store.t("importRollbackWindowHint"),
                T::CAPTION,
                P::ink3(),
            ));
        let card = if jobs.is_empty() {
            card_box().child(view().p(px(16.0)).child(tc(
                store.t("importHistoryEmpty"),
                T::SUBHEAD,
                P::ink3(),
            )))
        } else {
            jobs.into_iter().enumerate().fold(card_box(), |c, (i, j)| {
                let row = render_import_job_row(store, j, false, open_report);
                if i > 0 {
                    c.child(ui_divider()).child(row)
                } else {
                    c.child(row)
                }
            })
        };
        ui_col(8.0).w_full().child(hdr).child(card)
    });

    ui_col(18.0)
        .w_full()
        .child(safety_card)
        .child(sources_sec)
        .child(history_sec)
}

fn data_import_tab_mobile(store: ClientStore, is_owner: bool) -> View {
    let vp = store.viewport.get_untracked();
    let open_report: Signal<Option<uuid::Uuid>> = signal(None);
    let mut rows = Vec::new();
    for src in [
        "slack",
        "mattermost",
        "zulip",
        "rocketchat",
        "discord",
        "oarchat",
    ] {
        if src == "oarchat" && !is_owner {
            continue;
        }
        let (nk, _, fk, _, _) = import_source_meta(src);
        let row_id = format!("mobile-import-{src}-row");
        rows.push(settings_row(
            (row_id.as_str(), store.t(nk)),
            (Some(store.tr(fk)), None, true),
            vp,
            None,
            move || live_api_ext::open_import_wizard(store, src.to_string()),
        ));
    }
    let src_sec = settings_section(store.t("importSourcesSection"), rows);
    let note = tc(store.t("importSafetySub"), T::CAPTION, P::ink3());
    let jobs_view = dynamic(move || {
        let jobs = store.import_jobs.get();
        if jobs.is_empty() {
            let empty =
                view()
                    .p(px(16.0))
                    .child(tc(store.t("importHistoryEmpty"), T::SUBHEAD, P::ink3()));
            return settings_section(store.t("importHistorySection"), vec![empty]);
        }
        let jrows: Vec<View> = jobs
            .into_iter()
            .map(|j| render_import_job_row(store, j, true, open_report))
            .collect();
        settings_section(store.t("importHistorySection"), jrows)
    });
    ui_col(16.0)
        .w_full()
        .child(ui_col(8.0).child(src_sec).child(note))
        .child(jobs_view)
}

fn data_export_section(store: ClientStore) -> View {
    let vp = store.viewport.get_untracked();
    let narrow = store.viewport_flags_memo.get_untracked().is_compact_shell;
    let role = my_ws_role(store);
    let can_manage = matches!(role.as_str(), "owner" | "admin");
    let is_owner = role == "owner";
    let open_cli: Signal<Option<uuid::Uuid>> = signal(None);

    if !can_manage {
        if narrow {
            return card_box().child(settings_row(
                (
                    "export-member-go-privacy",
                    store.t("importOwnerAdminRequiredTitle"),
                ),
                (
                    Some(store.tr("importOwnerAdminRequiredSub")),
                    Some(store.tr("exportGoPrivacyBtn")),
                    true,
                ),
                vp,
                None,
                move || store.settings_section.set(S::Privacy),
            ));
        }
        let l = ui_row(12.0)
            .flex_1()
            .min_w(px(0.0))
            .child(icon_tile(I::Lock, 34.0, true))
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tsb(
                        store.t("importOwnerAdminRequiredTitle"),
                        T::BODY_DESKTOP,
                        P::ink(),
                    ))
                    .child(tc(
                        store.t("importOwnerAdminRequiredSub"),
                        T::CAPTION,
                        P::ink3(),
                    )),
            );
        let overlay_open = store.overlay.get().is_some();
        let btn = oarchat_button(
            "export-member-go-privacy",
            store.t("exportGoPrivacyBtn"),
            if overlay_open {
                BVar::Secondary
            } else {
                BVar::Primary
            },
            vp,
            move || store.settings_section.set(S::Privacy),
        )
        .flex_shrink_0();
        return card_box().child(between_row(16.0, 14.0, l, btn).gap(px(16.0)));
    }

    let tabs = migration_segmented_tabs(store, narrow, vp);

    if narrow {
        let body = dynamic(move || {
            if store.migration_subtab.get() == "import" {
                return data_import_tab_mobile(store, is_owner);
            }
            let sec_new = dynamic(move || {
                let mut create_rows = Vec::new();
                if is_owner {
                    let cs = store.export_consent.get();
                    let (a, b) = (
                        cs.consented_members.to_string(),
                        cs.total_active_members.max(1).to_string(),
                    );
                    let ratio_s =
                        store.tr_args("exportConsentRatio", &[("consented", &a), ("total", &b)]);
                    create_rows.push(settings_row(
                        (
                            "mobile-export-migration-row",
                            store.t("exportScopeMigration"),
                        ),
                        (Some(ratio_s), None, true),
                        vp,
                        None,
                        move || {
                            store.overlay.set(Some(Ov::CreateWorkspaceExport {
                                preset_public: false,
                            }));
                        },
                    ));
                }
                create_rows.push(settings_row(
                    ("mobile-export-public-row", store.t("exportScopePublic")),
                    (Some(store.tr("exportModePublicSub")), None, true),
                    vp,
                    None,
                    move || {
                        store.overlay.set(Some(Ov::CreateWorkspaceExport {
                            preset_public: true,
                        }));
                    },
                ));
                settings_section(store.t("exportNewBtn"), create_rows)
            });
            let note = tc(store.t("exportZeroPeekSub"), T::CAPTION, P::ink3());
            let jobs_view = dynamic(move || {
                let jobs = store.export_jobs.get();
                if jobs.is_empty() {
                    let empty = view().p(px(16.0)).child(tc(
                        store.t("exportHistoryEmpty"),
                        T::SUBHEAD,
                        P::ink3(),
                    ));
                    return settings_section(store.t("exportHistorySection"), vec![empty]);
                }
                let rows: Vec<View> = jobs
                    .into_iter()
                    .map(|j| render_export_job_row(store, j, true, open_cli))
                    .collect();
                settings_section(store.t("exportHistorySection"), rows)
            });
            ui_col(16.0)
                .child(ui_col(8.0).child(sec_new).child(note))
                .child(jobs_view)
        });
        return ui_col(16.0).w_full().child(tabs).child(body);
    }

    // Desktop 1:1 Quiet Precision v5.0 Data Migration (Import | Export)
    let tab_body = dynamic(move || {
        if store.migration_subtab.get() == "import" {
            return data_import_tab_desktop(store, is_owner);
        }
        let zp_dot = view()
            .w(px(6.0))
            .h(px(6.0))
            .rounded(px(R::FULL))
            .bg(P::green());
        let zp_title = ui_row(8.0)
            .flex_wrap()
            .child(tsb(store.t("exportZeroPeekTitle"), T::SUBHEAD, P::ink()))
            .child(ui_row(5.0).child(zp_dot).child(tm(
                store.t("exportZeroPeekBadge"),
                T::MICRO,
                P::green(),
            )));
        let zp_l = ui_row(12.0)
            .flex_1()
            .min_w(px(0.0))
            .child(icon_tile(I::Shield, 34.0, true))
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(zp_title)
                    .child(tc(store.t("exportZeroPeekSub"), T::CAPTION, P::ink3())),
            );
        let zp_btn = surf_btn("export-manage-consent-btn", 32.0, 12.0, R::SM, move || {
            store.settings_section.set(S::Privacy);
        })
        .flex_shrink_0()
        .child(tm(store.t("exportManageConsentBtn"), T::CAPTION, P::ink()));
        let zp_strip = card_box().child(between_row(16.0, 14.0, zp_l, zp_btn).gap(px(16.0)));

        let mode_card = dynamic(move || {
            let cur = store.export_mode_selected.get();
            let radio_opt = |id: &str, val: &'static str, tk: &'static str, dk: &'static str| {
                let sel = (cur == val) as usize;
                let b = ui_pressable(id, move || store.export_mode_selected.set(val.to_string()));
                let b = b
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(R::MD))
                    .bg([P::subtle(), P::selection_card_bg()][sel])
                    .border_1()
                    .border_color([P::line(), P::selection_border()][sel])
                    .hover(move |s| s.border_color([P::line_strong(), P::selection_border()][sel]))
                    .active(|s| s.opacity(0.86))
                    .flex_row()
                    .items_start()
                    .gap(px(12.0));
                let rd = view()
                    .w(px(18.0))
                    .h(px(18.0))
                    .mt(px(2.0))
                    .rounded(px(R::FULL))
                    .border_1()
                    .bg([P::surface(), P::brand_surface()][sel])
                    .border_color([P::line_strong(), P::brand_surface()][sel]);
                let dot = if sel == 1 {
                    view()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(P::surface())
                } else {
                    view()
                };
                let txt = ui_col(3.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tsb(store.t(tk), T::BODY_DESKTOP, P::ink()))
                    .child(tc(store.t(dk), T::CAPTION, P::ink3()));
                b.child(center_v(rd).child(dot)).child(txt)
            };

            let mut opts = ui_col(10.0).p(px(16.0));
            if is_owner {
                opts = opts.child(radio_opt(
                    "export-mode-migration",
                    "workspace_migration",
                    "exportModeMigrationTitle",
                    "exportModeMigrationSub",
                ));
            }
            opts = opts.child(radio_opt(
                "export-mode-public",
                "workspace_public",
                "exportModePublicTitle",
                "exportModePublicSub",
            ));

            let mut card = card_box().child(opts);
            if is_owner && cur == "workspace_migration" {
                let cs = store.export_consent.get();
                let total = cs.total_active_members.max(1);
                let (a, b) = (cs.consented_members.to_string(), total.to_string());
                let ratio_s =
                    store.tr_args("exportConsentRatio", &[("consented", &a), ("total", &b)]);
                let ratio_col = if cs.consented_members == 0 {
                    P::ink3()
                } else {
                    P::ink()
                };
                let bar_top = ui_row(12.0)
                    .w_full()
                    .justify_between()
                    .child(tm(
                        store.t("exportConsentProgressLabel"),
                        T::CAPTION,
                        P::ink2(),
                    ))
                    .child(tm(ratio_s, T::CAPTION, ratio_col).tabular_nums());
                let mut trk = view()
                    .w_full()
                    .h(px(5.0))
                    .rounded(px(R::FULL))
                    .bg(P::well())
                    .overflow_hidden();
                if cs.consented_members > 0 {
                    let frac = (cs.consented_members as f32 / total as f32).clamp(0.04, 1.0);
                    trk = trk.child(
                        view()
                            .h_full()
                            .w(relative(frac))
                            .rounded(px(R::FULL))
                            .bg(P::green()),
                    );
                }
                let l = ui_col(8.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(bar_top)
                    .child(trk);
                let r_btn = surf_btn("export-remind-consent-btn", 32.0, 12.0, R::SM, move || {
                    live_api_ext::remind_export_consent(store);
                })
                .flex_shrink_0()
                .child(tm(
                    store.t("exportRemindConsentBtn"),
                    T::CAPTION,
                    P::ink(),
                ));
                card = card.child(ui_divider()).child(
                    between_row(16.0, 14.0, l, r_btn)
                        .gap(px(16.0))
                        .bg(P::subtle()),
                );
            }
            card
        });

        let modes_sec = ui_col(8.0)
            .w_full()
            .child(tsb(store.t("exportModesSection"), T::CAPTION, P::ink3()))
            .child(mode_card)
            .child(tc(store.t("exportModesFootnote"), T::CAPTION, P::ink3()));

        let history_sec = dynamic(move || {
            let jobs = store.export_jobs.get();
            let hdr_l = ui_row(7.0)
                .child(tsb(store.t("exportHistorySection"), T::CAPTION, P::ink3()))
                .child(pill_tag(jobs.len().to_string(), 7.0, 2.0));
            let hdr = view()
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(hdr_l)
                .child(tc(store.t("exportRetentionHint"), T::CAPTION, P::ink3()));
            let card = if jobs.is_empty() {
                card_box().child(view().p(px(16.0)).child(tc(
                    store.t("exportHistoryEmpty"),
                    T::SUBHEAD,
                    P::ink3(),
                )))
            } else {
                jobs.into_iter().enumerate().fold(card_box(), |c, (i, j)| {
                    let row = render_export_job_row(store, j, false, open_cli);
                    if i > 0 {
                        c.child(ui_divider()).child(row)
                    } else {
                        c.child(row)
                    }
                })
            };
            ui_col(8.0).w_full().child(hdr).child(card)
        });

        ui_col(18.0)
            .w_full()
            .child(zp_strip)
            .child(modes_sec)
            .child(history_sec)
    });

    ui_col(16.0)
        .w_full()
        .child(view().flex_row().child(tabs))
        .child(tab_body)
}

fn language_section(store: ClientStore) -> View {
    let vp = store.viewport.get();
    let vf = store.viewport_flags_memo.get();
    let _cur_loc = store.locale.get();
    let cur_pref = store.locale_preference.get();
    let compact = vf.is_compact_overlay;
    let narrow_row = vf.is_compact_shell || vp.width < 840.0;
    let sys_lang = store.t(crate::state::detect_system_locale().name_key());
    let sys_hint = store.tr_args("settingsLanguageSystemHint", &[("lang", sys_lang)]);

    let system_card = settings_choice_card(
        "lang-system",
        store.tr("settingsLanguageSystem"),
        sys_hint,
        cur_pref == LP::System,
        compact,
        Some(Box::new(move || {
            if store.locale_preference.get_untracked() == LP::System {
                return;
            }
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.set_locale_preference(LP::System);
        })),
    );
    let zh_card = settings_choice_card(
        "lang-zh",
        store.tr("chinese"),
        store.tr("settingsLanguageChineseHint"),
        cur_pref == LP::ZhCn,
        compact,
        Some(Box::new(move || {
            if store.locale_preference.get_untracked() == LP::ZhCn {
                return;
            }
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.set_locale_preference(LP::ZhCn);
        })),
    );
    let en_card = settings_choice_card(
        "lang-en",
        store.tr("english"),
        store.tr("settingsLanguageEnglishHint"),
        cur_pref == LP::En,
        compact,
        Some(Box::new(move || {
            if store.locale_preference.get_untracked() == LP::En {
                return;
            }
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.set_locale_preference(LP::En);
        })),
    );
    let body = ui_col(8.0)
        .w_full()
        .p(px(16.0))
        .child(system_card)
        .child(zh_card)
        .child(en_card);
    notif_group_card(
        Some(store.t("settingsInterfaceLanguage")),
        vec![body],
        narrow_row,
    )
}

fn shortcut_keycaps(keys: &[&'static str]) -> View {
    keys.iter().fold(ui_row(4.0), |row, &k| {
        let cap = center_v(
            view()
                .min_w(px(26.0))
                .min_h(px(24.0))
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(R::SM))
                .bg(P::well())
                .border_1()
                .border_color(P::line_strong()),
        )
        .child(tsb(k, 12.0, P::ink()));
        row.child(cap)
    })
}

fn shortcuts_section(store: ClientStore) -> View {
    let vp = store.viewport.get();
    let vf = store.viewport_flags_memo.get();
    let _loc = store.locale.get();
    let enter = store.enter_to_send.get();
    let narrow_row = vf.is_compact_shell || vp.width < 840.0;
    let is_mac = nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"));
    let mod_key = if is_mac { "⌘" } else { "Ctrl" };

    let mk_row = |id: &str, title_key: &'static str, keys: &[&'static str]| {
        notif_settings_row(
            id,
            store.tr(title_key),
            None,
            shortcut_keycaps(keys),
            narrow_row,
            None,
        )
    };

    let mk_recorder =
        |rec_id: &str, title_key: &'static str, slot: crate::state::CustomShortcutSlot| -> View {
            let lbl = store.tr(title_key);
            let ph = store.tr("settingsKeyboardRecordPlaceholder");
            let rec = nsh_base::shortcut_input()
                .test_id(rec_id)
                .min_w(px(96.0))
                .min_h(px(28.0))
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(R::SM))
                .bg(P::well())
                .border_1()
                .border_color(P::line_strong())
                .focus(|s| s.border_color(P::accent()).bg(P::surface()))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(P::ink())
                .items_center()
                .justify_center()
                .placeholder(ph)
                .accessibility_label(lbl)
                .value(move || {
                    Some(SharedString::from(
                        store.custom_shortcuts.with(|sc| sc.get(slot).to_string()),
                    ))
                })
                .on_change(move |val: &SharedString| {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.set_custom_shortcut(slot, val.as_ref());
                });
            view().child(rec)
        };

    let nav_card = notif_group_card(
        Some(store.t("settingsKeyboardGroupNavigation")),
        vec![
            notif_settings_row(
                "shortcut-quick-switcher",
                store.tr("settingsKeyboardQuickSwitcher"),
                None,
                mk_recorder(
                    "shortcut-recorder-quick-switcher",
                    "settingsKeyboardQuickSwitcher",
                    crate::state::CustomShortcutSlot::QuickSwitcher,
                ),
                narrow_row,
                None,
            ),
            notif_settings_row(
                "shortcut-toggle-sidebar",
                store.tr("shortcutToggleSidebar"),
                None,
                mk_recorder(
                    "shortcut-recorder-toggle-sidebar",
                    "shortcutToggleSidebar",
                    crate::state::CustomShortcutSlot::ToggleSidebar,
                ),
                narrow_row,
                None,
            ),
            notif_settings_row(
                "shortcut-open-settings",
                store.tr("settingsKeyboardOpenSettings"),
                None,
                mk_recorder(
                    "shortcut-recorder-open-settings",
                    "settingsKeyboardOpenSettings",
                    crate::state::CustomShortcutSlot::OpenSettings,
                ),
                narrow_row,
                None,
            ),
            notif_settings_row(
                "shortcut-new-channel",
                store.tr("settingsKeyboardNewChannel"),
                None,
                mk_recorder(
                    "shortcut-recorder-new-channel",
                    "settingsKeyboardNewChannel",
                    crate::state::CustomShortcutSlot::NewChannel,
                ),
                narrow_row,
                None,
            ),
            mk_row(
                "shortcut-close-overlay",
                "settingsKeyboardCloseOverlay",
                &["Esc"],
            ),
        ],
        narrow_row,
    );

    let reset_bar = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .justify_between()
        .items_center()
        .child(
            tc(store.tr("settingsKeyboardCustomHint"), 12.0, P::ink3())
                .flex_1()
                .min_w(px(0.0)),
        )
        .child(when(
            move || store.custom_shortcuts.with(|sc| sc.is_customized()),
            move || {
                oarchat_button(
                    "shortcut-reset-defaults",
                    store.tr("settingsKeyboardResetDefaults"),
                    BVar::Secondary,
                    vp,
                    move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        store.reset_custom_shortcuts();
                    },
                )
            },
        ));

    let send_mod_keys: [&'static str; 2] = [mod_key, "Enter"];
    let send_keys: &[&'static str] = if enter { &["Enter"] } else { &send_mod_keys };
    let msg_card = notif_group_card(
        Some(store.t("settingsKeyboardGroupMessaging")),
        vec![
            mk_row(
                "shortcut-send-message",
                "settingsKeyboardSendMessage",
                send_keys,
            ),
            mk_row(
                "shortcut-new-line",
                "settingsKeyboardNewLine",
                &["Shift", "Enter"],
            ),
            mk_row(
                "shortcut-slash-commands",
                "settingsKeyboardSlashCommands",
                &["/"],
            ),
        ],
        narrow_row,
    );

    let fmt_card = notif_group_card(
        Some(store.t("settingsKeyboardGroupFormatting")),
        vec![
            mk_row("shortcut-bold", "settingsKeyboardBold", &[mod_key, "B"]),
            mk_row("shortcut-italic", "settingsKeyboardItalic", &[mod_key, "I"]),
            mk_row(
                "shortcut-inline-code",
                "settingsKeyboardInlineCode",
                &[mod_key, "E"],
            ),
            mk_row(
                "shortcut-link",
                "settingsKeyboardLink",
                &[mod_key, "Shift", "U"],
            ),
        ],
        narrow_row,
    );

    ui_col(if narrow_row { 18.0 } else { 20.0 })
        .w_full()
        .child(reset_bar)
        .child(nav_card)
        .child(msg_card)
        .child(fmt_card)
}

fn format_local_cache_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    if bytes == 0 {
        "0 B".to_string()
    } else if bytes < 1024 {
        format!("{bytes} B")
    } else if (bytes as f64) < MB {
        format!("{:.1} KB", (bytes as f64) / KB)
    } else if (bytes as f64) < GB {
        format!("{:.1} MB", (bytes as f64) / MB)
    } else {
        format!("{:.2} GB", (bytes as f64) / GB)
    }
}

fn about_section(store: ClientStore) -> View {
    let vp = store.viewport.get();
    let vf = store.viewport_flags_memo.get();
    let _loc = store.locale.get();
    let compact = vf.is_compact_overlay;
    let touch = vf.is_touch || compact;
    let narrow_row = vf.is_compact_shell || vp.width < 840.0;
    let app_version = store.desktop_app_version.get();

    let server_url = store.api_base_url.get();
    let ws_connected = store.ws_connected.get();
    let ws_connecting = store.ws_connecting.get();
    let resyncing = store.advanced_resyncing.with(Option::is_some);
    let clearing = store.advanced_clearing_cache.get();
    let tos_url = store.client_tos_url.get();
    let privacy_url = store.client_privacy_url.get();

    // 1. Connection & Version Card
    let title_sz = if narrow_row { 15.0 } else { 13.5 };
    let desc_sz = if narrow_row { 13.0 } else { 11.5 };
    let desc_lh = if narrow_row { 19.0 } else { 18.0 };
    let r_server = ui_col(2.0)
        .test_id("about-server-row")
        .w_full()
        .min_h(px(if narrow_row { 72.0 } else { 64.0 }))
        .px(px(16.0))
        .py(px(12.0))
        .justify_center()
        .overflow_hidden()
        .child(
            tm(store.tr("settingsAdvancedServerLabel"), title_sz, P::ink()).line_height(px(22.0)),
        )
        .child(
            tc(server_url, desc_sz, P::ink3())
                .line_height(px(desc_lh))
                .w_full()
                .min_w(px(0.0))
                .truncate(),
        );

    let (rt_key, rt_color) = if ws_connected {
        ("statusConnected", P::green())
    } else if ws_connecting {
        ("statusConnecting", P::amber())
    } else {
        ("statusOffline", P::ink3())
    };
    let rt_trailing = ui_row(6.0)
        .test_id("about-realtime-status")
        .child(
            view()
                .w(px(7.0))
                .h(px(7.0))
                .rounded(px(R::FULL))
                .bg(rt_color),
        )
        .child(tm(store.tr(rt_key), 13.0, P::ink2()));
    let r_realtime = notif_settings_row(
        "about-realtime-row",
        store.tr("settingsAdvancedRealtimeLabel"),
        None,
        rt_trailing,
        narrow_row,
        None,
    );

    let r_version = notif_settings_row(
        "about-version-row",
        store.tr("settingsAdvancedVersionLabel"),
        None,
        view().child(tm(app_version, 13.0, P::ink3()).tabular_nums()),
        narrow_row,
        None,
    );

    let conn_card = notif_group_card(
        Some(store.t("settingsAdvancedConnectionTitle")),
        vec![r_server, r_realtime, r_version],
        narrow_row,
    );

    // 2. Data & Cache Card (Desktop horizontal trailing button; Compact <600px stacked full-width 44pt button)
    let data_action_row = |row_id: &str,
                           title_k: &'static str,
                           desc_k: &'static str,
                           btn_id: &str,
                           btn_k: &'static str,
                           variant: BVar,
                           enabled: bool,
                           on_press: Box<dyn Fn()>|
     -> View {
        let btn_vp = if compact {
            ViewportProfile {
                is_touch: true,
                ..vp
            }
        } else {
            vp
        };
        let btn = oarchat_action_button(
            btn_id,
            None,
            store.t(btn_k),
            variant,
            btn_vp,
            enabled,
            compact,
            false,
            on_press,
        );
        if compact {
            ui_col(12.0)
                .test_id(row_id)
                .w_full()
                .px(px(16.0))
                .py(px(14.0))
                .child(
                    ui_col(2.0)
                        .w_full()
                        .child(tm(store.tr(title_k), title_sz, P::ink()).line_height(px(22.0)))
                        .child(tc(store.tr(desc_k), desc_sz, P::ink3()).line_height(px(desc_lh))),
                )
                .child(btn)
        } else {
            notif_settings_row(
                row_id,
                store.tr(title_k),
                Some(store.tr(desc_k)),
                btn,
                narrow_row,
                None,
            )
        }
    };

    let r_resync = data_action_row(
        "about-resync-row",
        "settingsAdvancedResyncTitle",
        "settingsAdvancedResyncBody",
        "about-resync-btn",
        "settingsAdvancedResyncAction",
        if touch { BVar::Soft } else { BVar::Secondary },
        !resyncing,
        Box::new(move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            live_api_ext::resync_workspace(store);
        }),
    );

    let cache_size_slot = move |sz_pt: f32| {
        dynamic(move || match store.local_cache_size_bytes.get() {
            Some(bytes) => tm(format_local_cache_bytes(bytes), sz_pt, P::ink3())
                .test_id("about-cache-size-label")
                .tabular_nums()
                .into_element(),
            None => view().into_element(),
        })
    };
    let r_clear = {
        let btn_vp = if touch {
            ViewportProfile {
                is_touch: true,
                ..vp
            }
        } else {
            vp
        };
        let btn = oarchat_action_button(
            "about-clear-cache-btn",
            None,
            store.t("settingsAdvancedClearCacheAction"),
            BVar::DangerSoft,
            btn_vp,
            !clearing,
            compact,
            false,
            Box::new(move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                store.overlay.set(Some(Ov::ConfirmClearCache));
            }),
        );
        if compact {
            let title_row = ui_row(8.0)
                .w_full()
                .items_center()
                .child(
                    tm(
                        store.tr("settingsAdvancedClearCacheTitle"),
                        title_sz,
                        P::ink(),
                    )
                    .line_height(px(22.0))
                    .flex_1(),
                )
                .child(cache_size_slot(12.0));
            ui_col(12.0)
                .test_id("about-clear-cache-row")
                .w_full()
                .px(px(16.0))
                .py(px(14.0))
                .child(
                    ui_col(2.0).w_full().child(title_row).child(
                        tc(
                            store.tr("settingsAdvancedClearCacheBody"),
                            desc_sz,
                            P::ink3(),
                        )
                        .line_height(px(desc_lh)),
                    ),
                )
                .child(btn)
        } else {
            let trailing = ui_row(10.0)
                .items_center()
                .child(cache_size_slot(12.5))
                .child(btn);
            notif_settings_row(
                "about-clear-cache-row",
                store.tr("settingsAdvancedClearCacheTitle"),
                Some(store.tr("settingsAdvancedClearCacheBody")),
                trailing,
                narrow_row,
                None,
            )
        }
    };

    let data_card = notif_group_card(
        Some(store.t("settingsAdvancedDataTitle")),
        vec![r_resync, r_clear],
        narrow_row,
    );

    let mut root = ui_col(if narrow_row { 18.0 } else { 20.0 }).w_full();
    if crate::desktop_updater::is_desktop_updater_active() && !vp.is_touch {
        root = root.child(crate::desktop_updater::desktop_updater_settings_card(
            store, narrow_row, compact,
        ));
    } else if crate::desktop_updater::is_mobile_updater_active() {
        root = root.child(crate::desktop_updater::mobile_updater_settings_card(
            store, narrow_row,
        ));
    }
    root = root.child(conn_card).child(data_card);

    // 3. Conditional Legal Card (Terms of Service / Privacy Policy when server exposes URLs)
    let mut legal_rows = Vec::new();
    if let Some(url) = tos_url {
        legal_rows.push(notif_settings_row(
            "about-tos-row",
            store.tr("settingsAdvancedTos"),
            None,
            tide_icon(I::ChevronRight, 16.0, P::ink3()),
            narrow_row,
            Some(Box::new(move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                crate::panels::open_safe_url(store, &url);
            })),
        ));
    }
    if let Some(url) = privacy_url {
        legal_rows.push(notif_settings_row(
            "about-privacy-policy-row",
            store.tr("settingsAdvancedPrivacyPolicy"),
            None,
            tide_icon(I::ChevronRight, 16.0, P::ink3()),
            narrow_row,
            Some(Box::new(move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                crate::panels::open_safe_url(store, &url);
            })),
        ));
    }
    if !legal_rows.is_empty() {
        let legal_card = notif_group_card(
            Some(store.t("settingsAdvancedLegalTitle")),
            legal_rows,
            narrow_row,
        );
        root = root.child(legal_card);
    }

    root
}

fn workspace_monogram_badge(name: &str, size: f32, elevated: bool) -> View {
    let rad = if size >= 48.0 { R::LG } else { R::MD };
    let glyph_sz = (size * 0.42).clamp(14.0, 22.0);
    let mut b = center_v(
        view()
            .flex_shrink_0()
            .w(px(size))
            .h(px(size))
            .rounded(px(rad))
            .bg(P::brand_surface()),
    )
    .child(tb(
        crate::state::workspace_monogram(name),
        glyph_sz,
        P::on_brand(),
    ));
    if elevated {
        b = b.shadow_md();
    }
    b
}

fn workspace_section(store: ClientStore) -> View {
    let vp = store.viewport.get();
    let vf = store.viewport_flags_memo.get();
    let _loc = store.locale.get();
    let narrow = vp.width < 600.0;
    let touch = vf.is_touch || narrow;
    let narrow_row = vf.is_compact_shell || vp.width < 840.0;
    let max_value_w = if vp.width < 360.0 {
        116.0
    } else if vp.width < 420.0 {
        150.0
    } else {
        280.0
    };

    let ws = store.active_workspace();
    let ws_name = ws
        .as_ref()
        .map(|w| w.name.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "—".to_string());
    let ws_slug = ws.as_ref().map(|w| w.slug.clone()).unwrap_or_default();
    let slug_cp = ws_slug.clone();
    let raw_role = my_ws_role_opt(store);
    let can_ren = ws.is_some() && matches!(raw_role.as_deref(), Some("owner") | Some("admin"));
    let r_lbl = raw_role.as_deref().map_or("—", |r| role_label(store, r));
    let m_cnt = store.members.with(Vec::len);
    let members_label = store.tr_plural("settingsWorkspaceOverviewMembers", m_cnt as i64, &[]);
    let plan_label = store.billing_summary.with(|b| {
        if b.self_hosted_unrestricted {
            Some(store.tr("settingsBillingPlanSelfHosted"))
        } else {
            crate::billing_view::billing_plan_label(store, &b.plan_tier)
        }
    });

    let mut summary_parts = Vec::with_capacity(3);
    if raw_role.is_some() {
        summary_parts.push(r_lbl.to_string());
    }
    summary_parts.push(members_label.clone());
    if !narrow
        && !store.is_mobile_store_billing_hidden()
        && let Some(ref pl) = plan_label
    {
        summary_parts.push(pl.clone());
    }
    let hero_summary = summary_parts.join(" · ");

    let monogram = workspace_monogram_badge(
        ws.as_ref().map_or("", |w| w.name.as_str()),
        if narrow { 54.0 } else { 56.0 },
        true,
    )
    .test_id("workspace-overview-monogram");

    let mut ttl_col = ui_col(4.0).flex_1().min_w(px(0.0)).child(
        tb(ws_name, if narrow { 17.0 } else { 17.5 }, P::ink())
            .test_id("workspace-overview-name")
            .line_height(px(23.0))
            .truncate(),
    );
    if !hero_summary.is_empty() {
        ttl_col = ttl_col.child(
            tc(hero_summary, 12.5, P::ink3())
                .line_height(px(18.0))
                .tabular_nums()
                .truncate(),
        );
    }

    let mut hero_top = ui_row(14.0).w_full().child(monogram).child(ttl_col);
    if can_ren {
        let ren_btn = if narrow || vp.is_touch {
            let vis = center_v(
                view()
                    .w(px(36.0))
                    .h(px(36.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line()),
            )
            .child(tide_icon(I::Edit, 16.0, P::ink2()));
            center_v(
                ui_pressable("ws-rename-row", move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.open_rename_workspace_dialog();
                })
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::MD)),
            )
            .tooltip(oarchat_tooltip(store.t("settingsWorkspaceRenameAction")))
            .child(vis)
        } else {
            oarchat_action_button(
                "ws-rename-row",
                Some(I::Edit),
                store.t("settingsWorkspaceRenameAction"),
                BVar::Secondary,
                ViewportProfile {
                    is_touch: false,
                    ..vp
                },
                true,
                false,
                false,
                move || store.open_rename_workspace_dialog(),
            )
        };
        hero_top = hero_top.child(view().flex_shrink_0().child(ren_btn));
    }

    // Integrated permanent slug strip
    let slug_text = if ws_slug.is_empty() {
        "—".to_string()
    } else {
        ws_slug.clone()
    };
    let slug_col = ui_col(2.0)
        .flex_1()
        .min_w(px(0.0))
        .child(
            tm(
                store.tr("settingsWorkspaceOverviewIdLabel"),
                11.0,
                P::ink3(),
            )
            .line_height(px(15.0))
            .truncate(),
        )
        .child(
            tm(slug_text, 13.0, P::ink())
                .font_family(F::MONO)
                .line_height(px(18.0))
                .tabular_nums()
                .truncate(),
        );
    let mut slug_strip = ui_row(10.0)
        .test_id("workspace-overview-slug-strip")
        .w_full()
        .pl(px(12.0))
        .pr(px(if touch { 6.0 } else { 8.0 }))
        .py(px(if touch { 6.0 } else { 8.0 }))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(
            view()
                .flex_shrink_0()
                .child(tide_icon(I::Hash, 15.0, P::ink3())),
        )
        .child(slug_col);
    if !ws_slug.is_empty() {
        let cp_btn = with_row_press_feedback_touch(
            ui_pressable("ws-copy-slug", move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                copy_clip(store, slug_cp.clone(), "settingsWorkspaceSlugCopied");
            })
            .flex_shrink_0()
            .min_h(px(if touch { 44.0 } else { 30.0 }))
            .px(px(if touch { 12.0 } else { 10.0 }))
            .py(px(if touch { 8.0 } else { 5.0 }))
            .rounded(px(if touch { R::FULL } else { R::SM }))
            .bg(P::surface())
            .border_1()
            .border_color(P::line_strong()),
            touch,
        )
        .tooltip(oarchat_tooltip(store.t("settingsWorkspaceCopySlugTooltip")))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .child(tide_icon(I::Copy, 13.5, P::ink2()))
        .child(tm(store.tr("copyShortLabel"), 12.5, P::ink()));
        slug_strip = slug_strip.child(cp_btn);
    }

    let hero_body = ui_col(14.0)
        .w_full()
        .p(px(16.0))
        .child(hero_top)
        .child(slug_strip);
    let hero_card = notif_group_card(None, vec![hero_body], narrow_row);
    let hint_key = if can_ren {
        "settingsWorkspaceOverviewRenameHint"
    } else {
        "settingsWorkspaceOverviewReadOnlyHint"
    };
    let hint_wrap = view()
        .w_full()
        .px(px(4.0))
        .child(tc(store.tr(hint_key), 12.0, P::ink3()).line_height(px(18.0)));
    let hero_block = ui_col(8.0).w_full().child(hero_card).child(hint_wrap);

    // Workspace Details Card
    let value_el = |val: String| {
        view()
            .max_w(px(max_value_w))
            .overflow_hidden()
            .child(tm(val, 13.5, P::ink2()).tabular_nums().truncate())
    };
    let role_pill = view()
        .test_id("ws-overview-role-badge")
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(R::FULL))
        .bg(P::accent_soft())
        .child(tsb(r_lbl, 12.0, P::accent()).line_height(px(16.0)));

    let mut detail_rows = vec![
        notif_settings_row_with_leading(
            "ws-detail-members-row",
            Some(oarchat_icon_badge(I::Users, 32.0)),
            store.tr("settingsWorkspaceOverviewMembersLabel"),
            None,
            value_el(members_label),
            narrow_row,
            None,
        ),
        notif_settings_row_with_leading(
            "ws-detail-role-row",
            Some(oarchat_icon_badge(I::Shield, 32.0)),
            store.tr("settingsWorkspaceOverviewYourRole"),
            None,
            role_pill,
            narrow_row,
            None,
        ),
    ];
    if !store.is_mobile_store_billing_hidden()
        && let Some(pl) = plan_label
    {
        detail_rows.push(notif_settings_row_with_leading(
            "ws-detail-plan-row",
            Some(oarchat_icon_badge(I::Sparkles, 32.0)),
            store.tr("settingsWorkspaceOverviewPlan"),
            None,
            value_el(pl),
            narrow_row,
            None,
        ));
    }
    let details_card = notif_group_card(
        Some(store.t("settingsWorkspaceOverviewDetailsTitle")),
        detail_rows,
        narrow_row,
    );

    let integrations_card = if can_ren {
        workspace_integrations_gallery_card(store, vp, touch)
    } else {
        view()
    };
    let sso_scim_card = if can_ren {
        workspace_sso_scim_card(store, vp, touch)
    } else {
        view()
    };

    ui_col(if narrow_row { 18.0 } else { 20.0 })
        .w_full()
        .child(hero_block)
        .child(details_card)
        .child(integrations_card)
        .child(sso_scim_card)
}

fn workspace_integrations_gallery_card(
    store: ClientStore,
    vp: ViewportProfile,
    touch: bool,
) -> View {
    let specs: &[(&str, &str, &str)] = &[
        ("github", "GitHub", "X-Hub-Signature-256"),
        ("gitlab", "GitLab", "X-Gitlab-Token"),
        ("linear", "Linear", "Linear-Signature"),
        ("sentry", "Sentry", "Sentry-Hook-Signature"),
    ];
    let mut grid = ui_row(12.0).w_full().flex_wrap();
    for &(prov, label, sig_hdr) in specs {
        let p_open = prov.to_string();
        let sig_hint = store.tr_args("settingsIntegrationsSignatureHint", &[("header", sig_hdr)]);
        let connect_btn = oarchat_action_button(
            &format!("integration-connect-{prov}"),
            Some(I::Link),
            store.t("settingsIntegrationsConnectBtn"),
            BVar::Secondary,
            ViewportProfile {
                is_touch: touch,
                ..vp
            },
            true,
            false,
            false,
            move || {
                let def_ch = store
                    .channels
                    .with_untracked(|chs| chs.iter().find(|c| c.kind != "dm").map(|c| c.id));
                store.integration_target_channel_id.set(def_ch);
                store.integration_secret_input.set(String::new());
                store.integration_created_url.set(None);
                store.overlay.set(Some(Ov::ConnectIntegration {
                    provider: p_open.clone(),
                }));
            },
        );
        let tile = ui_col(10.0)
            .test_id(&format!("integration-card-{prov}"))
            .flex_1()
            .min_w(px(210.0))
            .p(px(14.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(
                ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(tsb(label, 14.5, P::ink()).line_height(px(20.0)))
                    .child(connect_btn),
            )
            .child(tc(sig_hint, 12.0, P::ink3()).line_height(px(17.0)));
        grid = grid.child(tile);
    }

    card_box()
        .test_id("workspace-integrations-gallery")
        .p(px(16.0))
        .gap(px(12.0))
        .child(
            ui_col(4.0)
                .w_full()
                .child(
                    tsb(store.t("settingsIntegrationsSectionTitle"), 15.0, P::ink())
                        .line_height(px(21.0)),
                )
                .child(
                    tc(store.t("settingsIntegrationsSectionSub"), 12.5, P::ink3())
                        .line_height(px(18.0)),
                ),
        )
        .child(grid)
}

fn workspace_sso_scim_card(store: ClientStore, vp: ViewportProfile, touch: bool) -> View {
    let proto = store.sso_protocol.get();
    let is_saml = proto == "saml";
    let seg_h = if touch { 44.0 } else { 34.0 };
    let make_tab = |id: &str, key: &'static str, active: bool, target: &'static str| {
        ui_pressable(id, move || store.sso_protocol.set(target.into()))
            .flex_1()
            .h(px(seg_h))
            .px(px(12.0))
            .rounded(px(R::SM))
            .bg(if active { P::surface() } else { P::subtle() })
            .border_1()
            .border_color(if active {
                P::selection_border()
            } else {
                P::line()
            })
            .items_center()
            .justify_center()
            .child(
                tsb(
                    store.t(key),
                    13.0,
                    if active { P::accent() } else { P::ink2() },
                )
                .line_height(px(18.0)),
            )
    };
    let proto_tabs = ui_row(8.0)
        .w_full()
        .child(make_tab(
            "sso-proto-oidc",
            "settingsSsoProtocolOidc",
            !is_saml,
            "oidc",
        ))
        .child(make_tab(
            "sso-proto-saml",
            "settingsSsoProtocolSaml",
            is_saml,
            "saml",
        ));

    let enabled_row = ui_pressable("sso-toggle-enabled", move || {
        store.sso_enabled.set(!store.sso_enabled.get_untracked());
    })
    .w_full()
    .min_h(px(if touch { 44.0 } else { 36.0 }))
    .flex_row()
    .items_center()
    .justify_between()
    .child(tm(store.t("settingsSsoEnabledLabel"), 13.5, P::ink()).line_height(px(20.0)))
    .child(oarchat_switch_visual(
        "sso-enabled-switch",
        store.sso_enabled,
    ));

    let enforce_row = ui_pressable("sso-toggle-enforce", move || {
        store.sso_enforce.set(!store.sso_enforce.get_untracked());
    })
    .w_full()
    .min_h(px(if touch { 44.0 } else { 36.0 }))
    .flex_row()
    .items_center()
    .justify_between()
    .child(tm(store.t("settingsSsoEnforceLabel"), 13.0, P::ink2()).line_height(px(19.0)))
    .child(oarchat_switch_visual(
        "sso-enforce-switch",
        store.sso_enforce,
    ));

    let domains_field = ui_col(4.0)
        .w_full()
        .child(tm(store.t("settingsSsoDomainsLabel"), 12.5, P::ink2()).line_height(px(18.0)))
        .child(oarchat_ui::oarchat_input(
            "sso-domains-input",
            store.sso_domains_input,
            store.t("settingsSsoDomainsPlaceholder"),
            vp,
            false,
        ));

    let dns_verify_box = if let Some(cfg) = store.sso_config.get()
        && !cfg.domain_verification_token.trim().is_empty()
    {
        let txt_val = cfg.domain_verification_token.clone();
        let txt_cp = txt_val.clone();
        let mut verified_row = ui_row(6.0).w_full().flex_wrap();
        for vd in &cfg.verified_email_domains {
            verified_row = verified_row.child(
                view()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(R::FULL))
                    .bg(P::green_soft())
                    .child(
                        tm(
                            format!("{} · {}", vd, store.t("settingsSsoDomainVerifiedBadge")),
                            11.5,
                            P::green(),
                        )
                        .line_height(px(16.0)),
                    ),
            );
        }
        let verify_btn = oarchat_action_button(
            "sso-verify-domains-btn",
            Some(I::Shield),
            store.t("settingsSsoVerifyDomainsBtn"),
            BVar::Secondary,
            ViewportProfile {
                is_touch: touch,
                ..vp
            },
            !store.sso_busy.get(),
            false,
            false,
            move || live_api_ext::verify_workspace_sso_domains(store),
        );
        let mut box_v = ui_col(8.0)
            .test_id("sso-dns-verify-box")
            .w_full()
            .p(px(10.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(
                tc(store.t("settingsSsoDomainVerifyHint"), 12.0, P::ink2()).line_height(px(17.0)),
            )
            .child(
                ui_row(8.0)
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .child(tmono(txt_val, 12.0, P::ink()).line_height(px(17.0)))
                    .child(
                        ui_row(6.0)
                            .items_center()
                            .child(
                                surf_btn(
                                    "sso-copy-dns-txt",
                                    if touch { 44.0 } else { 30.0 },
                                    10.0,
                                    R::SM,
                                    move || {
                                        copy_clip(
                                            store,
                                            txt_cp.clone(),
                                            "settingsSsoTxtCopiedToast",
                                        );
                                    },
                                )
                                .child(tm(
                                    store.t("settingsSsoCopyTxtBtn"),
                                    12.0,
                                    P::ink(),
                                )),
                            )
                            .child(verify_btn),
                    ),
            );
        if !cfg.verified_email_domains.is_empty() {
            box_v = box_v.child(verified_row);
        }
        box_v
    } else {
        view()
    };

    let proto_fields = if is_saml {
        let ws_slug = store
            .active_workspace()
            .map(|w| w.slug)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "workspace".into());
        let base = store.api_base_url.get().trim_end_matches('/').to_string();
        let meta_url = format!("{base}/v1/auth/sso/{ws_slug}/saml/metadata.xml");
        let acs_url = format!("{base}/v1/auth/sso/{ws_slug}/saml/acs");
        let meta_cp = meta_url.clone();
        let acs_cp = acs_url.clone();
        ui_col(10.0)
            .w_full()
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(tm(
                        store.t("settingsSsoSamlMetadataUrlLabel"),
                        12.0,
                        P::ink3(),
                    ))
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .p(px(10.0))
                            .rounded(px(R::SM))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .items_center()
                            .justify_between()
                            .overflow_hidden()
                            .child(
                                tmono(meta_url, 12.0, P::ink2())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate(),
                            )
                            .child(
                                surf_btn(
                                    "sso-copy-metadata",
                                    if touch { 44.0 } else { 30.0 },
                                    10.0,
                                    R::SM,
                                    move || {
                                        copy_clip(
                                            store,
                                            meta_cp.clone(),
                                            "settingsIntegrationsCopiedToast",
                                        );
                                    },
                                )
                                .child(tm(
                                    store.t("settingsIntegrationsCopyUrlBtn"),
                                    12.0,
                                    P::ink(),
                                )),
                            ),
                    ),
            )
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(tm(store.t("settingsSsoSamlAcsUrlLabel"), 12.0, P::ink3()))
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .p(px(10.0))
                            .rounded(px(R::SM))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .items_center()
                            .justify_between()
                            .overflow_hidden()
                            .child(
                                tmono(acs_url, 12.0, P::ink2())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate(),
                            )
                            .child(
                                surf_btn(
                                    "sso-copy-acs",
                                    if touch { 44.0 } else { 30.0 },
                                    10.0,
                                    R::SM,
                                    move || {
                                        copy_clip(
                                            store,
                                            acs_cp.clone(),
                                            "settingsIntegrationsCopiedToast",
                                        );
                                    },
                                )
                                .child(tm(
                                    store.t("settingsIntegrationsCopyUrlBtn"),
                                    12.0,
                                    P::ink(),
                                )),
                            ),
                    ),
            )
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(tm(
                        store.t("settingsSsoSamlIdpEntityLabel"),
                        12.5,
                        P::ink2(),
                    ))
                    .child(oarchat_ui::oarchat_input(
                        "sso-saml-idp-entity",
                        store.sso_saml_idp_entity,
                        "https://idp.example.com/metadata",
                        vp,
                        false,
                    )),
            )
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(tm(store.t("settingsSsoSamlSsoUrlLabel"), 12.5, P::ink2()))
                    .child(oarchat_ui::oarchat_input(
                        "sso-saml-sso-url",
                        store.sso_saml_sso_url,
                        "https://idp.example.com/sso/saml",
                        vp,
                        false,
                    )),
            )
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(tm(store.t("settingsSsoSamlCertLabel"), 12.5, P::ink2()))
                    .child(oarchat_ui::oarchat_input(
                        "sso-saml-cert-pem",
                        store.sso_saml_cert,
                        "-----BEGIN CERTIFICATE----- ...",
                        vp,
                        false,
                    )),
            )
    } else {
        ui_col(10.0)
            .w_full()
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(tm(store.t("settingsSsoOidcIssuerLabel"), 12.5, P::ink2()))
                    .child(oarchat_ui::oarchat_input(
                        "sso-oidc-issuer",
                        store.sso_oidc_issuer,
                        "https://accounts.example.com",
                        vp,
                        false,
                    )),
            )
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(tm(store.t("settingsSsoOidcClientIdLabel"), 12.5, P::ink2()))
                    .child(oarchat_ui::oarchat_input(
                        "sso-oidc-client-id",
                        store.sso_oidc_client_id,
                        "oarchat-enterprise-client",
                        vp,
                        false,
                    )),
            )
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(tm(store.t("settingsSsoOidcSecretLabel"), 12.5, P::ink2()))
                    .child(oarchat_ui::oarchat_input(
                        "sso-oidc-client-secret",
                        store.sso_oidc_client_secret,
                        store.t("settingsSsoOidcSecretPlaceholder"),
                        vp,
                        true,
                    )),
            )
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(tm(store.t("settingsSsoOidcAuthUrlLabel"), 12.5, P::ink2()))
                    .child(oarchat_ui::oarchat_input(
                        "sso-oidc-auth-url",
                        store.sso_oidc_auth_url,
                        "https://accounts.example.com/oauth2/authorize",
                        vp,
                        false,
                    )),
            )
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(tm(store.t("settingsSsoOidcTokenUrlLabel"), 12.5, P::ink2()))
                    .child(oarchat_ui::oarchat_input(
                        "sso-oidc-token-url",
                        store.sso_oidc_token_url,
                        "https://accounts.example.com/oauth2/token",
                        vp,
                        false,
                    )),
            )
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(tm(store.t("settingsSsoOidcJwksUriLabel"), 12.5, P::ink2()))
                    .child(oarchat_ui::oarchat_input(
                        "sso-oidc-jwks-uri",
                        store.sso_oidc_jwks_uri,
                        "https://accounts.example.com/.well-known/jwks.json",
                        vp,
                        false,
                    )),
            )
    };

    let wl_hide_row = ui_pressable("sso-wl-hide-brand-toggle", move || {
        store
            .sso_wl_hide_brand
            .set(!store.sso_wl_hide_brand.get_untracked());
    })
    .w_full()
    .min_h(px(if touch { 44.0 } else { 36.0 }))
    .flex_row()
    .items_center()
    .justify_between()
    .child(
        tm(
            store.t("settingsSsoWhiteLabelHideBrandLabel"),
            13.0,
            P::ink2(),
        )
        .line_height(px(19.0)),
    )
    .child(oarchat_switch_visual(
        "sso-wl-hide-brand-switch",
        store.sso_wl_hide_brand,
    ));

    let white_label_box = ui_col(8.0)
        .test_id("sso-white-label-section")
        .w_full()
        .p(px(12.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(tsb(store.t("settingsSsoWhiteLabelTitle"), 13.0, P::ink()).line_height(px(18.0)))
        .child(oarchat_ui::oarchat_input(
            "sso-wl-title-input",
            store.sso_wl_title,
            store.t("settingsSsoWhiteLabelNameLabel"),
            vp,
            false,
        ))
        .child(oarchat_ui::oarchat_input(
            "sso-wl-sub-input",
            store.sso_wl_subtitle,
            store.t("settingsSsoWhiteLabelSubLabel"),
            vp,
            false,
        ))
        .child(wl_hide_row);

    let overlay_open = store.overlay.get().is_some();
    let save_sso_btn = oarchat_button(
        "sso-save-btn",
        store.t("settingsSsoSaveBtn"),
        if overlay_open {
            BVar::Secondary
        } else {
            BVar::Primary
        },
        ViewportProfile {
            is_touch: touch,
            ..vp
        },
        move || live_api_ext::save_workspace_sso(store),
    );

    // SCIM 2.0 Provisioning sub-section
    let scim_base = format!("{}/scim/v2", store.api_base_url.get().trim_end_matches('/'));
    let scim_tokens = store.scim_tokens.get();
    let scim_create_btn = oarchat_action_button(
        "scim-create-token-btn",
        Some(I::KeyRound),
        store.t("settingsScimCreateTokenBtn"),
        BVar::Secondary,
        ViewportProfile {
            is_touch: touch,
            ..vp
        },
        true,
        false,
        false,
        move || {
            let nm = store.scim_token_name_input.get_untracked();
            live_api_ext::create_scim_token(store, nm);
        },
    );
    let mut scim_box = ui_col(10.0)
        .test_id("workspace-scim-section")
        .w_full()
        .pt(px(12.0))
        .child(ui_divider())
        .child(
            ui_col(3.0)
                .w_full()
                .child(
                    tsb(store.t("settingsScimSectionTitle"), 14.0, P::ink()).line_height(px(20.0)),
                )
                .child(
                    tc(store.t("settingsScimSectionSub"), 12.5, P::ink3()).line_height(px(18.0)),
                ),
        )
        .child(
            ui_col(4.0)
                .w_full()
                .child(tm(store.t("settingsScimEndpointLabel"), 12.0, P::ink3()))
                .child(
                    view()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(tmono(scim_base, 12.0, P::ink2()).truncate()),
                ),
        )
        .child(
            ui_row(8.0)
                .w_full()
                .flex_wrap()
                .items_center()
                .child(
                    view()
                        .flex_1()
                        .min_w(px(180.0))
                        .child(oarchat_ui::oarchat_input(
                            "scim-token-name-input",
                            store.scim_token_name_input,
                            store.t("settingsScimTokenNamePlaceholder"),
                            vp,
                            false,
                        )),
                )
                .child(scim_create_btn),
        );
    if let Some(created_tok) = store.scim_last_created_token.get() {
        let tok_cp = created_tok.clone();
        scim_box = scim_box.child(
            ui_col(8.0)
                .test_id("scim-created-token-banner")
                .w_full()
                .p(px(10.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::selection_border())
                .child(tmono(created_tok, 12.0, P::accent()).line_height(px(17.0)))
                .child(
                    ui_row(8.0).w_full().justify_end().child(
                        surf_btn(
                            "scim-copy-created-token",
                            if touch { 44.0 } else { 30.0 },
                            10.0,
                            R::SM,
                            move || {
                                copy_clip(store, tok_cp.clone(), "settingsScimTokenCopiedToast");
                            },
                        )
                        .child(tm(
                            store.t("copyShortLabel"),
                            12.0,
                            P::ink(),
                        )),
                    ),
                ),
        );
    }
    for tok in scim_tokens {
        let tid = tok.id;
        let tok_name = tok.name.clone();
        scim_box = scim_box.child(
            ui_row(8.0)
                .w_full()
                .p(px(10.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .items_center()
                .justify_between()
                .child(
                    ui_col(2.0)
                        .child(tm(tok.name, 13.0, P::ink()).line_height(px(18.0)))
                        .child(tmono(format!("{}...", tok.token_prefix), 11.5, P::ink3())),
                )
                .child(
                    surf_btn(
                        &format!("scim-revoke-{tid}"),
                        if touch { 44.0 } else { 30.0 },
                        10.0,
                        R::SM,
                        move || {
                            store.overlay.set(Some(Ov::ConfirmRevokeScimToken {
                                token_id: tid,
                                name: tok_name.clone(),
                            }));
                        },
                    )
                    .child(tm(
                        store.t("settingsGuestRevokeBtn"),
                        12.0,
                        P::red(),
                    )),
                ),
        );
    }

    card_box()
        .test_id("workspace-sso-scim-section")
        .p(px(16.0))
        .gap(px(12.0))
        .child(
            ui_col(4.0)
                .w_full()
                .child(
                    tsb(store.t("settingsSsoSectionTitle"), 15.0, P::ink()).line_height(px(21.0)),
                )
                .child(tc(store.t("settingsSsoSectionSub"), 12.5, P::ink3()).line_height(px(18.0))),
        )
        .child(proto_tabs)
        .child(enabled_row)
        .child(enforce_row)
        .child(domains_field)
        .child(dns_verify_box)
        .child(proto_fields)
        .child(white_label_box)
        .child(ui_row(8.0).w_full().justify_end().child(save_sso_btn))
        .child(scim_box)
}

pub(crate) fn overlay_rename_workspace(store: ClientStore, vp: ViewportProfile) -> View {
    let touch = vp.is_touch || vp.is_compact_overlay();
    let compact = vp.is_compact_overlay();
    let wid = store.active_workspace_id.get_untracked();
    let (cur_name, ws_slug) = store.workspaces.with_untracked(|ws| {
        ws.iter()
            .find(|w| w.id == wid)
            .map(|w| (w.name.clone(), w.slug.clone()))
            .unwrap_or_default()
    });
    let composing = signal(false);
    let iref = element_ref();

    let close = move || {
        if !store.rename_workspace_busy.get_untracked() {
            store.overlay.set(None);
        }
    };
    let submit = move || {
        if !store.rename_workspace_busy.get_untracked() {
            iref.commit_composition();
            composing.set(false);
            let raw = store.rename_workspace_input.get_untracked();
            live_api::rename_live_workspace(store, raw);
        }
    };

    // Live workspace identity preview card
    let preview_name_fallback = cur_name.clone();
    let preview_slug = ws_slug;
    let preview_card = dynamic(move || {
        let raw = store.rename_workspace_input.get();
        let norm = crate::state::normalize_workspace_name_input(&raw);
        let is_empty = norm.is_empty();
        let display = if is_empty {
            preview_name_fallback.clone()
        } else {
            norm
        };
        let badge = workspace_monogram_badge(&display, 40.0, false);
        let txt_col = ui_col(2.0)
            .flex_1()
            .min_w(px(0.0))
            .child(
                tsb(display, 14.0, if is_empty { P::ink3() } else { P::ink() })
                    .line_height(px(20.0))
                    .truncate(),
            )
            .child(
                tc(preview_slug.clone(), 11.5, P::ink3())
                    .font_family(F::MONO)
                    .line_height(px(16.0))
                    .truncate(),
            );
        ui_row(12.0)
            .test_id("workspace-rename-preview")
            .w_full()
            .p(px(12.0))
            .rounded(px(R::MD))
            .bg(P::well())
            .border_1()
            .border_color(P::line())
            .child(badge)
            .child(txt_col)
    });

    // Live character counter (0 / 60)
    let counter = dynamic(move || {
        let count =
            crate::state::normalize_workspace_name_input(&store.rename_workspace_input.get())
                .chars()
                .count();
        let over = count > crate::state::MAX_WORKSPACE_NAME_LEN;
        tc(
            format!("{count} / {}", crate::state::MAX_WORKSPACE_NAME_LEN),
            11.0,
            if over { P::red() } else { P::ink3() },
        )
        .test_id("workspace-rename-counter")
        .tabular_nums()
    });
    // Input box with leading workspace icon + clear button (never remounted on error/busy toggle)
    let clear_sz = if touch { 44.0 } else { 32.0 };
    let rk = iref;
    let inp = input()
        .element_ref(&iref)
        .test_id("rename-workspace-input")
        .flex_1()
        .min_w(px(0.0))
        .value(move || store.rename_workspace_input.get())
        .placeholder(store.tr("settingsWorkspaceRenameFieldHint"))
        .disabled(move || store.rename_workspace_busy.get())
        .text_size(px(if touch {
            T::BODY_MOBILE
        } else {
            T::BODY_DESKTOP
        }))
        .text_color(P::ink())
        .on_composition_change(move |c: &Composition| composing.set(c.composing))
        .on_change(move |v: &str| {
            store.rename_workspace_input.set(v.to_string());
            if store.rename_workspace_error.with_untracked(Option::is_some) {
                store.rename_workspace_error.set(None);
            }
        })
        .on_key_down(move |ev: &KeyEvent| {
            if (ev.key == "Enter" || ev.key == "Return") && !ev.modifiers.shift && !composing.get()
            {
                rk.commit_composition();
                composing.set(false);
                submit();
            }
        });
    let clear_btn = dynamic(move || {
        if store.rename_workspace_busy.get() || store.rename_workspace_input.with(String::is_empty)
        {
            return view();
        }
        center_v(with_icon_btn_feedback(
            ui_pressable("workspace-rename-clear", move || {
                store.rename_workspace_input.set(String::new());
                store.rename_workspace_error.set(None);
            })
            .flex_shrink_0()
            .w(px(clear_sz))
            .h(px(clear_sz))
            .rounded(px(R::SM)),
            touch,
        ))
        .tooltip(oarchat_tooltip(store.t("close")))
        .child(tide_icon(I::Close, 14.0, P::ink3()))
    });
    let input_box = ui_row(8.0)
        .w_full()
        .min_h(px(if touch { 44.0 } else { 40.0 }))
        .pl(px(12.0))
        .pr(px(4.0))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(move || {
            if store.rename_workspace_error.with(Option::is_some) {
                P::red()
            } else {
                P::line_strong()
            }
        })
        .focus_within(|s| s.border_color(P::accent()))
        .child(
            view()
                .flex_shrink_0()
                .child(tide_icon(I::Building, 16.0, P::ink3())),
        )
        .child(inp)
        .child(clear_btn);

    let field = oarchat_dialog_field(
        store.tr("settingsWorkspaceRenameFieldLabel"),
        Some(counter),
        input_box,
    );

    let sync_note = view()
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(8.0))
        .child(
            view()
                .flex_shrink_0()
                .pt(px(2.0))
                .child(tide_icon(I::Info, 14.0, P::ink3())),
        )
        .child(
            tc(store.tr("settingsWorkspaceRenameSyncNote"), 12.0, P::ink3())
                .flex_1()
                .min_w(px(0.0))
                .line_height(px(17.0)),
        );

    let err_banner = dynamic(move || {
        store.rename_workspace_error.get().map_or_else(view, |err| {
            oarchat_dialog_banner("workspace-rename-error", err, BTone::Error)
        })
    });

    let body = ui_col(12.0)
        .w_full()
        .child(preview_card)
        .child(field)
        .child(sync_note)
        .child(err_banner);

    let cancel_b = dynamic(move || {
        oarchat_action_button(
            "rename-ws-cancel",
            None,
            store.t("cancel"),
            BVar::Secondary,
            vp,
            !store.rename_workspace_busy.get(),
            compact,
            false,
            close,
        )
    });
    let cur_name_cmp = cur_name;
    let save_b = dynamic(move || {
        let raw = store.rename_workspace_input.get();
        let is_busy = store.rename_workspace_busy.get();
        let unchanged = crate::state::normalize_workspace_name_input(&raw) == cur_name_cmp;
        oarchat_action_button(
            "rename-ws-confirm",
            None,
            store.t("save"),
            BVar::Primary,
            vp,
            !is_busy && !unchanged,
            compact,
            false,
            submit,
        )
    });
    let footer = if compact {
        ui_row(8.0)
            .w_full()
            .child(view().flex_1().min_w(px(0.0)).child(cancel_b))
            .child(view().flex_1().min_w(px(0.0)).child(save_b))
    } else {
        ui_row(8.0).child(cancel_b).child(save_b)
    };

    let sub =
        tc(store.tr("settingsWorkspaceRenameSubtitle"), 12.5, P::ink3()).line_height(px(18.0));
    oarchat_rich_dialog(
        "dialog-workspace-rename",
        Some((I::Edit, ITone::Neutral)),
        store.tr("settingsWorkspaceRenameTitle"),
        Some(sub.into_element()),
        448.0,
        vp,
        true,
        close,
        body,
        None,
        footer,
    )
}

pub(crate) fn render_siem_tokens_card(store: ClientStore, narrow: bool) -> View {
    view().w_full().child(dynamic(move || {
        // Gate SIEM card strictly to workspace Owners & Admins (#26).
        if !matches!(my_ws_role(store).as_str(), "owner" | "admin") {
            return view();
        }
        let vp = store.viewport.get_untracked();
        let tokens = store.siem_tokens.get();
        let ws_id = store.active_workspace_id.get_untracked();
        let base_url = store.api_base_url.get_untracked();
        let pull_cmd = build_siem_stream_curl_command(&base_url, ws_id, "<TOKEN>");
        let head_l = ui_row(8.0)
            .flex_wrap()
            .flex_1()
            .min_w(px(0.0))
            .child(tide_icon(I::Shield, 15.0, P::ink2()))
            .child(tsb(store.t("siemCardTitle"), T::SUBHEAD, P::ink()))
            .child(pill_tag(store.t("siemMetaBadge"), 7.0, 2.0));
        let create_h = [32.0, 44.0][(narrow || vp.is_touch) as usize];
        let create_b = surf_btn("siem-create-token-btn", create_h, 12.0, R::SM, move || {
            store.new_siem_token_name_input.set(String::new());
            store.overlay.set(Some(Ov::CreateSiemToken));
        })
        .flex_shrink_0()
        .child(tm(store.t("siemCreateBtn"), T::CAPTION, P::ink()));
        let mut card = card_box().child(between_row(16.0, 12.0, head_l, create_b).gap(px(16.0)));
        if tokens.is_empty() {
            card = card
                .child(ui_divider())
                .child(view().px(px(16.0)).py(px(12.0)).child(tc(
                    store.t("siemEmptyHint"),
                    T::CAPTION,
                    P::ink3(),
                )));
        } else {
            for t in tokens {
                let tid = t.id;
                let tname = t.name.clone();
                let cmd_c = pull_cmd.clone();
                let l = ui_row(8.0)
                    .flex_wrap()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tm(t.name, T::SUBHEAD, P::ink()))
                    .child(pill_tag(t.token_prefix, 7.0, 2.0));
                let cp_h = [30.0, 44.0][(narrow || vp.is_touch) as usize];
                let cp_b = surf_btn(
                    &format!("siem-copy-cmd-{tid}"),
                    cp_h,
                    10.0,
                    R::SM,
                    move || {
                        copy_clip(store, cmd_c.clone(), "siemCopiedCmdToast");
                    },
                )
                .child(tm(store.t("siemCopyCmdBtn"), T::CAPTION, P::ink()));
                let rv_b = oarchat_button(
                    &format!("siem-revoke-btn-{tid}"),
                    store.t("siemRevokeBtn"),
                    BVar::DangerSoft,
                    vp,
                    move || {
                        store.overlay.set(Some(Ov::ConfirmRevokeSiemToken {
                            token_id: tid,
                            name: tname.clone(),
                        }));
                    },
                );
                let row = if narrow {
                    let acts = ui_row(8.0).w_full().flex_wrap().child(cp_b).child(rv_b);
                    ui_col(10.0)
                        .w_full()
                        .px(px(16.0))
                        .py(px(12.0))
                        .child(l)
                        .child(acts)
                } else {
                    let acts = ui_row(8.0).flex_shrink_0().child(cp_b).child(rv_b);
                    between_row(16.0, 10.0, l, acts).gap(px(16.0))
                };
                card = card.child(ui_divider()).child(row);
            }
        }
        card
    }))
}
