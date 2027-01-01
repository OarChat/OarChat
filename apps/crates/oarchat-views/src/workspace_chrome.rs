//! Shared workspace navigation & conversation chrome views used by both the
//! Desktop Floating Island shell (`shells/desktop_island.rs`) and Mobile Hub
//! shell (`shells/mobile_hub.rs`), preserving `>= 92%` shared code and 1:1 parity.

use crate::composer::message_composer;
use crate::message_stream::message_stream;
use crate::panels::right_inspector_panel;
use crate::state::{
    ActiveOverlay as Ov, ChannelItem, ClientStore, ConnectionUiState, MemberItem,
    MessageDensity as MD, MobileMessagesSegment as MMSeg, RailView as RV, RightPanel as RP,
    SettingsSection as SSec, SidebarDragPayload as DragP, SidebarDropTarget as DropT,
    ThemePreference as TP, WorkspaceAppDescriptor, WorkspaceAppId, WorkspaceItem, reactive_avatar,
    reactive_user_avatar,
};
use crate::{
    icon_btn_press_wash, row_hover_wash, row_press_wash, with_icon_btn_feedback,
    with_icon_btn_feedback_store, with_row_press_feedback, with_sheet_row_feedback,
};
use nsh_core::ScrollbarSetting;
use nsh_core::element::ElementRef;
use nsh_core::prelude::*;
use nsh_core::{AuxClickButton, CanDrop, DragEvent, DragValue, Haptic, PointerEvents};
use oarchat_theme::{OpsToastTone, TideMotion as M, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, K_COMPACT_VERTICAL_FADE_PT, K_MOBILE_TOP_BAR_HEIGHT, K_VERTICAL_FEED_FADE_PT,
    OarChatButtonVariant as BVar, OarChatScrollExt, SheetBadgeTone, SheetHeader, SheetRow,
    TideAdaptivePalette as P, TideIcon as I, ViewportProfile, WindowControlsSide,
    bottom_scrollbar_inset, enter_modal_sheet, enter_popover, fade_backdrop,
    mobile_avatar_stack_views, oarchat_badge, oarchat_bottom_sheet_overlay, oarchat_button,
    oarchat_confirm_dialog, oarchat_loading_spinner, oarchat_tooltip, tide_avatar,
    tide_avatar_status_recoverable, tide_icon, ui_col, ui_divider, ui_eyebrow, ui_heading,
    ui_pressable, ui_row, ui_txt, vertical_feed_fade,
};
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq)]
struct ChStub {
    id: uuid::Uuid,
    name: String,
    kind: String,
}

#[derive(Clone, PartialEq, Eq)]
struct CatStub {
    id: uuid::Uuid,
    display_name: String,
    collapsed: bool,
    is_default_channels: bool,
    is_custom: bool,
    channels: Vec<ChStub>,
}

#[derive(Clone, PartialEq, Eq)]
struct SidebarStruct {
    compact: bool,
    is_touch: bool,
    sections: Vec<CatStub>,
    direct_cat_id: uuid::Uuid,
    direct_title: String,
    dms_open: bool,
    dms: Vec<ChStub>,
}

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
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .text_color(c)
}
fn trunc_f(t: Text) -> Text {
    t.flex_1().min_w(px(0.0)).truncate()
}
fn center_v(v: View) -> View {
    v.items_center().justify_center()
}
fn flex_min0(v: View) -> View {
    v.flex_1().min_w(px(0.0)).overflow_hidden()
}
fn shrink_el(c: impl IntoElement) -> View {
    view().flex_shrink_0().child(c)
}
fn with_tip(v: View, st: ClientStore, k: &'static str) -> View {
    v.tooltip(oarchat_tooltip(move || SharedString::from(st.tr(k))))
}
fn fmt_cap99(n: usize) -> String {
    match n > 99 {
        true => "99+".into(),
        false => n.to_string(),
    }
}
enum DmPeerLookup<'a> {
    Resolved(&'a crate::state::ChannelParticipantItem),
    GroupDm,
    NoParticipantMetadata,
}

fn classify_dm_peer<'a>(
    ch: &'a crate::state::ChannelItem,
    me_id: Option<uuid::Uuid>,
    me_name: &str,
) -> DmPeerLookup<'a> {
    if ch.is_group_direct() {
        return DmPeerLookup::GroupDm;
    }
    if ch.participants.is_empty() {
        return DmPeerLookup::NoParticipantMetadata;
    }
    let mut single: Option<&'a crate::state::ChannelParticipantItem> = None;
    let mut non_self_count = 0usize;
    for p in &ch.participants {
        if !is_self_user(me_id, me_name, p.id, &p.display_name) {
            non_self_count += 1;
            if non_self_count == 1 {
                single = Some(p);
            } else {
                return DmPeerLookup::GroupDm;
            }
        }
    }
    if let Some(peer) = single {
        DmPeerLookup::Resolved(peer)
    } else if let Some(first) = ch.participants.first() {
        // Self-DM (only participant is self).
        DmPeerLookup::Resolved(first)
    } else {
        DmPeerLookup::NoParticipantMetadata
    }
}

pub(crate) fn dm_peer_of(
    st: ClientStore,
    cid: uuid::Uuid,
    is_dm: bool,
    nm: &str,
) -> Option<Arc<MemberItem>> {
    if !is_dm {
        return None;
    }
    let me_id = st.current_user_id.get();
    let me_name = st.current_user_name.get();
    // Resolve 1:1 DM peers by stable participant user_id first so another member who
    // renames themselves to a colleague's display name cannot spoof that colleague's
    // avatar, title, status, or profile card (F-7a71496f0f).
    enum OwnedPeerLookup {
        Resolved(crate::state::ChannelParticipantItem),
        GroupDm,
        NoParticipantMetadata,
    }
    let lookup = st.channels.with(|chs| {
        let Some(ch) = chs.iter().find(|c| c.id == cid) else {
            return OwnedPeerLookup::NoParticipantMetadata;
        };
        match classify_dm_peer(ch, me_id, &me_name) {
            DmPeerLookup::GroupDm => OwnedPeerLookup::GroupDm,
            DmPeerLookup::Resolved(p) => OwnedPeerLookup::Resolved(p.clone()),
            DmPeerLookup::NoParticipantMetadata => OwnedPeerLookup::NoParticipantMetadata,
        }
    });
    match lookup {
        OwnedPeerLookup::GroupDm => None,
        OwnedPeerLookup::Resolved(peer) => st
            .member_index_memo
            .with(|ix| ix.by_id(peer.id).cloned())
            .or_else(|| {
                Some(Arc::new(MemberItem {
                    id: peer.id,
                    display_name: peer.display_name,
                    email: String::new(),
                    role: "member".into(),
                    title: peer.title.unwrap_or_default(),
                    status_emoji: peer.status_emoji,
                    status_text: peer.status_text,
                    status_expires_at: peer.status_expires_at,
                    avatar_url: peer.avatar_url,
                    online: peer.online,
                    last_active: String::new(),
                    last_active_at: None,
                    deactivated: false,
                }))
            }),
        OwnedPeerLookup::NoParticipantMetadata => {
            st.member_index_memo.with(|ix| ix.by_name(nm).cloned())
        }
    }
}
fn active_ws_name(st: ClientStore) -> String {
    st.active_workspace()
        .map_or_else(|| st.tr("workspaceFallbackName"), |w| w.name)
}
fn ws_role_label(st: ClientStore, role: &str) -> String {
    match role.trim().to_ascii_lowercase().as_str() {
        "owner" => st.tr("roleOwner"),
        "admin" => st.tr("roleAdmin"),
        "guest" => st.tr("settingsRoleGuest"),
        _ => st.tr("member"),
    }
}
fn ws_effective_member_count(st: ClientStore, ws: &WorkspaceItem, active_id: uuid::Uuid) -> u32 {
    if ws.member_count > 0 {
        ws.member_count
    } else if ws.id == active_id {
        st.members.with(|m| m.len() as u32)
    } else {
        0
    }
}
fn ws_meta_line(st: ClientStore, member_count: u32, slug: &str) -> String {
    let members = (member_count > 0).then(|| {
        oarchat_i18n::t_plural(
            st.locale.get(),
            "wsMenuMembersCount",
            member_count as i64,
            &[],
        )
    });
    match (members, slug.trim().is_empty()) {
        (Some(m), false) => format!("{m} · {}", slug.trim()),
        (Some(m), true) => m,
        (None, false) => slug.trim().to_string(),
        (None, true) => String::new(),
    }
}
fn user_status_text(st: ClientStore) -> String {
    let f = st.focus_mode.get();
    if f.active {
        if let Some(until) = f.until {
            let hm = oarchat_core::FocusModeState::format_until_hm(until);
            return st.tr_args("settingsNotificationsFocusStatus", &[("time", &hm)]);
        }
        return st.tr("statusFocusing");
    }
    if let Some((em, tx, _)) = st.active_user_status() {
        return match (em.is_empty(), tx.is_empty()) {
            (false, false) => format!("{em} {tx}"),
            (false, true) => em,
            _ => tx,
        };
    }
    match st.connection_ui_state() {
        ConnectionUiState::Online | ConnectionUiState::ConnectingQuiet => st.tr("online"),
        ConnectionUiState::ConnectingVisible => st.tr("statusConnectingEllipsis"),
        ConnectionUiState::SyncingVisible => st.tr("statusSyncing"),
        ConnectionUiState::Offline => st.tr("offline"),
    }
}

/// Shared Quiet Precision inline connection status pill (Scheme A: preserve title, 0px layout shift).
/// Hidden during `Online` and `ConnectingQuiet` so normal launches and quick reconnects never flicker.
pub(crate) fn render_header_connection_pill(
    store: ClientStore,
    test_id: &'static str,
    desktop_toolbar: bool,
) -> View {
    view().flex_shrink_0().child(when(
        move || {
            matches!(
                store.connection_ui_state(),
                ConnectionUiState::ConnectingVisible
                    | ConnectionUiState::SyncingVisible
                    | ConnectionUiState::Offline
            )
        },
        move || {
            dynamic(move || {
                let _loc = store.locale.get();
                let conn = store.connection_ui_state();
                let rm = store.reduce_motion_memo.get();
                match conn {
                    ConnectionUiState::ConnectingVisible => {
                        let mut pill = ui_row(5.0)
                            .test_id(test_id)
                            .flex_shrink_0()
                            .h(px(24.0))
                            .px(px(8.5))
                            .rounded(px(R::FULL))
                            .bg(if desktop_toolbar {
                                P::subtle()
                            } else {
                                P::surface()
                            })
                            .border_1()
                            .border_color(P::line())
                            .child(oarchat_loading_spinner(
                                12.0,
                                P::ink2(),
                                P::line_strong(),
                                rm,
                            ))
                            .child(
                                ui_txt(
                                    store.t("statusConnectingEllipsis"),
                                    T::MICRO,
                                    FontWeight::MEDIUM,
                                    P::ink2(),
                                )
                                .line_height(px(14.0)),
                            );
                        if desktop_toolbar {
                            pill = pill.mr(px(4.0));
                        }
                        pill
                    }
                    ConnectionUiState::SyncingVisible => {
                        let mut pill = ui_row(5.0)
                            .test_id(test_id)
                            .flex_shrink_0()
                            .h(px(24.0))
                            .px(px(8.5))
                            .rounded(px(R::FULL))
                            .bg(P::accent_soft())
                            .border_1()
                            .border_color(P::accent_border())
                            .child(oarchat_loading_spinner(
                                12.0,
                                P::accent(),
                                P::accent_border(),
                                rm,
                            ))
                            .child(
                                ui_txt(
                                    store.t("statusSyncing"),
                                    T::MICRO,
                                    FontWeight::MEDIUM,
                                    P::accent(),
                                )
                                .line_height(px(14.0)),
                            );
                        if desktop_toolbar {
                            pill = pill.mr(px(4.0));
                        }
                        pill
                    }
                    ConnectionUiState::Offline => {
                        let dot = view()
                            .flex_shrink_0()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(R::FULL))
                            .bg(P::amber());
                        let visual_pill = ui_row(5.0)
                            .flex_shrink_0()
                            .h(px(24.0))
                            .px(px(8.5))
                            .rounded(px(R::FULL))
                            .bg(P::amber_soft())
                            .border_1()
                            .border_color(P::amber_border())
                            .child(dot)
                            .child(
                                ui_txt(
                                    store.t("statusOfflineRetryShort"),
                                    T::MICRO,
                                    FontWeight::MEDIUM,
                                    P::amber_text(),
                                )
                                .line_height(px(14.0)),
                            );
                        if desktop_toolbar {
                            ui_pressable(test_id, move || {
                                store.trigger_haptic(Haptic::Selection);
                                crate::live_api::trigger_manual_reconnect(store);
                            })
                            .flex_shrink_0()
                            .mr(px(4.0))
                            .rounded(px(R::FULL))
                            .hover(|s| s.opacity(0.90))
                            .active(|s| s.opacity(0.80))
                            .tooltip(oarchat_tooltip(store.t("statusReconnectTooltip")))
                            .child(visual_pill)
                        } else {
                            center_v(
                                ui_pressable(test_id, move || {
                                    store.trigger_haptic(Haptic::Selection);
                                    crate::live_api::trigger_manual_reconnect(store);
                                })
                                .flex_shrink_0()
                                .min_h(px(44.0))
                                .rounded(px(R::FULL))
                                .active(|s| s.opacity(0.80)),
                            )
                            .child(visual_pill)
                        }
                    }
                    ConnectionUiState::Online | ConnectionUiState::ConnectingQuiet => view(),
                }
            })
        },
    ))
}

/// Shared Quiet Precision inline subtitle connection indicator for 2-line mobile headers
/// (Channel Chat subtitle & Home Hub workspace subtitle), keeping the title untouched.
/// Pass `interactive = false` when hosted inside an already-pressable 44pt header title block
/// (such as Mobile Channel Chat) so there are zero nested pressables.
fn render_inline_connection_subtitle(
    store: ClientStore,
    test_id: &'static str,
    font_size: f32,
    line_h: f32,
    sync_key: &'static str,
    interactive: bool,
) -> View {
    let conn = store.connection_ui_state();
    let rm = store.reduce_motion_memo.get();
    match conn {
        ConnectionUiState::ConnectingVisible => ui_row(5.0)
            .test_id(test_id)
            .w_full()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(oarchat_loading_spinner(
                11.5,
                P::ink2(),
                P::line_strong(),
                rm,
            ))
            .child(
                ui_txt(
                    store.t("statusConnectingEllipsis"),
                    font_size,
                    FontWeight::MEDIUM,
                    P::ink2(),
                )
                .flex_1()
                .min_w(px(0.0))
                .line_height(px(line_h))
                .truncate(),
            ),
        ConnectionUiState::SyncingVisible => ui_row(5.0)
            .test_id(test_id)
            .w_full()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(oarchat_loading_spinner(
                11.5,
                P::accent(),
                P::accent_border(),
                rm,
            ))
            .child(
                ui_txt(
                    store.t(sync_key),
                    font_size,
                    FontWeight::MEDIUM,
                    P::accent(),
                )
                .flex_1()
                .min_w(px(0.0))
                .line_height(px(line_h))
                .truncate(),
            ),
        ConnectionUiState::Offline => {
            let dot = view()
                .flex_shrink_0()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(R::FULL))
                .bg(P::amber());
            let lbl = ui_txt(
                store.t("statusOfflineRetry"),
                font_size,
                FontWeight::MEDIUM,
                P::amber_text(),
            )
            .flex_1()
            .min_w(px(0.0))
            .line_height(px(line_h))
            .truncate();
            if interactive {
                ui_pressable(test_id, move || {
                    store.trigger_haptic(Haptic::Selection);
                    crate::live_api::trigger_manual_reconnect(store);
                })
                .w_full()
                .min_w(px(0.0))
                .py(px(2.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .active(|s| s.opacity(0.75))
                .child(dot)
                .child(lbl)
            } else {
                ui_row(5.0)
                    .test_id(test_id)
                    .w_full()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(dot)
                    .child(lbl)
            }
        }
        ConnectionUiState::Online | ConnectionUiState::ConnectingQuiet => view(),
    }
}

fn focus_status_label(st: ClientStore, until: Option<chrono::DateTime<chrono::Utc>>) -> String {
    if let Some(dt) = until {
        let hm = oarchat_core::FocusModeState::format_until_hm(dt);
        st.tr_args("settingsNotificationsFocusStatus", &[("time", &hm)])
    } else {
        st.tr("statusFocusing")
    }
}

fn desktop_user_menu_overlay(store: ClientStore, anchor: &ElementRef, align: Align) -> Overlay {
    let close = move || store.user_menu_source.set(0);
    let active_status = store.active_user_status();
    let status_lbl = match active_status {
        Some((em, tx, _)) => {
            let combined = match (em.is_empty(), tx.is_empty()) {
                (false, false) => format!("{em} {tx}"),
                (false, true) => em,
                _ => tx,
            };
            format!("{} ({combined})", store.tr("settingsAccountStatusSet"))
        }
        None => store.tr("settingsAccountStatusSet"),
    };
    let focus_active = store.focus_mode.get_untracked().active;

    let mk = move |id: &str, ic: I, lbl: String, danger: bool, cb: Box<dyn Fn()>| {
        let (fg, icc) = if danger {
            (P::red(), P::red())
        } else {
            (P::ink(), P::ink2())
        };
        let row = ui_pressable(id, move || {
            close();
            cb();
        })
        .w_full()
        .min_h(px(34.0))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(R::XS));
        with_sheet_row_feedback(row, false, false, danger)
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(tide_icon(ic, 14.5, icc))
            .child(tm(lbl, 13.0, fg).truncate())
    };

    let mut col = ui_col(2.0)
        .w_full()
        .child(mk(
            "user-menu-status",
            I::Smile,
            status_lbl,
            false,
            Box::new(move || store.open_custom_status_editor()),
        ))
        .child(mk(
            "user-menu-avatar",
            I::Camera,
            store.tr("settingsAccountChangeAvatar"),
            false,
            Box::new(move || store.open_avatar_picker()),
        ))
        .child(view().w_full().py(px(3.0)).child(ui_divider()))
        .child(mk(
            "user-menu-focus-30m",
            I::Moon,
            store.tr("settingsNotificationsFocusPause30m"),
            false,
            Box::new(move || store.set_focus_duration_mins(30)),
        ))
        .child(mk(
            "user-menu-focus-1h",
            I::Moon,
            store.tr("settingsNotificationsFocusPause1h"),
            false,
            Box::new(move || store.set_focus_duration_mins(60)),
        ))
        .child(mk(
            "user-menu-focus-2h",
            I::Moon,
            store.tr("settingsNotificationsFocusPause2h"),
            false,
            Box::new(move || store.set_focus_duration_mins(120)),
        ))
        .child(mk(
            "user-menu-focus-tomorrow",
            I::Clock,
            store.tr("settingsNotificationsFocusUntilTomorrow"),
            false,
            Box::new(move || store.set_focus_until_tomorrow()),
        ));

    if focus_active {
        col = col.child(mk(
            "user-menu-focus-end",
            I::Sun,
            store.tr("settingsNotificationsFocusEnd"),
            false,
            Box::new(move || store.clear_focus()),
        ));
    }

    col = col
        .child(view().w_full().py(px(3.0)).child(ui_divider()))
        .child(mk(
            "user-menu-settings",
            I::Settings,
            store.tr("settings"),
            false,
            Box::new(move || {
                batch(|| {
                    store.workspace_menu_open.set(false);
                    store.open_settings_index();
                });
            }),
        ))
        .child(view().w_full().py(px(3.0)).child(ui_divider()))
        .child(mk(
            "user-menu-logout",
            I::LogOut,
            store.tr("logoutTooltip"),
            true,
            Box::new(move || store.overlay.set(Some(Ov::ConfirmSignOut))),
        ));

    let menu = view()
        .test_id("desktop-user-menu")
        .w(px(224.0))
        .p(px(5.0))
        .rounded(px(R::MD))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::menu_border())
        .shadow_lg()
        .flex_col()
        .on_press(|_: &()| {})
        .child(
            scroll()
                .w_full()
                .max_h(px(360.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(col),
        );

    overlay()
        .anchor(anchor)
        .placement(Placement::Top)
        .align(align)
        .offset(Points(6.0))
        .margin(Points(8.0))
        .on_press_outside(move |_: &Point<Points>| close())
        .on_cancel(move |_: &()| {
            store.mark_escape_consumed();
            close();
        })
        .child(menu)
}
fn first_upper(s: &str, fb: &'static str) -> String {
    s.chars()
        .next()
        .map_or_else(|| fb.to_string(), |c| c.to_uppercase().to_string())
}

fn mobile_circle_btn(id: &str, ic: I, isz: f32, cb: impl Fn() + 'static) -> View {
    let b = ui_pressable(id, cb).flex_shrink_0().w(px(44.0)).h(px(44.0));
    let b = b.rounded(px(R::FULL)).bg(P::surface()).border_1();
    let b = b.border_color(P::line()).active(|s| s.opacity(0.82));
    let b = b.hover(|s| s.bg(P::subtle()).border_color(P::line_strong()));
    center_v(b).child(tide_icon(ic, isz, P::ink()))
}

fn collect_regular_sections(store: ClientStore) -> Vec<CatStub> {
    store
        .resolved_regular_channel_stubs()
        .into_iter()
        .map(|(cat, chs)| CatStub {
            id: cat.id,
            display_name: cat.display_name(store),
            collapsed: cat.collapsed,
            is_default_channels: cat.is_default_channels(),
            is_custom: cat.is_custom(),
            channels: chs
                .into_iter()
                .map(|(id, name, kind)| ChStub { id, name, kind })
                .collect(),
        })
        .collect()
}

fn anchored_end_popover(
    store: ClientStore,
    anchor: &ElementRef,
    open: Signal<bool>,
    tid: &str,
    w: f32,
    rm: bool,
    body: View,
) -> Overlay {
    let m = ui_col(2.0).test_id(tid).w(px(w)).p(px(5.0));
    let m = m.rounded(px(12.0)).bg(P::menu_surface()).border_1();
    let m = enter_popover(
        m.shadow_md().border_color(P::menu_border()).child(
            scroll()
                .w_full()
                .max_h(px(320.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(body),
        ),
        rm,
    );
    let ov = overlay().anchor(anchor).placement(Placement::Bottom);
    let ov = ov.align(Align::End).offset(Points(4.0)).margin(Points(8.0));
    let ov = ov.on_press_outside(move |_: &Point<Points>| open.set(false));
    ov.on_cancel(move |_: &()| {
        store.mark_escape_consumed();
        open.set(false);
    })
    .child(m)
}

fn mobile_sheet_overlay(
    tids: (&str, &str),
    store: ClientStore,
    open: Signal<bool>,
    bg: AdaptiveColor,
    pads: (f32, f32),
    body: View,
) -> View {
    let rm = store.viewport.get_untracked().reduce_motion;
    let grab = view().w(px(36.0)).h(px(4.0)).rounded(px(R::FULL));
    let grab_r = view()
        .flex_shrink_0()
        .w_full()
        .pb(px(pads.1))
        .items_center();
    let grab_r = grab_r.child(grab.bg(P::line_strong()));
    let sh = view()
        .test_id(tids.0)
        .relative()
        .w_full()
        .max_w(px(520.0))
        .max_h(nsh_core::geometry::relative(0.88))
        .overflow_hidden();
    let sh = sh.rounded_t(px(24.0)).bg(bg).border_t_1();
    let sh = sh.border_color(P::line()).shadow_lg().px(px(pads.0));
    let sh = sh.pt(px(10.0)).flex_col().on_press(|_: &()| {});
    let sh = sh.pb(move || {
        let sb = if keyboard_height().0 > 0.5 {
            0.0
        } else {
            store.viewport_chrome_memo.get().safe_bottom
        };
        px(16.0 + sb)
    });
    let sh = enter_modal_sheet(sh.child(grab_r).child(body), rm);

    let scrim_bg = fade_backdrop(
        view()
            .absolute()
            .inset_0()
            .bg(P::backdrop())
            .pointer_events(PointerEvents::None),
        rm,
    );
    let sc = view()
        .test_id(tids.1)
        .relative()
        .flex_1()
        .min_h(px(24.0))
        .w_full();
    let sc = sc.on_press(move |_: &()| open.set(false));
    let wrap = view()
        .absolute()
        .inset_0()
        .pt(move || px(store.viewport_chrome_memo.get().safe_top.max(0.0)))
        .pb(move || px(keyboard_height().0.max(0.0)))
        .flex_col();
    let wrap = wrap.items_center().on_press(move |_: &()| open.set(false));
    wrap.child(scrim_bg).child(sc).child(sh)
}

fn drag_insertion_line(vis: impl Fn() -> bool + 'static, bottom: bool) -> View {
    let dot = view().w(px(6.0)).h(px(6.0)).rounded(px(R::FULL));
    let bar = view().flex_1().h(px(2.0)).rounded(px(1.0));
    let b = ui_row(0.0).absolute().left(px(6.0)).right(px(6.0));
    let b = b.h(px(6.0)).pointer_events(PointerEvents::None);
    let b = b.opacity(move || [0.0_f32, 1.0_f32][vis() as usize]);
    let b = b
        .child(dot.bg(P::brand_surface()))
        .child(bar.bg(P::brand_surface()));
    if bottom {
        b.bottom(px(0.0))
    } else {
        b.top(px(0.0))
    }
}

fn drag_pill(gap: f32, lead: View, name: String, max_w: f32, sz: f32) -> View {
    let t = tsb(name, sz, P::ink()).max_w(px(max_w)).truncate();
    let v = ui_row(gap).px(px(11.0)).py(px(6.0)).rounded(px(8.5));
    let v = v.bg(P::surface()).border_1();
    v.border_color(P::accent_border())
        .shadow_md()
        .child(lead)
        .child(t)
}

fn is_cat_bucket(st: ClientStore, cid: uuid::Uuid) -> bool {
    matches!(st.sidebar_drop_target.get(), Some(DropT::CategoryBucket { category_id, .. }) if category_id == cid)
}
fn bucket_bg(v: View, st: ClientStore, cid: uuid::Uuid) -> View {
    v.bg(move || [P::transparent(), P::accent_soft()][is_cat_bucket(st, cid) as usize])
}
fn bucket_bd(v: View, st: ClientStore, cid: uuid::Uuid, base: AdaptiveColor) -> View {
    v.border_color(move || [base, P::accent_border()][is_cat_bucket(st, cid) as usize])
}
fn drag_p(val: &DragValue) -> Option<DragP> {
    val.downcast_ref::<DragP>().copied()
}
fn drag_after(ev: &DragEvent) -> bool {
    ev.position.y.0 >= ev.size.height.0 / 2.0
}
fn set_drop_if_changed(st: ClientStore, next: Option<DropT>) {
    if st.sidebar_drop_target.get_untracked() != next {
        st.sidebar_drop_target.set(next);
    }
}

fn is_row_drop_hit(
    t: Option<DropT>,
    is_dm: bool,
    ids: (uuid::Uuid, uuid::Uuid),
    want: Option<bool>,
) -> bool {
    match t {
        Some(DropT::ChannelRow {
            target_channel_id: tc,
            category_id: cc,
            after,
            ..
        }) if !is_dm => tc == ids.0 && cc == ids.1 && want.is_none_or(|w| after == w),
        Some(DropT::DirectRow {
            target_channel_id: tc,
            after,
            ..
        }) if is_dm => tc == ids.0 && want.is_none_or(|w| after == w),
        _ => false,
    }
}

fn attach_row_dnd(
    v: View,
    st: ClientStore,
    ids: (uuid::Uuid, uuid::Uuid, usize),
    is_dm: bool,
    prev: View,
) -> View {
    let (cid, cat_id, row_idx) = ids;
    let pair = (cid, cat_id);
    let payload = [DragP::Channel(cid), DragP::Direct(cid)][is_dm as usize];
    let match_src = move |p: Option<DragP>| match (is_dm, p) {
        (false, Some(src @ DragP::Channel(s))) if s != cid => Some((src, s)),
        (true, Some(src @ DragP::Direct(s))) if s != cid => Some((src, s)),
        _ => None,
    };
    let line = |w: bool| {
        let vis = move || is_row_drop_hit(st.sidebar_drop_target.get(), is_dm, pair, Some(w));
        drag_insertion_line(vis, w).key(["dnd-line-top", "dnd-line-bottom"][w as usize])
    };
    let v = v.opacity(move || {
        let hit = st
            .sidebar_drop_target
            .get()
            .is_some_and(|t| t.source() == payload);
        [1.0_f32, 0.38_f32][hit as usize]
    });
    let v = v.drag_value(DragValue::new(payload)).drag_preview(prev);
    let v = v.can_drop(CanDrop::new(move |val: &DragValue| {
        match_src(drag_p(val)).is_some()
    }));
    let v = v.on_drag_over(move |ev: &DragEvent| {
        if let Some((source, _)) = match_src(drag_p(&ev.value)) {
            if matches!(st.overlay.get_untracked(), Some(Ov::ChannelContextMenu(_))) {
                st.overlay.set(None);
            }
            let (after, target_channel_id, category_id) = (drag_after(ev), cid, cat_id);
            let next = if is_dm {
                Some(DropT::DirectRow {
                    source,
                    target_channel_id,
                    after,
                })
            } else {
                Some(DropT::ChannelRow {
                    source,
                    target_channel_id,
                    category_id,
                    after,
                })
            };
            set_drop_if_changed(st, next);
        }
    });
    let v = v.on_drag_leave(move |_: &DragEvent| {
        if is_row_drop_hit(st.sidebar_drop_target.get_untracked(), is_dm, pair, None) {
            st.sidebar_drop_target.set(None);
        }
    });
    let v = v.on_drop(move |ev: &DragEvent| {
        st.sidebar_drop_target.set(None);
        if let Some((_, sid)) = match_src(drag_p(&ev.value)) {
            let idx = row_idx + usize::from(drag_after(ev));
            crate::live_api_ext::move_channel_to_category_at(st, sid, cat_id, Some(idx));
        }
    });
    v.child(line(false)).child(line(true))
}

fn attach_channel_row_dnd(
    v: View,
    st: ClientStore,
    ids: (uuid::Uuid, uuid::Uuid, usize),
    ic: I,
    name: String,
) -> View {
    let prev = drag_pill(7.0, tide_icon(ic, 14.0, P::ink()), name, 184.0, 13.0);
    attach_row_dnd(v, st, ids, false, prev)
}

fn attach_dm_row_dnd(
    v: View,
    st: ClientStore,
    ids: (uuid::Uuid, uuid::Uuid, usize),
    name: String,
    av: Option<String>,
    online: bool,
) -> View {
    let lead = tide_avatar(&name, av.as_deref(), 18.0, true, Some(online));
    attach_row_dnd(v, st, ids, true, drag_pill(7.0, lead, name, 176.0, 13.0))
}

fn attach_category_header_dnd(v: View, st: ClientStore, cat_id: uuid::Uuid, title: String) -> View {
    let payload = DragP::Category(cat_id);
    let line = |want: bool| {
        let vis = move || matches!(st.sidebar_drop_target.get(), Some(DropT::CategoryEdge { target_category_id: tc, after, .. }) if tc == cat_id && after == want);
        drag_insertion_line(vis, want).key(["dnd-line-top", "dnd-line-bottom"][want as usize])
    };
    let fld_ic = tide_icon(I::Folder, 13.0, P::accent());
    let v = v.drag_value(DragValue::new(payload));
    let v = v.drag_preview(drag_pill(6.0, fld_ic, title, 180.0, 12.5));
    let v = v.can_drop(CanDrop::new(move |val: &DragValue| match drag_p(val) {
        Some(DragP::Channel(_)) => true,
        Some(DragP::Category(s)) => s != cat_id,
        _ => false,
    }));
    let v = v.on_drag_over(move |ev: &DragEvent| {
        let next = match drag_p(&ev.value) {
            Some(source @ DragP::Channel(_)) => Some(DropT::CategoryBucket {
                source,
                category_id: cat_id,
            }),
            Some(source @ DragP::Category(sc)) if sc != cat_id => {
                let (target_category_id, after) = (cat_id, drag_after(ev));
                Some(DropT::CategoryEdge {
                    source,
                    target_category_id,
                    after,
                })
            }
            _ => return,
        };
        set_drop_if_changed(st, next);
    });
    let v = v.on_drag_leave(move |_: &DragEvent| {
        let mine = match st.sidebar_drop_target.get_untracked() {
            Some(DropT::CategoryBucket { category_id, .. }) => category_id == cat_id,
            Some(DropT::CategoryEdge {
                target_category_id: tc,
                ..
            }) => tc == cat_id,
            _ => false,
        };
        if mine {
            st.sidebar_drop_target.set(None);
        }
    });
    let v = v.on_drop(move |ev: &DragEvent| {
        st.sidebar_drop_target.set(None);
        match drag_p(&ev.value) {
            Some(DragP::Channel(sid)) => {
                crate::live_api_ext::move_channel_to_category_at(st, sid, cat_id, None);
            }
            Some(DragP::Category(sc)) if sc != cat_id => {
                crate::live_api_ext::move_category_to_position(st, sc, cat_id, drag_after(ev));
            }
            _ => {}
        }
    });
    v.child(line(false)).child(line(true))
}

fn attach_empty_cat_dnd(v: View, st: ClientStore, cat_id: uuid::Uuid) -> View {
    let v = v.can_drop(CanDrop::new(|val: &DragValue| {
        matches!(drag_p(val), Some(DragP::Channel(_)))
    }));
    let v = v.on_drag_over(move |ev: &DragEvent| {
        if let Some(source @ DragP::Channel(_)) = drag_p(&ev.value) {
            set_drop_if_changed(
                st,
                Some(DropT::CategoryBucket {
                    source,
                    category_id: cat_id,
                }),
            );
        }
    });
    let v = v.on_drag_leave(move |_: &DragEvent| {
        if matches!(st.sidebar_drop_target.get_untracked(), Some(DropT::CategoryBucket { category_id, .. }) if category_id == cat_id) {
            st.sidebar_drop_target.set(None);
        }
    });
    v.on_drop(move |ev: &DragEvent| {
        st.sidebar_drop_target.set(None);
        if let Some(DragP::Channel(sid)) = drag_p(&ev.value) {
            crate::live_api_ext::move_channel_to_category_at(st, sid, cat_id, Some(0));
        }
    })
}

fn render_cat_actions_pop(
    store: ClientStore,
    banch: &ElementRef,
    open: Signal<bool>,
    cat_id: uuid::Uuid,
    cat_title: &str,
    flags: (bool, bool, bool),
    menu_tid: &str,
) -> Overlay {
    let (is_direct, is_custom, touch) = flags;
    let t = touch as usize;
    let mw = if touch {
        (store.viewport.get_untracked().width - 24.0).clamp(184.0, 224.0)
    } else {
        196.0
    };
    let act_row = move |spec: (&str, I, &'static str, bool), cb: Box<dyn Fn()>| {
        let (pfx, ic, tr_k, danger) = spec;
        let d = danger as usize;
        let b = ui_pressable(&format!("cat-action-{pfx}-{cat_id}"), move || {
            open.set(false);
            cb();
        });
        let b = b.w_full().min_h(px([32.0, 44.0][t])).px(px(10.0));
        let b = with_sheet_row_feedback(b.rounded(px(7.0)), touch, false, danger);
        let ic_v = shrink_el(tide_icon(ic, [14.0, 16.0][t], [P::ink2(), P::red()][d]));
        let txt = trunc_f(tm(store.tr(tr_k), [13.0, 14.0][t], [P::ink(), P::red()][d]));
        let b = b.flex_row().items_center().gap(px(9.0));
        b.child(ic_v).child(txt)
    };

    let (ren_t, del_t) = (cat_title.to_string(), cat_title.to_string());
    let mut col = view().flex_col().gap(px(2.0));
    if is_direct {
        let cb = Box::new(move || store.overlay.set(Some(Ov::StartDirectMessage)));
        col = col.child(act_row(("add", I::Chat, "newDirectMessage", false), cb));
    } else {
        let c1 = Box::new(move || store.open_create_channel(Some(cat_id)));
        let c2 = Box::new(move || {
            crate::live_api_ext::fetch_channel_directory(store);
            store.overlay.set(Some(Ov::ChannelDirectory));
        });
        col = col.child(act_row(("add", I::Plus, "newChannel", false), c1));
        col = col.child(act_row(("browse", I::Compass, "browseChannels", false), c2));
    }
    let c_new = Box::new(move || {
        store.new_category_name_input.set(String::new());
        store.overlay.set(Some(Ov::CreateCategory));
    });
    let c_ren = Box::new(move || {
        store.rename_category_name_input.set(ren_t.clone());
        let name = ren_t.clone();
        store.overlay.set(Some(Ov::RenameCategory {
            category_id: cat_id,
            name,
        }));
    });
    col = col.child(ui_divider().my(px(3.0)));
    col = col.child(act_row(("new-cat", I::Folder, "newCategory", false), c_new));
    col = col.child(act_row(("rename", I::Edit, "renameCategory", false), c_ren));
    if is_custom {
        let c_del = Box::new(move || {
            let name = del_t.clone();
            store.overlay.set(Some(Ov::ConfirmDeleteCategory {
                category_id: cat_id,
                name,
            }));
        });
        col = col.child(ui_divider().my(px(3.0)));
        col = col.child(act_row(("delete", I::Trash, "deleteCategory", true), c_del));
    }
    anchored_end_popover(
        store,
        banch,
        open,
        menu_tid,
        mw,
        store.viewport.get_untracked().reduce_motion,
        col,
    )
}

fn category_actions_menu_button(
    store: ClientStore,
    cat: (uuid::Uuid, String),
    flags: (bool, bool, bool),
    tids: (String, String),
) -> View {
    let (cat_id, cat_title) = cat;
    let touch = flags.2;
    let (btn_tid, menu_tid) = tids;
    let open = signal(false);
    let bref = element_ref();
    let banch = bref;
    let t = touch as usize;
    let sz = [22.0, 44.0][t];

    let trig = ui_pressable(&btn_tid, move || open.set(!open.get()));
    let trig = trig
        .element_ref(&bref)
        .w(px(sz))
        .h(px(sz))
        .rounded(px(R::FULL));
    let trig = center_v(with_icon_btn_feedback(trig, touch));
    let mut trig = trig.child(tide_icon(I::Plus, [14.0, 16.0][t], P::ink3()));
    if !touch {
        trig = with_tip(trig, store, "categoryActions");
    }
    let pop = when(
        move || open.get(),
        move || render_cat_actions_pop(store, &banch, open, cat_id, &cat_title, flags, &menu_tid),
    );
    shrink_el(trig).child(pop)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SidebarChromeLayout {
    pub rail_width: f32,
    pub channel_width: f32,
    pub channel_left_pad: f32,
    pub rail_top_inset: f32,
    pub header_top_inset: f32,
}

impl SidebarChromeLayout {
    pub const BASE_ICON_RAIL_WIDTH: f32 = 54.0;
    pub const PAD_TOUCH_RAIL_WIDTH: f32 = 60.0;
    pub const MACOS_CENTERED_RAIL_WIDTH: f32 = 78.0;
    pub const CHANNEL_INNER_WIDTH: f32 = 212.0;
    pub const PAD_CHANNEL_INNER_WIDTH: f32 = 228.0;
    pub const DESKTOP_DRAWER_WIDTH: f32 = 232.0;
    pub const PAD_DRAWER_WIDTH: f32 = 276.0;
    pub const CHANNEL_RIGHT_PAD: f32 = 10.0;
    pub const SIDEBAR_HEADER_HEIGHT: f32 = 36.0;
    pub const RAIL_LOGO_SIZE: f32 = 34.0;

    pub fn resolve(profile: &ViewportProfile) -> Self {
        let off = (Self::SIDEBAR_HEADER_HEIGHT - Self::RAIL_LOGO_SIZE) / 2.0;
        if profile.chrome.controls_side == WindowControlsSide::Leading {
            let lpad = 2.0;
            let tbh = if profile.chrome.titlebar_height > 0.0 {
                profile.chrome.titlebar_height
            } else {
                28.0
            };
            let r_top = tbh + 8.0;
            Self {
                rail_width: Self::MACOS_CENTERED_RAIL_WIDTH,
                channel_width: Self::CHANNEL_INNER_WIDTH + lpad + Self::CHANNEL_RIGHT_PAD,
                channel_left_pad: lpad,
                rail_top_inset: r_top,
                header_top_inset: (r_top - off).max(0.0),
            }
        } else if profile.is_touch {
            let inner_w = if profile.width < 960.0 {
                204.0
            } else {
                Self::PAD_CHANNEL_INNER_WIDTH
            };
            Self {
                rail_width: Self::PAD_TOUCH_RAIL_WIDTH,
                channel_width: inner_w + 6.0 + Self::CHANNEL_RIGHT_PAD,
                channel_left_pad: 6.0,
                rail_top_inset: 8.0,
                header_top_inset: 8.0,
            }
        } else if profile.chrome.controls_side == WindowControlsSide::Trailing {
            // Windows / Linux desktop renders a dedicated 32pt `desktop-window-titlebar`
            // in `P::canvas()` above the entire shell, so rail & sidebar align flush underneath.
            Self {
                rail_width: Self::BASE_ICON_RAIL_WIDTH,
                channel_width: Self::CHANNEL_INNER_WIDTH + 6.0 + Self::CHANNEL_RIGHT_PAD,
                channel_left_pad: 6.0,
                rail_top_inset: off,
                header_top_inset: 0.0,
            }
        } else {
            Self {
                rail_width: Self::BASE_ICON_RAIL_WIDTH,
                channel_width: Self::CHANNEL_INNER_WIDTH + 6.0 + Self::CHANNEL_RIGHT_PAD,
                channel_left_pad: 6.0,
                rail_top_inset: 8.0 + off,
                header_top_inset: 8.0,
            }
        }
    }
}

fn navigate_rail_view(store: ClientStore, dst: RV) {
    store.close_pad_sidebar_drawer();
    if dst != RV::Apps && dst != RV::Analytics {
        store.dismiss_workspace_app_transient_overlays(true);
    }
    if dst == RV::Files {
        store.support.dismiss_all_popovers();
        store.support.mobile_chat_open.set(false);
        store.open_workspace_files(None);
        return;
    }
    if dst == RV::Apps {
        store.open_apps_hub();
        return;
    }
    if dst == RV::Analytics {
        store.open_workspace_app(WorkspaceAppId::Pulse);
        return;
    }
    store.workspace_menu_open.set(false);
    store.user_menu_source.set(0);
    if dst != RV::Support {
        store.support.dismiss_all_popovers();
        store.support.mobile_chat_open.set(false);
    }
    store.rail_view.set(dst);
    store.context_menu_message_id.set(None);
    store.image_context_menu_key.set(None);
    store.hover_menu_open.set(false);
    store.hovered_message_id.set(None);
    if dst == RV::Mentions {
        crate::live_api::fetch_mentions(store, None);
    } else if dst == RV::Later {
        crate::live_api::fetch_later_items(store);
    } else if dst == RV::Threads {
        crate::live_api::fetch_threads(store);
    } else if dst == RV::Saved {
        crate::live_api::fetch_saved_items(store);
    } else if dst == RV::Notebook {
        if store.right_panel.get_untracked() == RP::ChannelNotebook {
            store.set_right_panel_adaptive(RP::None);
        }
        crate::notebook_api::hydrate_notebook(store);
    } else if dst == RV::Support {
        crate::support_api::fetch_support_sessions(store);
    }
}

fn rail_nav_button(
    spec: (&str, I, RV, &'static str),
    store: ClientStore,
    badge: fn(ClientStore) -> u32,
    touch: bool,
) -> View {
    let (id, ic, dst, tip_k) = spec;
    let act = move || {
        let cur = store.rail_view.get();
        if dst == RV::Home {
            cur.is_home_cluster()
        } else if dst == RV::Apps {
            cur == RV::Apps
                && !store
                    .active_workspace_app
                    .get()
                    .is_some_and(|a| store.is_workspace_app_pinned(a))
        } else {
            cur == dst
        }
    };
    let b = ui_pressable(id, move || navigate_rail_view(store, dst));
    let btn_sz = if touch { 44.0 } else { 34.0 };
    let pill_inset = if touch { 3.0 } else { 0.0 };
    let b = b.relative().w(px(btn_sz)).h(px(btn_sz)).rounded(px(10.0));
    let b = with_tip(center_v(b.bg(P::transparent())), store, tip_k);
    let b = b.hover(move |s| s.bg(move || [P::subtle(), P::transparent()][act() as usize]));
    let pill = when(act, move || {
        let p = view().absolute().inset(px(pill_inset)).rounded(px(10.0));
        let p = p.bg(P::active_pill()).border_1();
        p.border_color(P::line()).shadow_2xs()
    });
    let ic_sz = if touch { 19.0 } else { 18.0 };
    let icon = tide_icon(ic, ic_sz, move || [P::ink3(), P::ink()][act() as usize]);
    let bdg_tid = format!("{id}-badge");
    let bdg = when(
        move || badge(store) > 0 && !act(),
        move || {
            let lbl = move || SharedString::from(fmt_cap99(badge(store) as usize));
            let (bt, br) = if touch { (3.0, 2.0) } else { (0.0, -2.0) };
            let p = view()
                .test_id(&bdg_tid)
                .absolute()
                .top(px(bt))
                .right(px(br));
            let p = p.min_w(px(16.0)).h(px(16.0)).px(px(4.0));
            let p = center_v(p.rounded(px(R::FULL)).bg(P::brand_surface()));
            p.child(
                tb(lbl, 10.5, P::on_brand())
                    .line_height(px(12.0))
                    .tabular_nums(),
            )
        },
    );
    b.child(pill).child(icon).child(bdg)
}

fn rail_pinned_app_button(desc: WorkspaceAppDescriptor, store: ClientStore, touch: bool) -> View {
    let app_id = desc.id;
    let act = move || {
        store.rail_view.get() == RV::Apps && store.active_workspace_app.get() == Some(app_id)
    };
    let id = format!("rail-pinned-app-{}", desc.slug);
    let b = ui_pressable(&id, move || store.open_workspace_app(app_id));
    let btn_sz = if touch { 44.0 } else { 34.0 };
    let pill_inset = if touch { 3.0 } else { 0.0 };
    let b = b.relative().w(px(btn_sz)).h(px(btn_sz)).rounded(px(10.0));
    let b = with_tip(center_v(b.bg(P::transparent())), store, desc.title_key);
    let b = b.hover(move |s| s.bg(move || [P::subtle(), P::transparent()][act() as usize]));
    let pill = when(act, move || {
        let p = view().absolute().inset(px(pill_inset)).rounded(px(10.0));
        let p = p.bg(P::active_pill()).border_1();
        p.border_color(P::line()).shadow_2xs()
    });
    let ic_sz = if touch { 19.0 } else { 18.0 };
    let icon = tide_icon(desc.icon, ic_sz, move || {
        [P::ink3(), P::accent()][act() as usize]
    });
    let triage_bdg = when(
        move || {
            app_id == crate::state::WorkspaceAppId::Issues
                && !act()
                && store.issues.triage_count() > 0
        },
        move || {
            let lbl = move || SharedString::from(fmt_cap99(store.issues.triage_count() as usize));
            let (bt, br) = if touch { (3.0, 2.0) } else { (-2.0, -3.0) };
            let p = view().absolute().top(px(bt)).right(px(br));
            let p = p.min_w(px(16.0)).h(px(16.0)).px(px(4.0));
            let p = center_v(p.rounded(px(R::FULL)).bg(P::amber()));
            p.child(tb(lbl, 11.0, P::on_brand()).tabular_nums())
        },
    );
    let beacon_alert_bdg = when(
        move || {
            app_id == crate::state::WorkspaceAppId::Beacon
                && !act()
                && store
                    .monitor
                    .overview
                    .with(|ov| ov.as_ref().is_some_and(|o| o.active_incident_count > 0))
        },
        move || {
            let lbl = move || {
                let n = store
                    .monitor
                    .overview
                    .with(|ov| ov.as_ref().map_or(0, |o| o.active_incident_count));
                SharedString::from(fmt_cap99(n as usize))
            };
            let (bt, br) = if touch { (3.0, 2.0) } else { (-2.0, -3.0) };
            let p = view().absolute().top(px(bt)).right(px(br));
            let p = p.min_w(px(16.0)).h(px(16.0)).px(px(4.0));
            let p = center_v(p.rounded(px(R::FULL)).bg(P::danger_surface()));
            p.child(tb(lbl, 11.0, P::on_brand()).tabular_nums())
        },
    );
    b.child(pill)
        .child(icon)
        .child(triage_bdg)
        .child(beacon_alert_bdg)
}

fn header_tool_btn(
    spec: (&str, I, &'static str),
    store: ClientStore,
    act: impl Fn() -> bool + Copy + 'static,
    cb: impl Fn() + 'static,
) -> View {
    let (id, ic, tip_k) = spec;
    let touch = store.viewport.get_untracked().is_touch;
    let (sz, pad_x, ic_sz) = if touch {
        (44.0, 10.0, 17.5)
    } else {
        (30.0, 7.0, 15.5)
    };
    let b = ui_pressable(id, cb).min_w(px(sz)).h(px(sz)).px(px(pad_x));
    let b = b
        .rounded(px(if touch { 10.0 } else { 8.0 }))
        .border_1()
        .active(|s| s.opacity(0.80));
    let b = b.bg(move || [P::transparent(), P::accent_soft()][act() as usize]);
    let b = b.border_color(move || [P::transparent(), P::accent_border()][act() as usize]);
    let b = b.hover(move |s| s.bg(move || [P::subtle(), P::accent_soft()][act() as usize]));
    let icon = tide_icon(ic, ic_sz, move || [P::ink2(), P::accent()][act() as usize]);
    with_tip(center_v(b), store, tip_k).child(icon)
}

pub fn workspace_icon_rail(store: ClientStore, _top_inset: f32) -> View {
    let vp_init = store.viewport.get_untracked();
    let touch = vp_init.is_touch;
    let layout = SidebarChromeLayout::resolve(&vp_init);

    let ws_logo = dynamic(move || {
        let ws_name = active_ws_name(store);
        let init = first_upper(&ws_name, "A");
        let is_open = move || store.workspace_menu_open.get();
        let b = ui_pressable("rail-ws-active", move || {
            let open = store.workspace_menu_open.get();
            store.user_menu_source.set(0);
            if !open {
                dismiss_keyboard();
            }
            store.workspace_menu_open.set(!open);
        });
        let sz = SidebarChromeLayout::RAIL_LOGO_SIZE;
        let badge = center_v(
            view()
                .w(px(sz))
                .h(px(sz))
                .rounded(px(10.0))
                .bg(P::ink())
                .border_2()
                .border_color(move || [P::transparent(), P::accent()][is_open() as usize]),
        )
        .child(ui_txt(init, 15.0, FontWeight::SEMIBOLD, P::on_ink()).line_height(px(18.0)));
        let hit_sz = if touch { 44.0 } else { sz };
        let b = b
            .w(px(hit_sz))
            .h(px(hit_sz))
            .rounded(px(10.0))
            .hover(|s| s.opacity(0.90))
            .active(|s| s.scale(0.95).opacity(0.84));
        center_v(b.tooltip(oarchat_tooltip(ws_name))).child(badge)
    });

    let zero_u = |_: ClientStore| 0u32;
    let nav = |id, ic, rv, k, f| rail_nav_button((id, ic, rv, k), store, f, touch);
    let f_tot = ClientStore::total_unread;
    let n_home = nav("rail-nav-home", I::Home, RV::Home, "railHome", f_tot);
    let n_notebook = nav(
        "rail-nav-notebook",
        I::BookOpen,
        RV::Notebook,
        "railNotebook",
        zero_u,
    );
    let modules_divider = when(
        move || store.support.is_entry_visible() || store.has_visible_workspace_apps(),
        move || {
            view()
                .w(px(22.0))
                .h(px(1.0))
                .bg(P::line_strong())
                .my(px(2.0))
        },
    );
    let support_slot = when(
        move || store.support.is_entry_visible(),
        move || {
            let f_sup = |s: ClientStore| s.support.total_unread();
            rail_nav_button(
                (
                    "rail-nav-support",
                    I::Headset,
                    RV::Support,
                    "railLiveSupport",
                ),
                store,
                f_sup,
                touch,
            )
        },
    );
    let apps_slot = when(
        move || store.has_visible_workspace_apps(),
        move || {
            rail_nav_button(
                ("rail-nav-apps", I::LayoutGrid, RV::Apps, "railApps"),
                store,
                zero_u,
                touch,
            )
        },
    );
    let nav_gap = if touch { 2.0 } else { 4.0 };
    let pinned_apps_slot = dynamic(move || {
        let pinned = store.pinned_visible_workspace_apps();
        if pinned.is_empty() {
            return view();
        }
        let mut col = ui_col(nav_gap)
            .w_full()
            .items_center()
            .child(view().w(px(16.0)).h(px(1.0)).bg(P::line()).my(px(2.0)));
        for desc in pinned {
            col = col.child(rail_pinned_app_button(desc, store, touch));
        }
        col
    });
    let navs = ui_col(nav_gap)
        .w_full()
        .pt(px(4.0))
        .pb(px(4.0))
        .items_center()
        .child([n_home, n_notebook])
        .child(modules_divider)
        .child(support_slot)
        .child(apps_slot)
        .child(pinned_apps_slot);
    // Scrollable nav column with `.bounces(false)` prevents vertical overflow at
    // 520pt minimum desktop height and 501..610pt iPad / foldable split-screen (P2-11).
    let nav_scroll = scroll()
        .test_id("rail-nav-scroll")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .child(navs);
    let top_col = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .flex_col()
        .items_center()
        .child(ws_logo)
        .child(view().h(px(if touch { 2.0 } else { 4.0 })).flex_shrink_0())
        .child(nav_scroll);

    let util_sz = if touch { 44.0 } else { 32.0 };
    let rail_ic = |id: &str, tip_k: &'static str, body: View, cb: Box<dyn Fn()>| {
        let b = ui_pressable(id, cb).w(px(util_sz)).h(px(util_sz));
        let b = b.rounded(px(9.0)).hover(|s| s.bg(P::subtle()));
        let b = with_tip(b.active(|s| s.opacity(0.80)), store, tip_k);
        center_v(b).child(body)
    };
    let th_ic = view().child(dynamic(move || {
        let dark = (store.theme.get() == TP::Dark) as usize;
        tide_icon([I::Moon, I::Sun][dark], 18.0, P::ink3())
    }));
    let th_cb = Box::new(move || store.toggle_quick_theme());
    let th_btn = rail_ic("rail-theme-toggle", "settingsTheme", th_ic, th_cb);
    let st_cb = Box::new(move || {
        batch(|| {
            store.workspace_menu_open.set(false);
            store.user_menu_source.set(0);
            store.open_settings_index();
        });
    });
    let st_ic = tide_icon(I::Sliders, 18.0, P::ink3());
    let st_btn = rail_ic("rail-open-settings", "settings", st_ic, st_cb);

    let av_ref = element_ref();
    let av_act = move || store.user_menu_source.get() == 1;
    let av_btn = ui_pressable("rail-user-avatar", move || {
        store.workspace_menu_open.set(false);
        let next = if store.user_menu_source.get_untracked() == 1 {
            0
        } else {
            1
        };
        store.user_menu_source.set(next);
    })
    .element_ref(&av_ref)
    .p(px(1.0))
    .rounded(px(11.0))
    .bg(move || [P::transparent(), icon_btn_press_wash()][av_act() as usize])
    .hover(|s| s.bg(row_hover_wash()))
    .active(|s| s.opacity(1.0).bg(icon_btn_press_wash()));
    let av_retried = stored(None::<(uuid::Uuid, u64)>);
    let av_btn =
        with_tip(av_btn, store, "settingsNotificationsFocusMenu").child(dynamic(move || {
            let nm = store.current_user_name.get();
            let raw = store.current_user_avatar_url.get();
            let raw_fid = crate::state::parse_avatar_file_id(raw.as_deref());
            let cur_epoch = store.media_retry_epoch.get_untracked();
            let av = store.resolved_avatar_shared(raw.as_deref());
            let online = store.is_connection_online();
            let focus = store.focus_mode.get().active;
            let on_err: Option<std::rc::Rc<dyn Fn()>> = raw_fid.map(|fid| {
                std::rc::Rc::new(move || {
                    let key = (fid, cur_epoch);
                    let already = av_retried.with(|r| {
                        let same = *r == Some(key);
                        *r = Some(key);
                        same
                    });
                    if !already {
                        store.evict_resolved_avatar_url(fid);
                        crate::live_api::resolve_avatar_media_url_priority(store, fid, true);
                    }
                }) as std::rc::Rc<dyn Fn()>
            });
            tide_avatar_status_recoverable(
                &nm,
                av.as_ref(),
                32.0,
                false,
                Some(online),
                focus,
                P::canvas(),
                on_err,
            )
        }));
    let av_pop = when(av_act, move || {
        desktop_user_menu_overlay(store, &av_ref, Align::Start)
    });
    let av_slot = view().child(av_btn).child(av_pop);
    let bot_col = view().flex_shrink_0().flex_col().items_center();
    let bot_col = bot_col.child([
        crate::desktop_updater::desktop_updater_rail_button(store),
        th_btn,
        view().h(px(4.0)),
        st_btn,
        view().h(px(8.0)),
        av_slot,
    ]);

    let root = view()
        .test_id("desktop-workspace-rail")
        .w(px(layout.rail_width));
    let root = root.h_full().pt(px(layout.rail_top_inset)).pb(px(9.0));
    let root = root.items_center().justify_between().flex_col();
    root.window_drag(true).child(top_col).child(bot_col)
}

fn render_ws_menu_overlay(store: ClientStore) -> View {
    let vp = store.viewport.get_untracked();
    let touch = vp.is_touch;
    let layout = SidebarChromeLayout::resolve(&vp);
    let (safe_l, safe_t) = if touch {
        (vp.chrome.safe_left, vp.chrome.safe_top)
    } else {
        (0.0, 0.0)
    };
    let win_tb_h = if !touch && vp.chrome.controls_side == WindowControlsSide::Trailing {
        vp.chrome.titlebar_height.max(32.0)
    } else {
        0.0
    };
    let pop_w = 288.0_f32.min((vp.width - 20.0).max(240.0));
    let m_left = (safe_l + (layout.rail_width - SidebarChromeLayout::RAIL_LOGO_SIZE) / 2.0)
        .min((vp.width - pop_w - 8.0).max(8.0));
    let m_top =
        safe_t + win_tb_h + layout.rail_top_inset + SidebarChromeLayout::RAIL_LOGO_SIZE + 6.0;

    let active_id = store.active_workspace_id.get();
    let workspaces = store.workspaces.get();
    let active_ws = workspaces
        .iter()
        .find(|w| w.id == active_id)
        .cloned()
        .or_else(|| workspaces.first().cloned());
    let hero_name = active_ws
        .as_ref()
        .map_or_else(|| active_ws_name(store), |w| w.name.clone());
    let hero_init = first_upper(hero_name.trim(), "O");
    let hero_role = active_ws
        .as_ref()
        .map_or_else(|| store.tr("member"), |w| ws_role_label(store, &w.role));
    let hero_members = active_ws
        .as_ref()
        .map_or(0, |w| ws_effective_member_count(store, w, active_id));
    let hero_slug = active_ws.as_ref().map_or("", |w| w.slug.as_str());
    let hero_meta = ws_meta_line(store, hero_members, hero_slug);

    let hero_tile = center_v(
        view()
            .flex_shrink_0()
            .w(px(36.0))
            .h(px(36.0))
            .rounded(px(10.0))
            .bg(P::ink())
            .shadow_xs(),
    )
    .child(tb(hero_init, 15.0, P::on_ink()));
    let role_chip = view()
        .flex_shrink_0()
        .px(px(5.5))
        .py(px(1.5))
        .rounded(px(4.5))
        .bg(P::accent_soft())
        .child(tsb(hero_role, 11.0, P::accent()));
    let mut hero_meta_row = ui_row(6.0).w_full().min_w(px(0.0)).overflow_hidden();
    hero_meta_row = hero_meta_row.child(role_chip);
    if !hero_meta.is_empty() {
        hero_meta_row = hero_meta_row.child(
            tc(hero_meta, 11.0, P::ink3())
                .tabular_nums()
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
        );
    }
    let hero_text = flex_min0(ui_col(4.0))
        .child(
            tb(hero_name, 13.0, P::ink())
                .line_height(px(18.0))
                .number_of_lines(2),
        )
        .child(hero_meta_row);
    let hero_card = view()
        .test_id("ws-menu-hero")
        .w_full()
        .px(px(10.0))
        .py(px(9.0))
        .mb(px(6.0))
        .rounded(px(10.0))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .child(hero_tile)
        .child(hero_text);

    let mdiv = || view().w_full().px(px(6.0)).py(px(4.0)).child(ui_divider());

    let ws_section = (workspaces.len() > 1).then(|| {
        let count_s = workspaces.len().to_string();
        let ws_hdr = ui_row(6.0)
            .w_full()
            .px(px(8.0))
            .pt(px(2.0))
            .pb(px(4.0))
            .justify_between()
            .child(tsb(
                store.tr("settingsWorkspaceSwitchTitle"),
                11.0,
                P::ink3(),
            ))
            .child(
                tc(
                    store.tr_args("wsMenuCountBadge", &[("count", &count_s)]),
                    11.0,
                    P::ink4(),
                )
                .tabular_nums(),
            );
        let mut ws_col = ui_col(2.0).w_full();
        for ws in workspaces {
            let (wid, sel) = (ws.id, ws.id == active_id);
            let tid = ["ws-menu-item-switch", "ws-menu-item-active"][sel as usize];
            let init = first_upper(ws.name.trim(), "O");
            let mc = ws_effective_member_count(store, &ws, active_id);
            let role_s = ws_role_label(store, &ws.role);
            let sub_meta = if mc > 0 {
                let mem_s = oarchat_i18n::t_plural(
                    store.locale.get(),
                    "wsMenuMembersCount",
                    mc as i64,
                    &[],
                );
                format!("{mem_s} · {role_s}")
            } else {
                role_s
            };
            let tile = if sel {
                center_v(
                    view()
                        .flex_shrink_0()
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded(px(6.5))
                        .bg(P::ink()),
                )
                .child(tb(init, 11.0, P::on_ink()))
            } else {
                center_v(
                    view()
                        .flex_shrink_0()
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded(px(6.5))
                        .bg(P::well())
                        .border_1()
                        .border_color(P::line()),
                )
                .child(tsb(init, 11.0, P::ink2()))
            };
            let fw = [FontWeight::MEDIUM, FontWeight::SEMIBOLD][sel as usize];
            let info = flex_min0(ui_col(1.0))
                .child(ui_txt(ws.name, 13.0, fw, P::ink()).truncate())
                .child(tc(sub_meta, 11.0, P::ink3()).tabular_nums().truncate());
            let lead = ui_row(9.0)
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(tile)
                .child(info);
            let chk = sel.then(|| shrink_el(tide_icon(I::Check, 15.0, P::accent())));
            let row = ui_pressable(tid, move || {
                store.workspace_menu_open.set(false);
                if !sel {
                    store.switch_workspace(wid);
                }
            })
            .w_full()
            .min_h(px(if touch { 44.0 } else { 38.0 }))
            .px(px(8.0))
            .py(px(5.0))
            .rounded(px(8.0))
            .overflow_hidden()
            .bg(if sel { P::subtle() } else { P::transparent() })
            .hover(|s| s.bg(P::subtle()))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(lead)
            .child(chk);
            ws_col = ws_col.child(row);
        }
        let ws_scroll = scroll()
            .w_full()
            .max_h(px(176.0))
            .bounces(false)
            .oarchat_vertical_scroll(false)
            .child(ws_col);
        view()
            .w_full()
            .flex_col()
            .child(ws_hdr)
            .child(ws_scroll)
            .child(mdiv())
    });

    let action_row = move |tid: &str,
                           ic: I,
                           lbl: String,
                           accent: bool,
                           kbd: Option<String>,
                           cb: Box<dyn Fn()>| {
        let fg = if accent { P::accent() } else { P::ink() };
        let ic_c = if accent { P::accent() } else { P::ink2() };
        let fw = if accent {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        };
        let lead = ui_row(9.0)
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(shrink_el(tide_icon(ic, 15.0, ic_c)))
            .child(ui_txt(lbl, 13.0, fw, fg).flex_1().min_w(px(0.0)).truncate());
        let kbd_v = kbd.map(|k| {
            shrink_el(
                view()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(5.0))
                    .bg(P::keycap_bg())
                    .border_1()
                    .border_color(P::line())
                    .child(tm(k, 11.0, P::ink3())),
            )
        });
        ui_pressable(tid, move || {
            store.workspace_menu_open.set(false);
            cb();
        })
        .w_full()
        .min_h(px(if touch { 44.0 } else { 34.0 }))
        .px(px(9.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .overflow_hidden()
        .bg(P::transparent())
        .hover(move |s| s.bg([P::subtle(), P::accent_soft()][accent as usize]))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(lead)
        .child(kbd_v)
    };

    let r_inv = action_row(
        "ws-menu-invite",
        I::UserPlus,
        store.tr("inviteMembers"),
        true,
        None,
        Box::new(move || store.open_invite_workspace()),
    );
    let r_set = action_row(
        "ws-menu-settings",
        I::Settings,
        store.tr("settingsWorkspaceSettingsMenu"),
        false,
        None,
        Box::new(move || store.open_settings_section_direct(SSec::Workspace)),
    );
    let r_ren = action_row(
        "ws-menu-rename",
        I::Edit,
        store.tr("settingsWorkspaceRenameMenu"),
        false,
        None,
        Box::new(move || store.open_rename_workspace_dialog()),
    );
    let r_join = action_row(
        "ws-menu-join",
        I::Plus,
        store.tr("settingsJoinWorkspaceMenu"),
        false,
        None,
        Box::new(move || store.overlay.set(Some(Ov::JoinWorkspace))),
    );
    let r_create = action_row(
        "ws-menu-create",
        I::Building,
        store.tr("createWorkspace"),
        false,
        None,
        Box::new(move || {
            store.new_workspace_name_input.set(String::new());
            store.overlay.set(Some(Ov::CreateWorkspace));
        }),
    );

    let pop_body = scroll()
        .w_full()
        .max_h(move || {
            let wh = window().height.0;
            let avail = if wh > 0.0 { wh - m_top - 16.0 } else { 520.0 };
            px(avail.clamp(220.0, 560.0))
        })
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .child(
            view()
                .w_full()
                .p(px(6.0))
                .flex_col()
                .child(hero_card)
                .child(ws_section)
                .child([r_inv, r_set, r_ren, mdiv(), r_join, r_create]),
        );

    let pop = view()
        .test_id("workspace-menu-popover")
        .absolute()
        .top(px(m_top))
        .left(px(m_left))
        .w(px(pop_w))
        .rounded(px(14.0))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::menu_border())
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .on_press(|_: &()| {})
        .child(pop_body);
    let pop = enter_popover(pop, vp.reduce_motion);

    let bg = view().test_id("workspace-menu-backdrop").absolute();
    bg.inset_0()
        .on_press(move |_: &()| store.workspace_menu_open.set(false))
        .child(pop)
}

pub fn workspace_menu_overlay(store: ClientStore) -> impl IntoElement {
    when(
        move || store.workspace_menu_open.get(),
        move || render_ws_menu_overlay(store),
    )
}

fn sidebar_cat_toggle(
    store: ClientStore,
    cat_id: uuid::Uuid,
    open_flag: bool,
    title: String,
) -> View {
    let b = ui_pressable("", move || {
        crate::live_api_ext::toggle_category_collapsed(store, cat_id);
    });
    let b = flex_min0(b).px(px(2.0)).py(px(2.0)).rounded(px(R::XS));
    let b = b.flex_row().items_center().gap(px(3.0));
    let ic = [I::ChevronRight, I::ChevronDown][open_flag as usize];
    let chev = shrink_el(tide_icon(ic, 13.0, P::ink3())).opacity([1.0, 0.55][open_flag as usize]);
    b.child(chev).child(trunc_f(ui_eyebrow(title, P::ink3())))
}

fn sidebar_row_shell(
    store: ClientStore,
    tid: String,
    sel: Memo<bool>,
    cid: uuid::Uuid,
    row_h: f32,
) -> View {
    let r = ui_pressable(&tid, move || store.select_channel(cid)).relative();
    let r = r.w_full().h(px(row_h)).px(px(8.0)).rounded(px(8.5));
    let r = r
        .border_1()
        .bg(move || [P::transparent(), P::active_pill()][sel.get() as usize]);
    let r = r.border_color(move || [P::transparent(), P::line()][sel.get() as usize]);
    let r = r.hover(move |s| s.bg(move || [P::subtle(), P::active_pill()][sel.get() as usize]));
    let r = r.active(|s| s.opacity(0.86)).flex_row().items_center();
    let r = r.justify_between().gap(px(6.0));
    r.on_context_menu(move |_: &ContextMenuEvent| {
        store.overlay.set(Some(Ov::ChannelContextMenu(cid)));
    })
    .on_long_press(move |_: &()| {
        if store.viewport.get_untracked().is_touch {
            store.trigger_haptic(Haptic::Impact(nsh_core::HapticImpact::Medium));
            store.overlay.set(Some(Ov::ChannelContextMenu(cid)));
        }
    })
}

fn ch_sel_unread(store: ClientStore, cid: uuid::Uuid) -> (Memo<bool>, Memo<u32>, Memo<bool>) {
    let sel =
        computed(move || store.rail_view.get() == RV::Home && store.active_channel_id.get() == cid);
    let u_cnt = computed(move || {
        if store.focus_mode.get().active {
            0u32
        } else {
            let unread = store
                .channel_unread_map_memo
                .with(|m| m.get(&cid).map_or(0, |&(u, m)| u.max(m)));
            // Only hide unread indicators on the selected channel while the user is
            // actively viewing the bottom of that conversation; if scrolled up,
            // in Settings, or unfocused, keep the sidebar unread cue visible.
            if sel.get()
                && !store.settings_open.get()
                && store.desktop_window_focused.get()
                && !store.show_scroll_to_bottom.get()
                && store.channel_has_newer_gap.get() != Some(cid)
            {
                0u32
            } else {
                unread
            }
        }
    });
    (sel, u_cnt, computed(move || sel.get() || u_cnt.get() > 0))
}

fn render_channel_attachment_badge(
    store: ClientStore,
    cid: uuid::Uuid,
    hide_when_selected: bool,
) -> impl IntoElement {
    let badge_memo = computed(move || {
        if hide_when_selected && store.active_channel_id.get() == cid {
            return crate::state::ChannelAttachmentBadgeSummary::default();
        }
        store.channel_attachment_badge_summary(cid)
    });
    // Coarse state discriminant so 1% upload progress ticks update text in-place without
    // tearing down the badge DOM or flickering its hover tooltip.
    let badge_kind = computed(move || {
        let sum = badge_memo.get();
        if sum.active_uploads > 0 {
            1u8
        } else if sum.failed_count > 0 {
            2u8
        } else if sum.ready_count > 0 {
            3u8
        } else {
            0u8
        }
    });
    when(
        move || badge_kind.get() != 0,
        move || {
            dynamic(move || match badge_kind.get() {
                1 => ui_row(3.0)
                    .test_id(&format!("ch-bg-upload-{cid}"))
                    .flex_shrink_0()
                    .items_center()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border())
                    .tooltip(oarchat_tooltip(move || {
                        let sum = badge_memo.get();
                        let pct = sum.avg_progress_pct.to_string();
                        SharedString::from(store.tr_plural(
                            "sidebarBackgroundUploadingTooltip",
                            sum.active_uploads.max(1) as i64,
                            &[("percent", &pct)],
                        ))
                    }))
                    .child(shrink_el(tide_icon(I::Upload, 10.5, P::accent())))
                    .child(
                        text(move || format!("{}%", badge_memo.get().avg_progress_pct))
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(P::accent())
                            .tabular_nums()
                            .line_height(px(14.0)),
                    )
                    .into_element(),
                2 => ui_row(3.0)
                    .test_id(&format!("ch-bg-upload-fail-{cid}"))
                    .flex_shrink_0()
                    .items_center()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(P::red_soft())
                    .tooltip(oarchat_tooltip(move || {
                        let sum = badge_memo.get();
                        SharedString::from(store.tr_plural(
                            "sidebarBackgroundUploadFailedTooltip",
                            sum.failed_count.max(1) as i64,
                            &[],
                        ))
                    }))
                    .child(shrink_el(tide_icon(I::AlertCircle, 10.5, P::red())))
                    .child(
                        text(move || badge_memo.get().failed_count.to_string())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(P::red())
                            .tabular_nums()
                            .line_height(px(14.0)),
                    )
                    .into_element(),
                3 => ui_row(3.0)
                    .test_id(&format!("ch-bg-att-draft-{cid}"))
                    .flex_shrink_0()
                    .items_center()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(4.5))
                    .bg(P::amber_soft())
                    .tooltip(oarchat_tooltip(move || {
                        let sum = badge_memo.get();
                        SharedString::from(store.tr_plural(
                            "sidebarBackgroundAttachmentsTooltip",
                            sum.ready_count.max(1) as i64,
                            &[],
                        ))
                    }))
                    .child(shrink_el(tide_icon(I::Paperclip, 10.5, P::amber_text())))
                    .child(
                        text(move || badge_memo.get().ready_count.to_string())
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(P::amber_text())
                            .tabular_nums()
                            .line_height(px(14.0)),
                    )
                    .into_element(),
                _ => view().into_element(),
            })
        },
    )
}

fn render_sidebar_ch_row(
    store: ClientStore,
    ch: &ChStub,
    cat_id: uuid::Uuid,
    ri: usize,
    row_h: f32,
) -> View {
    let cid = ch.id;
    let (sel, u_cnt, _emph) = ch_sel_unread(store, cid);
    let is_muted = computed(move || {
        store.channels.with(|cs| {
            cs.iter()
                .find(|c| c.id == cid)
                .is_some_and(|c| matches!(c.notify_level.as_str(), "none" | "mute" | "muted"))
        })
    });
    let show_unread_dot = computed(move || u_cnt.get() > 0 && !is_muted.get());
    let emph_eff = computed(move || sel.get() || show_unread_dot.get());
    let ic = [I::Hash, I::Lock][(ch.kind == "private") as usize];
    let r = sidebar_row_shell(store, format!("sidebar-ch-{}", ch.name), sel, cid, row_h)
        .key(format!("sidebar-ch-row-{cid}"));
    let r = r.on_aux_click(move |ev: &AuxClickEvent| {
        if ev.button == AuxClickButton::Middle {
            store.open_channel_settings(cid);
        }
    });
    let r = attach_channel_row_dnd(r, store, (cid, cat_id, ri), ic, ch.name.clone());
    let lead = shrink_el(tide_icon(ic, 15.0, move || {
        if is_muted.get() && !sel.get() {
            P::ink4()
        } else {
            [P::ink3(), P::ink()][emph_eff.get() as usize]
        }
    }));
    let ch_nm = ch.name.clone();
    let nm_el = flex_min0(view()).child(dynamic(move || {
        let e = emph_eff.get();
        let fw = [FontWeight::NORMAL, FontWeight::SEMIBOLD][e as usize];
        let col = if is_muted.get() && !sel.get() {
            P::ink4()
        } else {
            [P::ink2(), P::ink()][e as usize]
        };
        ui_txt(ch_nm.clone(), 13.0, fw, col).truncate()
    }));
    let left = flex_min0(ui_row(8.0))
        .key("sidebar-row-left")
        .child(lead)
        .child(nm_el);
    let mk_dot = || {
        let d = view().flex_shrink_0().w(px(6.0)).h(px(6.0));
        d.rounded(px(R::FULL)).bg(P::brand_surface())
    };
    let trailing = ui_row(5.0)
        .key("sidebar-row-trailing")
        .flex_shrink_0()
        .items_center()
        .child(render_channel_attachment_badge(store, cid, true))
        .child(when(
            move || is_muted.get(),
            move || shrink_el(tide_icon(I::BellOff, 12.0, P::ink4())),
        ))
        .child(when(move || show_unread_dot.get(), mk_dot));
    r.child(left).child(trailing)
}

fn is_self_user(
    me_id: Option<uuid::Uuid>,
    me_name: &str,
    uid: uuid::Uuid,
    display_name: &str,
) -> bool {
    me_id.is_some_and(|id| id == uid)
        || (me_id.is_none()
            && !me_name.trim().is_empty()
            && display_name.trim().eq_ignore_ascii_case(me_name.trim()))
}

fn render_sidebar_dm_row(
    store: ClientStore,
    dm: &ChStub,
    dcat: uuid::Uuid,
    di: usize,
    row_h: f32,
    compact: bool,
) -> View {
    let cid = dm.id;
    let (nm, nm_m, nm_av) = (dm.name.clone(), dm.name.clone(), dm.name.clone());
    let (sel, u_cnt, emph) = ch_sel_unread(store, cid);
    let peer_memo = computed(move || {
        let me_id = store.current_user_id.get();
        let me_name = store.current_user_name.get();
        enum SidebarPeerLookup {
            Resolved(
                uuid::Uuid,
                Option<String>,
                Option<String>,
                Option<chrono::DateTime<chrono::Utc>>,
            ),
            GroupDm,
            NoParticipantMetadata,
        }
        let (muted, lookup) = store.channels.with(|chs| {
            let Some(c) = chs.iter().find(|c| c.id == cid) else {
                return (false, SidebarPeerLookup::NoParticipantMetadata);
            };
            let muted = matches!(c.notify_level.as_str(), "none" | "mute" | "muted");
            let res = match classify_dm_peer(c, me_id, &me_name) {
                DmPeerLookup::GroupDm => SidebarPeerLookup::GroupDm,
                DmPeerLookup::Resolved(p) => SidebarPeerLookup::Resolved(
                    p.id,
                    p.avatar_url.clone(),
                    p.status_emoji.clone(),
                    p.status_expires_at,
                ),
                DmPeerLookup::NoParticipantMetadata => SidebarPeerLookup::NoParticipantMetadata,
            };
            (muted, res)
        });
        let pick_emoji = |emoji: Option<&str>, expires: Option<chrono::DateTime<chrono::Utc>>| {
            let trimmed = emoji.map(str::trim).filter(|s| !s.is_empty())?;
            let alive = expires.is_none_or(|exp| exp > chrono::Utc::now());
            alive.then(|| trimmed.to_owned())
        };
        let (uid, raw_av, active_emoji) = match lookup {
            SidebarPeerLookup::GroupDm => (None, None, None),
            SidebarPeerLookup::Resolved(pid, p_av, p_emoji, p_exp) => {
                let mem = store.member_index_memo.with(|ix| {
                    ix.by_id(pid).map(|m| {
                        (
                            m.id,
                            m.avatar_url.clone(),
                            m.status_emoji.clone(),
                            m.status_expires_at,
                        )
                    })
                });
                let uid = Some(mem.as_ref().map_or(pid, |m| m.0));
                let raw_av = mem.as_ref().and_then(|m| m.1.clone()).or(p_av);
                let active_emoji = mem
                    .as_ref()
                    .and_then(|m| pick_emoji(m.2.as_deref(), m.3))
                    .or_else(|| pick_emoji(p_emoji.as_deref(), p_exp));
                (uid, raw_av, active_emoji)
            }
            SidebarPeerLookup::NoParticipantMetadata => {
                let mem = store.member_index_memo.with(|ix| {
                    ix.by_name(&nm_m).map(|m| {
                        (
                            m.id,
                            m.avatar_url.clone(),
                            m.status_emoji.clone(),
                            m.status_expires_at,
                        )
                    })
                });
                let uid = mem.as_ref().map(|m| m.0);
                let raw_av = mem.as_ref().and_then(|m| m.1.clone());
                let active_emoji = mem.as_ref().and_then(|m| pick_emoji(m.2.as_deref(), m.3));
                (uid, raw_av, active_emoji)
            }
        };
        (uid, raw_av, active_emoji, muted)
    });
    let has_draft = computed(move || {
        if store.active_channel_id.get() == cid {
            store.composer_draft.with(|d| !d.trim().is_empty())
        } else {
            store
                .channel_drafts
                .with(|m| m.get(&cid).is_some_and(|d| !d.text.trim().is_empty()))
        }
    });
    let (i_uid, i_raw, _, _) = peer_memo.get_untracked();
    let i_av = store
        .resolved_avatar_shared_untracked(i_raw.as_deref())
        .map(|s| s.to_string());
    let i_on = i_uid.is_some_and(|u| store.is_user_online_untracked(u));

    let r = sidebar_row_shell(store, format!("sidebar-dm-{nm}"), sel, cid, row_h)
        .key(format!("sidebar-dm-row-{cid}"));
    let r = r.on_aux_click(move |ev: &AuxClickEvent| {
        if ev.button == AuxClickButton::Middle {
            store.select_channel(cid);
            store.right_panel.set(RP::ChannelSettings);
        }
    });
    let r = attach_dm_row_dnd(r, store, (cid, dcat, di), nm.clone(), i_av, i_on);
    let av_sz = [22.0, 18.0][compact as usize];
    let av_el = shrink_el(dynamic(move || {
        let (uid, raw, _, _) = peer_memo.get();
        reactive_avatar(store, &nm_av, raw.as_deref(), av_sz, true, uid)
    }));
    let nm_el = flex_min0(view()).child(dynamic(move || {
        let muted = peer_memo.with(|(_, _, _, m)| *m);
        let e = sel.get() || (!muted && emph.get());
        let fw = [FontWeight::NORMAL, FontWeight::SEMIBOLD][e as usize];
        let col = if muted && !sel.get() {
            P::ink4()
        } else {
            [P::ink2(), P::ink()][e as usize]
        };
        ui_txt(nm.clone(), 13.0, fw, col).truncate()
    }));
    let emoji_el = dynamic(move || {
        peer_memo.with(|(_, _, em, _)| {
            em.as_ref().map_or_else(view, |e| {
                view()
                    .flex_shrink_0()
                    .child(tc(e.clone(), 11.0, P::ink2()).line_height(px(14.0)))
            })
        })
    });
    let left = ui_row(7.0)
        .flex_1()
        .min_w(px(0.0))
        .key("sidebar-row-left")
        .child(av_el)
        .child(nm_el)
        .child(emoji_el);
    let trailing = ui_row(4.0)
        .key("sidebar-row-trailing")
        .flex_shrink_0()
        .items_center()
        .child(render_channel_attachment_badge(store, cid, true))
        .child(when(
            move || has_draft.get(),
            move || {
                view()
                    .test_id(&format!("sidebar-dm-draft-{cid}"))
                    .flex_shrink_0()
                    .px(px(4.5))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(P::amber_soft())
                    .child(
                        tsb(move || store.tr("draftBadge"), 11.0, P::amber_text())
                            .line_height(px(13.0)),
                    )
            },
        ))
        .child(when(
            move || peer_memo.with(|(_, _, _, m)| *m),
            move || shrink_el(tide_icon(I::BellOff, 12.0, P::ink4())),
        ))
        .child(when(
            move || u_cnt.get() > 0 && !peer_memo.with(|(_, _, _, m)| *m),
            move || {
                shrink_el(dynamic(move || {
                    oarchat_badge(u_cnt.get().to_string(), false)
                }))
            },
        ));
    r.child(left).child(trailing)
}

fn render_sidebar_cat_list(store: ClientStore, st: &SidebarStruct) -> View {
    let row_h = if st.is_touch {
        44.0
    } else {
        [32.0, 24.0][st.compact as usize]
    };
    let cat_hdr_h = if st.is_touch { 34.0 } else { 26.0 };
    let mut col = ui_col(1.0).key("sidebar-cat-list").mt(px(4.0));

    for (sec_i, cat) in st.sections.iter().enumerate() {
        let (cat_id, cat_title) = (cat.id, cat.display_name.clone());
        let btn_tid = if cat.is_default_channels {
            "sidebar-create-channel".to_string()
        } else {
            format!("cat-actions-{cat_id}")
        };
        let tids = (btn_tid, format!("cat-actions-menu-{cat_id}"));
        let cat_p = (cat_id, cat_title.clone());
        let acts = category_actions_menu_button(store, cat_p, (false, cat.is_custom, false), tids)
            .key(format!("sidebar-cat-acts-{cat_id}"));
        let drag_c = DragP::Category(cat_id);
        let hdr = ui_row(4.0)
            .key(format!("sidebar-cat-hdr-{cat_id}"))
            .test_id(&format!("sidebar-cat-header-{cat_id}"));
        let hdr = hdr.relative().w_full().h(px(cat_hdr_h)).px(px(6.0));
        let hdr = bucket_bg(hdr.rounded(px(6.0)).border_1(), store, cat_id);
        let hdr = bucket_bd(hdr, store, cat_id, P::transparent());
        let hdr = hdr.hover(|s| s.bg(P::subtle())).justify_between();
        let hdr = hdr.opacity(move || {
            let hit = store
                .sidebar_drop_target
                .get()
                .is_some_and(|t| t.source() == drag_c);
            [1.0_f32, 0.40_f32][hit as usize]
        });
        let hdr = attach_category_header_dnd(hdr, store, cat_id, cat_title.clone());
        let tog = sidebar_cat_toggle(store, cat_id, !cat.collapsed, cat_title)
            .key(format!("sidebar-cat-tog-{cat_id}"));
        let mut hdr = hdr.child(tog).child(acts);
        if sec_i > 0 {
            hdr = hdr.mt(px(8.0));
        }
        col = col.child(hdr);

        if !cat.collapsed {
            if cat.channels.is_empty() && !cat.is_default_channels {
                let emp = ui_row(0.0)
                    .key(format!("sidebar-cat-empty-{cat_id}"))
                    .test_id(&format!("sidebar-cat-empty-{cat_id}"));
                let emp = emp.w_full().h(px(28.0)).px(px(10.0)).rounded(px(7.0));
                let emp = bucket_bg(emp.border_1(), store, cat_id);
                let emp = bucket_bd(emp, store, cat_id, P::transparent());
                let emp = attach_empty_cat_dnd(emp, store, cat_id);
                let no_ch = tc(move || store.tr("noChannels"), T::MICRO, P::ink4()).truncate();
                col = col.child(emp.child(no_ch));
            } else {
                for (ri, ch) in cat.channels.iter().enumerate() {
                    col = col.child(render_sidebar_ch_row(store, ch, cat_id, ri, row_h));
                }
            }
        }
    }

    if !st.dms.is_empty() {
        let (dcat, dtitle, dopen) = (st.direct_cat_id, st.direct_title.clone(), st.dms_open);
        let tids = (
            "sidebar-create-dm".into(),
            format!("cat-actions-menu-{dcat}"),
        );
        let acts =
            category_actions_menu_button(store, (dcat, dtitle.clone()), (true, false, false), tids)
                .key(format!("sidebar-cat-acts-{dcat}"));
        let dhdr = ui_row(4.0)
            .key(format!("sidebar-dm-hdr-{dcat}"))
            .w_full()
            .h(px(26.0))
            .px(px(6.0))
            .mt(px(14.0));
        let dhdr = dhdr.rounded(px(6.0)).hover(|s| s.bg(P::subtle()));
        let tog =
            sidebar_cat_toggle(store, dcat, dopen, dtitle).key(format!("sidebar-cat-tog-{dcat}"));
        col = col.child(dhdr.justify_between().child(tog).child(acts));
        if dopen {
            for (di, dm) in st.dms.iter().enumerate() {
                col = col.child(render_sidebar_dm_row(
                    store, dm, dcat, di, row_h, st.compact,
                ));
            }
        }
    }
    col
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HomeViewBadgeTone {
    None,
    Brand,
    Amber,
}

#[allow(clippy::too_many_arguments)]
fn render_sidebar_home_view_row(
    store: ClientStore,
    tid: &'static str,
    ic: I,
    dst: RV,
    label_key: &'static str,
    badge_fn: fn(ClientStore) -> u32,
    tone: HomeViewBadgeTone,
    row_h: f32,
) -> View {
    let sel = computed(move || store.rail_view.get() == dst);
    let count = computed(move || {
        if tone == HomeViewBadgeTone::Brand && store.focus_mode.get().active {
            0u32
        } else {
            badge_fn(store)
        }
    });
    let emph = computed(move || sel.get() || (tone == HomeViewBadgeTone::Brand && count.get() > 0));

    let r = ui_pressable(tid, move || navigate_rail_view(store, dst))
        .key(format!("sidebar-home-view-{tid}"))
        .relative()
        .w_full()
        .h(px(row_h))
        .px(px(8.0))
        .rounded(px(8.5))
        .border_1()
        .bg(move || [P::transparent(), P::active_pill()][sel.get() as usize])
        .border_color(move || [P::transparent(), P::line()][sel.get() as usize])
        .hover(move |s| s.bg(move || [P::subtle(), P::active_pill()][sel.get() as usize]))
        .active(|s| s.opacity(0.86))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0));

    let lead = shrink_el(tide_icon(ic, 15.0, move || {
        [P::ink3(), P::ink()][emph.get() as usize]
    }));
    let lbl = flex_min0(view()).child(dynamic(move || {
        let e = emph.get();
        let fw = [FontWeight::MEDIUM, FontWeight::SEMIBOLD][e as usize];
        let col = [P::ink2(), P::ink()][e as usize];
        ui_txt(store.tr(label_key), 13.0, fw, col).truncate()
    }));
    let left = flex_min0(ui_row(8.0)).child(lead).child(lbl);

    let trailing = match tone {
        HomeViewBadgeTone::None => view().into_element(),
        HomeViewBadgeTone::Brand => when(
            move || count.get() > 0,
            move || {
                shrink_el(dynamic(move || {
                    oarchat_badge(fmt_cap99(count.get() as usize), false)
                }))
            },
        )
        .into_element(),
        HomeViewBadgeTone::Amber => when(
            move || count.get() > 0,
            move || {
                shrink_el(
                    center_v(
                        view()
                            .min_w(px(18.0))
                            .h(px(17.0))
                            .px(px(5.5))
                            .rounded(px(R::FULL))
                            .bg(P::amber_soft()),
                    )
                    .child(
                        tsb(
                            move || SharedString::from(fmt_cap99(count.get() as usize)),
                            11.0,
                            P::amber_text(),
                        )
                        .line_height(px(12.0))
                        .tabular_nums(),
                    ),
                )
            },
        )
        .into_element(),
    };
    r.child(left).child(trailing)
}

fn render_sidebar_home_views(store: ClientStore) -> View {
    let layout_memo = computed(move || {
        let _loc = store.locale.get();
        let is_touch = store.viewport_flags_memo.get().is_touch;
        let compact = store.density.get() == MD::Compact;
        let folded = store.home_views_folded.get();
        (is_touch, compact, folded)
    });
    view()
        .test_id("sidebar-home-views")
        .w_full()
        .flex_col()
        .child(dynamic(move || {
            let (is_touch, compact, folded) = layout_memo.get();
            let row_h = if is_touch {
                44.0
            } else {
                [31.0, 24.0][compact as usize]
            };
            let zero_u = |_: ClientStore| 0u32;
            let f_men = ClientStore::unread_mentions_count;
            let f_lat = |s: ClientStore| s.later_ids.with(HashSet::len) as u32;
            let f_thr = ClientStore::unread_threads_count;

            let r_men = render_sidebar_home_view_row(
                store,
                "rail-nav-mentions",
                I::At,
                RV::Mentions,
                "mentionsTitle",
                f_men,
                HomeViewBadgeTone::Brand,
                row_h,
            );
            let r_lat = render_sidebar_home_view_row(
                store,
                "rail-nav-later",
                I::Clock,
                RV::Later,
                "railLater",
                f_lat,
                HomeViewBadgeTone::Amber,
                row_h,
            );
            let r_thr = render_sidebar_home_view_row(
                store,
                "rail-nav-threads",
                I::Threads,
                RV::Threads,
                "railThreads",
                f_thr,
                HomeViewBadgeTone::Brand,
                row_h,
            );

            let mut col = ui_col(1.0)
                .key("sidebar-home-views-col")
                .w_full()
                .child([r_men, r_lat, r_thr]);

            if !folded {
                let r_files = render_sidebar_home_view_row(
                    store,
                    "rail-nav-files",
                    I::Folder,
                    RV::Files,
                    "railFiles",
                    zero_u,
                    HomeViewBadgeTone::None,
                    row_h,
                );
                let r_saved = render_sidebar_home_view_row(
                    store,
                    "rail-nav-saved",
                    I::Bookmark,
                    RV::Saved,
                    "railSaved",
                    zero_u,
                    HomeViewBadgeTone::None,
                    row_h,
                );
                col = col.child([r_files, r_saved]);
            }

            let toggle_h = if is_touch { 36.0 } else { 26.0 };
            let fold_icon = if folded {
                I::ChevronRight
            } else {
                I::ChevronUp
            };
            let fold_lbl = store.tr(if folded {
                "homeViewsShowMore"
            } else {
                "homeViewsShowLess"
            });
            let folded_active =
                computed(move || folded && matches!(store.rail_view.get(), RV::Files | RV::Saved));
            let fold_left = flex_min0(ui_row(7.0))
                .child(shrink_el(tide_icon(fold_icon, 13.0, P::ink3())))
                .child(trunc_f(tm(fold_lbl, 12.0, P::ink3())));
            let fold_right = ui_row(5.0)
                .flex_shrink_0()
                .items_center()
                .child(folded.then(|| tc(store.tr("homeViewsFoldedHint"), 11.0, P::ink4())))
                .child(when(
                    move || folded_active.get(),
                    move || {
                        view()
                            .flex_shrink_0()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(R::FULL))
                            .bg(P::brand_surface())
                    },
                ));
            let fold_btn = ui_pressable("home-views-fold-toggle", move || {
                store
                    .home_views_folded
                    .set(!store.home_views_folded.get_untracked());
            })
            .w_full()
            .h(px(toggle_h))
            .px(px(8.0))
            .mt(px(1.0))
            .rounded(px(7.5))
            .hover(|s| s.bg(P::subtle()))
            .active(|s| s.opacity(0.84))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(fold_left)
            .child(fold_right);

            // Spacing-first proximity between sidebar groups instead of decorative hairlines.
            let sep = view().w_full().h(px(10.0));

            col.child(fold_btn).child(sep)
        }))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarMode {
    Docked,
    Drawer,
    BookFill,
}

pub fn workspace_channel_sidebar(store: ClientStore, _top_inset: f32) -> View {
    workspace_channel_sidebar_inner(store, SidebarMode::Docked)
}

pub fn workspace_channel_sidebar_drawer(store: ClientStore) -> View {
    workspace_channel_sidebar_inner(store, SidebarMode::Drawer)
}

/// Flexible-width channel sidebar hosted inside the left pane of a `BookVertical`
/// half-folded split, filling `[rail_width..hinge_left - 6pt]` without straddling the crease.
pub fn workspace_channel_sidebar_book(store: ClientStore) -> View {
    workspace_channel_sidebar_inner(store, SidebarMode::BookFill)
}

fn workspace_channel_sidebar_inner(store: ClientStore, mode: SidebarMode) -> View {
    let as_drawer = mode == SidebarMode::Drawer;
    let vp_init = store.viewport.get_untracked();
    let touch = vp_init.is_touch;
    let layout = SidebarChromeLayout::resolve(&vp_init);

    let struct_memo = computed(move || {
        let _loc = store.locale.get();
        let is_touch = store.viewport_flags_memo.get().is_touch;
        let compact = store.density.get() == MD::Compact;
        let sections = collect_regular_sections(store);
        let (direct_cat_id, dms_stubs) = store.resolved_dm_stubs();
        let dms = dms_stubs
            .into_iter()
            .map(|(id, name, kind)| ChStub { id, name, kind })
            .collect();
        let by_cat = store.channel_categories.with(|cs| {
            cs.iter()
                .find(|c| c.kind == "direct")
                .map(|c| c.display_name(store))
        });
        let direct_title = by_cat.unwrap_or_else(|| store.tr("directMessages"));
        let dms_open = store.dms_expanded.get();
        let s = SidebarStruct {
            compact,
            is_touch,
            sections,
            direct_cat_id,
            direct_title,
            dms_open,
            dms,
        };
        Arc::new(s)
    });
    let channel_list = dynamic(move || render_sidebar_cat_list(store, &struct_memo.get()));

    let name_ref = element_ref();
    let name_act = move || store.user_menu_source.get() == 2;
    let name_content = dynamic(move || {
        let _loc = store.locale.get();
        let nm = store.current_user_name.get();
        let focus_on = store.focus_mode.get().active;
        let title_opt = (!focus_on).then(|| store.normalized_user_title()).flatten();
        let mut r = ui_row(6.0).w_full().min_w(px(0.0)).overflow_hidden().child(
            view()
                .min_w(px(0.0))
                .flex_shrink(1.0)
                .child(tsb(nm, 13.0, P::ink()).truncate()),
        );
        if let Some(ttl) = title_opt {
            r = r.child(
                view().min_w(px(0.0)).flex_shrink(1.0).child(
                    tc(ttl, 12.0, P::ink3())
                        .test_id("sidebar-user-title")
                        .truncate(),
                ),
            );
        }
        r
    });
    let user_trig = ui_pressable("sidebar-user-trigger", move || {
        store.workspace_menu_open.set(false);
        let next = if store.user_menu_source.get_untracked() == 2 {
            0
        } else {
            2
        };
        store.user_menu_source.set(next);
    })
    .element_ref(&name_ref)
    .flex_1()
    .min_w(px(0.0))
    .px(px(4.0))
    .py(px(6.0))
    .rounded(px(8.0))
    .bg(move || [P::transparent(), row_press_wash()][name_act() as usize])
    .hover(|s| s.bg(row_hover_wash()))
    .active(|s| s.opacity(1.0).bg(row_press_wash()));
    let user_trig =
        with_tip(user_trig, store, "settingsNotificationsFocusMenu").child(name_content);
    let name_pop = when(name_act, move || {
        desktop_user_menu_overlay(store, &name_ref, Align::Start)
    });
    let left_user = view()
        .flex_1()
        .min_w(px(0.0))
        .child(user_trig)
        .child(name_pop);

    let pill_ref = element_ref();
    let pill_act = move || store.user_menu_source.get() == 3;
    let status_slot = dynamic(move || {
        let _loc = store.locale.get();
        let focus = store.focus_mode.get();
        if focus.active {
            let lbl = focus_status_label(store, focus.until);
            let dot = view()
                .flex_shrink_0()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(R::FULL))
                .bg(P::amber());
            let txt_el = tm(lbl, 11.0, P::ink2()).tabular_nums().truncate();
            let b = ui_pressable("sidebar-focus-indicator", move || {
                store.user_menu_source.set(0);
                store.clear_focus();
            })
            .flex_shrink_0()
            .max_w(px(132.0))
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(R::FULL))
            .bg(P::recessed_pill())
            .border_1()
            .border_color(P::line())
            .hover(|s| {
                s.bg(P::recessed_pill_hover())
                    .border_color(P::line_strong())
            })
            .active(|s| s.opacity(0.84))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(dot)
            .child(view().min_w(px(0.0)).flex_shrink(1.0).child(txt_el));
            return with_tip(b, store, "settingsNotificationsFocusEnd").into_element();
        }

        let conn = store.connection_ui_state();
        let rm = store.reduce_motion_memo.get();
        let (online_text, conn_dot_color) = match conn {
            ConnectionUiState::Online | ConnectionUiState::ConnectingQuiet => {
                (store.tr("online"), P::green_dot())
            }
            ConnectionUiState::ConnectingVisible => {
                (store.tr("statusConnectingEllipsis"), P::amber())
            }
            ConnectionUiState::SyncingVisible => (store.tr("statusSyncing"), P::accent()),
            ConnectionUiState::Offline => (store.tr("offline"), P::ink4()),
        };
        let status = store.active_user_status();
        let inner = match conn {
            ConnectionUiState::ConnectingVisible => ui_row(5.0)
                .min_w(px(0.0))
                .child(oarchat_loading_spinner(
                    11.5,
                    P::ink2(),
                    P::line_strong(),
                    rm,
                ))
                .child(
                    view()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .child(tm(online_text, 12.0, P::ink2()).truncate()),
                ),
            ConnectionUiState::SyncingVisible => ui_row(5.0)
                .min_w(px(0.0))
                .child(oarchat_loading_spinner(
                    11.5,
                    P::accent(),
                    P::accent_border(),
                    rm,
                ))
                .child(
                    view()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .child(tm(online_text, 12.0, P::accent()).truncate()),
                ),
            ConnectionUiState::Offline => {
                let dot = view()
                    .flex_shrink_0()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(P::amber());
                ui_row(5.0).min_w(px(0.0)).child(dot).child(
                    view()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .child(tm(online_text, 12.0, P::amber_text()).truncate()),
                )
            }
            ConnectionUiState::Online | ConnectionUiState::ConnectingQuiet => match status {
                Some((em, tx, _)) if !em.is_empty() => {
                    let label = if tx.is_empty() {
                        format!("{em} {online_text}")
                    } else {
                        format!("{em} {tx}")
                    };
                    view()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .child(tm(label, 12.0, P::ink2()).truncate())
                }
                Some((_, tx, _)) => {
                    let dot = view()
                        .flex_shrink_0()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(conn_dot_color);
                    let label = if tx.is_empty() { online_text } else { tx };
                    ui_row(5.0).min_w(px(0.0)).child(dot).child(
                        view()
                            .min_w(px(0.0))
                            .flex_shrink(1.0)
                            .child(tm(label, 12.0, P::ink2()).truncate()),
                    )
                }
                None => {
                    let dot = view()
                        .flex_shrink_0()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(conn_dot_color);
                    ui_row(5.0).min_w(px(0.0)).child(dot).child(
                        view()
                            .min_w(px(0.0))
                            .flex_shrink(1.0)
                            .child(tm(online_text, 12.0, P::ink2()).truncate()),
                    )
                }
            },
        };

        let b = ui_pressable("rail-focus-toggle", move || {
            store.workspace_menu_open.set(false);
            let next = if store.user_menu_source.get_untracked() == 3 {
                0
            } else {
                3
            };
            store.user_menu_source.set(next);
        })
        .element_ref(&pill_ref)
        .flex_shrink_0()
        .max_w(px(110.0))
        .h(px(24.0))
        .px(px(8.5))
        .rounded(px(R::FULL))
        .bg(move || [P::recessed_pill(), P::recessed_pill_hover()][pill_act() as usize])
        .border_1()
        .border_color(P::line())
        .hover(|s| {
            s.bg(P::recessed_pill_hover())
                .border_color(P::line_strong())
        })
        .active(|s| s.opacity(0.84))
        .flex_row()
        .items_center()
        .child(inner);
        let pop = when(pill_act, move || {
            desktop_user_menu_overlay(store, &pill_ref, Align::End)
        });
        view()
            .flex_shrink_0()
            .child(with_tip(b, store, "settingsNotificationsFocusMenu"))
            .child(pop)
            .into_element()
    });

    let (lpad, rpad) = if as_drawer && touch {
        (10.0, 10.0)
    } else {
        (
            layout.channel_left_pad,
            SidebarChromeLayout::CHANNEL_RIGHT_PAD,
        )
    };
    let footer = ui_row(6.0).h(px(50.0)).ml(px(lpad)).mr(px(rpad));
    let footer = footer.border_t_1().border_color(P::line());
    let footer = footer
        .justify_between()
        .overflow_hidden()
        .child(left_user)
        .child(status_slot);

    let ws_title = flex_min0(view().test_id("sidebar-ws-title"))
        .min_h(px(if touch { 44.0 } else { 28.0 }))
        .py(px(2.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .window_drag(!touch)
        .tooltip(oarchat_tooltip(move || {
            SharedString::from(active_ws_name(store))
        }))
        .child(
            ui_heading(
                move || active_ws_name(store),
                if touch { T::TITLE } else { T::BODY_MOBILE },
                P::ink(),
            )
            .test_id("sidebar-ws-title-text")
            .flex_1()
            .min_w(px(0.0))
            .line_height(px(if touch {
                T::TITLE_LINE_HEIGHT_PX
            } else {
                T::BODY_MOBILE_LINE_HEIGHT_PX
            }))
            .letter_spacing(px(T::TRACKING_TITLE_PX))
            .truncate(),
        );

    let cmd_k = ui_pressable("desktop-cmd-k-trigger", move || {
        store.close_pad_sidebar_drawer();
        store.open_command_palette();
    });
    let cmd_k = if touch {
        let b = cmd_k
            .flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(10.0))
            .hover(|s| s.bg(P::well()))
            .active(|s| s.scale(0.94).opacity(0.84));
        with_tip(center_v(b), store, "search").child(tide_icon(I::Search, 16.5, P::ink2()))
    } else {
        let b = cmd_k
            .flex_shrink_0()
            .w(px(28.0))
            .h(px(28.0))
            .rounded(px(8.0))
            .hover(|s| s.bg(P::well()))
            .active(|s| s.scale(0.94).opacity(0.84));
        with_tip(center_v(b), store, "search").child(tide_icon(I::Search, 15.0, P::ink2()))
    };

    let drawer_close = as_drawer.then(|| {
        let btn_sz = if touch { 44.0 } else { 28.0 };
        let b = ui_pressable("pad-drawer-close-btn", move || {
            store.close_pad_sidebar_drawer();
        })
        .flex_shrink_0()
        .w(px(btn_sz))
        .h(px(btn_sz))
        .rounded(px(8.0))
        .hover(|s| s.bg(P::well()))
        .active(|s| s.scale(0.94).opacity(0.84));
        with_tip(center_v(b), store, "sidebarCloseTooltip").child(tide_icon(
            I::PanelLeft,
            if touch { 17.5 } else { 15.0 },
            P::ink2(),
        ))
    });

    let hdr_h = if touch {
        44.0
    } else {
        SidebarChromeLayout::SIDEBAR_HEADER_HEIGHT
    };
    let mut top_hdr = ui_row(8.0).w_full().h(px(hdr_h));
    top_hdr = top_hdr.pl(px(lpad + 6.0)).pr(px(rpad)).overflow_hidden();
    top_hdr = top_hdr.justify_between();
    if !touch {
        top_hdr = top_hdr.window_drag(true);
    }
    let mut top_right = ui_row(2.0).flex_shrink_0().child(cmd_k);
    if let Some(close_btn) = drawer_close {
        top_right = top_right.child(close_btn);
    }
    let top_hdr = top_hdr.child(ws_title).child(top_right);

    let home_views = render_sidebar_home_views(store);
    let body = view().w_full().pl(px(lpad)).pr(px(rpad)).pt(px(2.0));
    let body = body.pb(px(12.0)).flex_col();
    let body = body.child(home_views).child(channel_list);
    let sc = scroll()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .fading_edge_length(|| vertical_feed_fade(K_COMPACT_VERTICAL_FADE_PT));

    let root = match mode {
        SidebarMode::Drawer => view()
            .test_id("pad-channel-sidebar-drawer-body")
            .size_full()
            .bg(P::canvas())
            .pt(px(layout.header_top_inset))
            .flex_col(),
        SidebarMode::BookFill => view()
            .test_id("desktop-channel-sidebar")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .pt(px(layout.header_top_inset))
            .flex_col(),
        SidebarMode::Docked => {
            let ch_w = computed(move || {
                let c = store.viewport_chrome_memo.get();
                let vf = store.viewport_flags_memo.get();
                if c.controls_side == WindowControlsSide::Leading {
                    SidebarChromeLayout::CHANNEL_INNER_WIDTH
                        + 2.0
                        + SidebarChromeLayout::CHANNEL_RIGHT_PAD
                } else if vf.is_touch {
                    let inner_w = if store.viewport.get().width < 960.0 {
                        204.0
                    } else {
                        SidebarChromeLayout::PAD_CHANNEL_INNER_WIDTH
                    };
                    inner_w + 6.0 + SidebarChromeLayout::CHANNEL_RIGHT_PAD
                } else {
                    SidebarChromeLayout::CHANNEL_INNER_WIDTH
                        + 6.0
                        + SidebarChromeLayout::CHANNEL_RIGHT_PAD
                }
            });
            view()
                .test_id("desktop-channel-sidebar")
                .w(move || px(ch_w.get()))
                .h_full()
                .pt(px(layout.header_top_inset))
                .flex_col()
        }
    };
    root.child(top_hdr)
        .child(sc.child(body))
        .child(crate::desktop_updater::desktop_updater_sidebar_card(
            store, lpad, rpad,
        ))
        .child(footer)
}

fn render_island_left_inner(store: ClientStore, show_topic_memo: Memo<bool>) -> View {
    let meta = store.active_channel_meta_memo.get().unwrap_or_default();
    let (is_dm, is_priv) = (meta.kind == "dm", meta.kind == "private");
    let cid = meta.id;
    let (is_group_dm, group_part_ids): (bool, Vec<uuid::Uuid>) = if is_dm {
        store.channels.with_untracked(|cs| {
            cs.iter()
                .find(|c| c.id == cid && c.is_group_direct())
                .map_or((false, Vec::new()), |c| {
                    (true, c.participants.iter().map(|pt| pt.id).collect())
                })
        })
    } else {
        (false, Vec::new())
    };
    let name = if cid.is_nil() {
        store.tr("authAmbientChannelName")
    } else {
        meta.name
    };
    let topic = meta.topic;
    let has_topic = !topic.trim().is_empty() && !is_dm && show_topic_memo.get();
    let dm_peer = if is_group_dm {
        None
    } else {
        dm_peer_of(store, cid, is_dm, &name)
    };
    let unset = store.tr("settingsAccountTitleUnset");
    let dm_ttl = dm_peer
        .as_ref()
        .map(|m| m.title.trim().to_string())
        .filter(|s| !s.is_empty() && s != &unset);
    let dm_st = dm_peer.as_ref().and_then(|m| m.active_status());
    let has_dm_meta = is_dm && (dm_ttl.is_some() || dm_st.is_some() || is_group_dm);

    let badge = if is_group_dm {
        let b = view().flex_shrink_0().w(px(24.0)).h(px(24.0));
        let b = b.rounded(px(R::XS)).bg(P::subtle()).border_1();
        center_v(b.border_color(P::line())).child(tide_icon(I::Users, 13.0, P::ink2()))
    } else if is_dm {
        let pid = dm_peer.as_ref().map(|m| m.id);
        let av = dm_peer.as_ref().and_then(|m| m.avatar_url.as_deref());
        shrink_el(reactive_avatar(store, &name, av, 24.0, true, pid))
    } else {
        let ic = [I::Hash, I::Lock][is_priv as usize];
        let b = view().flex_shrink_0().w(px(24.0)).h(px(24.0));
        let b = b.rounded(px(R::XS)).bg(P::subtle()).border_1();
        center_v(b.border_color(P::line())).child(tide_icon(ic, 13.0, P::ink2()))
    };

    let nm_txt = tb(name, 15.0, P::ink()).truncate();
    let nm_box = if has_topic || has_dm_meta {
        let v = view().min_w(px(0.0)).max_w(px(220.0)).overflow_hidden();
        v.child(nm_txt)
    } else {
        flex_min0(view()).child(nm_txt)
    };

    let mut trig = if is_dm {
        let pid = dm_peer.as_ref().map(|m| m.id);
        let b = ui_row(8.0).test_id("header-dm-profile-btn").min_w(px(0.0));
        let b = b
            .overflow_hidden()
            .px(px(5.0))
            .py(px(3.0))
            .rounded(px(R::SM));
        let mut b = b.child(badge).child(nm_box);
        if is_group_dm {
            b = b
                .role(AccessibilityRole::Button)
                .cursor_pointer()
                .window_drag(false)
                .transition()
                .hover(|s| s.bg(P::subtle()))
                .active(|s| s.opacity(0.84))
                .on_press(move |_: &()| store.open_channel_settings(cid));
            let total_s = group_part_ids.len().to_string();
            let sum = tc(
                move || {
                    let on = group_part_ids
                        .iter()
                        .filter(|id| store.watch_user_online(**id))
                        .count();
                    store.tr_args(
                        "dmGroupOnlineSummary",
                        &[("total", &total_s), ("online", &on.to_string())],
                    )
                },
                T::CAPTION,
                P::ink3(),
            )
            .tabular_nums()
            .truncate();
            b = b.child(sum);
        } else if let Some(uid) = pid {
            b = b.role(AccessibilityRole::Button).cursor_pointer();
            b = b
                .window_drag(false)
                .transition()
                .hover(|s| s.bg(P::subtle()));
            b = b.active(|s| s.opacity(0.84));
            b = b.on_press(move |_: &()| store.overlay.set(Some(Ov::MemberProfile(uid))));
        } else if !cid.is_nil() {
            b = b
                .role(AccessibilityRole::Button)
                .cursor_pointer()
                .window_drag(false)
                .transition()
                .hover(|s| s.bg(P::subtle()))
                .active(|s| s.opacity(0.84))
                .on_press(move |_: &()| store.open_channel_settings(cid));
        }
        if let Some(ref dt) = dm_ttl {
            b = b.child(crate::message_stream::render_sender_title_badge(
                pid,
                Some(dt.as_str()),
            ));
        }
        if let Some((ref em, ref tx)) = dm_st {
            b = b.child(crate::message_stream::render_sender_status_badge(
                pid, em, tx,
            ));
        }
        b
    } else {
        let cid = meta.id;
        let b = ui_pressable("header-channel-title-btn", move || {
            store.open_channel_settings(cid)
        });
        let b = b.min_w(px(0.0)).overflow_hidden().px(px(5.0)).py(px(3.0));
        let b = b.rounded(px(R::SM)).hover(|s| s.bg(P::subtle()));
        let b = with_tip(b, store, "channelSettingsEditTooltip");
        let b = b.flex_row().items_center().gap(px(8.0));
        b.child(badge).child(nm_box)
    };
    if !has_topic {
        trig = trig.flex_1();
    }
    let left = ui_row(6.0).w_full().min_w(px(0.0)).overflow_hidden();
    let mut left = left.child(trig);
    if has_topic {
        let sep = view().flex_shrink_0().w(px(1.0)).h(px(14.0)).bg(P::line());
        let tp = flex_min0(view()).tooltip(oarchat_tooltip(topic.clone()));
        let tp = tp.child(tc(topic, T::CAPTION, P::ink3()).truncate());
        left = left.child(sep).child(tp);
    }
    left.key(if is_dm {
        "island-hdr-dm"
    } else {
        "island-hdr-ch"
    })
}

pub(crate) fn render_sidebar_toggle_btn(store: ClientStore) -> impl IntoElement {
    let show = computed(move || {
        let vf = store.viewport_flags_memo.get();
        if vf.fold_kind == oarchat_ui::FoldPostureKind::BookVertical {
            return false;
        }
        vf.is_pad_shell || vf.sidebar_as_drawer || store.sidebar_collapsed_desktop.get()
    });
    let has_hidden_unread = computed(move || {
        let vf = store.viewport_flags_memo.get();
        let sidebar_hidden = if vf.sidebar_as_drawer {
            !store.pad_sidebar_drawer_open.get()
        } else {
            store.sidebar_collapsed_desktop.get()
        };
        if !sidebar_hidden || store.focus_mode.get().active {
            return false;
        }
        let active_cid = store.active_channel_id.get();
        store.channel_unread_map_memo.with(|m| {
            m.iter()
                .any(|(&cid, &(u, mn))| cid != active_cid && (u > 0 || mn > 0))
        })
    });
    let is_active = move || {
        let vf = store.viewport_flags_memo.get();
        if vf.sidebar_as_drawer {
            store.pad_sidebar_drawer_open.get()
        } else {
            store.sidebar_collapsed_desktop.get()
        }
    };
    when(
        move || show.get(),
        move || {
            let touch = store.viewport.get_untracked().is_touch;
            let sz = if touch { 44.0 } else { 30.0 };
            let ic_sz = if touch { 17.5 } else { 15.5 };
            let b = ui_pressable("header-btn-sidebar-toggle", move || {
                store.toggle_channel_sidebar();
            })
            .relative()
            .flex_shrink_0()
            .w(px(sz))
            .h(px(sz))
            .rounded(px(if touch { 10.0 } else { 8.0 }))
            .border_1()
            .bg(move || [P::transparent(), P::accent_soft()][is_active() as usize])
            .border_color(move || [P::transparent(), P::accent_border()][is_active() as usize])
            .hover(move |s| s.bg(move || [P::subtle(), P::accent_soft()][is_active() as usize]))
            .active(|s| s.opacity(0.80));
            let ic = tide_icon(I::PanelLeft, ic_sz, move || {
                [P::ink2(), P::accent()][is_active() as usize]
            });
            let dot = when(
                move || has_hidden_unread.get(),
                move || {
                    let (dt, dr) = if touch { (8.0, 8.0) } else { (4.0, 4.0) };
                    view()
                        .test_id("sidebar-toggle-unread-dot")
                        .absolute()
                        .top(px(dt))
                        .right(px(dr))
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(R::FULL))
                        .bg(P::brand_surface())
                        .border_1()
                        .border_color(P::surface())
                },
            );
            with_tip(center_v(b), store, "sidebarToggleTooltip")
                .child(ic)
                .child(dot)
        },
    )
}

fn render_island_left_cluster(store: ClientStore) -> View {
    let show_topic_memo = computed(move || {
        let vp_now = store.viewport.get();
        let vf_now = store.viewport_flags_memo.get();
        let right_docked_open =
            store.right_panel.get() != RP::None && !vf_now.right_panel_as_overlay;
        let sidebar_docked_open =
            !vf_now.sidebar_as_drawer && !store.sidebar_collapsed_desktop.get();
        let scl = SidebarChromeLayout::resolve(&vp_now);
        let approx_main_w = vp_now.width
            - scl.rail_width
            - if sidebar_docked_open {
                scl.channel_width
            } else {
                0.0
            }
            - if right_docked_open { 356.0 } else { 0.0 };
        approx_main_w >= 620.0
    });
    flex_min0(ui_row(4.0))
        .child(render_sidebar_toggle_btn(store))
        .child(flex_min0(view()).child(dynamic(move || {
            render_island_left_inner(store, show_topic_memo)
        })))
}

fn render_island_more_pop(
    store: ClientStore,
    anch: &ElementRef,
    more_open: Signal<bool>,
    compact_header: bool,
) -> Overlay {
    let more_item = move |tid: &'static str,
                          ic: I,
                          lk: &'static str,
                          badge: Option<String>,
                          cb: Box<dyn Fn()>| {
        let b = ui_pressable(tid, move || {
            more_open.set(false);
            cb();
        });
        let b = b.w_full().h(px(34.0)).px(px(10.0)).rounded(px(7.0));
        let b = with_sheet_row_feedback(b, false, false, false);
        let t = ui_txt(store.t(lk), 13.0, FontWeight::NORMAL, P::ink()).truncate();
        let lead = ui_row(9.0)
            .flex_1()
            .min_w(px(0.0))
            .child(tide_icon(ic, 15.0, P::ink2()))
            .child(t);
        let mut row = b
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(lead);
        if let Some(bdg) = badge {
            let pill = center_v(
                view()
                    .flex_shrink_0()
                    .h(px(18.0))
                    .px(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line()),
            )
            .child(tsb(bdg, 11.0, P::ink3()).tabular_nums());
            row = row.child(pill);
        }
        row
    };
    let c_th = Box::new(move || {
        if store.right_panel.get() == RP::Thread {
            store.right_panel.set(RP::None);
        } else if let Some(fid) = store.active_channel_messages_memo.with_untracked(|ms| {
            ms.iter()
                .find(|m| m.parent_id.is_none() && m.reply_count > 0)
                .map(|m| m.id)
        }) {
            store.open_thread(fid);
        } else {
            store.rail_view.set(RV::Threads);
        }
    });
    let r_th = more_item("header-more-threads", I::Threads, "railThreads", None, c_th);
    let c_fl = Box::new(move || {
        let cid = store.active_channel_id.get_untracked();
        store.open_workspace_files((!cid.is_nil()).then_some(cid));
    });
    let r_fl = more_item("header-more-files", I::Folder, "railFiles", None, c_fl);
    let c_nb = Box::new(move || {
        store.set_right_panel_adaptive(RP::ChannelNotebook);
        crate::notebook_api::hydrate_notebook(store);
    });
    let r_nb = more_item(
        "header-more-notebook",
        I::BookOpen,
        "notebookChannelPanelTitle",
        None,
        c_nb,
    );
    let c_iss = Box::new(move || {
        store.set_right_panel_adaptive(RP::ChannelIssues);
        crate::issues_api::hydrate_issues(store, false);
    });
    let r_iss = more_item(
        "header-more-issues",
        I::Issues,
        "issuesChannelPanelTitle",
        None,
        c_iss,
    );
    let (is_dm, is_group_dm) = store.channels.with_untracked(|cs| {
        let cid = store.active_channel_id.get_untracked();
        cs.iter()
            .find(|c| c.id == cid)
            .map_or((false, false), |c| (c.kind == "dm", c.is_group_direct()))
    });
    let mk_sep = || {
        view()
            .w_full()
            .h(px(1.0))
            .my(px(3.0))
            .px(px(5.0))
            .child(view().size_full().bg(P::line()))
    };
    let c_st = Box::new(move || store.open_channel_settings(store.active_channel_id.get()));
    let k_cs = if is_group_dm {
        "groupDmSettingsTitle"
    } else if is_dm {
        "dmDetailsTitle"
    } else {
        "channelSettingsMenu"
    };
    let r_st = more_item("header-more-settings", I::Settings, k_cs, None, c_st);
    let c_ex = Box::new(move || {
        let cid = store.active_channel_id.get();
        if cid.is_nil() {
            return;
        }
        let name = store
            .active_channel_meta_memo
            .get_untracked()
            .map(|m| m.name)
            .unwrap_or_default();
        store.overlay.set(Some(Ov::ExportChannel {
            channel_id: cid,
            name,
        }));
    });
    let r_ex = more_item(
        "header-more-export-channel",
        I::Download,
        if is_dm {
            "dmExportMenu"
        } else {
            "exportChannelMenu"
        },
        None,
        c_ex,
    );
    let mut col = view().flex_col().gap(px(2.0));
    if compact_header {
        let member_cnt = store.members.with_untracked(Vec::len);
        let pinned_cnt = store
            .active_channel_meta_memo
            .get_untracked()
            .map_or(0, |m| m.pinned_count);
        let c_mem = Box::new(move || {
            let next = if store.right_panel.get_untracked() == RP::Members {
                RP::None
            } else {
                RP::Members
            };
            store.set_right_panel_adaptive(next);
        });
        let r_mem = more_item(
            "header-more-members",
            I::Users,
            "membersTooltip",
            Some(member_cnt.to_string()),
            c_mem,
        );
        let c_pin = Box::new(move || {
            if store.right_panel.get_untracked() == RP::Pinned {
                store.right_panel.set(RP::None);
            } else {
                store.open_pinned_panel();
            }
        });
        let r_pin = more_item(
            "header-more-pinned",
            I::Pin,
            "pinnedTooltip",
            Some(pinned_cnt.to_string()),
            c_pin,
        );
        let c_nt = Box::new(move || {
            store.channel_notify_menu_open.set(true);
        });
        let r_nt = more_item(
            "header-more-notify",
            I::Bell,
            "settingsNotificationsChannelMenuTooltip",
            None,
            c_nt,
        );
        col = col.child([r_mem, r_pin, r_nt, mk_sep()]);
    }
    col = col.child([r_th, r_fl]);
    if !is_dm {
        col = col.child([r_nb, r_iss]);
    }
    let col = col.child([mk_sep(), r_ex, r_st]);
    anchored_end_popover(
        store,
        anch,
        more_open,
        "header-more-menu",
        220.0,
        store.viewport.get_untracked().reduce_motion,
        col,
    )
}

pub fn channel_island_header(store: ClientStore) -> View {
    let more_open = signal(false);
    let more_ref = element_ref();
    let more_anch = more_ref;
    let touch_hdr = store.viewport.get_untracked().is_touch;

    // Companion narrow desktop (`island < 520pt`, e.g. 520..679pt windows): progressively fold
    // Members / Pinned / Notifications into the `⋯` popover so the single-row desktop header
    // preserves full channel title room & zero collision with Windows 138x32 caption buttons.
    let compact_hdr_memo = computed(move || {
        let vp_now = store.viewport.get();
        let vf_now = store.viewport_flags_memo.get();
        if vf_now.is_touch {
            return false;
        }
        let right_docked_open =
            store.right_panel.get() != RP::None && !vf_now.right_panel_as_overlay;
        let sidebar_docked_open =
            !vf_now.sidebar_as_drawer && !store.sidebar_collapsed_desktop.get();
        let scl = SidebarChromeLayout::resolve(&vp_now);
        let approx_main_w = vp_now.width
            - scl.rail_width
            - if sidebar_docked_open {
                scl.channel_width
            } else {
                0.0
            }
            - if right_docked_open { 356.0 } else { 0.0 }
            - 8.0;
        approx_main_w < 520.0
    });

    let full_tools_group = when(
        move || !compact_hdr_memo.get(),
        move || {
            let m_act = move || store.right_panel.get() == RP::Members;
            let members_btn = ui_pressable("header-btn-members", move || {
                more_open.set(false);
                store.set_right_panel_adaptive([RP::Members, RP::None][m_act() as usize]);
            });
            let members_btn = members_btn
                .h(px(if touch_hdr { 44.0 } else { 30.0 }))
                .pl(px(if touch_hdr { 8.0 } else { 5.0 }))
                .pr(px(if touch_hdr { 10.0 } else { 8.0 }));
            let members_btn = members_btn.rounded(px(R::FULL)).border_1();
            let members_btn =
                members_btn.bg(move || [P::transparent(), P::accent_soft()][m_act() as usize]);
            let members_btn = members_btn
                .border_color(move || [P::transparent(), P::accent_border()][m_act() as usize]);
            let members_btn = members_btn
                .hover(move |s| s.bg(move || [P::subtle(), P::accent_soft()][m_act() as usize]));
            let members_btn = members_btn.active(|s| s.opacity(0.82)).flex_row();
            let members_btn = with_tip(
                members_btn.items_center().gap(px(6.0)),
                store,
                "membersTooltip",
            );
            let stack_memo = computed(move || {
                let tight = store.viewport_flags_memo.get().is_narrow_header
                    && store.right_panel.get() != RP::None;
                let (cnt, top3) = store.members.with(|ms| {
                    let t = ms
                        .iter()
                        .take(3)
                        .map(|m| (m.id, m.display_name.clone(), m.avatar_url.clone()))
                        .collect::<Vec<_>>();
                    (ms.len(), t)
                });
                (tight, m_act(), cnt, top3)
            });
            let members_btn = members_btn.child(dynamic(move || {
                let (tight, act, cnt, top3) = stack_memo.get();
                let fg = [P::ink2(), P::accent()][act as usize];
                let use_icon = tight || top3.is_empty();
                let lead = if use_icon {
                    tide_icon(I::Users, 14.5, fg)
                } else {
                    top3.into_iter()
                        .enumerate()
                        .fold(ui_row(0.0), |st, (i, (uid, nm, av))| {
                            let ring = view().rounded(px(R::FULL)).border_1();
                            let ring = ring.border_color(P::surface());
                            let ring = ring.child(reactive_user_avatar(
                                store,
                                Some(uid),
                                &nm,
                                av.as_deref(),
                                20.0,
                                true,
                                None,
                            ));
                            st.child(if i > 0 { ring.ml(px(-6.0)) } else { ring })
                        })
                };
                let cnt_t = tsb(cnt.to_string(), 12.0, fg).tabular_nums();
                let row_key = if use_icon {
                    "hdr-mem-icon"
                } else {
                    "hdr-mem-stack"
                };
                ui_row(6.0).key(row_key).child(lead).child(cnt_t)
            }));

            let p_act = move || store.right_panel.get() == RP::Pinned;
            let pinned_cnt = dynamic(move || {
                let cnt = store
                    .active_channel_meta_memo
                    .get()
                    .map_or(0, |m| m.pinned_count);
                if cnt == 0 {
                    return view();
                }
                let fg = [P::ink3(), P::accent()][p_act() as usize];
                view().child(tsb(cnt.to_string(), 11.0, fg).tabular_nums())
            });
            let pin_cb = move || {
                more_open.set(false);
                if p_act() {
                    store.right_panel.set(RP::None);
                } else {
                    store.open_pinned_panel();
                }
            };
            let p_sp = ("header-btn-pinned", I::Pin, "pinnedTooltip");
            let pinned_btn = header_tool_btn(p_sp, store, p_act, pin_cb);
            let pinned_btn = pinned_btn.flex_row().gap(px(4.0)).child(pinned_cnt);

            let n_sp = (
                "header-btn-notify",
                I::Bell,
                "settingsNotificationsChannelMenuTooltip",
            );
            let n_act = move || store.channel_notify_menu_open.get();
            let n_cb = move || {
                more_open.set(false);
                store
                    .channel_notify_menu_open
                    .set(!store.channel_notify_menu_open.get());
            };
            let notify_btn = header_tool_btn(n_sp, store, n_act, n_cb);
            let vsep = view().w(px(1.0)).h(px(16.0)).mx(px(6.0)).bg(P::line());
            ui_row(2.0).child([members_btn, vsep, notify_btn, pinned_btn])
        },
    );

    let nb_act = move || store.right_panel.get() == RP::ChannelNotebook;
    let nb_sp = (
        "header-btn-channel-notebook",
        I::BookOpen,
        "notebookChannelPanelTitle",
    );
    let notebook_btn = when(
        move || {
            !compact_hdr_memo.get()
                && !store.viewport_flags_memo.get().is_narrow_header
                && !store
                    .active_channel_meta_memo
                    .get()
                    .is_some_and(|m| m.kind == "dm")
        },
        move || {
            let nb_cb = move || {
                more_open.set(false);
                if nb_act() {
                    store.set_right_panel_adaptive(RP::None);
                } else {
                    store.set_right_panel_adaptive(RP::ChannelNotebook);
                    crate::notebook_api::hydrate_notebook(store);
                }
            };
            header_tool_btn(nb_sp, store, nb_act, nb_cb)
        },
    );

    let iss_act = move || store.right_panel.get() == RP::ChannelIssues;
    let iss_sp = (
        "header-btn-channel-issues",
        I::Issues,
        "issuesChannelPanelTooltip",
    );
    let issues_btn = when(
        move || {
            !compact_hdr_memo.get()
                && !store.viewport_flags_memo.get().is_narrow_header
                && !store
                    .active_channel_meta_memo
                    .get()
                    .is_some_and(|m| m.kind == "dm")
        },
        move || {
            let iss_cb = move || {
                more_open.set(false);
                if iss_act() {
                    store.set_right_panel_adaptive(RP::None);
                } else {
                    store.set_right_panel_adaptive(RP::ChannelIssues);
                    crate::issues_api::hydrate_issues(store, false);
                }
            };
            header_tool_btn(iss_sp, store, iss_act, iss_cb)
        },
    );

    let more_act = move || {
        more_open.get()
            || matches!(
                store.right_panel.get(),
                RP::Thread | RP::Files | RP::ChannelSettings
            )
            || (compact_hdr_memo.get()
                && matches!(
                    store.right_panel.get(),
                    RP::Members | RP::Pinned | RP::ChannelNotebook | RP::ChannelIssues
                ))
            || (store.viewport_flags_memo.get().is_narrow_header
                && matches!(
                    store.right_panel.get(),
                    RP::ChannelNotebook | RP::ChannelIssues
                ))
    };
    let m_sp = (
        "header-btn-ch-settings",
        I::MoreHoriz,
        "channelSettingsEditTooltip",
    );
    let more_cb = move || {
        store.channel_notify_menu_open.set(false);
        more_open.set(!more_open.get());
    };
    let more_trig = header_tool_btn(m_sp, store, more_act, more_cb).element_ref(&more_ref);
    let more_pop = when(
        move || more_open.get(),
        move || render_island_more_pop(store, &more_anch, more_open, compact_hdr_memo.get()),
    );

    let offline_pill = render_header_connection_pill(store, "channel-connection-pill", true);
    let s_sp = ("header-btn-search", I::Search, "search");
    let s_act = move || store.command_palette_open.get();
    let s_cb = move || {
        more_open.set(false);
        store.open_command_palette();
    };
    let search_btn = header_tool_btn(s_sp, store, s_act, s_cb);
    let bar = ui_row(2.0)
        .test_id("channel-header-toolbar")
        .flex_shrink_0();
    let bar = bar
        .child(offline_pill)
        .child(full_tools_group)
        .child(notebook_btn)
        .child(issues_btn)
        .child(search_btn)
        .child(view().child(more_trig).child(more_pop));

    let hdr = ui_row(8.0).test_id("channel-island-header").w_full();
    let hdr = hdr
        .h(px(52.0))
        .pl(move || {
            let base = if touch_hdr || compact_hdr_memo.get() {
                12.0
            } else {
                20.0
            };
            px(base + store.fold_geometry.get().top_left_occlusion_inset)
        })
        .pr(move || {
            let base = if touch_hdr {
                12.0
            } else if compact_hdr_memo.get() {
                10.0
            } else {
                20.0
            };
            px(base + store.fold_geometry.get().top_right_occlusion_inset)
        })
        .overflow_hidden()
        .border_b_1();
    let hdr = hdr
        .border_color(P::line())
        .justify_between()
        .window_drag(true);
    hdr.child(render_island_left_cluster(store)).child(bar)
}

fn render_mobile_hub_ch_row(
    store: ClientStore,
    ch: &ChStub,
    cat_id: uuid::Uuid,
    ri: usize,
) -> View {
    let cid = ch.id;
    let is_muted = computed(move || {
        store.channels.with(|cs| {
            cs.iter()
                .find(|c| c.id == cid)
                .is_some_and(|c| matches!(c.notify_level.as_str(), "none" | "mute" | "muted"))
        })
    });
    let badge_state = computed(move || {
        if store.focus_mode.get().active || is_muted.get() {
            (0u32, 0u32)
        } else {
            store
                .channel_unread_map_memo
                .with(|m| m.get(&cid).copied().unwrap_or((0, 0)))
        }
    });
    let has_unread = computed(move || {
        let (u, m) = badge_state.get();
        u > 0 || m > 0
    });
    let ic = [I::Hash, I::Lock][(ch.kind == "private") as usize];
    let nm_txt = ch.name.clone();

    let tap = ui_pressable(&format!("mobile-ch-{}", ch.name), move || {
        store.trigger_haptic(Haptic::Selection);
        batch(|| {
            store.select_channel(cid);
            store.mobile_chat_open.set(true);
        });
    });
    let tap = with_row_press_feedback(
        tap.w_full().min_h(px(48.0)).px(px(14.0)).py(px(10.0)),
        store,
    )
    .on_long_press(move |_: &()| {
        store.trigger_haptic(Haptic::Impact(nsh_core::HapticImpact::Medium));
        store.overlay.set(Some(Ov::ChannelContextMenu(cid)));
    })
    .on_context_menu(move |_: &ContextMenuEvent| {
        store.overlay.set(Some(Ov::ChannelContextMenu(cid)));
    });
    let tap = tap.flex_row().items_center().justify_between().gap(px(8.0));

    let sb_ic = shrink_el(tide_icon(ic, 17.0, move || {
        if is_muted.get() {
            P::ink4()
        } else if has_unread.get() {
            P::ink()
        } else {
            P::ink3()
        }
    }));
    let sb_nm = dynamic(move || {
        let muted = is_muted.get();
        let fw = [FontWeight::MEDIUM, FontWeight::BOLD][has_unread.get() as usize];
        let fg = if muted { P::ink4() } else { P::ink() };
        ui_txt(nm_txt.clone(), 15.0, fw, fg)
            .flex_1()
            .min_w(px(0.0))
            .truncate()
    });
    let left = flex_min0(ui_row(10.0)).child(sb_ic).child(sb_nm);
    let muted_ic = when(
        move || is_muted.get(),
        move || shrink_el(tide_icon(I::BellOff, 14.0, P::ink4())),
    );
    let bdg = when(
        move || has_unread.get(),
        move || {
            shrink_el(dynamic(move || {
                let (u, m) = badge_state.get();
                if m > 0 {
                    oarchat_badge(format!("@{m}"), true)
                } else {
                    oarchat_badge(u.to_string(), false)
                }
            }))
        },
    );
    let trailing = ui_row(6.0)
        .flex_shrink_0()
        .items_center()
        .child(render_channel_attachment_badge(store, cid, false))
        .child(muted_ic)
        .child(bdg);

    let row = view()
        .key(format!("mobile-ch-row-{cid}"))
        .test_id(&format!("mobile-ch-row-{}", ch.name));
    let row = row.relative().w_full().min_h(px(48.0));
    let row = attach_channel_row_dnd(row, store, (cid, cat_id, ri), ic, ch.name.clone());
    row.child(tap.child(left).child(trailing))
}

fn render_mobile_cat_card(store: ClientStore, cat: &CatStub) -> View {
    let (cat_id, cat_title) = (cat.id, cat.display_name.clone());
    let tids = if cat.is_default_channels {
        (
            "mobile-home-create-ch".into(),
            "mobile-channels-actions-menu".into(),
        )
    } else {
        (
            format!("mobile-cat-actions-{cat_id}"),
            format!("mobile-cat-actions-menu-{cat_id}"),
        )
    };
    let acts = category_actions_menu_button(
        store,
        (cat_id, cat_title.clone()),
        (false, cat.is_custom, true),
        tids,
    );
    let tog = ui_pressable("", move || {
        crate::live_api_ext::toggle_category_collapsed(store, cat_id);
    });
    let tog = with_row_press_feedback(
        tog.w_full()
            .min_h(px(46.0))
            .pl(px(14.0))
            .pr(px(52.0))
            .py(px(2.0)),
        store,
    );
    let tog = tog.flex_row().items_center().gap(px(6.0));
    let chev_ic = [I::ChevronDown, I::ChevronRight][cat.collapsed as usize];
    let chev = shrink_el(tide_icon(chev_ic, 14.0, P::ink3()));
    let c_lbl = trunc_f(tsb(cat_title.clone(), T::CAPTION, P::ink3()));

    let acts_wrap = view()
        .absolute()
        .top(px(0.0))
        .bottom(px(0.0))
        .right(px(4.0))
        .items_center()
        .justify_center()
        .pointer_events(PointerEvents::BoxNone)
        .child(acts);
    let hdr = view()
        .key(format!("mobile-cat-hdr-{cat_id}"))
        .test_id(&format!("mobile-cat-header-{cat_id}"));
    let hdr = bucket_bg(hdr.relative().w_full().min_h(px(46.0)), store, cat_id);
    let hdr = attach_category_header_dnd(hdr, store, cat_id, cat_title);
    let hdr = hdr
        .child(
            tog.key(format!("mobile-cat-tog-{cat_id}"))
                .child(chev)
                .child(c_lbl),
        )
        .child(acts_wrap.key(format!("mobile-cat-acts-{cat_id}")));

    let cat_p = DragP::Category(cat_id);
    let card = view()
        .key(format!("mobile-cat-card-{cat_id}"))
        .w_full()
        .rounded(px(R::LG))
        .bg(P::surface());
    let card = bucket_bd(card.border_1(), store, cat_id, P::line());
    let card = card.opacity(move || {
        let hit = store
            .sidebar_drop_target
            .get()
            .is_some_and(|t| t.source() == cat_p);
        [1.0_f32, 0.45_f32][hit as usize]
    });
    let mut card = card.shadow_2xs().overflow_hidden().flex_col().child(hdr);

    if !cat.collapsed {
        if cat.channels.is_empty() && !cat.is_default_channels {
            let emp = ui_pressable(&format!("mobile-cat-empty-{cat_id}"), move || {
                store.open_create_channel(Some(cat_id));
            })
            .key(format!("mobile-cat-empty-{cat_id}"));
            let emp = emp.w_full().min_h(px(44.0)).px(px(16.0)).py(px(10.0));
            let emp = with_row_press_feedback(bucket_bg(emp, store, cat_id), store);
            let emp =
                attach_empty_cat_dnd(emp.flex_row().items_center().gap(px(8.0)), store, cat_id);
            let no_ch = trunc_f(tc(move || store.tr("noChannels"), T::CAPTION, P::ink4()));
            let hash = shrink_el(tide_icon(I::Hash, 14.0, P::ink4()));
            card = card.child(emp.child(hash).child(no_ch));
        } else {
            for (ri, ch) in cat.channels.iter().enumerate() {
                if ri > 0 {
                    card = card.child(
                        view()
                            .key(format!("mobile-ch-div-{}", ch.id))
                            .w_full()
                            .px(px(14.0))
                            .child(ui_divider()),
                    );
                }
                card = card.child(render_mobile_hub_ch_row(store, ch, cat_id, ri));
            }
        }
    }
    card
}

fn mobile_floating_dock_clearance(store: ClientStore) -> f32 {
    if keyboard_height().0 > 0.5 {
        16.0
    } else if store.viewport_flags_memo.get().duo_vertical_bar != oarchat_ui::VerticalBarSide::None
    {
        // iPhone Duo outer display places the 4-Tab Bar vertically along the side edge,
        // freeing the full vertical height at the bottom.
        store.viewport_chrome_memo.get().safe_bottom.max(12.0) + 12.0
    } else {
        56.0 + store.viewport_chrome_memo.get().safe_bottom.max(10.0) + 18.0
    }
}

/// Bottom scrollbar inset for mobile root tab views so the native vertical scroll
/// indicator terminates cleanly above the floating Liquid Glass 4-Tab Capsule Dock.
pub(crate) fn mobile_floating_dock_scrollbar_inset(store: ClientStore) -> f32 {
    if keyboard_height().0 > 0.5
        || store.viewport_flags_memo.get().duo_vertical_bar != oarchat_ui::VerticalBarSide::None
    {
        0.0
    } else {
        56.0 + store.viewport_chrome_memo.get().safe_bottom.max(10.0) + 8.0
    }
}

/// Wires active-tab re-tap smooth scroll-to-top for a mobile root tab scroll view.
pub(crate) fn bind_mobile_tab_scroll_top(store: ClientStore, tab_idx: u8, scroll_ref: ElementRef) {
    let last_seq: Stored<u64> = stored(store.mobile_tab_scroll_top_req.get_untracked().1);
    effect(move || {
        let (target_tab, seq) = store.mobile_tab_scroll_top_req.get();
        let changed = last_seq.with(|prev| {
            if *prev == seq {
                false
            } else {
                *prev = seq;
                true
            }
        });
        if changed && seq > 0 && target_tab == tab_idx {
            let anim = !store.viewport.get_untracked().reduce_motion;
            scroll_ref.scroll_to(Point::new(px(0.0), px(0.0)), anim);
        }
    });
}

pub fn mobile_home_hub_view(store: ClientStore) -> View {
    let triage_tile = |id: &'static str,
                       ic: I,
                       lk: &'static str,
                       dst: RV,
                       badge_fn: fn(ClientStore) -> u32,
                       tone: HomeViewBadgeTone| {
        let count = computed(move || {
            if tone == HomeViewBadgeTone::Brand && store.focus_mode.get().active {
                0u32
            } else {
                badge_fn(store)
            }
        });
        let has_brand = computed(move || tone == HomeViewBadgeTone::Brand && count.get() > 0);
        let b = ui_pressable(id, move || {
            store.trigger_haptic(Haptic::Selection);
            navigate_rail_view(store, dst);
        })
        .flex_shrink_0()
        .min_w(px(92.0))
        .min_h(px(74.0))
        .p(px(10.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .shadow_2xs()
        .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
        .active(|s| s.opacity(0.86))
        .flex_col()
        .justify_between()
        .gap(px(8.0));

        let bi = center_v(
            view()
                .flex_shrink_0()
                .w(px(30.0))
                .h(px(30.0))
                .rounded(px(R::SM))
                .bg(move || [P::subtle(), P::accent_soft()][has_brand.get() as usize])
                .border_1()
                .border_color(move || [P::line(), P::accent_border()][has_brand.get() as usize]),
        )
        .child(tide_icon(ic, 16.0, move || {
            [P::ink2(), P::accent()][has_brand.get() as usize]
        }));

        let badge = match tone {
            HomeViewBadgeTone::None => view().into_element(),
            HomeViewBadgeTone::Brand => when(
                move || count.get() > 0,
                move || {
                    shrink_el(
                        center_v(
                            view()
                                .min_w(px(18.0))
                                .h(px(18.0))
                                .px(px(5.5))
                                .rounded(px(R::FULL))
                                .bg(P::brand_surface()),
                        )
                        .child(
                            tb(
                                move || SharedString::from(fmt_cap99(count.get() as usize)),
                                11.0,
                                P::on_brand(),
                            )
                            .line_height(px(12.0))
                            .tabular_nums(),
                        ),
                    )
                },
            )
            .into_element(),
            HomeViewBadgeTone::Amber => when(
                move || count.get() > 0,
                move || {
                    shrink_el(
                        center_v(
                            view()
                                .min_w(px(18.0))
                                .h(px(18.0))
                                .px(px(5.5))
                                .rounded(px(R::FULL))
                                .bg(P::amber_soft()),
                        )
                        .child(
                            tsb(
                                move || SharedString::from(fmt_cap99(count.get() as usize)),
                                11.0,
                                P::amber_text(),
                            )
                            .line_height(px(12.0))
                            .tabular_nums(),
                        ),
                    )
                },
            )
            .into_element(),
        };

        let top_row = ui_row(6.0)
            .w_full()
            .items_center()
            .justify_between()
            .child(bi)
            .child(badge);
        b.child(top_row)
            .child(tsb(store.t(lk), T::SUBHEAD, P::ink()).truncate())
    };

    let sections_memo = computed(move || {
        let _loc = store.locale.get();
        Arc::new(collect_regular_sections(store))
    });
    let channel_cards = dynamic(move || {
        let s = sections_memo.get();
        s.iter().fold(ui_col(14.0).w_full(), |c, x| {
            c.child(render_mobile_cat_card(store, x))
        })
    });

    let ws_btn = dynamic(move || {
        let ws_name = active_ws_name(store);
        let init = first_upper(&ws_name, "O");
        let is_open = move || store.workspace_menu_open.get();
        let badge = center_v(
            view()
                .w(px(38.0))
                .h(px(38.0))
                .rounded(px(11.0))
                .bg(P::ink())
                .border_2()
                .border_color(move || [P::transparent(), P::accent()][is_open() as usize]),
        )
        .child(ui_txt(init, 16.0, FontWeight::SEMIBOLD, P::on_ink()).line_height(px(20.0)));
        center_v(
            ui_pressable("mobile-ws-switcher-btn", move || {
                store.trigger_haptic(Haptic::Selection);
                let next = !store.workspace_menu_open.get();
                if next {
                    dismiss_keyboard();
                }
                store.workspace_menu_open.set(next);
            })
            .flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(12.0))
            .hover(|s| s.opacity(0.90))
            .active(|s| s.scale(0.94).opacity(0.84)),
        )
        .child(badge)
    });

    let ws_sub_s = move || {
        let (st_s, u) = (user_status_text(store), store.channel_unread());
        if u > 0 {
            format!(
                "{st_s} · {}",
                store.tr_plural("unreadMessages", u as i64, &[])
            )
        } else {
            st_s
        }
    };
    let ws_sub_row = view()
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(dynamic(move || {
            let _loc = store.locale.get();
            let conn = store.connection_ui_state();
            if matches!(
                conn,
                ConnectionUiState::ConnectingVisible
                    | ConnectionUiState::SyncingVisible
                    | ConnectionUiState::Offline
            ) {
                return render_inline_connection_subtitle(
                    store,
                    "mobile-home-connection-status",
                    T::CAPTION,
                    16.0,
                    "statusSyncing",
                    true,
                );
            }
            let status_dot = view()
                .flex_shrink_0()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(R::FULL))
                .bg(P::green_dot());
            ui_row(5.0)
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(status_dot)
                .child(
                    tc(ws_sub_s, T::CAPTION, P::ink3())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                )
        }));
    let ws_title = flex_min0(view().test_id("mobile-ws-title-static"))
        .min_h(px(44.0))
        .overflow_hidden()
        .flex_col()
        .justify_center()
        .gap(px(2.0))
        .child(
            ui_txt(
                move || active_ws_name(store),
                T::TITLE,
                FontWeight::SEMIBOLD,
                P::ink(),
            )
            .test_id("mobile-ws-title-text")
            .w_full()
            .min_w(px(0.0))
            .line_height(px(22.0))
            .truncate(),
        )
        .child(ws_sub_row);

    let comp = when(
        move || {
            store.viewport_flags_memo.get().duo_vertical_bar == oarchat_ui::VerticalBarSide::None
        },
        move || {
            mobile_circle_btn("mobile-home-compose", I::Edit, 17.0, move || {
                store.overlay.set(Some(Ov::MobileQuickActions));
            })
            .shadow_2xs()
        },
    );

    let top_bar = ui_row(10.0)
        .test_id("mobile-top-bar")
        .w_full()
        .min_h(px(K_MOBILE_TOP_BAR_HEIGHT))
        .overflow_hidden()
        .child(ws_btn)
        .child(ws_title)
        .child(comp);

    let search = ui_pressable("mobile-search-pill", move || store.open_command_palette());
    let search = search.w_full().h(px(42.0)).px(px(14.0)).rounded(px(R::MD));
    let search = search.bg(P::well()).hover(|s| s.opacity(0.88));
    let search = search.active(|s| s.opacity(0.80)).flex_row();
    let search = search.items_center().gap(px(8.0));
    let s_ph = store.t("nshMobileSearchPlaceholder");
    let search = search.child(tide_icon(I::Search, 16.0, P::ink3()));
    let search = search.child(tc(s_ph, T::SUBHEAD, P::ink3()));

    let zero_u = |_: ClientStore| 0u32;
    let f_men = ClientStore::unread_mentions_count;
    let f_lat = |s: ClientStore| s.later_ids.with(HashSet::len) as u32;
    let f_thr = ClientStore::unread_threads_count;
    let q_mentions = triage_tile(
        "mobile-quick-mentions",
        I::At,
        "mentionsTitle",
        RV::Mentions,
        f_men,
        HomeViewBadgeTone::Brand,
    );
    let q_later = triage_tile(
        "mobile-quick-later",
        I::Clock,
        "railLater",
        RV::Later,
        f_lat,
        HomeViewBadgeTone::Amber,
    );
    let q_threads = triage_tile(
        "mobile-quick-threads",
        I::Threads,
        "railThreads",
        RV::Threads,
        f_thr,
        HomeViewBadgeTone::Brand,
    );
    let q_files = triage_tile(
        "mobile-quick-files",
        I::Folder,
        "filesTitle",
        RV::Files,
        zero_u,
        HomeViewBadgeTone::None,
    );
    let q_saved = triage_tile(
        "mobile-quick-saved",
        I::Bookmark,
        "railSaved",
        RV::Saved,
        zero_u,
        HomeViewBadgeTone::None,
    );

    let triage_row = ui_row(8.0)
        .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(24.0 + store.viewport_chrome_memo.get().safe_right))
        .py(px(2.0))
        .child([q_mentions, q_later, q_threads, q_files, q_saved]);
    let triage_strip = scroll()
        .test_id("mobile-home-triage-strip")
        .w_full()
        .horizontal()
        .bounces(false)
        .oarchat_horizontal_scroll()
        .scrollbar(ScrollbarSetting::Hidden)
        .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
        .child(triage_row);

    let app_icon_tile = |ic: I, accent: bool| {
        center_v(
            view()
                .flex_shrink_0()
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(R::SM))
                .bg(if accent {
                    P::accent_soft()
                } else {
                    P::subtle()
                })
                .border_1()
                .border_color(if accent {
                    P::accent_border()
                } else {
                    P::line()
                }),
        )
        .child(tide_icon(
            ic,
            16.0,
            if accent { P::accent() } else { P::ink2() },
        ))
    };
    let inset_div = || {
        view()
            .w_full()
            .pl(px(56.0))
            .child(view().w_full().h(px(1.0)).bg(P::line()))
    };

    let notebook_row = {
        let row = ui_pressable("mobile-quick-notebook", move || {
            store.trigger_haptic(Haptic::Selection);
            store.notebook.reset_mobile_nav();
            navigate_rail_view(store, RV::Notebook);
        })
        .w_full()
        .min_h(px(54.0))
        .px(px(14.0))
        .py(px(10.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            ui_row(10.0)
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .child(app_icon_tile(I::BookOpen, false))
                .child(
                    ui_col(2.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            tsb(move || store.tr("railNotebook"), T::SUBHEAD, P::ink()).truncate(),
                        )
                        .child(
                            tc(
                                move || store.tr("notebookMobileQuickSub"),
                                T::CAPTION,
                                P::ink3(),
                            )
                            .truncate(),
                        ),
                ),
        )
        .child(shrink_el(tide_icon(I::ChevronRight, 15.0, P::ink4())));
        crate::with_row_press_feedback(row, store)
    };

    let issues_row = when(
        move || !store.is_workspace_guest(),
        move || {
            let row = ui_pressable("mobile-quick-issues", move || {
                store.trigger_haptic(Haptic::Selection);
                store.open_workspace_app(crate::state::WorkspaceAppId::Issues);
            })
            .w_full()
            .min_h(px(54.0))
            .px(px(14.0))
            .py(px(10.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                ui_row(10.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(app_icon_tile(I::Issues, true))
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                tsb(move || store.tr("issuesTitle"), T::SUBHEAD, P::ink())
                                    .truncate(),
                            )
                            .child(
                                tc(
                                    move || store.tr("issuesMobileQuickSub"),
                                    T::CAPTION,
                                    P::ink3(),
                                )
                                .truncate(),
                            ),
                    ),
            )
            .child(
                ui_row(6.0)
                    .flex_shrink_0()
                    .items_center()
                    .child(when(
                        move || store.issues.triage_count() > 0,
                        move || {
                            view()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(R::FULL))
                                .bg(P::amber_soft())
                                .child(
                                    tm(
                                        move || {
                                            SharedString::from(
                                                store.issues.triage_count().to_string(),
                                            )
                                        },
                                        T::MICRO,
                                        P::amber_text(),
                                    )
                                    .tabular_nums(),
                                )
                        },
                    ))
                    .child(shrink_el(tide_icon(I::ChevronRight, 15.0, P::ink4()))),
            );
            view()
                .w_full()
                .flex_col()
                .child(inset_div())
                .child(crate::with_row_press_feedback(row, store))
        },
    );

    let support_row = crate::support_view::mobile_hub_support_group_row(store);

    // Unified Apps Center entry row inside Workspace Apps card (Option A: mirrors Desktop's
    // 3 non-Home pillars: Notebook, Live Support, Apps). Hidden for Guests when no apps are visible.
    let apps_row = when(
        move || store.has_visible_workspace_apps(),
        move || {
            let row = ui_pressable("mobile-quick-apps", move || {
                store.trigger_haptic(Haptic::Selection);
                navigate_rail_view(store, RV::Apps);
            })
            .w_full()
            .min_h(px(54.0))
            .px(px(14.0))
            .py(px(10.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                ui_row(10.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(app_icon_tile(I::LayoutGrid, false))
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                tsb(move || store.tr("railApps"), T::SUBHEAD, P::ink()).truncate(),
                            )
                            .child(
                                tc(
                                    move || store.tr("appsMobileQuickSub"),
                                    T::CAPTION,
                                    P::ink3(),
                                )
                                .truncate(),
                            ),
                    ),
            )
            .child(
                ui_row(6.0)
                    .flex_shrink_0()
                    .items_center()
                    .child(
                        view()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(R::FULL))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .child(
                                tm(
                                    move || {
                                        SharedString::from(
                                            store.visible_workspace_apps().len().to_string(),
                                        )
                                    },
                                    T::MICRO,
                                    P::ink3(),
                                )
                                .tabular_nums(),
                            ),
                    )
                    .child(shrink_el(tide_icon(I::ChevronRight, 15.0, P::ink4()))),
            );
            view()
                .w_full()
                .flex_col()
                .child(inset_div())
                .child(crate::with_row_press_feedback(row, store))
        },
    );

    let apps_hdr = ui_row(6.0)
        .w_full()
        .px(px(14.0))
        .py(px(9.0))
        .border_b_1()
        .border_color(P::line())
        .child(tsb(
            move || store.tr("mobileHubWorkspaceApps"),
            T::CAPTION,
            P::ink3(),
        ));
    let workspace_apps_card = view()
        .test_id("mobile-hub-workspace-apps")
        .w_full()
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .shadow_2xs()
        .overflow_hidden()
        .flex_col()
        .child(apps_hdr)
        .child(notebook_row)
        .child(issues_row)
        .child(support_row)
        .child(apps_row);

    let body_top = ui_col(14.0)
        .w_full()
        .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
        .pt(move || {
            let t = store.viewport_chrome_memo.get().safe_top;
            px(if t > 0.0 { t + 6.0 } else { 16.0 })
        })
        .pb(px(12.0))
        .child([top_bar, search]);
    let lifecycle = crate::billing_view::workspace_lifecycle_banner(store);
    let padded_sections = ui_col(14.0)
        .w_full()
        .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
        .child(channel_cards)
        .child(workspace_apps_card);
    let body = ui_col(12.0)
        .w_full()
        .pt(px(2.0))
        .pb(move || px(mobile_floating_dock_clearance(store)))
        .child(triage_strip)
        .child(padded_sections);
    let home_scroll_ref = element_ref();
    bind_mobile_tab_scroll_top(store, 0, home_scroll_ref);
    let sc = scroll()
        .element_ref(&home_scroll_ref)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll(true)
        .scrollbar_inset(move || {
            bottom_scrollbar_inset(mobile_floating_dock_scrollbar_inset(store))
        })
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT));
    view()
        .size_full()
        .bg(P::canvas())
        .flex_col()
        .child(body_top)
        .child(lifecycle)
        .child(sc.child(body))
}

fn render_mobile_ws_sheet(store: ClientStore) -> View {
    let active_id = store.active_workspace_id.get();
    let workspaces = store.workspaces.get();
    let ws_count = workspaces.len();

    let close_circle = center_v(
        view()
            .w(px(32.0))
            .h(px(32.0))
            .rounded(px(R::FULL))
            .bg(P::sheet_close_bg()),
    )
    .child(tide_icon(I::Close, 14.0, P::ink2()));
    let close_btn = center_v(
        ui_pressable("mobile-ws-sheet-close", move || {
            store.workspace_menu_open.set(false);
        })
        .flex_shrink_0()
        .min_w(px(44.0))
        .min_h(px(44.0))
        .rounded(px(R::FULL))
        .hover(|s| s.bg(P::sheet_close_hover()))
        .active(|s| s.opacity(0.80)),
    )
    .child(close_circle);

    let header = ui_row(8.0)
        .w_full()
        .px(px(2.0))
        .pt(px(6.0))
        .pb(px(12.0))
        .justify_between()
        .child(
            tb(store.tr("settingsWorkspaceSwitchTitle"), 16.5, P::ink())
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
        )
        .child(close_btn);

    let inset_div = |pl_px: f32| {
        view()
            .w_full()
            .pl(px(pl_px))
            .child(view().w_full().h(px(1.0)).bg(P::sheet_divider()))
    };

    let ws_sec_hdr = {
        let mut r = ui_row(6.0).w_full().px(px(4.0)).justify_between();
        r = r.child(tsb(store.tr("wsMenuMyWorkspaces"), 12.0, P::ink3()));
        if ws_count > 1 {
            let cnt_s = ws_count.to_string();
            r = r.child(
                tc(
                    store.tr_args("wsMenuCountBadge", &[("count", &cnt_s)]),
                    11.0,
                    P::ink4(),
                )
                .tabular_nums(),
            );
        }
        r
    };

    let mut ws_card = view()
        .w_full()
        .rounded(px(14.0))
        .bg(P::sheet_card())
        .border_1()
        .border_color(P::sheet_card_border())
        .overflow_hidden()
        .flex_col();
    for (idx, ws) in workspaces.into_iter().enumerate() {
        if idx > 0 {
            ws_card = ws_card.child(inset_div(64.0));
        }
        let (wid, sel) = (ws.id, ws.id == active_id);
        let init = first_upper(ws.name.trim(), "O");
        let tid = ["mobile-ws-item-switch", "mobile-ws-item-active"][sel as usize];
        let role_lbl = ws_role_label(store, &ws.role);
        let mc = ws_effective_member_count(store, &ws, active_id);
        let meta_str = ws_meta_line(store, mc, &ws.slug);

        let monogram = if sel {
            center_v(
                view()
                    .flex_shrink_0()
                    .w(px(38.0))
                    .h(px(38.0))
                    .rounded(px(10.0))
                    .bg(P::ink())
                    .shadow_xs(),
            )
            .child(tb(init, 15.0, P::on_ink()))
        } else {
            center_v(
                view()
                    .flex_shrink_0()
                    .w(px(38.0))
                    .h(px(38.0))
                    .rounded(px(10.0))
                    .bg(P::well())
                    .border_1()
                    .border_color(P::line()),
            )
            .child(tsb(init, 15.0, P::ink2()))
        };

        let role_chip = view()
            .flex_shrink_0()
            .px(px(5.5))
            .py(px(1.5))
            .rounded(px(4.5))
            .bg(if sel { P::accent_soft() } else { P::well() })
            .child(tsb(
                role_lbl,
                11.0,
                if sel { P::accent() } else { P::ink3() },
            ));
        let mut meta_row = ui_row(6.0).w_full().min_w(px(0.0)).overflow_hidden();
        meta_row = meta_row.child(role_chip);
        if !meta_str.is_empty() {
            meta_row = meta_row.child(
                tc(meta_str, 12.0, P::ink3())
                    .tabular_nums()
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
            );
        }

        let fw = [FontWeight::SEMIBOLD, FontWeight::BOLD][sel as usize];
        let text_col = flex_min0(ui_col(4.0))
            .child(
                ui_txt(ws.name, 15.0, fw, P::ink())
                    .line_height(px(20.0))
                    .number_of_lines(2),
            )
            .child(meta_row);
        let lead = ui_row(12.0)
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(monogram)
            .child(text_col);
        let chk = sel.then(|| shrink_el(tide_icon(I::Check, 19.0, P::accent())));
        let row = ui_pressable(tid, move || {
            store.workspace_menu_open.set(false);
            if !sel {
                store.switch_workspace(wid);
            }
        })
        .w_full()
        .min_h(px(62.0))
        .px(px(14.0))
        .py(px(11.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0));
        let row = if sel {
            row.bg(P::selection_card_bg()).active(|s| s.opacity(0.92))
        } else {
            with_sheet_row_feedback(row.bg(P::transparent()), true, false, false)
        };
        ws_card = ws_card.child(row.child(lead).child(chk));
    }
    let ws_group = ui_col(6.0).w_full().child(ws_sec_hdr).child(ws_card);

    let sheet_action_row = move |tid: &str, ic: I, lbl: String, accent: bool, cb: Box<dyn Fn()>| {
        let fg = if accent { P::accent() } else { P::ink() };
        let ic_c = if accent { P::accent() } else { P::ink2() };
        let fw = if accent {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        };
        let icon_tile = center_v(
            view()
                .flex_shrink_0()
                .w(px(30.0))
                .h(px(30.0))
                .rounded(px(8.5))
                .bg(if accent {
                    P::accent_soft()
                } else {
                    P::sheet_icon_bg()
                })
                .border_1()
                .border_color(if accent {
                    P::accent_border()
                } else {
                    P::line()
                }),
        )
        .child(tide_icon(ic, 16.0, ic_c));
        let lead = ui_row(12.0)
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(icon_tile)
            .child(ui_txt(lbl, 15.0, fw, fg).flex_1().min_w(px(0.0)).truncate());
        let row = ui_pressable(tid, move || {
            store.workspace_menu_open.set(false);
            cb();
        })
        .w_full()
        .min_h(px(50.0))
        .px(px(14.0))
        .py(px(10.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0));
        with_sheet_row_feedback(row.bg(P::transparent()), true, false, false)
            .child(lead)
            .child(shrink_el(tide_icon(I::ChevronRight, 15.0, P::ink4())))
    };

    let manage_hdr =
        view()
            .w_full()
            .px(px(4.0))
            .child(tsb(store.tr("wsMenuManageSection"), 12.0, P::ink3()));
    let r_inv = sheet_action_row(
        "mobile-ws-sheet-invite",
        I::UserPlus,
        store.tr("inviteMembers"),
        true,
        Box::new(move || store.open_invite_workspace()),
    );
    let r_set = sheet_action_row(
        "mobile-ws-sheet-settings",
        I::Settings,
        store.tr("settingsWorkspaceSettingsMenu"),
        false,
        Box::new(move || store.open_settings_section_direct(SSec::Workspace)),
    );
    let r_ren = sheet_action_row(
        "mobile-ws-sheet-rename",
        I::Edit,
        store.tr("settingsWorkspaceRenameMenu"),
        false,
        Box::new(move || store.open_rename_workspace_dialog()),
    );
    let manage_card = view()
        .w_full()
        .rounded(px(14.0))
        .bg(P::sheet_card())
        .border_1()
        .border_color(P::sheet_card_border())
        .overflow_hidden()
        .flex_col()
        .child([r_inv, inset_div(56.0), r_set, inset_div(56.0), r_ren]);
    let manage_group = ui_col(6.0).w_full().child(manage_hdr).child(manage_card);

    let dual_btn = move |tid: &str, ic: I, lbl: String, cb: Box<dyn Fn()>| {
        ui_pressable(tid, move || {
            store.workspace_menu_open.set(false);
            cb();
        })
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(46.0))
        .px(px(10.0))
        .py(px(10.0))
        .rounded(px(12.0))
        .overflow_hidden()
        .bg(P::sheet_card())
        .border_1()
        .border_color(P::sheet_card_border())
        .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
        .active(|s| s.opacity(0.84))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .child(shrink_el(tide_icon(ic, 15.5, P::ink2())))
        .child(tm(lbl, 13.0, P::ink()).truncate())
    };
    let b_join = dual_btn(
        "mobile-ws-sheet-join",
        I::Plus,
        store.tr("settingsJoinWorkspaceMenu"),
        Box::new(move || store.overlay.set(Some(Ov::JoinWorkspace))),
    );
    let b_create = dual_btn(
        "mobile-ws-sheet-create",
        I::Building,
        store.tr("createWorkspace"),
        Box::new(move || {
            store.new_workspace_name_input.set(String::new());
            store.overlay.set(Some(Ov::CreateWorkspace));
        }),
    );
    let dual_row = ui_row(8.0).w_full().child(b_join).child(b_create);

    let sc_body = ui_col(14.0)
        .w_full()
        .pb(px(4.0))
        .child([ws_group, manage_group, dual_row]);
    let sc = scroll()
        .w_full()
        .flex_shrink(1.0)
        .min_h(px(0.0))
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
        .child(sc_body);
    let body = view()
        .flex_col()
        .w_full()
        .flex_shrink(1.0)
        .min_h(px(0.0))
        .overflow_hidden()
        .child(view().flex_shrink_0().w_full().child(header))
        .child(sc);
    let tids = ("mobile-ws-switcher-sheet", "mobile-ws-sheet-backdrop");
    let open = store.workspace_menu_open;
    mobile_sheet_overlay(tids, store, open, P::sheet_canvas(), (14.0, 4.0), body)
}

pub fn mobile_workspace_switcher_sheet(store: ClientStore) -> impl IntoElement {
    when(
        move || store.workspace_menu_open.get(),
        move || render_mobile_ws_sheet(store),
    )
}

fn render_mobile_chat_title(store: ClientStore) -> View {
    flex_min0(view()).child(dynamic(move || {
        let meta = store.active_channel_meta_memo.get().unwrap_or_default();
        let (is_dm, is_priv) = (meta.kind == "dm", meta.kind == "private");
        let (cid, pins) = (meta.id, meta.pinned_count);
        let ch_name = if cid.is_nil() {
            store.tr("authAmbientChannelName")
        } else {
            meta.name
        };
        let (is_group_dm, group_part_ids): (bool, Vec<uuid::Uuid>) = if is_dm {
            store.channels.with_untracked(|cs| {
                cs.iter()
                    .find(|c| c.id == cid && c.is_group_direct())
                    .map_or((false, Vec::new()), |c| {
                        (true, c.participants.iter().map(|pt| pt.id).collect())
                    })
            })
        } else {
            (false, Vec::new())
        };
        let peer = if is_group_dm {
            None
        } else {
            dm_peer_of(store, cid, is_dm, &ch_name)
        };
        let pid = peer.as_ref().map(|m| m.id);
        let raw_av = peer.as_ref().and_then(|m| m.avatar_url.clone());

        let mut inn = ui_col(1.5).w_full().min_w(px(0.0)).min_h(px(44.0));
        inn = inn.overflow_hidden().rounded(px(R::SM)).justify_center();
        let btn_style = |v: View, tid: &str| {
            let v = v.test_id(tid).role(AccessibilityRole::Button);
            v.cursor_pointer()
                .hover(|s| s.bg(P::subtle()))
                .active(|s| s.opacity(0.80))
        };
        if (!is_dm || is_group_dm) && !cid.is_nil() {
            inn = btn_style(
                inn,
                if is_group_dm {
                    "mobile-dm-profile-btn"
                } else {
                    "mobile-channel-title-btn"
                },
            );
            inn = inn.on_press(move |_: &()| {
                if store.connection_ui_state() == ConnectionUiState::Offline {
                    store.trigger_haptic(Haptic::Selection);
                    crate::live_api::trigger_manual_reconnect(store);
                } else {
                    store.open_channel_settings(cid);
                }
            });
        } else if let Some(uid) = pid {
            inn = btn_style(inn, "mobile-dm-profile-btn");
            inn = inn.on_press(move |_: &()| {
                store.trigger_haptic(Haptic::Selection);
                if store.connection_ui_state() == ConnectionUiState::Offline {
                    crate::live_api::trigger_manual_reconnect(store);
                } else {
                    store.overlay.set(Some(Ov::MemberProfile(uid)));
                }
            });
        } else if is_dm && !cid.is_nil() {
            inn = btn_style(inn, "mobile-dm-profile-btn");
            inn = inn.on_press(move |_: &()| {
                if store.connection_ui_state() == ConnectionUiState::Offline {
                    store.trigger_haptic(Haptic::Selection);
                    crate::live_api::trigger_manual_reconnect(store);
                } else {
                    store.open_channel_settings(cid);
                }
            });
        }

        let unset = store.tr("settingsAccountTitleUnset");
        let mut extra = Vec::new();
        if let Some(ref p) = peer {
            let t = p.title.trim();
            if !t.is_empty() && t != unset {
                extra.push(t.to_string());
            }
            if let Some((em, tx)) = p.active_status() {
                let st = match (em.is_empty(), tx.is_empty()) {
                    (false, false) => format!("{em} {tx}"),
                    (false, true) => em,
                    _ => tx,
                };
                extra.push(st);
            }
        }

        let lead = if is_group_dm {
            shrink_el(tide_icon(I::Users, 15.0, P::ink3()))
        } else if is_dm {
            let av_u = raw_av.as_deref();
            shrink_el(reactive_user_avatar(
                store, pid, &ch_name, av_u, 20.0, true, None,
            ))
        } else if is_priv {
            shrink_el(tide_icon(I::Lock, 15.0, P::ink3()))
        } else {
            shrink_el(tide_icon(I::Hash, 15.0, P::ink3()))
        };
        let sb = flex_min0(ui_row(4.0)).w_full().child(lead);
        let sb = sb.child(
            tb(ch_name, T::TITLE, P::ink())
                .line_height(px(19.0))
                .min_w(px(0.0))
                .truncate(),
        );
        let r1 = ui_row(0.0).w_full().min_w(px(0.0)).overflow_hidden();
        let group_total_s = group_part_ids.len().to_string();
        let sub = view()
            .w_full()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(dynamic(move || {
                let _loc = store.locale.get();
                let conn = store.connection_ui_state();
                if matches!(
                    conn,
                    ConnectionUiState::ConnectingVisible
                        | ConnectionUiState::SyncingVisible
                        | ConnectionUiState::Offline
                ) {
                    return render_inline_connection_subtitle(
                        store,
                        "mobile-chat-connection-status",
                        T::MICRO,
                        13.0,
                        "statusSyncingMessages",
                        false,
                    );
                }
                let txt = if is_group_dm {
                    let on = group_part_ids
                        .iter()
                        .filter(|id| store.watch_user_online(**id))
                        .count();
                    store.tr_args(
                        "dmGroupOnlineSummary",
                        &[("total", &group_total_s), ("online", &on.to_string())],
                    )
                } else if is_dm {
                    let on = pid.is_some_and(|u| store.watch_user_online(u));
                    let mut ps = Vec::with_capacity(1 + extra.len());
                    ps.push(store.tr(["offline", "online"][on as usize]));
                    ps.extend(extra.iter().cloned());
                    ps.join(" · ")
                } else {
                    let on_cnt = store.online_user_ids.with(HashSet::len);
                    let (os, ps) = (on_cnt.to_string(), pins.to_string());
                    store.tr_args("nshMobileChannelMeta", &[("online", &os), ("pinned", &ps)])
                };
                view().w_full().min_w(px(0.0)).overflow_hidden().child(
                    tc(txt, T::MICRO, P::ink3())
                        .w_full()
                        .min_w(px(0.0))
                        .line_height(px(13.0))
                        .truncate(),
                )
            }));
        inn.key(if is_dm {
            "mobile-hdr-dm"
        } else {
            "mobile-hdr-ch"
        })
        .child(r1.child(sb))
        .child(sub)
    }))
}

fn render_mobile_chat_more_pop(
    store: ClientStore,
    anch: &ElementRef,
    more_open: Signal<bool>,
) -> Overlay {
    let more_item =
        move |tid: &'static str, ic: I, lk: &'static str, bdg: u32, cb: Box<dyn Fn()>| {
            let b = ui_pressable(tid, move || {
                more_open.set(false);
                cb();
            });
            let b = b.w_full().min_h(px(44.0)).px(px(12.0)).rounded(px(8.0));
            let b =
                with_sheet_row_feedback(b, store.viewport.get_untracked().is_touch, false, false);
            let l = ui_row(10.0).flex_1().min_w(px(0.0));
            let l = l
                .child(tide_icon(ic, 16.0, P::ink2()))
                .child(tm(store.t(lk), 14.0, P::ink()).truncate());
            let r = b.flex_row().items_center().justify_between().gap(px(8.0));
            let mut r = r.child(l);
            if bdg > 0 {
                let p = view().flex_shrink_0().h(px(20.0)).px(px(7.0));
                let p = center_v(p.rounded(px(R::FULL)).bg(P::subtle()));
                r = r.child(p.child(tsb(bdg.to_string(), 11.0, P::ink3()).tabular_nums()));
            }
            r
        };
    let pins = store
        .active_channel_meta_memo
        .get()
        .map_or(0, |m| m.pinned_count);
    let mw = (store.viewport.get_untracked().width - 24.0).clamp(184.0, 224.0);
    let (is_dm, is_group_dm) = store.channels.with_untracked(|cs| {
        let cid = store.active_channel_id.get_untracked();
        cs.iter()
            .find(|c| c.id == cid)
            .map_or((false, false), |c| (c.kind == "dm", c.is_group_direct()))
    });
    let sep = view().w_full().h(px(1.0)).my(px(3.0)).px(px(5.0));
    let sep = sep.child(view().size_full().bg(P::line()));
    let k_nt = "settingsNotificationsChannelMenuTooltip";
    let k_cs = if is_group_dm {
        "groupDmSettingsTitle"
    } else if is_dm {
        "dmDetailsTitle"
    } else {
        "channelSettingsMenu"
    };
    let c1 = Box::new(move || {
        dismiss_keyboard();
        store.channel_notify_menu_open.set(true);
    });
    let i1 = more_item("mobile-more-notify", I::Bell, k_nt, 0, c1);
    let c2 = Box::new(move || {
        dismiss_keyboard();
        store.right_panel.set(RP::Members);
    });
    let i2 = more_item("mobile-more-members", I::Users, "membersTooltip", 0, c2);
    let c3 = Box::new(move || {
        store.open_pinned_panel();
    });
    let i3 = more_item("mobile-more-pinned", I::Pin, "pinnedTooltip", pins, c3);
    let c4 = Box::new(move || {
        let cid = store.active_channel_id.get_untracked();
        store.open_workspace_files((!cid.is_nil()).then_some(cid));
    });
    let i4 = more_item("mobile-more-files", I::Folder, "railFiles", 0, c4);
    let c_nb = Box::new(move || {
        store.set_right_panel_adaptive(RP::ChannelNotebook);
        crate::notebook_api::hydrate_notebook(store);
    });
    let i_nb = more_item(
        "mobile-more-notebook",
        I::BookOpen,
        "notebookChannelPanelTitle",
        0,
        c_nb,
    );
    let c_iss = Box::new(move || {
        let cid = store.active_channel_id.get_untracked();
        if !cid.is_nil() {
            crate::issues_api::hydrate_issues(store, false);
            store.issues.mobile_channel_issues_id.set(Some(cid));
        }
    });
    let i_iss = more_item(
        "mobile-more-issues",
        I::Issues,
        "issuesChannelPanelTitle",
        0,
        c_iss,
    );
    let c5 = Box::new(move || store.open_channel_settings(store.active_channel_id.get()));
    let i5 = more_item("mobile-more-settings", I::Settings, k_cs, 0, c5);
    let c6 = Box::new(move || {
        let cid = store.active_channel_id.get();
        if cid.is_nil() {
            return;
        }
        let name = store
            .active_channel_meta_memo
            .get_untracked()
            .map(|m| m.name)
            .unwrap_or_default();
        store.overlay.set(Some(Ov::ExportChannel {
            channel_id: cid,
            name,
        }));
    });
    let i6 = more_item(
        "mobile-more-export-channel",
        I::Download,
        if is_dm {
            "dmExportMenu"
        } else {
            "exportChannelMenu"
        },
        0,
        c6,
    );
    let mut col = view().flex_col().gap(px(2.0)).child(i1);
    if !is_dm || is_group_dm {
        col = col.child(i2);
    }
    col = col.child([i3, i4]);
    if !is_dm {
        col = col.child([i_nb, i_iss]);
    }
    let col = col.child([sep, i6, i5]);
    anchored_end_popover(
        store,
        anch,
        more_open,
        "mobile-chat-more-menu",
        mw,
        store.viewport.get_untracked().reduce_motion,
        col,
    )
}

pub fn mobile_channel_chat_view(store: ClientStore) -> View {
    mobile_channel_chat_inner(store, true)
}

/// Mobile Channel Chat page hosted inside `mobile_hub_shell`'s native `NavStack`
/// (where `RightPanel` is pushed as its own swipeable `NavPage` instead of an
/// inline absolute overlay).
pub fn mobile_channel_chat_page_view(store: ClientStore) -> View {
    mobile_channel_chat_inner(store, false)
}

fn mobile_channel_chat_inner(store: ClientStore, embed_inspector: bool) -> View {
    let more_open = signal(false);
    let more_ref = element_ref();
    let more_anch = more_ref;

    let av_memo = computed(move || {
        if store.viewport_flags_memo.get().is_mobile_compact_avatars {
            return None;
        }
        let pairs = store.members.with(|ms| {
            ms.iter()
                .take(2)
                .map(|m| (m.id, m.display_name.clone(), m.avatar_url.clone()))
                .collect::<Vec<_>>()
        });
        Some(pairs)
    });
    let av_slot = dynamic(move || {
        let Some(ps) = av_memo.get() else {
            return view().key("mobile-av-none");
        };
        let avatars: Vec<View> = ps
            .into_iter()
            .map(|(uid, n, av)| {
                reactive_user_avatar(store, Some(uid), &n, av.as_deref(), 24.0, true, None)
            })
            .collect();
        mobile_avatar_stack_views("mobile-members-pill", avatars, move || {
            dismiss_keyboard();
            more_open.set(false);
            store.right_panel.set(RP::Members);
        })
        .key("mobile-av-stack")
    });

    let nav_ic = move |id: &str, ic: I, sz: f32, fg: AdaptiveColor, cb: Box<dyn Fn()>| {
        let b = ui_pressable(id, cb)
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(R::MD));
        center_v(with_icon_btn_feedback_store(b, store)).child(tide_icon(ic, sz, fg))
    };

    let more_cb = Box::new(move || {
        let next = !more_open.get();
        if next {
            dismiss_keyboard();
        }
        more_open.set(next);
    });
    let more_trig =
        nav_ic("mobile-chat-more", I::MoreHoriz, 19.0, P::ink2(), more_cb).element_ref(&more_ref);
    let more_pop = when(
        move || more_open.get(),
        move || render_mobile_chat_more_pop(store, &more_anch, more_open),
    );

    let back_b = when(
        move || {
            store.viewport_flags_memo.get().duo_vertical_bar == oarchat_ui::VerticalBarSide::None
        },
        move || {
            let back_cb = Box::new(move || {
                dismiss_keyboard();
                more_open.set(false);
                store.pop_mobile_screen(move || {
                    store.channel_notify_menu_open.set(false);
                    store.mobile_chat_open.set(false);
                });
            });
            nav_ic("mobile-chat-back", I::ArrowLeft, 20.0, P::ink2(), back_cb).flex_shrink_0()
        },
    );
    let srch_b = when(
        move || {
            store.viewport_flags_memo.get().duo_vertical_bar == oarchat_ui::VerticalBarSide::None
        },
        move || {
            let srch_cb = Box::new(move || {
                more_open.set(false);
                store.open_command_palette();
            });
            nav_ic("mobile-chat-search", I::Search, 19.0, P::ink2(), srch_cb)
        },
    );

    let ch_issues_b = when(
        move || {
            !store
                .active_channel_meta_memo
                .get()
                .is_some_and(|m| m.kind == "dm")
        },
        move || {
            let iss_cb = Box::new(move || {
                more_open.set(false);
                let cid = store.active_channel_id.get_untracked();
                if !cid.is_nil() {
                    crate::issues_api::hydrate_issues(store, false);
                    store.issues.mobile_channel_issues_id.set(Some(cid));
                }
            });
            let cnt_badge = dynamic(move || {
                let cid = store.active_channel_id.get();
                let is_guest = store.is_workspace_guest();
                let n = store.issues.issues.with(|list| {
                    list.iter()
                        .filter(|i| {
                            i.channel_id == Some(cid)
                                && (!is_guest
                                    || (i.status != oarchat_protocol::ISSUE_STATUS_TRIAGE
                                        && i.source_type.as_deref() != Some("beacon")))
                        })
                        .count()
                });
                if n == 0 {
                    return view();
                }
                view().child(
                    ui_txt(n.to_string(), T::MICRO, FontWeight::SEMIBOLD, P::accent())
                        .tabular_nums(),
                )
            });
            let btn = ui_pressable("mobile-chat-issues-btn", iss_cb)
                .min_w(px(44.0))
                .h(px(44.0))
                .px(px(6.0))
                .rounded(px(R::MD))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(3.0))
                .child(tide_icon(I::Issues, 18.0, P::accent()))
                .child(cnt_badge);
            with_icon_btn_feedback_store(btn, store)
        },
    );

    let t_left = flex_min0(ui_row(6.0)).child(back_b);
    let t_left = t_left.child(render_mobile_chat_title(store));
    let more_w = view().child(more_trig).child(more_pop);
    let t_right = ui_row(0.0).flex_shrink_0().child(av_slot);
    let t_right = t_right.child(ch_issues_b).child(srch_b).child(more_w);
    let top_bar = ui_row(4.0)
        .test_id("mobile-top-bar")
        .flex_shrink_0()
        .w_full();
    let top_bar = top_bar
        .h(move || px(K_MOBILE_TOP_BAR_HEIGHT + store.viewport_chrome_memo.get().safe_top))
        .pt(move || px(store.viewport_chrome_memo.get().safe_top))
        .pl(move || {
            let base = if store.viewport_flags_memo.get().duo_vertical_bar
                != oarchat_ui::VerticalBarSide::None
            {
                14.0
            } else {
                4.0
            };
            px(base + store.viewport_chrome_memo.get().safe_left)
        })
        .pr(move || px(6.0 + store.viewport_chrome_memo.get().safe_right));
    let top_bar = top_bar.overflow_hidden().bg(P::surface()).border_b_1();
    let top_bar = top_bar.border_color(P::line()).justify_between();
    let top_bar = top_bar.child(t_left).child(t_right);

    let pinned_strip = dynamic(move || {
        let meta = store.active_channel_meta_memo.get().unwrap_or_default();
        if meta.pinned_count == 0 {
            return view().key("mobile-pin-none");
        }
        let cs = meta.pinned_count.to_string();
        let lbl = if meta.topic.trim().is_empty() {
            store.tr_args("nshHeaderPinnedCount", &[("count", &cs)])
        } else {
            store.tr_args("nshMobilePinnedStrip", &[("topic", meta.topic.trim())])
        };
        let b = ui_pressable("mobile-pinned-strip", move || {
            store.open_pinned_panel();
        });
        let b = b
            .flex_shrink_0()
            .w_full()
            .min_h(px(44.0))
            .pl(move || px(14.0 + store.viewport_chrome_memo.get().safe_left))
            .pr(move || px(14.0 + store.viewport_chrome_memo.get().safe_right))
            .py(px(4.0));
        let b = b.bg(P::subtle()).border_b_1().border_color(P::line());
        let b = with_row_press_feedback(b, store);
        let pin_ic = shrink_el(tide_icon(I::Pin, 13.0, P::red())).opacity(0.8_f32);
        let l = flex_min0(ui_row(6.0)).child(pin_ic);
        let l = l.child(trunc_f(tc(lbl, T::CAPTION, P::ink2())));
        let v_btn = view().test_id("mobile-pinned-view-btn").flex_shrink_0();
        let v_btn = center_v(v_btn.px(px(2.0)));
        let v_btn = v_btn.child(tsb(store.t("nshActionView"), T::CAPTION, P::accent()));
        let b = b.flex_row().items_center().justify_between().gap(px(8.0));
        b.key("mobile-pin-strip")
            .overflow_hidden()
            .child(l)
            .child(v_btn)
    });

    let body_area = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .pl(move || px(store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(store.viewport_chrome_memo.get().safe_right))
        .flex_col()
        .child(message_stream(store))
        .child(message_composer(store));
    let chat_col = view().size_full().z_index(0).flex_col();
    let chat_col = chat_col
        .child(top_bar)
        .child(crate::billing_view::workspace_lifecycle_banner(store))
        .child(pinned_strip)
        .child(body_area);
    let root = view()
        .relative()
        .size_full()
        .bg(P::surface())
        .child(chat_col);
    if embed_inspector {
        let insp = when(
            move || store.right_panel.get() != RP::None,
            move || {
                let p = view().absolute().inset_0().z_index(10).bg(P::surface());
                p.child(right_inspector_panel(store))
            },
        );
        root.child(insp)
    } else {
        root
    }
}

fn mobile_empty_state(
    key: &'static str,
    ic: I,
    ttl: &'static str,
    hint: &'static str,
    cta: Option<View>,
) -> AnyElement {
    let gap = [8.0, 10.0][cta.is_some() as usize];
    let c = ui_col(gap).w_full().p(px(24.0)).rounded(px(R::LG));
    let c = c.bg(P::surface()).border_1().border_color(P::line());
    let c = c.items_center().child(tide_icon(ic, 28.0, P::ink3()));
    let c = c.child(tsb(ttl, T::TITLE, P::ink()));
    let c = c.child(tc(hint, T::SUBHEAD, P::ink3())).child(cta);
    view()
        .key(key)
        .test_id(key)
        .w_full()
        .px(px(16.0))
        .child(c)
        .into_element()
}

#[derive(Clone, PartialEq)]
struct MobileDmRowData {
    ch: ChannelItem,
    draft: Option<crate::state::ChannelDraftPreview>,
    activity_at: Option<chrono::DateTime<chrono::Utc>>,
    muted: bool,
    has_unread: bool,
}

fn format_dm_preview_parts(
    store: ClientStore,
    dm: &ChannelItem,
    draft: Option<&crate::state::ChannelDraftPreview>,
    is_group: bool,
) -> (Option<String>, String) {
    if let Some(d) = draft {
        let snippet = crate::mentions_view::strip_markdown_fast(&d.text);
        return (
            Some(store.tr("mobileMessagesPreviewDraftTag")),
            if snippet.is_empty() {
                d.text.trim().to_string()
            } else {
                snippet
            },
        );
    }
    let me_id = store.current_user_id.get_untracked();
    let me_name = store.current_user_name.get_untracked();
    let preview_from_channel = dm.last_message_preview.as_ref().map(|p| {
        (
            p.sender_id,
            p.sender_name.as_str(),
            p.text.as_str(),
            p.attachment_kind.as_deref(),
        )
    });
    let local_fallback = if preview_from_channel.is_none() {
        store.messages.with_untracked(|all| {
            all.iter()
                .rev()
                .find(|m| m.channel_id == dm.id && m.parent_id.is_none())
                .map(|m| {
                    (
                        m.sender_id,
                        m.sender_name.clone(),
                        m.body.clone(),
                        ClientStore::channel_attachment_kind(&m.attachments),
                    )
                })
        })
    } else {
        None
    };

    let resolved = preview_from_channel.map_or_else(
        || {
            local_fallback
                .as_ref()
                .map(|(sid, sname, txt, ak)| (*sid, sname.as_str(), txt.as_str(), ak.as_deref()))
        },
        Some,
    );

    if let Some((sender_id, sender_name, raw_text, att_kind)) = resolved {
        let is_own = (sender_id.is_some() && sender_id == me_id)
            || (me_id.is_none()
                && !me_name.trim().is_empty()
                && sender_name.trim().eq_ignore_ascii_case(me_name.trim()));
        let prefix = if is_own {
            store.tr("mobileMessagesPreviewYouPrefix")
        } else if is_group && !sender_name.trim().is_empty() {
            format!("{}: ", sender_name.trim())
        } else {
            String::new()
        };
        let att_tag = match att_kind {
            Some("image") => store.tr("mobileMessagesPreviewImageTag"),
            Some("video") => store.tr("mobileMessagesPreviewVideoTag"),
            Some("file") => store.tr("mobileMessagesPreviewFileTag"),
            _ => String::new(),
        };
        let plain = crate::mentions_view::strip_markdown_fast(raw_text);
        let combined = match (att_tag.is_empty(), plain.is_empty()) {
            (false, false) => format!("{att_tag} {plain}"),
            (false, true) => att_tag,
            (true, false) => plain,
            (true, true) => String::new(),
        };
        if !combined.is_empty() {
            return (None, format!("{prefix}{combined}"));
        }
    }

    if is_group {
        let count = dm.participants.len().max(2) as i64;
        return (
            None,
            store.tr_plural("directMessageParticipants", count, &[]),
        );
    }
    (None, store.tr("mobileMessagesPreviewNoMessages"))
}

fn render_mobile_dm_row(
    store: ClientStore,
    row_data: MobileDmRowData,
    now: chrono::DateTime<chrono::Utc>,
) -> View {
    let dm = row_data.ch;
    let cid = dm.id;
    let dm_name = dm.name.clone();
    let muted = row_data.muted;
    let focus_active = store.focus_mode.get().active;
    let dm_unread = dm.unread_count.max(dm.mention_count);
    let show_u = !focus_active && !muted && dm_unread > 0;
    let show_muted_dot = !focus_active && muted && dm_unread > 0;
    let me_id = store.current_user_id.get_untracked();
    let me_name = store.current_user_name.get_untracked();
    let peer_lookup = classify_dm_peer(&dm, me_id, &me_name);
    let is_group = matches!(peer_lookup, DmPeerLookup::GroupDm);
    let single_peer = match peer_lookup {
        DmPeerLookup::Resolved(p) => Some(p),
        DmPeerLookup::GroupDm | DmPeerLookup::NoParticipantMetadata => None,
    };
    let mem = store.member_index_memo.with(|ix| match peer_lookup {
        DmPeerLookup::GroupDm => None,
        DmPeerLookup::Resolved(p) => ix.by_id(p.id).cloned(),
        DmPeerLookup::NoParticipantMetadata => ix.by_name(&dm_name).cloned(),
    });
    let p_uid = mem
        .as_ref()
        .map(|m| m.id)
        .or_else(|| single_peer.map(|p| p.id));
    let p_raw = mem
        .as_ref()
        .and_then(|m| m.avatar_url.clone())
        .or_else(|| single_peer.and_then(|p| p.avatar_url.clone()));

    let active_emoji = if is_group {
        None
    } else {
        mem.as_ref()
            .and_then(|m| {
                let alive = m.status_expires_at.is_none_or(|exp| exp > now);
                alive
                    .then(|| m.status_emoji.as_deref().map(str::trim))
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
            })
            .or_else(|| {
                single_peer.and_then(|p| {
                    let alive = p.status_expires_at.is_none_or(|exp| exp > now);
                    alive
                        .then(|| p.status_emoji.as_deref().map(str::trim))
                        .flatten()
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                })
            })
    };

    let unset_title = store.t("settingsAccountTitleUnset");
    let role_title = if is_group {
        None
    } else {
        mem.as_ref()
            .map(|m| m.title.trim())
            .filter(|t| !t.is_empty() && *t != unset_title)
            .map(ToOwned::to_owned)
            .or_else(|| {
                single_peer
                    .and_then(|p| p.title.as_deref())
                    .map(str::trim)
                    .filter(|t| !t.is_empty() && *t != unset_title)
                    .map(ToOwned::to_owned)
            })
    };

    let time_label = row_data
        .activity_at
        .map(|ts| crate::threads_view::format_thread_timestamp(store, ts, now));
    let (draft_tag, preview_text) =
        format_dm_preview_parts(store, &dm, row_data.draft.as_ref(), is_group);

    let tap = ui_pressable(&format!("mobile-dm-{dm_name}"), move || {
        store.trigger_haptic(Haptic::Selection);
        batch(|| {
            store.select_channel(cid);
            store.mobile_chat_open.set(true);
        });
    });
    let tap = with_row_press_feedback(
        tap.w_full().min_h(px(70.0)).px(px(14.0)).py(px(11.0)),
        store,
    )
    .on_long_press(move |_: &()| {
        store.trigger_haptic(Haptic::Impact(nsh_core::HapticImpact::Medium));
        store.overlay.set(Some(Ov::ChannelContextMenu(cid)));
    })
    .on_context_menu(move |_: &ContextMenuEvent| {
        store.overlay.set(Some(Ov::ChannelContextMenu(cid)));
    })
    .flex_row()
    .items_center()
    .gap(px(12.0));

    let av = shrink_el(reactive_avatar(
        store,
        &dm_name,
        p_raw.as_deref(),
        44.0,
        false,
        if is_group { None } else { p_uid },
    ));

    let name_fw = [FontWeight::MEDIUM, FontWeight::SEMIBOLD][show_u as usize];
    let name_col = if muted { P::ink3() } else { P::ink() };
    let mut name_row = flex_min0(ui_row(5.0))
        .child(trunc_f(ui_txt(dm_name.clone(), 15.0, name_fw, name_col)).line_height(px(21.0)));
    if let Some(em) = active_emoji {
        name_row = name_row.child(
            view()
                .flex_shrink_0()
                .child(tc(em, 13.0, P::ink()).line_height(px(16.0))),
        );
    }
    if is_group {
        let g_lbl = store.tr_args(
            "mobileMessagesGroupCount",
            &[("count", &dm.participants.len().max(2).to_string())],
        );
        name_row = name_row.child(
            view()
                .flex_shrink_0()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(P::subtle())
                .child(
                    tm(g_lbl, 11.0, P::ink3())
                        .line_height(px(14.0))
                        .tabular_nums(),
                ),
        );
    } else if let Some(title_s) = role_title {
        name_row = name_row.child(
            view()
                .flex_shrink_0()
                .max_w(px(96.0))
                .px(px(5.5))
                .py(px(1.0))
                .rounded(px(4.0))
                .bg(P::subtle())
                .child(
                    tm(title_s, 11.0, P::ink3())
                        .line_height(px(14.0))
                        .truncate(),
                ),
        );
    }
    if muted {
        name_row = name_row.child(shrink_el(tide_icon(I::BellOff, 13.0, P::ink4())));
    }

    let top_line = ui_row(8.0)
        .w_full()
        .justify_between()
        .child(name_row)
        .child(time_label.map(|t| {
            let t_col = if show_u { P::accent() } else { P::ink3() };
            let t_fw = if show_u {
                FontWeight::MEDIUM
            } else {
                FontWeight::NORMAL
            };
            ui_txt(t, 12.0, t_fw, t_col)
                .flex_shrink_0()
                .line_height(px(16.0))
                .tabular_nums()
        }));

    let preview_col = if muted {
        P::ink4()
    } else if show_u || draft_tag.is_some() {
        P::ink2()
    } else {
        P::ink3()
    };
    let preview_el = if let Some(d_tag) = draft_tag {
        flex_min0(ui_row(4.0))
            .child(
                tsb(d_tag, 13.0, P::amber_text())
                    .flex_shrink_0()
                    .line_height(px(19.0)),
            )
            .child(trunc_f(tc(preview_text, 13.0, P::ink2())).line_height(px(19.0)))
    } else {
        flex_min0(ui_row(0.0))
            .child(trunc_f(tc(preview_text, 13.0, preview_col)).line_height(px(19.0)))
    };

    let trailing_badge = if show_u {
        Some(shrink_el(oarchat_badge(dm_unread.to_string(), false)))
    } else if show_muted_dot {
        Some(
            view()
                .flex_shrink_0()
                .w(px(8.0))
                .h(px(8.0))
                .rounded(px(R::FULL))
                .bg(P::ink4()),
        )
    } else {
        None
    };

    let bot_trailing = ui_row(6.0)
        .flex_shrink_0()
        .items_center()
        .child(render_channel_attachment_badge(store, dm.id, false))
        .child(trailing_badge);

    let bot_line = ui_row(8.0)
        .w_full()
        .justify_between()
        .child(preview_el)
        .child(bot_trailing);

    let mid = ui_col(3.0)
        .flex_1()
        .min_w(px(0.0))
        .child(top_line)
        .child(bot_line);

    let row = view()
        .test_id(&format!("mobile-dm-row-{dm_name}"))
        .relative()
        .w_full()
        .min_h(px(70.0))
        .bg(P::surface())
        .overflow_hidden();
    // Mobile DMs are ordered by recent activity (and may be filtered to unread),
    // so category-index drag reordering is desktop-sidebar-only.
    row.child(tap.child(av).child(mid))
}

fn mobile_messages_segment_thumb(
    store: ClientStore,
    id: &str,
    seg: MMSeg,
    label_key: &'static str,
    badge_count: u32,
    active: bool,
) -> View {
    let mut row = ui_row(6.0).items_center().justify_center().child(
        ui_txt(
            store.tr(label_key),
            14.0,
            if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if active { P::ink() } else { P::ink3() },
        )
        .min_w(px(0.0))
        .truncate(),
    );
    if badge_count > 0 {
        let lbl = if badge_count > 99 {
            "99+".to_string()
        } else {
            badge_count.to_string()
        };
        row = row.child(
            center_v(
                view()
                    .test_id(&format!("{id}-badge"))
                    .flex_shrink_0()
                    .min_w(px(18.0))
                    .h(px(18.0))
                    .px(px(5.0))
                    .rounded(px(R::FULL))
                    .bg(if active {
                        P::brand_surface()
                    } else {
                        P::accent_soft()
                    }),
            )
            .child(tb(lbl, 11.0, if active { P::on_brand() } else { P::accent() }).tabular_nums()),
        );
    }

    center_v(
        ui_pressable(id, move || {
            if store.mobile_messages_segment.get_untracked() != seg {
                store.trigger_haptic(Haptic::Selection);
                store.mobile_messages_segment.set(seg);
                if seg == MMSeg::Mentions {
                    crate::live_api::fetch_mentions(store, None);
                }
            }
        })
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(44.0))
        .px(px(8.0))
        .rounded(px(R::SM)),
    )
    .child(row)
}

fn render_mobile_dms_quick_people(
    store: ClientStore,
    existing_dms: &[MobileDmRowData],
) -> Option<View> {
    let me_id = store.current_user_id.get_untracked();
    let me_name = store.current_user_name.get_untracked();
    let mut existing_peer_ids: HashSet<uuid::Uuid> = HashSet::new();
    let mut existing_names: HashSet<String> = HashSet::new();
    for item in existing_dms {
        existing_names.insert(item.ch.name.trim().to_ascii_lowercase());
        let others: Vec<_> = item
            .ch
            .participants
            .iter()
            .filter(|p| !is_self_user(me_id, &me_name, p.id, &p.display_name))
            .collect();
        if others.len() == 1 {
            existing_peer_ids.insert(others[0].id);
        }
    }
    let candidates: Vec<MemberItem> = store.members.with(|mems| {
        mems.iter()
            .filter(|m| {
                !m.deactivated
                    && !is_self_user(me_id, &me_name, m.id, &m.display_name)
                    && !existing_peer_ids.contains(&m.id)
                    && !existing_names.contains(&m.display_name.trim().to_ascii_lowercase())
            })
            .take(6)
            .cloned()
            .collect()
    });
    if candidates.is_empty() {
        return None;
    }
    let unset_title = store.t("settingsAccountTitleUnset");
    let mut strip = ui_row(8.0).pr(px(16.0));
    for m in candidates {
        let uid = m.id;
        let name = m.display_name.clone();
        let name_cb = name.clone();
        let role = (!m.title.trim().is_empty() && m.title.trim() != unset_title)
            .then(|| m.title.trim().to_string());
        let av = shrink_el(reactive_avatar(
            store,
            &name,
            m.avatar_url.as_deref(),
            34.0,
            false,
            Some(uid),
        ));
        let mut info = ui_col(1.0).min_w(px(0.0)).max_w(px(116.0)).child(
            tsb(name.clone(), 13.0, P::ink())
                .line_height(px(17.0))
                .truncate(),
        );
        if let Some(r) = role {
            info = info.child(tc(r, 11.0, P::ink3()).line_height(px(15.0)).truncate());
        }
        let chip = with_row_press_feedback(
            ui_pressable(&format!("mobile-dms-quick-person-{uid}"), move || {
                store.trigger_haptic(Haptic::Selection);
                crate::live_api_ext::start_direct_message(store, uid, name_cb.clone());
            })
            .flex_shrink_0()
            .min_h(px(48.0))
            .pl(px(8.0))
            .pr(px(12.0))
            .py(px(7.0))
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .flex_row()
            .items_center()
            .gap(px(8.0)),
            store,
        )
        .child(av)
        .child(info);
        strip = strip.child(chip);
    }

    let hdr = ui_row(8.0)
        .w_full()
        .px(px(4.0))
        .pb(px(8.0))
        .justify_between()
        .child(tsb(store.tr("mobileMessagesQuickStart"), 12.0, P::ink3()))
        .child(
            center_v(
                ui_pressable("mobile-dms-quick-all-members", move || {
                    store.trigger_haptic(Haptic::Selection);
                    store.overlay.set(Some(Ov::StartDirectMessage));
                })
                .min_h(px(32.0))
                .px(px(4.0))
                .rounded(px(R::XS)),
            )
            .child(tm(store.tr("mobileMessagesAllMembers"), 12.0, P::accent())),
        );

    Some(
        view()
            .test_id("mobile-dms-quick-people")
            .w_full()
            .pt(px(16.0))
            .flex_col()
            .child(hdr)
            .child(
                scroll()
                    .w_full()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .scrollbar(ScrollbarSetting::Hidden)
                    .child(strip),
            ),
    )
}

pub fn mobile_dms_list_view(store: ClientStore) -> View {
    let ttl = tb(move || store.tr("mobileTabMessages"), T::DISPLAY, P::ink());
    let search_b = mobile_circle_btn(
        "mobile-messages-search-button",
        I::Search,
        18.0,
        move || {
            store.open_command_palette();
        },
    );
    let new_b = mobile_circle_btn("mobile-dms-new-btn", I::ChatPlus, 18.0, move || {
        store.overlay.set(Some(Ov::StartDirectMessage));
    });
    let hdr = ui_row(8.0).w_full().min_h(px(K_MOBILE_TOP_BAR_HEIGHT));
    let hdr = hdr.overflow_hidden().justify_between();
    let title_grp = ui_row(8.0)
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(ttl.min_w(px(0.0)).truncate())
        .child(render_header_connection_pill(
            store,
            "mobile-messages-connection-pill",
            false,
        ));
    let hdr = hdr
        .child(title_grp)
        .child(ui_row(8.0).flex_shrink_0().child(search_b).child(new_b));

    let prev_seg_idx: Stored<usize> = stored(usize::from(
        store.mobile_messages_segment.get_untracked() == MMSeg::Mentions,
    ));
    let seg_bar = dynamic(move || {
        let _loc = store.locale.get();
        let cur = store.mobile_messages_segment.get();
        let seg_idx = usize::from(cur == MMSeg::Mentions);
        let switched = prev_seg_idx.with(|p| {
            let changed = *p != seg_idx;
            *p = seg_idx;
            changed
        });
        let reduce_motion = store.reduce_motion_memo.get();
        let sum = store.unread_summary_memo.get();
        let thumb = view()
            .test_id("mobile-messages-segment-thumb")
            .absolute()
            .top(px(3.0))
            .bottom(px(3.0))
            .left(px(3.0))
            .w(relative(0.5))
            .pr(px(6.0))
            .pointer_events(PointerEvents::None)
            .translate_x(relative(seg_idx as f32))
            .transition_transform()
            .duration(if switched && !reduce_motion {
                M::DOCK_MS
            } else {
                0.0_f32
            })
            .ease_bezier(
                M::EASE_OUT_CUBIC[0],
                M::EASE_OUT_CUBIC[1],
                M::EASE_OUT_CUBIC[2],
                M::EASE_OUT_CUBIC[3],
            )
            .child(
                view()
                    .size_full()
                    .rounded(px(R::SM + 1.0))
                    .bg(P::active_pill())
                    .border_1()
                    .border_color(P::line())
                    .shadow_2xs(),
            );
        let seg_row = ui_row(0.0)
            .relative()
            .w_full()
            .child(mobile_messages_segment_thumb(
                store,
                "mobile-messages-segment-directs",
                MMSeg::Directs,
                "mobileMessagesSegmentDirects",
                sum.dm_unread,
                cur == MMSeg::Directs,
            ))
            .child(mobile_messages_segment_thumb(
                store,
                "mobile-messages-segment-mentions",
                MMSeg::Mentions,
                "mobileMessagesSegmentMentions",
                sum.unread_mentions,
                cur == MMSeg::Mentions,
            ));
        view()
            .test_id("mobile-messages-segmented-control")
            .w_full()
            .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
            .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
            .pb(px(8.0))
            .child(
                view()
                    .relative()
                    .w_full()
                    .rounded(px(R::LG))
                    .bg(P::well())
                    .overflow_hidden()
                    .child(thumb)
                    .child(seg_row),
            )
    });

    let dm_memo = computed(move || {
        let _loc = store.locale.get();
        let focus_active = store.focus_mode.get().active;
        let (_cat_id, dms) = store.resolved_dm_section();
        let dm_ids: HashSet<uuid::Uuid> = dms.iter().map(|c| c.id).collect();
        let fallback_msg_times: std::collections::HashMap<
            uuid::Uuid,
            chrono::DateTime<chrono::Utc>,
        > = store.messages.with(|all| {
            let mut out = std::collections::HashMap::new();
            for m in all.iter().rev() {
                if m.parent_id.is_none() && dm_ids.contains(&m.channel_id) {
                    out.entry(m.channel_id).or_insert(m.created_at);
                    if out.len() == dm_ids.len() {
                        break;
                    }
                }
            }
            out
        });
        let mut projected: Vec<(usize, MobileDmRowData)> = dms
            .into_iter()
            .enumerate()
            .map(|(orig_idx, ch)| {
                let draft = store.channel_draft_preview(ch.id);
                let msg_at = ch
                    .last_message_at
                    .or_else(|| fallback_msg_times.get(&ch.id).copied());
                let activity_at = match (msg_at, draft.as_ref().map(|d| d.updated_at)) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };
                let muted = matches!(ch.notify_level.as_str(), "none" | "mute" | "muted");
                let has_unread =
                    !focus_active && !muted && ch.unread_count.max(ch.mention_count) > 0;
                (
                    orig_idx,
                    MobileDmRowData {
                        ch,
                        draft,
                        activity_at,
                        muted,
                        has_unread,
                    },
                )
            })
            .collect();
        projected
            .sort_by(|(ia, a), (ib, b)| b.activity_at.cmp(&a.activity_at).then_with(|| ia.cmp(ib)));
        let rows: Vec<MobileDmRowData> = projected.into_iter().map(|(_, d)| d).collect();
        Arc::new(rows)
    });

    let dms_scroll_ref = element_ref();
    bind_mobile_tab_scroll_top(store, 1, dms_scroll_ref);

    let body = dynamic(move || {
        if store.mobile_messages_segment.get() == MMSeg::Mentions {
            return crate::mentions_view::mobile_mentions_tab_view(store).into_element();
        }
        let _loc = store.locale.get();
        let all_dms = dm_memo.get();
        if all_dms.is_empty() {
            let vp = store.viewport.get_untracked();
            let cb = move || store.overlay.set(Some(Ov::StartDirectMessage));
            let lbl = store.t("nshStartDmTitle");
            let cta_var = if store.overlay.get().is_some() {
                BVar::Secondary
            } else {
                BVar::Primary
            };
            let cta = oarchat_button("mobile-dms-empty-start", lbl, cta_var, vp, cb);
            let t_k = store.t("mobileMessagesNoDirectsTitle");
            let h_k = store.t("mobileMessagesNoDirectsHint");
            return mobile_empty_state("mobile-dms-empty", I::Chat, t_k, h_k, Some(cta));
        }
        let unread_only = store.mobile_dms_unread_only.get();
        let unread_chat_cnt = all_dms.iter().filter(|d| d.has_unread).count();
        let show_filter = unread_chat_cnt > 0 || unread_only;
        let visible: Vec<MobileDmRowData> = if unread_only {
            all_dms.iter().filter(|d| d.has_unread).cloned().collect()
        } else {
            all_dms.iter().cloned().collect()
        };

        let filter_row = show_filter.then(|| {
            let all_chip = crate::mentions_view::filter_chip(
                "mobile-messages-filter-all",
                store.tr("mobileMessagesFilterAll"),
                None,
                !unread_only,
                true,
                move || {
                    if store.mobile_dms_unread_only.get_untracked() {
                        store.trigger_haptic(Haptic::Selection);
                        store.mobile_dms_unread_only.set(false);
                    }
                },
            );
            let unread_chip = crate::mentions_view::filter_chip(
                "mobile-messages-filter-unread",
                store.tr("mobileMessagesFilterUnread"),
                (unread_chat_cnt > 0).then_some(unread_chat_cnt),
                unread_only,
                true,
                move || {
                    if !store.mobile_dms_unread_only.get_untracked() {
                        store.trigger_haptic(Haptic::Selection);
                        store.mobile_dms_unread_only.set(true);
                    }
                },
            );
            let mark_all_btn = (unread_chat_cnt > 0).then(|| {
                center_v(
                    ui_pressable("mobile-messages-mark-all-read", move || {
                        store.trigger_haptic(Haptic::Selection);
                        store.overlay.set(Some(Ov::ConfirmMarkAllDmsRead));
                    })
                    .flex_shrink_0()
                    .min_h(px(44.0))
                    .px(px(6.0))
                    .rounded(px(R::SM)),
                )
                .child(tm(store.tr("mobileMessagesMarkAllRead"), 13.0, P::ink3()))
            });
            ui_row(8.0)
                .test_id("mobile-messages-filter-row")
                .w_full()
                .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
                .pr(move || px(14.0 + store.viewport_chrome_memo.get().safe_right))
                .pb(px(4.0))
                .justify_between()
                .child(ui_row(6.0).child(all_chip).child(unread_chip))
                .child(mark_all_btn)
        });

        let content: AnyElement = if visible.is_empty() {
            let vp = store.viewport.get_untracked();
            let cta = oarchat_button(
                "mobile-dms-show-all-btn",
                store.t("mobileMessagesShowAllAction"),
                BVar::Secondary,
                vp,
                move || {
                    store.trigger_haptic(Haptic::Selection);
                    store.mobile_dms_unread_only.set(false);
                },
            );
            mobile_empty_state(
                "mobile-dms-unread-empty",
                I::CheckCircle,
                store.t("mobileMessagesEmptyUnreadTitle"),
                store.t("mobileMessagesEmptyUnreadHint"),
                Some(cta),
            )
        } else {
            let now = chrono::Utc::now();
            let mut card = view()
                .test_id("mobile-dms-group-card")
                .w_full()
                .rounded(px(14.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .overflow_hidden()
                .flex_col();
            for (idx, row_data) in visible.iter().enumerate() {
                if idx > 0 {
                    card = card.child(
                        view()
                            .w_full()
                            .pl(px(70.0))
                            .pr(px(14.0))
                            .bg(P::surface())
                            .child(ui_divider()),
                    );
                }
                card = card.child(render_mobile_dm_row(store, row_data.clone(), now));
            }
            let quick = (!unread_only && visible.len() <= 2)
                .then(|| render_mobile_dms_quick_people(store, &all_dms))
                .flatten();
            let stack = ui_col(0.0)
                .w_full()
                .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
                .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
                .pt(px(2.0))
                .pb(move || px(mobile_floating_dock_clearance(store)))
                .child(card)
                .child(quick);
            scroll()
                .key("mobile-dms-list")
                .element_ref(&dms_scroll_ref)
                .size_full()
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .scrollbar_inset(move || {
                    bottom_scrollbar_inset(mobile_floating_dock_scrollbar_inset(store))
                })
                .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
                .child(stack)
                .into_element()
        };

        view()
            .size_full()
            .flex_col()
            .child(filter_row)
            .child(view().flex_1().min_h(px(0.0)).w_full().child(content))
            .into_element()
    });

    let top = view()
        .w_full()
        .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
        .pt(move || {
            let t = store.viewport_chrome_memo.get().safe_top;
            px(if t > 0.0 { t + 6.0 } else { 16.0 })
        })
        .pb(px(8.0))
        .child(hdr);
    let list_body = view().flex_1().min_h(px(0.0)).w_full().child(body);
    view()
        .test_id("mobile-messages-tab")
        .size_full()
        .bg(P::canvas())
        .flex_col()
        .child(top)
        .child(seg_bar)
        .child(list_body)
}

pub fn mobile_threads_list_view(store: ClientStore) -> View {
    crate::threads_view::mobile_threads_tab_view(store)
}

fn render_notify_menu_overlay(store: ClientStore) -> View {
    let mob = store
        .viewport_flags_memo
        .get_untracked()
        .is_touch_or_compact;
    let m = mob as usize;
    let items_body = dynamic(move || {
        let cid = store.active_channel_id.get();
        let cur = store
            .active_channel_meta_memo
            .get()
            .map_or_else(|| "inherit".to_string(), |x| x.notify_level);

        let item = |id: &str, ic: I, lk: &'static str, lv: &'static str| {
            let sel = match lv {
                "inherit" => {
                    !matches!(cur.as_str(), "all" | "mentions" | "none" | "mute" | "muted")
                }
                "none" => matches!(cur.as_str(), "none" | "mute" | "muted"),
                o => cur == o,
            };
            let b = ui_pressable(id, move || store.set_channel_notify_level(cid, lv));
            let b = b.w_full().min_h(px([34.0, 48.0][m]));
            let b = b.px(px([9.0, 12.0][m])).py(px([5.0, 8.0][m]));
            let b = b.rounded(px([R::XS, R::SM][m])).bg(P::transparent());
            let b = b.hover(|s| s.bg(P::subtle())).flex_row();
            let b = b.items_center().justify_between();
            let fw = [FontWeight::NORMAL, FontWeight::SEMIBOLD][sel as usize];
            let isz = [15.0, 17.0][m];
            let l = ui_row([9.0, 11.0][m]).child(tide_icon(ic, isz, P::ink2()));
            let l = l.child(ui_txt(store.t(lk), [13.0, 15.0][m], fw, P::ink()));
            b.child(l)
                .child(sel.then(|| tide_icon(I::Check, isz, P::ink())))
        };

        let k_def = "nshNotifyUseDefault";
        let k_men = "nshNotifyMentionsOnly";
        let i1 = item("ch-notify-default", I::Sliders, k_def, "inherit");
        let i2 = item("ch-notify-all", I::Bell, "nshNotifyAllMessages", "all");
        let i3 = item("ch-notify-mentions", I::At, k_men, "mentions");
        let i4 = item("ch-notify-mute", I::BellOff, "nshNotifyMute", "none");
        let div = view().w_full().px(px(5.0)).py(px(4.0)).child(ui_divider());
        let ft_t = tc(store.t("nshNotifyMuteFooter"), [11.0, 12.0][m], P::ink3());
        let foot = view()
            .w_full()
            .px(px([9.0, 12.0][m]))
            .py(px(6.0))
            .child(ft_t);
        let list = view().flex_col().child([i1, i2, i3, i4, div, foot]);

        if mob {
            list
        } else {
            let off = if store.right_panel.get() != RP::None {
                332.0
            } else {
                0.0
            };
            let card = view().test_id("channel-notify-menu").bg(P::menu_surface());
            let card = card.shadow_lg().flex_col().on_press(|_: &()| {});
            let card = card.absolute().top(px(56.0)).right(px(116.0 + off));
            let card = card.w(px(220.0)).p(px(5.0)).rounded(px(R::MD)).border_1();
            card.border_color(P::menu_border()).child(list)
        }
    });

    let open = store.channel_notify_menu_open;
    if mob {
        let tids = ("channel-notify-menu", "channel-notify-menu-scrim");
        let body = view()
            .flex_col()
            .w_full()
            .flex_shrink(1.0)
            .min_h(px(0.0))
            .overflow_hidden()
            .child(
                scroll()
                    .w_full()
                    .flex_shrink(1.0)
                    .min_h(px(0.0))
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .child(items_body),
            );
        mobile_sheet_overlay(tids, store, open, P::sheet_canvas(), (14.0, 10.0), body)
    } else {
        let scrim = view().test_id("channel-notify-menu-scrim").absolute();
        scrim
            .inset_0()
            .on_press(move |_: &()| open.set(false))
            .child(items_body)
    }
}

pub fn channel_notify_menu_overlay(store: ClientStore) -> impl IntoElement {
    when(
        move || store.channel_notify_menu_open.get(),
        move || render_notify_menu_overlay(store),
    )
}

fn mobile_profile_icon_badge(icon: I, bg: AdaptiveColor, fg: AdaptiveColor) -> View {
    center_v(
        view()
            .flex_shrink_0()
            .w(px(32.0))
            .h(px(32.0))
            .rounded(px(R::SM))
            .bg(bg)
            .border_1()
            .border_color(P::line()),
    )
    .child(tide_icon(icon, 16.0, fg))
}

fn mobile_profile_action_row(
    store: ClientStore,
    id: &str,
    icon: I,
    label: impl IntoReactive<SharedString>,
    trailing: Option<String>,
    flags: (bool, bool),
    on_press: impl Fn() + 'static,
) -> View {
    let (danger, show_chevron) = flags;
    let (fg, ibg, ifg) = if danger {
        (P::red(), P::red_soft(), P::red())
    } else {
        (P::ink(), P::subtle(), P::ink2())
    };
    let mut right = ui_row(6.0).flex_shrink_0();
    if let Some(tr) = trailing {
        right = right.child(
            view()
                .max_w(px(140.0))
                .min_w(px(0.0))
                .child(tc(tr, 13.0, P::ink3()).truncate()),
        );
    }
    if show_chevron {
        right = right.child(tide_icon(I::ChevronRight, 16.0, P::ink4()));
    }
    let row = ui_pressable(id, on_press)
        .w_full()
        .min_h(px(52.0))
        .px(px(14.0))
        .py(px(10.0));
    with_sheet_row_feedback(row, store.viewport.get_untracked().is_touch, false, danger)
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            ui_row(12.0)
                .flex_1()
                .min_w(px(0.0))
                .child(mobile_profile_icon_badge(icon, ibg, ifg))
                .child(tm(label, 14.0, fg).truncate()),
        )
        .child(right)
}

/// 1:1 Flutter `MobileProfileTabView` (`我的与偏好` / `Me & Preferences`) rendered
/// for `MobileTab::Me` with the floating liquid glass dock visible below.
pub fn mobile_profile_tab_view(store: ClientStore) -> View {
    store.refresh_notification_permission();
    // Keep retry guard and focus memo outside the outer `dynamic` so evicting/re-resolving a
    // broken avatar URL does not reset `prof_av_retried` and trigger an infinite refetch loop.
    let focus_active = computed(move || store.focus_mode.get().active);
    let prof_av_retried = stored(None::<(uuid::Uuid, u64)>);
    let profile_scroll_ref = element_ref();
    bind_mobile_tab_scroll_top(store, 3, profile_scroll_ref);
    let header_row = ui_row(8.0)
        .w_full()
        .min_h(move || {
            px(if store.viewport_chrome_memo.get().safe_top > 0.0 {
                K_MOBILE_TOP_BAR_HEIGHT
            } else {
                34.0
            })
        })
        .overflow_hidden()
        .child(
            tb(move || store.tr("mobileProfileTitle"), T::DISPLAY, P::ink())
                .min_w(px(0.0))
                .truncate(),
        )
        .child(render_header_connection_pill(
            store,
            "mobile-profile-connection-pill",
            false,
        ));
    let header = view()
        .test_id("mobile-profile-header")
        .flex_shrink_0()
        .w_full()
        .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
        .pt(move || {
            let t = store.viewport_chrome_memo.get().safe_top;
            px(if t > 0.0 { t + 6.0 } else { 12.0 })
        })
        .pb(px(6.0))
        .child(header_row);
    // Keep the outer `scroll()` container mounted OUTSIDE `dynamic(...)` so
    // reactive status, focus-mode, avatar, or connectivity updates never tear
    // down the scroll view and snap the user back to offset 0.
    let list_body = dynamic(move || {
        let _loc = store.locale.get();
        let nm = store.current_user_name.get();
        let email = store.current_user_email.get();
        let title_opt = store.normalized_user_title();
        let raw_av = store.current_user_avatar_url.get();
        let raw_fid = crate::state::parse_avatar_file_id(raw_av.as_deref());
        let cur_epoch = store.media_retry_epoch.get_untracked();
        let av = store.resolved_avatar_shared(raw_av.as_deref());
        let conn_state = store.connection_ui_state();
        let active_status = store.active_user_status();
        let status_label =
            active_status
                .as_ref()
                .map(|(em, tx, _)| match (em.is_empty(), tx.is_empty()) {
                    (false, false) => format!("{em} {tx}"),
                    (false, true) => em.clone(),
                    _ => tx.clone(),
                });

        let notify_enabled = store.desktop_notifications_enabled.get();
        let notify_denied = store.notification_permission_denied.get();
        let notify_scope = store.notify_scope.get();
        let notify_trailing = if !notify_enabled {
            store.tr("mobileProfileNotifyOff")
        } else if notify_denied {
            store.tr("notificationPermissionOffShort")
        } else if notify_scope == "all" {
            store.tr("nshNotifyAllMessages")
        } else {
            store.tr("mobileProfileNotifyMentionsDms")
        };

        // 1. Tappable Profile Card -> Account Settings
        let nm_av = nm.clone();
        let av_tap = ui_pressable("mobile-profile-avatar-tap", move || {
            store.trigger_haptic(Haptic::Selection);
            if store.has_custom_avatar() {
                store.overlay.set(Some(Ov::AvatarActionSheet));
            } else {
                store.open_avatar_picker();
            }
        })
        .flex_shrink_0()
        .rounded(px(14.0))
        .hover(|s| s.opacity(0.88))
        .active(|s| s.opacity(0.78))
        .child(dynamic(move || {
            let focus = focus_active.get();
            let on_err: Option<std::rc::Rc<dyn Fn()>> = raw_fid.map(|fid| {
                std::rc::Rc::new(move || {
                    let key = (fid, cur_epoch);
                    let already = prof_av_retried.with(|r| {
                        let same = *r == Some(key);
                        *r = Some(key);
                        same
                    });
                    if !already {
                        store.evict_resolved_avatar_url(fid);
                        crate::live_api::resolve_avatar_media_url_priority(store, fid, true);
                    }
                }) as std::rc::Rc<dyn Fn()>
            });
            tide_avatar_status_recoverable(
                &nm_av,
                av.as_ref(),
                48.0,
                false,
                focus.then_some(true),
                focus,
                P::surface(),
                on_err,
            )
        }));

        let mut name_row = ui_row(6.0)
            .w_full()
            .flex_wrap()
            .child(tb(nm.clone(), 16.0, P::ink()).truncate());
        if let Some(ttl) = title_opt {
            name_row = name_row.child(
                view()
                    .test_id("mobile-profile-title")
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(R::XS))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(tm(ttl, 11.0, P::ink3()).truncate()),
            );
        }
        let sub_el = match &status_label {
            Some(s) => tc(s.clone(), 12.0, P::ink2()).truncate(),
            None => tc(email, 12.0, P::ink3()).truncate(),
        };
        let info_col = ui_col(2.0)
            .flex_1()
            .min_w(px(0.0))
            .child(name_row)
            .child(sub_el);

        let rm = store.reduce_motion_memo.get();
        let online_pill = match conn_state {
            ConnectionUiState::Online | ConnectionUiState::ConnectingQuiet => view()
                .test_id("mobile-profile-online-pill")
                .flex_shrink_0()
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(R::FULL))
                .bg(P::green_soft())
                .child(tsb(store.tr("online"), 11.0, P::green())),
            ConnectionUiState::ConnectingVisible => ui_row(5.0)
                .test_id("mobile-profile-online-pill")
                .flex_shrink_0()
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(R::FULL))
                .bg(P::amber_soft())
                .child(oarchat_loading_spinner(
                    11.0,
                    P::amber_text(),
                    P::amber_border(),
                    rm,
                ))
                .child(tsb(
                    store.tr("statusConnectingEllipsis"),
                    11.0,
                    P::amber_text(),
                )),
            ConnectionUiState::SyncingVisible => ui_row(5.0)
                .test_id("mobile-profile-online-pill")
                .flex_shrink_0()
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(R::FULL))
                .bg(P::accent_soft())
                .child(oarchat_loading_spinner(
                    11.0,
                    P::accent(),
                    P::accent_border(),
                    rm,
                ))
                .child(tsb(store.tr("statusSyncing"), 11.0, P::accent())),
            ConnectionUiState::Offline => view()
                .test_id("mobile-profile-online-pill")
                .flex_shrink_0()
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(R::FULL))
                .bg(P::well())
                .child(tsb(store.tr("offline"), 11.0, P::ink3())),
        };

        let profile_main = with_row_press_feedback(
            ui_pressable("mobile-profile-card", move || {
                store.trigger_haptic(Haptic::Selection);
                store.open_settings_section_direct(SSec::Account);
            })
            .w_full()
            .min_h(px(76.0))
            .pl(px(74.0))
            .pr(px(14.0))
            .py(px(14.0)),
            store,
        )
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(info_col)
        .child(online_pill)
        .child(tide_icon(I::ChevronRight, 16.0, P::ink4()));

        let av_wrap = view()
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .left(px(14.0))
            .items_center()
            .justify_center()
            .pointer_events(PointerEvents::BoxNone)
            .child(av_tap);

        let profile_card = view()
            .relative()
            .w_full()
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(profile_main)
            .child(av_wrap);

        // 2. Update Status Card
        let status_card = view()
            .w_full()
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(mobile_profile_action_row(
                store,
                "mobile-profile-status",
                I::Smile,
                store.tr("mobileProfileUpdateStatus"),
                Some(status_label.unwrap_or_else(|| store.tr("mobileProfileStatusUnset"))),
                (false, true),
                move || {
                    store.trigger_haptic(Haptic::Selection);
                    store.open_custom_status_editor();
                },
            ));

        // 3. Focus Mode Switch Card (tap card -> MobileFocusSheet, switch -> toggle 1h)
        let focus_sub = move || {
            let f = store.focus_mode.get();
            SharedString::from(if f.active {
                focus_status_label(store, f.until)
            } else {
                store.tr("settingsNotificationsFocusPause1h")
            })
        };
        let sw_dur = move || M::duration(M::CONTROL_MS, store.reduce_motion_memo.get());
        let focus_icon_badge = center_v(
            view()
                .flex_shrink_0()
                .w(px(30.0))
                .h(px(30.0))
                .rounded(px(9.0))
                .bg(move || [P::subtle(), P::amber_soft()][focus_active.get() as usize])
                .transition_colors()
                .duration(sw_dur)
                .ease_out(),
        )
        .child(tide_icon(I::Moon, 16.0, P::amber_text()));
        let focus_lead = with_row_press_feedback(
            ui_pressable("mobile-focus-card", move || {
                store.trigger_haptic(Haptic::Selection);
                store.overlay.set(Some(Ov::MobileFocusSheet));
            })
            .w_full()
            .min_h(px(56.0))
            .pl(px(14.0))
            .pr(px(66.0))
            .py(px(11.0)),
            store,
        )
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .child(focus_icon_badge)
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(tsb(store.tr("settingsNotificationsFocusTitle"), 14.0, P::ink()).truncate())
                .child(
                    text(focus_sub)
                        .text_size(px(12.0))
                        .text_color(P::ink3())
                        .truncate()
                        .tabular_nums(),
                ),
        );

        let sw_thumb = view()
            .w(px(20.0))
            .h(px(20.0))
            .ml(px(2.0))
            .rounded(px(R::FULL))
            .bg(P::surface())
            .shadow_2xs()
            .translate_x(move || px([0.0, 18.0][focus_active.get() as usize]))
            .transition_transform()
            .duration(sw_dur)
            .ease_bezier(
                M::EASE_OUT_CUBIC[0],
                M::EASE_OUT_CUBIC[1],
                M::EASE_OUT_CUBIC[2],
                M::EASE_OUT_CUBIC[3],
            );
        let sw_track = ui_row(0.0)
            .w(px(42.0))
            .h(px(24.0))
            .rounded(px(R::FULL))
            .bg(move || [P::well(), P::brand_surface()][focus_active.get() as usize])
            .transition_colors()
            .duration(sw_dur)
            .ease_out()
            .child(sw_thumb);
        let focus_switch = center_v(
            ui_pressable("mobile-focus-switch", move || {
                store.trigger_haptic(Haptic::Selection);
                if store.focus_mode.with_untracked(|f| f.active) {
                    store.clear_focus();
                } else {
                    store.set_focus_duration_mins(60);
                }
            })
            .min_w(px(54.0))
            .min_h(px(48.0))
            .pr(px(12.0)),
        )
        .child(sw_track);
        let focus_switch_wrap = view()
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .right(px(0.0))
            .items_center()
            .justify_center()
            .pointer_events(PointerEvents::BoxNone)
            .child(focus_switch);

        let focus_card = view()
            .relative()
            .w_full()
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(focus_lead)
            .child(focus_switch_wrap);

        // 4. Grouped Notifications & Settings Card
        let settings_card = ui_col(0.0)
            .w_full()
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(mobile_profile_action_row(
                store,
                "mobile-profile-notifications",
                I::Bell,
                store.tr("settingsNavNotifications"),
                Some(notify_trailing),
                (false, true),
                move || {
                    store.trigger_haptic(Haptic::Selection);
                    store.open_settings_section_direct(SSec::Notifications);
                },
            ))
            .child(
                view()
                    .w_full()
                    .pl(px(56.0))
                    .pr(px(14.0))
                    .child(ui_divider()),
            )
            .child(mobile_profile_action_row(
                store,
                "mobile-profile-settings",
                I::Sliders,
                store.tr("settingsTitle"),
                None,
                (false, true),
                move || {
                    store.trigger_haptic(Haptic::Selection);
                    store.open_settings_index();
                },
            ));

        // 5. Sign Out Card
        let logout_card = view()
            .w_full()
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(mobile_profile_action_row(
                store,
                "mobile-profile-logout",
                I::LogOut,
                store.tr("logoutTooltip"),
                None,
                (true, false),
                move || {
                    store.trigger_haptic(Haptic::Impact(nsh_core::HapticImpact::Medium));
                    store.overlay.set(Some(Ov::ConfirmSignOut));
                },
            ));

        ui_col(12.0)
            .w_full()
            .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
            .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
            .pt(px(4.0))
            .pb(move || px(mobile_floating_dock_clearance(store)))
            .child(profile_card)
            .child(status_card)
            .child(focus_card)
            .child(settings_card)
            .child(logout_card)
    });

    view()
        .test_id("mobile-profile-tab")
        .size_full()
        .bg(P::canvas())
        .flex_col()
        .child(header)
        .child(
            view().flex_1().min_h(px(0.0)).w_full().child(
                scroll()
                    .test_id("mobile-profile-scroll")
                    .element_ref(&profile_scroll_ref)
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .scrollbar_inset(move || {
                        bottom_scrollbar_inset(mobile_floating_dock_scrollbar_inset(store))
                    })
                    .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
                    .child(list_body),
            ),
        )
}

/// Mobile Focus Mode duration bottom sheet (`ActiveOverlay::MobileFocusSheet`).
pub fn overlay_mobile_focus_sheet(store: ClientStore) -> View {
    let vp = store.viewport.get_untracked();
    let focus_on = store.focus_mode.get_untracked().active;
    let close = move || store.overlay.set(None);

    let mut spec = BottomSheetSpec::new("mobile-focus-sheet")
        .header(SheetHeader::with_icon(
            I::Moon,
            SheetBadgeTone::Amber,
            store.tr("settingsNotificationsFocusTitle"),
            None,
            Some("mobile-focus-sheet-close".to_string()),
            store.tr("close"),
        ))
        .group(vec![
            SheetRow::action(
                "mobile-focus-30m",
                I::Clock,
                store.tr("settingsNotificationsFocusPause30m"),
                move || {
                    store.trigger_haptic(Haptic::Selection);
                    close();
                    store.set_focus_duration_mins(30);
                },
            ),
            SheetRow::action(
                "mobile-focus-1h",
                I::Clock,
                store.tr("settingsNotificationsFocusPause1h"),
                move || {
                    store.trigger_haptic(Haptic::Selection);
                    close();
                    store.set_focus_duration_mins(60);
                },
            ),
            SheetRow::action(
                "mobile-focus-2h",
                I::Clock,
                store.tr("settingsNotificationsFocusPause2h"),
                move || {
                    store.trigger_haptic(Haptic::Selection);
                    close();
                    store.set_focus_duration_mins(120);
                },
            ),
            SheetRow::action(
                "mobile-focus-tomorrow",
                I::Moon,
                store.tr("settingsNotificationsFocusUntilTomorrow"),
                move || {
                    store.trigger_haptic(Haptic::Selection);
                    close();
                    store.set_focus_until_tomorrow();
                },
            ),
        ]);

    if focus_on {
        spec = spec.group(vec![
            SheetRow::action(
                "mobile-focus-resume",
                I::Bell,
                store.tr("mobileProfileFocusResumeNow"),
                move || {
                    store.trigger_haptic(Haptic::Selection);
                    close();
                    store.clear_focus();
                },
            )
            .with_badge_tone(SheetBadgeTone::Accent),
        ]);
    }

    oarchat_bottom_sheet_overlay(
        Some("mobile-focus-sheet-backdrop"),
        None,
        spec,
        vp,
        move || {
            let c = store.viewport_chrome_memo.get();
            (c.safe_left, c.safe_right, c.safe_bottom)
        },
        close,
    )
}

/// Centered confirmation dialog for bulk marking all unread direct messages as read.
pub(crate) fn overlay_confirm_mark_all_dms_read(store: ClientStore, vp: ViewportProfile) -> View {
    let close = move || store.overlay.set(None);
    oarchat_confirm_dialog(
        "confirm-mark-all-dms-read",
        &store.tr("mobileMessagesMarkAllReadConfirmTitle"),
        &store.tr("mobileMessagesMarkAllReadConfirmBody"),
        store.t("cancel"),
        store.t("mobileMessagesMarkAllRead"),
        true,
        vp,
        close,
        move || {
            store.overlay.set(None);
            let unread_dm_ids: Vec<uuid::Uuid> = store.channels.with_untracked(|chs| {
                chs.iter()
                    .filter(|c| c.kind == "dm" && (c.unread_count > 0 || c.mention_count > 0))
                    .map(|c| c.id)
                    .collect()
            });
            if !unread_dm_ids.is_empty() {
                crate::live_api_ext::mark_channels_read_bulk(store, unread_dm_ids);
            }
            store.show_toast(
                store.tr("mobileMessagesMarkedAllReadToast"),
                OpsToastTone::Success,
            );
        },
    )
}

#[cfg(test)]
mod dm_peer_lookup_tests {
    use super::{DmPeerLookup, classify_dm_peer};
    use crate::state::{ChannelItem, ChannelParticipantItem};
    use uuid::Uuid;

    fn mk_part(id: Uuid, name: &str) -> ChannelParticipantItem {
        ChannelParticipantItem {
            id,
            display_name: name.into(),
            avatar_url: None,
            online: false,
            title: None,
            status_emoji: None,
            status_text: None,
            status_expires_at: None,
        }
    }

    fn mk_dm(
        name: &str,
        is_group_dm: bool,
        participants: Vec<ChannelParticipantItem>,
    ) -> ChannelItem {
        ChannelItem {
            id: Uuid::new_v4(),
            name: name.into(),
            topic: String::new(),
            kind: "dm".into(),
            is_default: false,
            can_manage: false,
            unread_count: 0,
            mention_count: 0,
            pinned_count: 0,
            notify_level: "inherit".into(),
            last_seq: 0,
            last_read_seq: 0,
            last_message_at: None,
            last_message_preview: None,
            participants,
            cleared_before_seq: 0,
            is_group_dm,
        }
    }

    #[test]
    fn classify_dm_peer_distinguishes_group_dm_self_dm_one_to_one_and_empty_metadata() {
        let me_id = Uuid::new_v4();
        let peer_a = Uuid::new_v4();
        let peer_b = Uuid::new_v4();

        // 1. Group DM with multiple non-self participants -> GroupDm (never falls back to by_name).
        let g1 = mk_dm(
            "Alice",
            false,
            vec![
                mk_part(me_id, "Me"),
                mk_part(peer_a, "PeerA"),
                mk_part(peer_b, "PeerB"),
            ],
        );
        assert!(matches!(
            classify_dm_peer(&g1, Some(me_id), "Me"),
            DmPeerLookup::GroupDm
        ));

        // 2. Explicit is_group_dm flag even with empty or 1 participant -> GroupDm.
        let g2 = mk_dm(
            "Alice",
            true,
            vec![mk_part(me_id, "Me"), mk_part(peer_a, "PeerA")],
        );
        assert!(matches!(
            classify_dm_peer(&g2, Some(me_id), "Me"),
            DmPeerLookup::GroupDm
        ));

        // 3. Self-DM (only self in participants) -> Resolved(self), never by_name.
        let self_dm = mk_dm("Me", false, vec![mk_part(me_id, "Me")]);
        match classify_dm_peer(&self_dm, Some(me_id), "Me") {
            DmPeerLookup::Resolved(p) => assert_eq!(p.id, me_id),
            _ => panic!("expected Self-DM to resolve to self participant id"),
        }

        // 4. 1:1 DM -> Resolved(peer_a).
        let one_to_one = mk_dm(
            "PeerA",
            false,
            vec![mk_part(me_id, "Me"), mk_part(peer_a, "PeerA")],
        );
        match classify_dm_peer(&one_to_one, Some(me_id), "Me") {
            DmPeerLookup::Resolved(p) => assert_eq!(p.id, peer_a),
            _ => panic!("expected 1:1 DM to resolve to peer_a"),
        }

        // 5. Missing participant metadata on non-group DM -> NoParticipantMetadata.
        let legacy = mk_dm("PeerA", false, Vec::new());
        assert!(matches!(
            classify_dm_peer(&legacy, Some(me_id), "Me"),
            DmPeerLookup::NoParticipantMetadata
        ));
    }
}
