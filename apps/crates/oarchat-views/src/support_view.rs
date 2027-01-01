//! Shared Pure Rust NSH Live Support UI (`>= 92%` shared across Desktop & Mobile):
//! - Workspace Settings -> Live Support (`live_support_settings_section`)
//! - Desktop Floating Island Workbench + Docked Visitor Inspector (`support_pane_view`)
//! - Mobile Home Hub ceramic card (`mobile_hub_support_card`) + native NavStack Queue & Chat screens.

use crate::settings::copy_clip;
use crate::state::{ActiveOverlay, ClientStore, RailView, SettingsSection, reactive_user_avatar};
use crate::support_api::{
    build_embed_snippet, download_support_attachment, ensure_support_attachment_image_uri,
    fetch_support_sessions, pick_and_upload_support_attachment, rotate_support_hmac_secret,
    save_support_settings_form, select_support_session, send_active_support_reply,
    set_primary_support_agent, set_support_agent_membership, toggle_my_support_duty,
    toggle_support_enabled, update_support_session,
};
use crate::support_state::{SupportComposerMode, SupportQueueFilter};
use crate::{icon_btn_press_wash, row_hover_wash, row_press_wash};
use chrono::{DateTime, Local, Utc};
use nsh_core::element::{ImageSrc, input};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use oarchat_i18n::formatters::{
    format_bytes, format_chat_time, format_date_divider, format_local_short_datetime,
    format_search_timestamp,
};
use oarchat_markdown::MarkdownMode;
use oarchat_protocol::support::{
    SupportAttachmentDto, SupportMessageDto, SupportRoutingMode, SupportSenderKind,
    SupportSessionDto, SupportSessionStatus, SupportWidgetPosition, UpdateSupportSessionRequest,
};
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuAction, K_MOBILE_TOP_BAR_HEIGHT, K_VERTICAL_FEED_FADE_PT,
    OarChatButtonVariant as BVar, OarChatDialogBannerTone as BTone, OarChatScrollExt, SheetHeader,
    SheetSurfaceTone, TideAdaptivePalette as P, TideIcon as I, enter_hover_bar, enter_popover,
    oarchat_action_button, oarchat_badge, oarchat_bottom_sheet_overlay, oarchat_button,
    oarchat_confirm_dialog, oarchat_dialog_banner, oarchat_input, oarchat_modal_sheet,
    oarchat_sheet_inset_card, oarchat_switch_visual, oarchat_tooltip, tide_avatar, tide_icon,
    ui_col, ui_divider, ui_eyebrow, ui_pressable, ui_row, vertical_feed_fade,
};
use uuid::Uuid;

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c)
}

fn tsb(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c)
}

fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .text_color(c)
}

fn tmono(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .font_weight(FontWeight::NORMAL)
        .text_color(c)
        .font_family(F::MONO)
}

fn center_v(v: View) -> View {
    v.items_center().justify_center()
}

fn card_box() -> View {
    view()
        .w_full()
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .flex_col()
}

fn group_section(title: impl IntoReactive<SharedString>, content: View) -> View {
    ui_col(8.0)
        .w_full()
        .child(tsb(title, T::CAPTION, P::ink3()).line_height(px(16.0)))
        .child(content)
}

fn agent_avatar_view(
    store: ClientStore,
    uid: Option<Uuid>,
    name: &str,
    sz: f32,
    circle: bool,
    show_presence: bool,
) -> View {
    let fallback_url = uid.and_then(|id| {
        store
            .member_index_memo
            .with_untracked(|ix| ix.by_id(id).and_then(|m| m.avatar_url.clone()))
    });
    reactive_user_avatar(
        store,
        uid,
        name,
        fallback_url.as_deref(),
        sz,
        circle,
        if show_presence { uid } else { None },
    )
}

fn visitor_avatar_view(name: &str, sz: f32, online: Option<bool>) -> View {
    tide_avatar(name, None, sz, false, online)
}

fn format_queue_session_time(loc: oarchat_i18n::Locale, dt: DateTime<Utc>) -> String {
    let local_dt = dt.with_timezone(&Local);
    let local_now = Local::now();
    if local_dt.date_naive() == local_now.date_naive() {
        format_chat_time(dt)
    } else {
        format_local_short_datetime(loc, dt)
    }
}

/// Converts backend-stored UTC `"HH:MM"` page-trail timestamps into the client's local
/// timezone `"HH:MM"` using an explicit offset in seconds (preserving non-`HH:MM` values).
fn format_utc_hhmm_with_offset(raw: &str, offset_secs: i32) -> String {
    let trimmed = raw.trim();
    let Some((h_str, m_str)) = trimmed.split_once(':') else {
        return trimmed.to_string();
    };
    if h_str.len() != 2 || m_str.len() != 2 {
        return trimmed.to_string();
    }
    let (Ok(h), Ok(m)) = (h_str.parse::<i32>(), m_str.parse::<i32>()) else {
        return trimmed.to_string();
    };
    if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
        return trimmed.to_string();
    }
    let total_mins = (h * 60 + m + offset_secs / 60).rem_euclid(24 * 60);
    format!("{:02}:{:02}", total_mins / 60, total_mins % 60)
}

fn format_utc_hhmm_to_local(raw: &str) -> String {
    let offset_secs = Local::now().offset().local_minus_utc();
    format_utc_hhmm_with_offset(raw, offset_secs)
}

fn extract_ua_major(ua: &str, token: &str) -> Option<String> {
    let idx = ua.find(token)?;
    let rest = &ua[idx + token.len()..];
    let ver: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    (!ver.is_empty()).then_some(ver)
}

/// Condenses raw `Mozilla/5.0 (...)` User-Agent strings into calm scannable `OS · Browser`
/// labels while leaving already-concise device labels untouched.
fn summarize_user_agent(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "—".to_string();
    }
    if !trimmed.starts_with("Mozilla/") && trimmed.len() <= 36 {
        return trimmed.to_string();
    }
    let os = if trimmed.contains("iPhone") || trimmed.contains("iPad") || trimmed.contains("iPod") {
        "iOS"
    } else if trimmed.contains("Android") {
        "Android"
    } else if trimmed.contains("Macintosh") || trimmed.contains("Mac OS X") {
        "macOS"
    } else if trimmed.contains("Windows") {
        "Windows"
    } else if trimmed.contains("Linux") {
        "Linux"
    } else {
        ""
    };
    let browser = if let Some(v) = extract_ua_major(trimmed, "Edg/") {
        format!("Edge {v}")
    } else if let Some(v) = extract_ua_major(trimmed, "Chrome/") {
        format!("Chrome {v}")
    } else if let Some(v) = extract_ua_major(trimmed, "Firefox/") {
        format!("Firefox {v}")
    } else if trimmed.contains("Safari/") {
        extract_ua_major(trimmed, "Version/")
            .map(|v| format!("Safari {v}"))
            .unwrap_or_else(|| "Safari".to_string())
    } else {
        String::new()
    };
    match (os.is_empty(), browser.is_empty()) {
        (false, false) => format!("{os} · {browser}"),
        (false, true) => os.to_string(),
        (true, false) => browser,
        (true, true) => trimmed.to_string(),
    }
}

fn display_referrer_short(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "—".to_string();
    }
    let no_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    no_scheme
        .strip_prefix("www.")
        .unwrap_or(no_scheme)
        .to_string()
}

/// 1:1 parity with main chat `message_stream.rs` 5-minute consecutive sender collapsing.
fn should_collapse_support_message(
    prev: Option<&SupportMessageDto>,
    cur: &SupportMessageDto,
) -> bool {
    if cur.is_internal || cur.sender_kind == SupportSenderKind::Internal {
        return false;
    }
    let Some(p) = prev else {
        return false;
    };
    if p.is_internal || p.sender_kind == SupportSenderKind::Internal {
        return false;
    }
    if p.sender_kind != cur.sender_kind {
        return false;
    }
    let same_sender = match cur.sender_kind {
        SupportSenderKind::Agent => {
            p.agent_user_id.is_some() && p.agent_user_id == cur.agent_user_id
                || (p.agent_user_id.is_none()
                    && cur.agent_user_id.is_none()
                    && p.author_name == cur.author_name)
        }
        SupportSenderKind::Visitor => p.author_name == cur.author_name,
        SupportSenderKind::Internal => false,
    };
    if !same_sender {
        return false;
    }
    let p_local = p.created_at.with_timezone(&Local);
    let c_local = cur.created_at.with_timezone(&Local);
    if p_local.date_naive() != c_local.date_naive() {
        return false;
    }
    let delta = (cur.created_at - p.created_at).num_seconds();
    (0..=300).contains(&delta)
}

fn pill_badge(label: String, bg: AdaptiveColor, fg: AdaptiveColor) -> View {
    view()
        .flex_shrink_0()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .child(tsb(label, T::MICRO, fg).line_height(px(15.0)))
}

fn display_visitor_name(store: ClientStore, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        store.t("supportVisitorAnonymous").to_string()
    } else {
        trimmed.to_string()
    }
}

fn mask_secret(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() <= 10 {
        return "••••••••••••".to_string();
    }
    let head: String = chars[..7].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}••••••••••••{tail}")
}

fn role_label(store: ClientStore, role: &str) -> String {
    match role.trim().to_ascii_lowercase().as_str() {
        "owner" => store.tr("roleOwner"),
        "admin" => store.tr("roleAdmin"),
        _ => store.tr("member"),
    }
}

fn duty_toggle_chip(store: ClientStore, id: &'static str) -> If {
    when(
        move || {
            store
                .support
                .config
                .with(|c| c.as_ref().is_some_and(|x| x.is_agent))
        },
        move || {
            let is_online = move || {
                store
                    .support
                    .config
                    .with(|c| c.as_ref().is_some_and(|x| x.my_duty_online))
            };
            let is_compact = move || store.viewport_flags_memo.get().is_compact_shell;
            ui_pressable(id, move || toggle_my_support_duty(store))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .min_h(move || px(if is_compact() { 44.0 } else { 28.0 }))
                .px(move || px(if is_compact() { 12.0 } else { 9.0 }))
                .rounded(px(R::FULL))
                .bg(move || {
                    if is_online() {
                        P::green_soft()
                    } else {
                        P::well()
                    }
                })
                .hover(|s| s.opacity(0.90))
                .child(
                    view()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(move || {
                            if is_online() {
                                P::green_dot()
                            } else {
                                P::ink4()
                            }
                        }),
                )
                .child(tsb(
                    move || {
                        if is_online() {
                            store.tr("supportDutyOnline")
                        } else {
                            store.tr("supportDutyPaused")
                        }
                    },
                    T::MICRO,
                    move || {
                        if is_online() {
                            P::green_text()
                        } else {
                            P::ink3()
                        }
                    },
                ))
        },
    )
}

fn filtered_sessions(store: ClientStore) -> Vec<SupportSessionDto> {
    let filter = store.support.queue_filter.get();
    let query = store.support.queue_search.with(|q| q.trim().to_lowercase());
    let me = store.current_user_id.get();
    store.support.sessions.with(|list| {
        list.iter()
            .filter(|s| match filter {
                SupportQueueFilter::Unassigned => {
                    s.status == SupportSessionStatus::Open && s.assignee_id.is_none()
                }
                SupportQueueFilter::Mine => {
                    s.status == SupportSessionStatus::Open && s.assignee_id == me && me.is_some()
                }
                SupportQueueFilter::Open => s.status == SupportSessionStatus::Open,
                SupportQueueFilter::Resolved => s.status == SupportSessionStatus::Resolved,
            })
            .filter(|s| {
                query.is_empty()
                    || s.visitor_name.to_lowercase().contains(&query)
                    || s.visitor_email.to_lowercase().contains(&query)
                    || s.current_page.to_lowercase().contains(&query)
                    || s.last_message_preview.to_lowercase().contains(&query)
                    || s.tags.iter().any(|t| t.to_lowercase().contains(&query))
            })
            .cloned()
            .collect()
    })
}

fn agent_name_for(store: ClientStore, uid: Option<Uuid>) -> Option<String> {
    let id = uid?;
    store.support.config.with(|c| {
        c.as_ref().and_then(|cfg| {
            cfg.agents
                .iter()
                .find(|a| a.user_id == id)
                .map(|a| a.display_name.clone())
        })
    })
}

// ============================================================================
// 1. Workspace Settings -> Live Support (Desktop + Mobile Shared)
// ============================================================================

pub(crate) fn live_support_settings_section(store: ClientStore) -> View {
    let vp = store.viewport.get_untracked();
    let sup = store.support;

    // 1. Master Switch
    let enabled_sig = signal(
        sup.config
            .with_untracked(|c| c.as_ref().is_some_and(|x| x.enabled)),
    );
    effect(move || {
        let on = sup.config.with(|c| c.as_ref().is_some_and(|x| x.enabled));
        if enabled_sig.get_untracked() != on {
            enabled_sig.set(on);
        }
    });

    let master_row = ui_row(12.0)
        .w_full()
        .px(px(16.0))
        .py(px(14.0))
        .items_center()
        .justify_between()
        .child(
            ui_col(3.0)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    ui_row(8.0)
                        .items_center()
                        .child(tm(
                            move || store.tr("supportMasterSwitchTitle"),
                            vp.ui_body_size(),
                            P::ink(),
                        ))
                        .child(dynamic(move || {
                            let on = enabled_sig.get();
                            pill_badge(
                                if on {
                                    store.t("supportStatusRunning").to_string()
                                } else {
                                    store.t("supportStatusOff").to_string()
                                },
                                if on { P::green_soft() } else { P::subtle() },
                                if on { P::green_text() } else { P::ink3() },
                            )
                        })),
                )
                .child(
                    tc(
                        move || store.tr("supportMasterSwitchDesc"),
                        T::CAPTION,
                        P::ink3(),
                    )
                    .line_height(px(18.0)),
                ),
        )
        .child(
            ui_pressable("support-master-switch-btn", move || {
                let next = !enabled_sig.get_untracked();
                toggle_support_enabled(store, next);
            })
            .child(oarchat_switch_visual("support-master-switch", enabled_sig)),
        );

    let master_group = group_section(
        move || store.tr("supportMasterSwitchGroup"),
        card_box().child(master_row),
    );

    let body = dynamic(move || {
        let _loc = store.locale.get();
        let compact = store.viewport_flags_memo.get().is_compact_shell;
        let vp_cur = store.viewport.get_untracked();
        // Subscribe ONLY to `enabled_sig` at the outer level so incoming WS unread/session
        // updates never rebuild the 5 settings text inputs or interrupt active CJK IME.
        if !enabled_sig.get() {
            return ui_col(6.0)
                .w_full()
                .child(tsb(
                    store.t("supportDisabledNoticeTitle"),
                    T::SUBHEAD,
                    P::ink2(),
                ))
                .child(oarchat_dialog_banner(
                    "support-disabled-banner",
                    store.t("supportDisabledNoticeBody"),
                    BTone::Info,
                ));
        }

        // 2. One-Line Website Embed + Domain Allowlist + HMAC Identity Secret
        let copy_snippet_btn = oarchat_action_button(
            "support-copy-snippet-btn",
            Some(I::Copy),
            store.t("supportCopySnippetBtn"),
            BVar::Secondary,
            vp_cur,
            true,
            compact,
            false,
            move || {
                let code = build_embed_snippet(store);
                copy_clip(store, code, "supportSnippetCopiedToast");
            },
        );

        let snippet_surface = if compact {
            ui_col(10.0)
                .w_full()
                .p(px(12.0))
                .rounded(px(R::MD))
                .bg(P::code_surface())
                .border_1()
                .border_color(P::line_strong())
                .child(
                    tmono(move || build_embed_snippet(store), T::CAPTION, P::ink())
                        .w_full()
                        .line_height(px(18.0)),
                )
                .child(copy_snippet_btn)
        } else {
            ui_row(10.0)
                .w_full()
                .p(px(12.0))
                .rounded(px(R::MD))
                .bg(P::code_surface())
                .border_1()
                .border_color(P::line_strong())
                .items_center()
                .justify_between()
                .child(
                    tmono(move || build_embed_snippet(store), T::CAPTION, P::ink())
                        .flex_1()
                        .min_w(px(0.0))
                        .line_height(px(18.0)),
                )
                .child(copy_snippet_btn)
        };

        let snippet_box = ui_col(10.0)
            .w_full()
            .p(px(16.0))
            .child(
                ui_row(8.0)
                    .items_center()
                    .child(tm(
                        store.t("supportEmbedTitle"),
                        vp_cur.ui_body_size(),
                        P::ink(),
                    ))
                    .child(pill_badge(
                        store.t("supportEmbedBadge").to_string(),
                        P::accent_soft(),
                        P::accent(),
                    )),
            )
            .child(tc(store.t("supportEmbedDesc"), T::CAPTION, P::ink3()).line_height(px(18.0)))
            .child(snippet_surface);

        let domains_row = ui_col(6.0)
            .w_full()
            .p(px(16.0))
            .child(tm(
                store.t("supportAllowedDomainsTitle"),
                vp_cur.ui_body_size(),
                P::ink(),
            ))
            .child(
                tc(store.t("supportAllowedDomainsDesc"), T::CAPTION, P::ink3())
                    .line_height(px(18.0)),
            )
            .child(
                oarchat_input(
                    "support-allowed-domains-input",
                    sup.form_domains,
                    store.t("supportAllowedDomainsPlaceholder"),
                    vp_cur,
                    false,
                )
                .w_full(),
            );

        // HMAC-SHA256 Identity Verification Secret (Reveal, Copy, Rotate) — fine-grained reactivity
        let hmac_display = move || match sup
            .config
            .with(|c| c.as_ref().and_then(|x| x.hmac_secret.clone()))
        {
            Some(sec) if sup.hmac_secret_revealed.get() => SharedString::from(sec),
            Some(sec) => SharedString::from(mask_secret(&sec)),
            None => SharedString::from("••••••••••••"),
        };
        let hmac_actions = dynamic(move || {
            let has_secret = sup
                .config
                .with(|c| c.as_ref().and_then(|x| x.hmac_secret.as_ref()).is_some());
            let revealed_now = sup.hmac_secret_revealed.get();
            let saving = sup.saving_config.get();
            ui_row(8.0)
                .flex_wrap()
                .items_center()
                .child(oarchat_action_button(
                    "support-hmac-reveal-btn",
                    Some(if revealed_now { I::EyeOff } else { I::Eye }),
                    if revealed_now {
                        store.t("supportHmacSecretHide")
                    } else {
                        store.t("supportHmacSecretReveal")
                    },
                    BVar::Secondary,
                    vp_cur,
                    has_secret,
                    false,
                    false,
                    move || {
                        sup.hmac_secret_revealed
                            .set(!sup.hmac_secret_revealed.get_untracked());
                    },
                ))
                .child(oarchat_action_button(
                    "support-hmac-copy-btn",
                    Some(I::Copy),
                    store.t("supportHmacSecretCopy"),
                    BVar::Secondary,
                    vp_cur,
                    has_secret,
                    false,
                    false,
                    move || {
                        if let Some(sec) = sup
                            .config
                            .with_untracked(|c| c.as_ref().and_then(|x| x.hmac_secret.clone()))
                        {
                            copy_clip(store, sec, "supportHmacSecretCopiedToast");
                        }
                    },
                ))
                .child(oarchat_action_button(
                    "support-hmac-rotate-btn",
                    Some(I::KeyRound),
                    store.t("supportHmacSecretRotateBtn"),
                    BVar::Soft,
                    vp_cur,
                    !saving,
                    false,
                    false,
                    move || {
                        sup.rotate_hmac_confirm_open.set(true);
                    },
                ))
        });

        let identify_row = ui_col(10.0)
            .w_full()
            .p(px(16.0))
            .bg(P::subtle())
            .child(
                ui_col(3.0)
                    .w_full()
                    .child(tm(
                        store.t("supportHmacSecretSectionTitle"),
                        vp_cur.ui_body_size(),
                        P::ink(),
                    ))
                    .child(
                        tc(
                            store.t("supportHmacSecretSectionDesc"),
                            T::CAPTION,
                            P::ink3(),
                        )
                        .line_height(px(18.0)),
                    ),
            )
            .child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(R::MD))
                    .bg(P::code_surface())
                    .border_1()
                    .border_color(P::line_strong())
                    .child(tmono(hmac_display, T::CAPTION, P::ink()).line_height(px(18.0))),
            )
            .child(hmac_actions)
            .child(
                tmono(store.t("supportHmacSecretHint"), T::MICRO, P::ink3()).line_height(px(16.0)),
            );

        let embed_group = group_section(
            store.t("supportEmbedGroup"),
            card_box()
                .child(snippet_box)
                .child(ui_divider())
                .child(domains_row)
                .child(ui_divider())
                .child(identify_row),
        );

        // 3. Routing Mode & Designated Agents
        let routing_btn = |id: &'static str, mode: SupportRoutingMode, key: &'static str| {
            let active = move || sup.form_routing_mode.get() == mode;
            ui_pressable(id, move || {
                sup.form_routing_mode.set(mode);
            })
            .flex_1()
            .px(px(10.0))
            .min_h(px(if compact { 44.0 } else { 30.0 }))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .bg(move || {
                if active() {
                    P::surface()
                } else {
                    P::transparent()
                }
            })
            .border_1()
            .border_color(move || {
                if active() {
                    P::line()
                } else {
                    P::transparent()
                }
            })
            .child(tsb(store.t(key), T::CAPTION, move || {
                if active() { P::ink() } else { P::ink2() }
            }))
        };

        let routing_row = ui_col(10.0)
            .w_full()
            .p(px(16.0))
            .child(tm(
                store.t("supportRoutingStrategyTitle"),
                vp_cur.ui_body_size(),
                P::ink(),
            ))
            .child(
                tc(store.t("supportRoutingStrategyDesc"), T::CAPTION, P::ink3())
                    .line_height(px(18.0)),
            )
            .child(
                ui_row(4.0)
                    .p(px(3.0))
                    .rounded(px(R::MD))
                    .bg(P::well())
                    .child(routing_btn(
                        "support-routing-single",
                        SupportRoutingMode::Single,
                        "supportRoutingSingle",
                    ))
                    .child(routing_btn(
                        "support-routing-rr",
                        SupportRoutingMode::RoundRobin,
                        "supportRoutingRoundRobin",
                    ))
                    .child(routing_btn(
                        "support-routing-pool",
                        SupportRoutingMode::Pool,
                        "supportRoutingPool",
                    )),
            );

        let members_list = dynamic(move || {
            let members = store.members.get();
            let cfg_opt = sup.config.get();
            let primary_id = cfg_opt.as_ref().and_then(|c| c.primary_agent_id);
            let routing_single = sup.form_routing_mode.get() == SupportRoutingMode::Single;
            let agent_ids: Vec<Uuid> = cfg_opt
                .as_ref()
                .map(|c| c.agents.iter().map(|a| a.user_id).collect())
                .unwrap_or_default();

            members
                .into_iter()
                .filter(|m| !m.deactivated && m.role != "guest")
                .fold(ui_col(0.0).w_full(), |col, m| {
                    let uid = m.id;
                    let is_agent = agent_ids.contains(&uid);
                    let is_primary = primary_id == Some(uid);
                    let row_sig = signal(is_agent);
                    let mut right = ui_row(8.0).items_center();
                    if is_agent && routing_single && !is_primary {
                        right = right.child(oarchat_button(
                            &format!("support-primary-{uid}"),
                            store.t("supportSetPrimaryBtn"),
                            BVar::Soft,
                            vp_cur,
                            move || set_primary_support_agent(store, uid),
                        ));
                    }
                    right = right.child(
                        ui_pressable(&format!("support-agent-toggle-{uid}"), move || {
                            set_support_agent_membership(store, uid, !is_agent);
                        })
                        .child(oarchat_switch_visual(
                            &format!("support-agent-sw-{uid}"),
                            row_sig,
                        )),
                    );

                    let mut title_row = ui_row(6.0).items_center().child(
                        tsb(m.display_name.clone(), T::SUBHEAD, P::ink())
                            .line_height(px(19.0))
                            .truncate(),
                    );
                    if is_agent && routing_single && is_primary {
                        title_row = title_row.child(pill_badge(
                            store.t("supportPrimaryAgentBadge").to_string(),
                            P::accent_soft(),
                            P::accent(),
                        ));
                    }

                    let row = ui_row(12.0)
                        .w_full()
                        .px(px(16.0))
                        .py(px(10.0))
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(10.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .items_center()
                                .child(agent_avatar_view(
                                    store,
                                    Some(uid),
                                    &m.display_name,
                                    32.0,
                                    false,
                                    true,
                                ))
                                .child(
                                    ui_col(2.0).flex_1().min_w(px(0.0)).child(title_row).child(
                                        tc(role_label(store, &m.role), T::CAPTION, P::ink3())
                                            .line_height(px(16.0)),
                                    ),
                                ),
                        )
                        .child(right);
                    col.child(ui_divider()).child(row)
                })
        });

        let routing_group = group_section(
            store.t("supportRoutingGroup"),
            card_box().child(routing_row).child(members_list),
        );

        // 4. Pre-Chat Visitor Gate
        let prechat_row = ui_row(12.0)
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .items_center()
            .justify_between()
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tm(
                        store.t("supportRequirePrechatTitle"),
                        vp_cur.ui_body_size(),
                        P::ink(),
                    ))
                    .child(
                        tc(store.t("supportRequirePrechatDesc"), T::CAPTION, P::ink3())
                            .line_height(px(18.0)),
                    ),
            )
            .child(
                ui_pressable("support-prechat-toggle", move || {
                    sup.form_require_prechat
                        .set(!sup.form_require_prechat.get_untracked());
                })
                .child(oarchat_switch_visual(
                    "support-prechat-sw",
                    sup.form_require_prechat,
                )),
            );

        let field_row =
            |label_k: &'static str, id: &'static str, sig: Signal<String>, ph_k: &'static str| {
                ui_col(6.0)
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .child(tm(store.t(label_k), T::SUBHEAD, P::ink()))
                    .child(oarchat_input(id, sig, store.t(ph_k), vp_cur, false).w_full())
            };

        let prechat_group = group_section(
            store.t("supportPrechatGroup"),
            card_box()
                .child(prechat_row)
                .child(ui_divider())
                .child(field_row(
                    "supportBrandNameLabel",
                    "support-brand-name-input",
                    sup.form_brand_name,
                    "supportBrandNamePlaceholder",
                ))
                .child(ui_divider())
                .child(field_row(
                    "supportGreetingLabel",
                    "support-greeting-input",
                    sup.form_greeting,
                    "supportGreetingPlaceholder",
                ))
                .child(ui_divider())
                .child(field_row(
                    "supportResponseHintLabel",
                    "support-response-hint-input",
                    sup.form_response_hint,
                    "supportResponseHintPlaceholder",
                )),
        );

        // 5. Appearance, Swatch Presets, Live Preview & Custom CSS
        let preset_btn = |key: &'static str, lbl_k: &'static str| {
            let active = move || sup.form_style_preset.with(|cur| cur == key);
            ui_pressable(&format!("support-preset-{key}"), move || {
                sup.form_style_preset.set(key.to_string());
                sup.form_custom_css
                    .set(crate::support_state::SupportClientState::preset_css(key).to_string());
            })
            .flex_1()
            .min_h(px(if compact { 44.0 } else { 38.0 }))
            .px(px(10.0))
            .rounded(px(R::MD))
            .flex_row()
            .gap(px(7.0))
            .items_center()
            .justify_center()
            .bg(move || {
                if active() {
                    P::selection_card_bg()
                } else {
                    P::subtle()
                }
            })
            .border_1()
            .border_color(move || {
                if active() {
                    P::selection_border()
                } else {
                    P::line()
                }
            })
            .child(
                view()
                    .w(px(10.0))
                    .h(px(10.0))
                    .rounded(px(R::FULL))
                    .bg(P::support_preset_swatch(key))
                    .border_1()
                    .border_color(P::line()),
            )
            .child(tsb(store.t(lbl_k), T::CAPTION, move || {
                if active() { P::accent() } else { P::ink2() }
            }))
        };

        let pos_btn = |id: &'static str, pos: SupportWidgetPosition, lbl_k: &'static str| {
            let active = move || sup.form_position.get() == pos;
            ui_pressable(id, move || {
                sup.form_position.set(pos);
            })
            .px(px(10.0))
            .min_h(px(if compact { 44.0 } else { 30.0 }))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .bg(move || {
                if active() {
                    P::surface()
                } else {
                    P::transparent()
                }
            })
            .border_1()
            .border_color(move || {
                if active() {
                    P::line()
                } else {
                    P::transparent()
                }
            })
            .child(tsb(store.t(lbl_k), T::CAPTION, move || {
                if active() { P::ink() } else { P::ink2() }
            }))
        };

        // 2x2 grid on compact mobile (320-375pt), single 4-column row on desktop
        let presets_grid = if compact {
            ui_col(8.0)
                .w_full()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .child(preset_btn("oarchat", "supportPresetOarchat"))
                        .child(preset_btn("minimal-dark", "supportPresetMinimal")),
                )
                .child(
                    ui_row(8.0)
                        .w_full()
                        .child(preset_btn("warm-editorial", "supportPresetEditorial"))
                        .child(preset_btn("brand-emerald", "supportPresetBrand")),
                )
        } else {
            ui_row(8.0)
                .w_full()
                .child(preset_btn("oarchat", "supportPresetOarchat"))
                .child(preset_btn("minimal-dark", "supportPresetMinimal"))
                .child(preset_btn("warm-editorial", "supportPresetEditorial"))
                .child(preset_btn("brand-emerald", "supportPresetBrand"))
        };

        let appearance_top = ui_col(10.0)
            .w_full()
            .p(px(16.0))
            .child(
                ui_row(12.0)
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(160.0))
                            .child(tm(
                                store.t("supportPresetTitle"),
                                vp_cur.ui_body_size(),
                                P::ink(),
                            ))
                            .child(
                                tc(store.t("supportPresetDesc"), T::CAPTION, P::ink3())
                                    .line_height(px(18.0)),
                            ),
                    )
                    .child(
                        ui_row(4.0)
                            .p(px(3.0))
                            .rounded(px(R::MD))
                            .bg(P::well())
                            .child(pos_btn(
                                "support-pos-right",
                                SupportWidgetPosition::Right,
                                "supportPosRight",
                            ))
                            .child(pos_btn(
                                "support-pos-left",
                                SupportWidgetPosition::Left,
                                "supportPosLeft",
                            )),
                    ),
            )
            .child(presets_grid);

        // Live Interactive Widget Preview (Pre-chat Form <-> Chat View)
        let live_preview_card = dynamic(move || {
            let tab_min_h = if compact || vp_cur.is_touch {
                44.0
            } else {
                28.0
            };
            let preview_tab_btn = |id: &'static str, is_chat: bool, lbl_k: &'static str| {
                let active = move || sup.preview_tab_chat.get() == is_chat;
                ui_pressable(id, move || sup.preview_tab_chat.set(is_chat))
                    .px(px(10.0))
                    .min_h(px(tab_min_h))
                    .rounded(px(R::SM))
                    .items_center()
                    .justify_center()
                    .bg(move || {
                        if active() {
                            P::surface()
                        } else {
                            P::transparent()
                        }
                    })
                    .border_1()
                    .border_color(move || {
                        if active() {
                            P::line()
                        } else {
                            P::transparent()
                        }
                    })
                    .child(tsb(store.t(lbl_k), T::MICRO, move || {
                        if active() { P::ink() } else { P::ink2() }
                    }))
            };
            let preset = sup.form_style_preset.get();
            let brand = {
                let s = sup.form_brand_name.get();
                if s.trim().is_empty() {
                    store.t("supportBrandNamePlaceholder").to_string()
                } else {
                    s
                }
            };
            let greeting = {
                let s = sup.form_greeting.get();
                if s.trim().is_empty() {
                    store.t("supportGreetingPlaceholder").to_string()
                } else {
                    s
                }
            };
            let hint = {
                let s = sup.form_response_hint.get();
                if s.trim().is_empty() {
                    store.t("supportResponseHintPlaceholder").to_string()
                } else {
                    s
                }
            };
            let show_chat = sup.preview_tab_chat.get() || !sup.form_require_prechat.get();
            let custom_css_now = sup.form_custom_css.get();
            let (
                primary,
                on_primary,
                hdr_bg,
                hdr_fg,
                stream_bg,
                surface_bg,
                text_color,
                muted_color,
                radius,
                bubble_radius,
            ) = P::support_preview_resolved(&preset, &custom_css_now);

            let widget_hdr = ui_row(8.0)
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .bg(hdr_bg)
                .border_b_1()
                .border_color(P::line())
                .items_center()
                .justify_between()
                .child(
                    ui_col(2.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(tsb(brand, T::CAPTION, hdr_fg).truncate())
                        .child(
                            ui_row(5.0)
                                .items_center()
                                .child(
                                    view()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded(px(R::FULL))
                                        .bg(P::green_dot()),
                                )
                                .child(tc(hint, T::MICRO, hdr_fg).opacity(0.82).truncate()),
                        ),
                )
                .child(tide_icon(I::Close, 13.0, hdr_fg));

            let widget_body = if show_chat {
                ui_col(8.0)
                    .w_full()
                    .p(px(12.0))
                    .bg(stream_bg)
                    .child(
                        view().w_full().flex_row().justify_end().child(
                            view()
                                .max_w(px(230.0))
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(bubble_radius))
                                .bg(primary)
                                .child(
                                    tc(
                                        store.t("supportPreviewSampleVisitorMsg"),
                                        T::MICRO,
                                        on_primary,
                                    )
                                    .line_height(px(16.0)),
                                ),
                        ),
                    )
                    .child(
                        view()
                            .max_w(px(240.0))
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(bubble_radius))
                            .bg(surface_bg)
                            .border_1()
                            .border_color(P::line())
                            .child(
                                tc(
                                    store.t("supportPreviewSampleAgentMsg"),
                                    T::MICRO,
                                    text_color,
                                )
                                .line_height(px(16.0)),
                            ),
                    )
            } else {
                ui_col(7.0)
                    .w_full()
                    .p(px(12.0))
                    .bg(stream_bg)
                    .child(
                        view()
                            .w_full()
                            .p(px(9.0))
                            .rounded(px(8.0))
                            .bg(surface_bg)
                            .border_1()
                            .border_color(P::line())
                            .child(tc(greeting, T::MICRO, text_color).line_height(px(16.0))),
                    )
                    .child(
                        view()
                            .w_full()
                            .px(px(9.0))
                            .py(px(6.0))
                            .rounded(px(7.0))
                            .bg(surface_bg)
                            .border_1()
                            .border_color(P::line_strong())
                            .child(tc(store.t("supportPreviewFormName"), T::MICRO, muted_color)),
                    )
                    .child(
                        view()
                            .w_full()
                            .px(px(9.0))
                            .py(px(6.0))
                            .rounded(px(7.0))
                            .bg(surface_bg)
                            .border_1()
                            .border_color(P::line_strong())
                            .child(tc(
                                store.t("supportPreviewFormEmail"),
                                T::MICRO,
                                muted_color,
                            )),
                    )
                    .child(center_v(
                        view()
                            .w_full()
                            .h(px(30.0))
                            .rounded(px(8.0))
                            .bg(primary)
                            .child(tsb(store.t("supportPreviewStartCta"), T::MICRO, on_primary)),
                    ))
            };

            let mini_widget = ui_col(0.0)
                .w(px(if compact { 268.0 } else { 304.0 }))
                .rounded(px(radius))
                .bg(surface_bg)
                .border_1()
                .border_color(P::line_strong())
                .overflow_hidden()
                .child(widget_hdr)
                .child(widget_body);

            let preview_tabs = ui_row(3.0)
                .p(px(2.0))
                .rounded(px(R::MD))
                .bg(P::well())
                .child(preview_tab_btn(
                    "support-preview-tab-prechat",
                    false,
                    "supportPreviewTabPrechat",
                ))
                .child(preview_tab_btn(
                    "support-preview-tab-chat",
                    true,
                    "supportPreviewTabChat",
                ));
            let preview_hdr = if compact {
                ui_col(8.0)
                    .w_full()
                    .items_start()
                    .child(tm(store.t("supportPreviewTitle"), T::SUBHEAD, P::ink()))
                    .child(preview_tabs)
            } else {
                ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        tm(store.t("supportPreviewTitle"), T::SUBHEAD, P::ink())
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                    )
                    .child(preview_tabs.flex_shrink_0())
            };

            ui_col(10.0)
                .w_full()
                .p(px(16.0))
                .bg(P::subtle())
                .child(preview_hdr)
                .child(view().w_full().items_center().child(mini_widget))
        });

        let custom_launcher_row = ui_row(12.0)
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .items_center()
            .justify_between()
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tm(
                        store.t("supportCustomLauncherTitle"),
                        vp_cur.ui_body_size(),
                        P::ink(),
                    ))
                    .child(
                        tc(store.t("supportCustomLauncherDesc"), T::CAPTION, P::ink3())
                            .line_height(px(18.0)),
                    ),
            )
            .child(
                ui_pressable("support-custom-launcher-toggle", move || {
                    sup.form_custom_launcher
                        .set(!sup.form_custom_launcher.get_untracked());
                })
                .child(oarchat_switch_visual(
                    "support-custom-launcher-sw",
                    sup.form_custom_launcher,
                )),
            );

        let css_row = ui_col(8.0)
            .w_full()
            .p(px(16.0))
            .child(
                ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(tm(store.t("supportCustomCssLabel"), T::SUBHEAD, P::ink()))
                    .child(oarchat_action_button(
                        "support-css-reset-btn",
                        Some(I::RotateCcw),
                        store.t("supportCssResetBtn"),
                        BVar::Ghost,
                        vp_cur,
                        true,
                        false,
                        false,
                        move || {
                            let preset = sup.form_style_preset.get_untracked();
                            sup.form_custom_css.set(
                                crate::support_state::SupportClientState::preset_css(&preset)
                                    .to_string(),
                            );
                            store.toast_info("supportCssResetToast");
                        },
                    )),
            )
            .child(
                oarchat_input(
                    "support-custom-css-input",
                    sup.form_custom_css,
                    store.t("supportCustomCssPlaceholder"),
                    vp_cur,
                    false,
                )
                .w_full()
                .multiline(true)
                .min_h(px(110.0))
                .font_family(F::MONO),
            );

        let appearance_group = group_section(
            store.t("supportAppearanceGroup"),
            card_box()
                .child(appearance_top)
                .child(ui_divider())
                .child(live_preview_card)
                .child(ui_divider())
                .child(custom_launcher_row)
                .child(ui_divider())
                .child(css_row),
        );

        // Single Primary CTA for the entire settings section (+ Unsaved changes indicator)
        let unsaved_badge = when(
            move || sup.has_unsaved_form_edits(),
            move || {
                pill_badge(
                    store.t("supportUnsavedChangesBadge").to_string(),
                    P::amber_soft(),
                    P::amber_text(),
                )
            },
        );
        let save_btn = dynamic(move || {
            let saving = sup.saving_config.get();
            let save_var = if store.overlay.get().is_some() {
                BVar::Secondary
            } else {
                BVar::Primary
            };
            oarchat_action_button(
                "support-save-config-btn",
                Some(I::Check),
                store.t("supportSaveConfigBtn"),
                save_var,
                vp_cur,
                !saving,
                compact,
                false,
                move || save_support_settings_form(store),
            )
        });
        let save_bar = if compact {
            ui_col(8.0)
                .w_full()
                .items_end()
                .child(unsaved_badge)
                .child(save_btn)
        } else {
            ui_row(10.0)
                .w_full()
                .items_center()
                .justify_end()
                .child(unsaved_badge)
                .child(save_btn)
        };

        ui_col(20.0)
            .w_full()
            .child(embed_group)
            .child(routing_group)
            .child(prechat_group)
            .child(appearance_group)
            .child(save_bar)
    });

    ui_col(20.0).w_full().child(master_group).child(body)
}

/// Full-viewport centered confirmation overlays owned by Workspace Settings -> Live Support
/// (mounted at the Settings root so backdrop & centering cover the entire window cleanly).
pub(crate) fn support_settings_overlays(store: ClientStore) -> If {
    let sup = store.support;
    when(
        move || sup.rotate_hmac_confirm_open.get(),
        move || {
            let vp_cur = store.viewport.get_untracked();
            oarchat_confirm_dialog(
                "support-rotate-hmac-dialog",
                store.t("supportHmacSecretRotateTitle"),
                store.t("supportHmacSecretRotateBody"),
                store.t("cancel"),
                store.t("supportHmacSecretRotateConfirm"),
                true,
                vp_cur,
                move || sup.rotate_hmac_confirm_open.set(false),
                move || {
                    sup.rotate_hmac_confirm_open.set(false);
                    rotate_support_hmac_secret(store);
                },
            )
        },
    )
}

// ============================================================================
// 2. Mobile Home Hub Ceramic Entry Card (untouched 4-Tab Liquid Glass dock)
// ============================================================================

pub fn mobile_hub_support_card(store: ClientStore) -> If {
    when(
        move || store.support.is_entry_visible(),
        move || {
            let duty_on = move || {
                store
                    .support
                    .config
                    .with(|c| c.as_ref().is_some_and(|x| x.my_duty_online))
            };
            let unread = move || store.support.total_unread();
            let unassigned = move || store.support.unassigned_count();

            let icon_box = center_v(
                view()
                    .flex_shrink_0()
                    .w(px(36.0))
                    .h(px(36.0))
                    .rounded(px(R::MD))
                    .bg(P::accent_soft()),
            )
            .child(tide_icon(I::Headset, 18.0, P::accent()));

            let title_row = ui_row(6.0)
                .items_center()
                .child(tsb(
                    move || store.tr("railLiveSupport"),
                    T::BODY_MOBILE,
                    P::ink(),
                ))
                .child(when(
                    move || {
                        store
                            .support
                            .config
                            .with(|c| c.as_ref().is_some_and(|x| x.is_agent))
                    },
                    move || {
                        dynamic(move || {
                            let on = duty_on();
                            pill_badge(
                                if on {
                                    store.t("supportDutyOnline").to_string()
                                } else {
                                    store.t("supportDutyPaused").to_string()
                                },
                                if on { P::green_soft() } else { P::well() },
                                if on { P::green_text() } else { P::ink3() },
                            )
                        })
                    },
                ));

            let sub = tc(
                move || {
                    let u = unassigned();
                    if u > 0 {
                        store.tr_args("supportHubCardUnassigned", &[("count", &u.to_string())])
                    } else {
                        store.tr("supportHubCardSub")
                    }
                },
                T::CAPTION,
                P::ink3(),
            )
            .truncate();

            let trailing = ui_row(6.0)
                .flex_shrink_0()
                .items_center()
                .child(when(
                    move || unread() > 0,
                    move || oarchat_badge(move || unread().to_string(), true),
                ))
                .child(tide_icon(I::ChevronRight, 15.0, P::ink3()));

            ui_pressable("mobile-home-live-support-card", move || {
                store.support.mobile_chat_open.set(false);
                store.rail_view.set(RailView::Support);
                fetch_support_sessions(store);
            })
            .w_full()
            .min_h(px(62.0))
            .px(px(14.0))
            .py(px(12.0))
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::accent_border())
            .shadow_2xs()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .hover(|s| s.bg(row_hover_wash()))
            .active(|s| s.bg(row_press_wash()))
            .child(
                ui_row(11.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(icon_box)
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(title_row)
                            .child(sub),
                    ),
            )
            .child(trailing)
        },
    )
}

/// Compact grouped-row variant of the Live Support entry for Mobile Hub's
/// `Workspace Apps` ceramic card below Channels (`min_h >= 54pt`, `ChevronRight`).
pub(crate) fn mobile_hub_support_group_row(store: ClientStore) -> If {
    when(
        move || store.support.is_entry_visible(),
        move || {
            let duty_on = move || {
                store
                    .support
                    .config
                    .with(|c| c.as_ref().is_some_and(|x| x.my_duty_online))
            };
            let unread = move || store.support.total_unread();
            let unassigned = move || store.support.unassigned_count();

            let icon_box = center_v(
                view()
                    .flex_shrink_0()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(R::SM))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border()),
            )
            .child(tide_icon(I::Headset, 16.0, P::accent()));

            let title_row = ui_row(6.0)
                .items_center()
                .child(tsb(
                    move || store.tr("railLiveSupport"),
                    T::SUBHEAD,
                    P::ink(),
                ))
                .child(when(
                    move || {
                        store
                            .support
                            .config
                            .with(|c| c.as_ref().is_some_and(|x| x.is_agent))
                    },
                    move || {
                        dynamic(move || {
                            let on = duty_on();
                            pill_badge(
                                if on {
                                    store.t("supportDutyOnline").to_string()
                                } else {
                                    store.t("supportDutyPaused").to_string()
                                },
                                if on { P::green_soft() } else { P::well() },
                                if on { P::green_text() } else { P::ink3() },
                            )
                        })
                    },
                ));

            let sub = tc(
                move || {
                    let u = unassigned();
                    if u > 0 {
                        store.tr_args("supportHubCardUnassigned", &[("count", &u.to_string())])
                    } else {
                        store.tr("supportHubCardSub")
                    }
                },
                T::CAPTION,
                P::ink3(),
            )
            .truncate();

            let trailing = ui_row(6.0)
                .flex_shrink_0()
                .items_center()
                .child(when(
                    move || unread() > 0,
                    move || oarchat_badge(move || unread().to_string(), true),
                ))
                .child(tide_icon(I::ChevronRight, 15.0, P::ink4()));

            let divider = view()
                .w_full()
                .pl(px(56.0))
                .child(view().w_full().h(px(1.0)).bg(P::line()));

            let row = ui_pressable("mobile-home-live-support-card", move || {
                store.support.mobile_chat_open.set(false);
                store.rail_view.set(RailView::Support);
                fetch_support_sessions(store);
            })
            .w_full()
            .min_h(px(54.0))
            .px(px(14.0))
            .py(px(10.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .hover(|s| s.bg(row_hover_wash()))
            .active(|s| s.bg(row_press_wash()))
            .child(
                ui_row(10.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(icon_box)
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(title_row)
                            .child(sub),
                    ),
            )
            .child(trailing);

            view().w_full().flex_col().child(divider).child(row)
        },
    )
}

// ============================================================================
// 3. Shared Support Queue + Conversation + Visitor Inspector Workbench
// ============================================================================

fn queue_search_bar(store: ClientStore, mobile: bool) -> View {
    let sup = store.support;
    let h_px = if mobile { 40.0 } else { 32.0 };
    let search_inp = input()
        .test_id(if mobile {
            "support-mobile-queue-search"
        } else {
            "support-desktop-queue-search"
        })
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(P::transparent())
        .value(move || sup.queue_search.get())
        .placeholder(move || store.tr("supportQueueSearchPlaceholder"))
        .text_size(px(if mobile { T::BODY_DESKTOP } else { T::CAPTION }))
        .text_color(P::ink())
        .on_change(move |v: &str| sup.queue_search.set(v.to_string()));
    let clear_btn = when(
        move || !sup.queue_search.with(|q| q.trim().is_empty()),
        move || {
            ui_pressable("support-queue-search-clear", move || {
                sup.queue_search.set(String::new());
            })
            .w(px(if mobile { 32.0 } else { 22.0 }))
            .h(px(if mobile { 32.0 } else { 22.0 }))
            .rounded(px(R::FULL))
            .items_center()
            .justify_center()
            .hover(|s| s.bg(row_hover_wash()))
            .child(tide_icon(I::Close, 12.0, P::ink3()))
        },
    );
    ui_row(7.0)
        .w_full()
        .h(px(h_px))
        .px(px(10.0))
        .rounded(px(if mobile { R::MD } else { R::SM }))
        .bg(if mobile { P::surface() } else { P::subtle() })
        .border_1()
        .border_color(P::line())
        .transition()
        .focus_within(|s| s.bg(P::surface()).border_color(P::accent_border()))
        .items_center()
        .child(tide_icon(I::Search, 13.5, P::ink3()))
        .child(search_inp)
        .child(clear_btn)
}

fn queue_filter_bar(store: ClientStore) -> View {
    let sup = store.support;
    let is_compact = move || store.viewport_flags_memo.get().is_compact_shell;
    let tab_btn = move |id: &'static str, f: SupportQueueFilter, key: &'static str| {
        let active = move || sup.queue_filter.get() == f;
        let count_memo = computed(move || {
            let me = store.current_user_id.get();
            sup.sessions.with(|list| match f {
                SupportQueueFilter::Unassigned => list
                    .iter()
                    .filter(|s| s.status == SupportSessionStatus::Open && s.assignee_id.is_none())
                    .count(),
                SupportQueueFilter::Mine => list
                    .iter()
                    .filter(|s| {
                        s.status == SupportSessionStatus::Open
                            && me.is_some()
                            && s.assignee_id == me
                    })
                    .count(),
                SupportQueueFilter::Open => list
                    .iter()
                    .filter(|s| s.status == SupportSessionStatus::Open)
                    .count(),
                SupportQueueFilter::Resolved => 0,
            })
        });
        ui_pressable(id, move || sup.queue_filter.set(f))
            .flex_1()
            .min_w(px(0.0))
            .min_h(move || px(if is_compact() { 40.0 } else { 28.0 }))
            .px(px(5.0))
            .rounded(move || px(if is_compact() { R::MD } else { R::XS }))
            .flex_row()
            .gap(px(3.0))
            .items_center()
            .justify_center()
            .bg(move || {
                if active() {
                    P::active_pill()
                } else {
                    P::transparent()
                }
            })
            .border_1()
            .border_color(move || {
                if active() {
                    P::line()
                } else {
                    P::transparent()
                }
            })
            .child(
                tsb(
                    move || store.tr(key),
                    T::MICRO,
                    move || {
                        if active() { P::ink() } else { P::ink2() }
                    },
                )
                .truncate(),
            )
            .child(when(
                move || count_memo.get() > 0,
                move || {
                    tsb(
                        move || SharedString::from(count_memo.get().to_string()),
                        10.5,
                        move || {
                            if active() { P::accent() } else { P::ink3() }
                        },
                    )
                    .line_height(px(14.0))
                    .tabular_nums()
                },
            ))
    };

    let is_narrow_mobile = computed(move || store.viewport.get().width < 380.0);
    view().w_full().child(dynamic(move || {
        let narrow = is_narrow_mobile.get();
        let make_tab = |id: &'static str, f: SupportQueueFilter, key: &'static str| {
            let b = tab_btn(id, f, key);
            if narrow {
                b.flex_none().flex_shrink_0().px(px(10.0))
            } else {
                b
            }
        };
        let row = ui_row(2.0)
            .p(px(3.0))
            .rounded(move || px(if is_compact() { R::LG } else { R::SM }))
            .bg(P::well())
            .child(make_tab(
                "support-filter-unassigned",
                SupportQueueFilter::Unassigned,
                "supportFilterUnassigned",
            ))
            .child(make_tab(
                "support-filter-mine",
                SupportQueueFilter::Mine,
                "supportFilterMine",
            ))
            .child(make_tab(
                "support-filter-open",
                SupportQueueFilter::Open,
                "supportFilterOpen",
            ))
            .child(make_tab(
                "support-filter-resolved",
                SupportQueueFilter::Resolved,
                "supportFilterResolved",
            ));
        if narrow {
            scroll()
                .test_id("support-filter-bar-scroll")
                .w_full()
                .horizontal()
                .bounces(false)
                .oarchat_horizontal_scroll()
                .scrollbar(nsh_core::ScrollbarSetting::Hidden)
                .fading_edge_length(|| nsh_core::FadingEdge::both(px(12.0)))
                .child(row)
                .into_element()
        } else {
            row.w_full().into_element()
        }
    }))
}

fn queue_list_view(store: ClientStore, mobile_push: bool) -> Scroll {
    let sup = store.support;
    let body = dynamic(move || {
        let loc = store.locale.get();
        let err_msg = sup.sessions_error.get();
        let has_search = !sup.queue_search.with(|q| q.trim().is_empty());
        let items = filtered_sessions(store);
        let active_id = sup.active_session_id.get();

        if items.is_empty() {
            let mut empty = ui_col(8.0).w_full();
            if let Some(err) = err_msg {
                empty = empty.child(oarchat_dialog_banner(
                    "support-sessions-error-banner",
                    err,
                    BTone::Error,
                ));
            }
            let empty_key = if has_search {
                "supportQueueSearchEmpty"
            } else {
                "supportQueueEmpty"
            };
            let empty_card = ui_col(8.0)
                .w_full()
                .py(px(56.0))
                .items_center()
                .child(tide_icon(I::Headset, 26.0, P::ink4()))
                .child(tc(store.t(empty_key), T::CAPTION, P::ink3()));
            return if mobile_push {
                empty.child(card_box().child(empty_card))
            } else {
                empty.child(empty_card)
            };
        }

        let mut root_col = ui_col(if mobile_push { 8.0 } else { 2.0 }).w_full();
        if let Some(err) = err_msg {
            root_col = root_col.child(oarchat_dialog_banner(
                "support-sessions-error-banner",
                err,
                BTone::Error,
            ));
        }

        if mobile_push {
            // Mobile L2: calm grouped ceramic card with 1px inset dividers (1:1 mobile_dms_list_view)
            let grouped = items
                .into_iter()
                .enumerate()
                .fold(card_box(), |card, (idx, s)| {
                    let sid = s.id;
                    let vname = display_visitor_name(store, &s.visitor_name);
                    let assignee_name = agent_name_for(store, s.assignee_id);
                    let time_str = format_queue_session_time(loc, s.last_message_at);
                    let has_unread = s.unread_count > 0;

                    let mut name_row = ui_row(4.0).flex_1().min_w(px(0.0)).items_center().child(
                        tsb(vname.clone(), T::BODY_MOBILE, P::ink())
                            .line_height(px(21.0))
                            .truncate(),
                    );
                    if s.verified {
                        name_row = name_row.child(tide_icon(I::Check, 13.0, P::accent()));
                    }

                    let top_row = ui_row(6.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(name_row)
                        .child(tc(time_str, T::MICRO, P::ink3()).tabular_nums());

                    let preview = if has_unread {
                        tm(s.last_message_preview.clone(), T::SUBHEAD, P::ink())
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                    } else {
                        tc(s.last_message_preview.clone(), T::SUBHEAD, P::ink2())
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                    };

                    let mut trailing_meta = ui_row(5.0).flex_shrink_0().items_center();
                    if has_unread {
                        trailing_meta =
                            trailing_meta.child(oarchat_badge(s.unread_count.to_string(), true));
                    } else if let Some(aname) = assignee_name {
                        trailing_meta = trailing_meta.child(tc(aname, T::MICRO, P::ink3()));
                    } else {
                        trailing_meta = trailing_meta.child(pill_badge(
                            store.t("supportFilterUnassigned").to_string(),
                            P::amber_soft(),
                            P::amber_text(),
                        ));
                    }

                    let bottom_row = ui_row(6.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(preview)
                        .child(trailing_meta);

                    let row_btn = ui_pressable(&format!("support-session-{sid}"), move || {
                        select_support_session(store, sid, true);
                    })
                    .w_full()
                    .min_h(px(66.0))
                    .px(px(14.0))
                    .py(px(11.0))
                    .hover(|st| st.bg(row_hover_wash()))
                    .active(|st| st.bg(row_press_wash()))
                    .flex_row()
                    .items_center()
                    .gap(px(11.0))
                    .child(visitor_avatar_view(&vname, 38.0, Some(s.visitor_online)))
                    .child(
                        ui_col(3.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(top_row)
                            .child(bottom_row),
                    )
                    .child(tide_icon(I::ChevronRight, 15.0, P::ink4()));

                    if idx > 0 {
                        let inset_div = view()
                            .w_full()
                            .pl(px(63.0))
                            .child(view().w_full().h(px(1.0)).bg(P::line()));
                        card.child(inset_div).child(row_btn)
                    } else {
                        card.child(row_btn)
                    }
                });
            return root_col.child(grouped);
        }

        // Desktop sidebar rows: calm active_pill + 1px line (1:1 workspace_channel_sidebar)
        items.into_iter().fold(root_col, |col, s| {
            let sid = s.id;
            let is_active = active_id == Some(sid);
            let vname = display_visitor_name(store, &s.visitor_name);
            let assignee_name = agent_name_for(store, s.assignee_id);
            let time_str = format_queue_session_time(loc, s.last_message_at);
            let has_unread = s.unread_count > 0;

            let mut name_row = ui_row(4.0).flex_1().min_w(px(0.0)).items_center().child(
                tsb(vname.clone(), T::SUBHEAD, P::ink())
                    .line_height(px(18.0))
                    .truncate(),
            );
            if s.verified {
                name_row = name_row.child(tide_icon(I::Check, 12.5, P::accent()));
            }

            let top_row = ui_row(6.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(name_row)
                .child(tc(time_str, T::MICRO, P::ink3()).tabular_nums());

            let preview_el = if has_unread {
                tm(s.last_message_preview.clone(), T::CAPTION, P::ink())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
            } else {
                tc(s.last_message_preview.clone(), T::CAPTION, P::ink2())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
            };

            let preview_row = ui_row(6.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(preview_el)
                .child(when(
                    move || has_unread,
                    move || oarchat_badge(s.unread_count.to_string(), true),
                ));

            let assignee_meta = if let Some(aname) = assignee_name {
                tc(aname, T::MICRO, P::ink3())
                    .flex_shrink_0()
                    .into_element()
            } else {
                pill_badge(
                    store.t("supportFilterUnassigned").to_string(),
                    P::amber_soft(),
                    P::amber_text(),
                )
                .into_element()
            };

            let meta_row = ui_row(6.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    tmono(s.current_page.clone(), 10.5, P::ink3())
                        .line_height(px(14.0))
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                )
                .child(assignee_meta);

            let mut row_btn = ui_pressable(&format!("support-session-{sid}"), move || {
                select_support_session(store, sid, false);
            })
            .w_full()
            .px(px(10.0))
            .py(px(9.0))
            .rounded(px(R::MD))
            .bg(if is_active {
                P::active_pill()
            } else {
                P::transparent()
            })
            .border_1()
            .border_color(if is_active {
                P::line()
            } else {
                P::transparent()
            })
            .hover(move |st| {
                st.bg(if is_active {
                    P::active_pill()
                } else {
                    row_hover_wash()
                })
            })
            .active(|st| st.bg(row_press_wash()))
            .flex_row()
            .items_start()
            .gap(px(9.0))
            .child(visitor_avatar_view(&vname, 34.0, Some(s.visitor_online)))
            .child(
                ui_col(3.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(top_row)
                    .child(preview_row)
                    .child(meta_row),
            );
            if is_active {
                row_btn = row_btn.shadow_2xs();
            }
            col.child(row_btn)
        })
    });

    scroll()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
        .child(body)
}

fn split_line_mention_segments(line: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut seg_start = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let at_boundary = i == 0 || bytes[i - 1].is_ascii_whitespace();
            if at_boundary {
                let mut j = i + 1;
                while j < line.len() {
                    let ch = line[j..].chars().next().unwrap_or(' ');
                    if ch.is_whitespace() || matches!(ch, ',' | ';' | ':' | '，' | '。' | '；') {
                        break;
                    }
                    j += ch.len_utf8();
                }
                if j > i + 1 {
                    if i > seg_start {
                        out.push((&line[seg_start..i], false));
                    }
                    out.push((&line[i..j], true));
                    i = j;
                    seg_start = j;
                    continue;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap_or(' ');
        i += ch.len_utf8();
    }
    if seg_start < line.len() {
        out.push((&line[seg_start..], false));
    }
    out
}

/// Renders an internal note preserving all line breaks & spacing while highlighting `@mentions`.
fn internal_note_body_view(body: &str, body_sz: f32, body_lh: f32) -> View {
    if !body.contains('@') {
        return view()
            .w_full()
            .child(tc(body.to_string(), body_sz, P::ink()).line_height(px(body_lh)));
    }
    body.split('\n').fold(ui_col(2.0).w_full(), |col, line| {
        if line.is_empty() {
            return col.child(view().h(px(body_lh * 0.55)));
        }
        if !line.contains('@') {
            return col.child(tc(line.to_string(), body_sz, P::ink()).line_height(px(body_lh)));
        }
        let row = split_line_mention_segments(line).into_iter().fold(
            ui_row(0.0).w_full().flex_wrap().items_center(),
            |r, (seg, is_mention)| {
                if is_mention {
                    r.child(
                        view()
                            .px(px(5.0))
                            .py(px(1.0))
                            .mx(px(1.0))
                            .rounded(px(R::XS))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::amber_border())
                            .child(tsb(seg.to_string(), body_sz - 1.0, P::amber_text())),
                    )
                } else {
                    r.child(tc(seg.to_string(), body_sz, P::ink()).line_height(px(body_lh)))
                }
            },
        );
        col.child(row)
    })
}

fn message_attachments_view(store: ClientStore, atts: &[SupportAttachmentDto]) -> View {
    if atts.is_empty() {
        return view();
    }
    let sup = store.support;
    atts.iter()
        .fold(ui_col(6.0).w_full().pt(px(4.0)), |col, a| {
            let att_dl = a.clone();
            let aid = a.id;
            let sz_txt = format_bytes(a.size_bytes.max(0) as u64);
            if a.is_image {
                ensure_support_attachment_image_uri(store, a.clone());
                let preview_slot =
                    dynamic(move || {
                        let uri = sup
                            .attachment_image_uris
                            .with(|m| m.get(&aid).cloned())
                            .unwrap_or_else(|| SharedString::from(""));
                        if uri.is_empty() {
                            center_v(view().w(px(220.0)).h(px(148.0)).bg(P::subtle()))
                                .child(tide_icon(I::Image, 22.0, P::ink3()))
                        } else {
                            view().child(
                                image(ImageSrc::from(uri))
                                    .w(px(220.0))
                                    .h(px(148.0))
                                    .object_fit(ResizeMode::Cover),
                            )
                        }
                    });
                col.child(
                    ui_pressable(&format!("support-att-img-{aid}"), move || {
                        let cached_uri = sup
                            .attachment_image_uris
                            .with_untracked(|m| m.get(&aid).cloned())
                            .filter(|u| !u.is_empty());
                        if let Some(uri) = cached_uri {
                            // Directly reuse main chat zoomable ImageLightbox overlay while
                            // recording the attachment metadata for high-res data-URI & Save/Share.
                            batch(|| {
                                store.lightbox_zoom.set(Default::default());
                                store.lightbox_rotation_deg.set(0);
                                sup.lightbox_attachment
                                    .set(Some((uri.clone(), att_dl.clone())));
                                store.overlay.set(Some(ActiveOverlay::ImageLightbox {
                                    file_id: None,
                                    title: att_dl.file_name.clone(),
                                    url: Some(uri),
                                    size_bytes: att_dl.size_bytes.max(0) as u64,
                                    width: None,
                                    height: None,
                                    gallery: Vec::new(),
                                    index: 0,
                                    origin: None,
                                }));
                            });
                        } else {
                            download_support_attachment(store, att_dl.clone());
                        }
                    })
                    .rounded(px(R::MD))
                    .overflow_hidden()
                    .border_1()
                    .border_color(P::line())
                    .bg(P::subtle())
                    .max_w(px(260.0))
                    .child(preview_slot),
                )
            } else {
                col.child(
                    ui_pressable(&format!("support-att-file-{aid}"), move || {
                        download_support_attachment(store, att_dl.clone());
                    })
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .hover(|st| st.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .max_w(px(320.0))
                    .child(tide_icon(I::FileText, 15.0, P::accent()))
                    .child(
                        ui_col(1.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(tm(a.file_name.clone(), T::CAPTION, P::ink()).truncate())
                            .child(tc(sz_txt, T::MICRO, P::ink3())),
                    )
                    .child(tide_icon(I::Download, 13.0, P::ink3())),
                )
            }
        })
}

#[derive(Clone, PartialEq)]
struct SupportRowDisplay {
    msg: SupportMessageDto,
    date_label: Option<String>,
    collapsed_sender: bool,
    first_after_group: bool,
}

fn message_hover_bar_view(
    store: ClientStore,
    msg_id: Uuid,
    author_label: String,
    body_text: String,
    reduce_motion: bool,
) -> View {
    let sup = store.support;
    let can_public = sup.can_reply_publicly_untracked();
    let copy_body = body_text.clone();
    let quote_body = body_text;
    let quote_author = author_label;

    let copy_btn = ui_pressable(&format!("support-msg-copy-{msg_id}"), move || {
        copy_clip(store, copy_body.clone(), "supportMsgCopiedToast");
    })
    .h(px(24.0))
    .px(px(6.0))
    .rounded(px(R::XS))
    .flex_row()
    .items_center()
    .gap(px(4.0))
    .hover(|s| s.bg(row_hover_wash()))
    .active(|s| s.bg(icon_btn_press_wash()))
    .child(tide_icon(I::Copy, 12.0, P::ink2()))
    .child(tm(store.t("supportMsgCopyAction"), T::MICRO, P::ink2()).line_height(px(14.0)));

    let mut bar = ui_row(2.0)
        .test_id(&format!("support-hover-bar-{msg_id}"))
        .h(px(30.0))
        .px(px(4.0))
        .rounded(px(9.0))
        .bg(P::active_pill())
        .border_1()
        .border_color(P::line_strong())
        .shadow_sm()
        .items_center()
        .child(copy_btn);

    if can_public && !quote_body.trim().is_empty() {
        let quote_btn = ui_pressable(&format!("support-msg-quote-{msg_id}"), move || {
            let snippet = quote_body.replace('\n', " ");
            batch(|| {
                sup.composer_mode.set(SupportComposerMode::Internal);
                sup.composer_draft
                    .set(format!("> {quote_author}: {snippet}\n"));
                sup.canned_open.set(false);
                sup.emoji_picker_open.set(false);
            });
            store.toast_info("supportMsgQuotedToInternalToast");
        })
        .h(px(24.0))
        .px(px(6.0))
        .rounded(px(R::XS))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .hover(|s| s.bg(row_hover_wash()))
        .active(|s| s.bg(icon_btn_press_wash()))
        .child(tide_icon(I::Lock, 12.0, P::ink2()))
        .child(
            tm(
                store.t("supportMsgQuoteInternalAction"),
                T::MICRO,
                P::ink2(),
            )
            .line_height(px(14.0)),
        );
        bar = bar
            .child(view().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(P::line()))
            .child(quote_btn);
    }

    enter_hover_bar(bar, reduce_motion)
}

fn message_item_view(store: ClientStore, row: &SupportRowDisplay) -> View {
    let msg = &row.msg;
    let vp = store.viewport.get_untracked();
    let vf = store.viewport_flags_memo.get_untracked();
    let touch = vf.is_touch_or_compact;
    let body_sz = vp.chat_body_size();
    let body_lh = vp.chat_line_height_px();
    let sender_sz = T::scaled(
        if vp.is_touch {
            T::CHAT_SENDER_MOBILE
        } else {
            T::CHAT_SENDER_DESKTOP
        },
        vp.text_scale,
    );
    let time_str = format_chat_time(msg.created_at);
    let author_label = if msg.author_name.trim().is_empty() {
        store.t("supportVisitorAnonymous").to_string()
    } else {
        msg.author_name.clone()
    };

    let hov = signal(false);
    let show_hover = !vp.is_touch;
    let msg_id = msg.id;
    let hover_author = author_label.clone();
    let hover_body = msg.body.clone();
    let reduce_motion = vp.reduce_motion;
    let collapsed = row.collapsed_sender;

    let hover_bar = when(
        move || show_hover && hov.get(),
        move || {
            let bar = message_hover_bar_view(
                store,
                msg_id,
                hover_author.clone(),
                hover_body.clone(),
                reduce_motion,
            );
            bar.absolute()
                .top(px(if collapsed { 0.0 } else { 2.0 }))
                .right(px(8.0))
        },
    );

    let row_el = if msg.is_internal || msg.sender_kind == SupportSenderKind::Internal {
        let mut content = ui_col(4.0).flex_1().min_w(px(0.0)).child(
            ui_row(6.0)
                .flex_wrap()
                .items_center()
                .child(tsb(author_label.clone(), sender_sz, P::ink()))
                .child(
                    view()
                        .flex_shrink_0()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(5.0))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::amber_border())
                        .child(
                            tsb(
                                store.t("supportInternalNoteBadge"),
                                T::MICRO,
                                P::amber_text(),
                            )
                            .line_height(px(14.0)),
                        ),
                )
                .child(tc(time_str, T::CAPTION, P::ink3()).tabular_nums()),
        );
        if !msg.body.is_empty() {
            content = content.child(internal_note_body_view(&msg.body, body_sz, body_lh));
        }
        if !msg.attachments.is_empty() {
            content = content.child(message_attachments_view(store, &msg.attachments));
        }
        ui_row(11.0)
            .relative()
            .w_full()
            .mt(px(6.0))
            .mb(px(4.0))
            .p(px(11.0))
            .rounded(px(R::MD))
            .bg(P::amber_soft())
            .border_1()
            .border_color(P::amber_border())
            .items_start()
            .on_mouse_enter(move |_: &MouseEvent| {
                if show_hover {
                    hov.set(true);
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                if show_hover {
                    hov.set(false);
                }
            })
            .child(agent_avatar_view(
                store,
                msg.agent_user_id,
                &author_label,
                32.0,
                false,
                false,
            ))
            .child(content)
            .child(hover_bar)
    } else {
        let is_agent = msg.sender_kind == SupportSenderKind::Agent;
        let mut content = ui_col(2.0).flex_1().min_w(px(0.0));
        if !collapsed {
            let mut meta_row = ui_row(6.0).w_full().flex_wrap().items_center().child(tsb(
                author_label.clone(),
                sender_sz,
                P::ink(),
            ));
            if is_agent {
                meta_row = meta_row.child(
                    view()
                        .flex_shrink_0()
                        .px(px(5.5))
                        .py(px(1.5))
                        .rounded(px(5.0))
                        .bg(P::accent_soft())
                        .child(
                            tm(store.t("supportAgentRole"), T::MICRO, P::accent())
                                .line_height(px(14.0)),
                        ),
                );
            }
            meta_row = meta_row.child(tc(time_str.clone(), T::CAPTION, P::ink3()).tabular_nums());
            content = content.child(meta_row);
        }
        if !msg.body.is_empty() {
            // Directly reuse main chat Markdown body renderer (bold, 0.88em inline code,
            // code blocks, links, readable 680px desktop measure, touch-safe selection).
            let parsed_body = crate::message_stream::render_parsed_message_body_with_suffix(
                store,
                msg.id,
                msg.body.clone(),
                body_sz,
                body_lh,
                vp.text_scale,
                false,
                !vp.is_touch,
                None,
                msg.attachments.is_empty(),
                None,
            );
            content = content.child(parsed_body);
        }
        if !msg.attachments.is_empty() {
            content = content.child(message_attachments_view(store, &msg.attachments));
        }

        let gutter: AnyElement = if collapsed {
            view()
                .w(px(32.0))
                .h(px(body_lh.min(24.0)))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(when(
                    move || show_hover && hov.get(),
                    move || {
                        tc(time_str.clone(), 10.5, P::ink4())
                            .line_height(px(14.0))
                            .tabular_nums()
                    },
                ))
                .into_element()
        } else if is_agent {
            agent_avatar_view(store, msg.agent_user_id, &author_label, 32.0, false, false)
                .into_element()
        } else {
            visitor_avatar_view(&author_label, 32.0, None).into_element()
        };

        let mut r = ui_row(11.0)
            .relative()
            .w_full()
            .px(px(if touch { 6.0 } else { 8.0 }))
            .py(px(if collapsed { 2.5 } else { 4.0 }))
            .rounded(px(9.0))
            .items_start()
            .bg(move || {
                if show_hover && hov.get() {
                    row_hover_wash()
                } else {
                    P::transparent()
                }
            })
            .on_mouse_enter(move |_: &MouseEvent| {
                if show_hover {
                    hov.set(true);
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                if show_hover {
                    hov.set(false);
                }
            })
            .child(gutter)
            .child(content)
            .child(hover_bar);
        if row.first_after_group {
            r = r.mt(px(6.0));
        }
        r
    };

    if let Some(ref date_lbl) = row.date_label {
        ui_col(0.0)
            .w_full()
            .child(crate::message_stream::date_divider(date_lbl))
            .child(row_el)
    } else {
        row_el
    }
}

fn trailing_mention_query(draft: &str) -> Option<String> {
    let idx = draft.rfind('@')?;
    if idx > 0 {
        let prev = draft[..idx].chars().next_back()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let after = &draft[idx + 1..];
    if after.chars().any(char::is_whitespace) || after.len() > 32 {
        return None;
    }
    Some(after.to_string())
}

fn composer_view(store: ClientStore, sid: Uuid, mobile: bool) -> View {
    let sup = store.support;
    let vp_init = store.viewport.get_untracked();
    let box_ref = element_ref();
    let input_ref = element_ref();
    let composing = signal(false);
    let can_public = move || sup.can_reply_publicly();
    let is_internal =
        move || !can_public() || sup.composer_mode.get() == SupportComposerMode::Internal;
    let is_touch_or_compact = move || {
        let vf = store.viewport_flags_memo.get();
        vf.is_compact_shell || vf.is_touch
    };

    effect(move || {
        let draft = sup.composer_draft.get();
        if draft.starts_with('/') && draft.len() <= 16 && !draft.contains('\n') {
            if !sup.canned_open.get_untracked() {
                sup.canned_open.set(true);
            }
            if sup.mention_picker_open.get_untracked() {
                sup.mention_picker_open.set(false);
            }
            if sup.emoji_picker_open.get_untracked() {
                sup.emoji_picker_open.set(false);
            }
            return;
        }
        if draft.is_empty() && sup.canned_open.get_untracked() {
            sup.canned_open.set(false);
        }
        if sup.can_reply_publicly() && sup.composer_mode.get() == SupportComposerMode::Internal {
            if let Some(q) = trailing_mention_query(&draft) {
                sup.mention_query.set(q);
                if !sup.mention_picker_open.get_untracked() {
                    sup.mention_picker_open.set(true);
                }
            } else if sup.mention_picker_open.get_untracked() {
                sup.mention_picker_open.set(false);
            }
        } else if sup.mention_picker_open.get_untracked() {
            sup.mention_picker_open.set(false);
        }
    });

    let send_now = move || {
        input_ref.commit_composition();
        composing.set(false);
        send_active_support_reply(store);
    };

    let mode_tab = |id: &'static str, mode: SupportComposerMode, icon: I, key: &'static str| {
        let active = move || {
            if mode == SupportComposerMode::Internal {
                is_internal()
            } else {
                !is_internal()
            }
        };
        let is_int = mode == SupportComposerMode::Internal;
        ui_pressable(id, move || {
            if mode == SupportComposerMode::Public && !can_public() {
                return;
            }
            sup.composer_mode.set(mode);
        })
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .min_h(move || px(if mobile { 32.0 } else { 24.0 }))
        .px(px(9.0))
        .rounded(px(R::XS))
        .opacity(move || {
            if mode == SupportComposerMode::Public && !can_public() {
                0.42_f32
            } else {
                1.0_f32
            }
        })
        .bg(move || {
            if !active() {
                P::transparent()
            } else if is_int {
                P::amber_soft()
            } else {
                P::surface()
            }
        })
        .border_1()
        .border_color(move || {
            if !active() {
                P::transparent()
            } else if is_int {
                P::amber_border()
            } else {
                P::line()
            }
        })
        .child(tide_icon(icon, 12.5, move || {
            if !active() {
                P::ink3()
            } else if is_int {
                P::amber_text()
            } else {
                P::ink()
            }
        }))
        .child(tsb(
            move || store.tr(key),
            T::MICRO,
            move || {
                if !active() {
                    P::ink3()
                } else if is_int {
                    P::amber_text()
                } else {
                    P::ink()
                }
            },
        ))
    };

    let mention_popover = when(
        move || sup.mention_picker_open.get() && can_public(),
        move || {
            let query = sup.mention_query.get().to_lowercase();
            let me = store.current_user_id.get();
            let matches: Vec<_> = store
                .members
                .get()
                .into_iter()
                .filter(|m| Some(m.id) != me && !m.deactivated && m.role != "guest")
                .filter(|m| {
                    query.is_empty()
                        || m.display_name.to_lowercase().contains(&query)
                        || role_label(store, &m.role).to_lowercase().contains(&query)
                })
                .take(6)
                .collect();

            let mut box_col = ui_col(2.0)
                .w_full()
                .mb(px(6.0))
                .p(px(6.0))
                .rounded(px(12.0))
                .bg(P::menu_surface())
                .border_1()
                .border_color(P::amber_border())
                .shadow_md()
                .child(
                    tsb(
                        store.t("supportMentionPickerTitle"),
                        T::MICRO,
                        P::amber_text(),
                    )
                    .px(px(8.0))
                    .py(px(4.0)),
                );
            if matches.is_empty() {
                box_col = box_col.child(
                    tc(store.t("supportMentionNoMatches"), T::CAPTION, P::ink3())
                        .px(px(8.0))
                        .py(px(6.0)),
                );
            } else {
                for m in matches {
                    let mid = m.id;
                    let mname = m.display_name.clone();
                    let mrole = role_label(store, &m.role);
                    let focus_back = input_ref;
                    box_col = box_col.child(
                        ui_pressable(&format!("support-mention-pick-{mid}"), move || {
                            let cur = sup.composer_draft.get_untracked();
                            let next = if let Some(pos) = cur.rfind('@') {
                                format!("{}@{} ", &cur[..pos], mname)
                            } else {
                                format!("{cur}@{mname} ")
                            };
                            batch(|| {
                                sup.composer_mode.set(SupportComposerMode::Internal);
                                sup.composer_draft.set(next);
                                sup.pending_mention_ids.update(|ids| {
                                    if !ids.contains(&mid) {
                                        ids.push(mid);
                                    }
                                });
                                sup.mention_picker_open.set(false);
                            });
                            focus_back.focus();
                        })
                        .w_full()
                        .min_h(move || px(if is_touch_or_compact() { 44.0 } else { 34.0 }))
                        .px(px(8.0))
                        .py(px(7.0))
                        .rounded(px(R::SM))
                        .hover(|s| s.bg(P::subtle()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(8.0)
                                .items_center()
                                .child(agent_avatar_view(
                                    store,
                                    Some(mid),
                                    &m.display_name,
                                    24.0,
                                    true,
                                    true,
                                ))
                                .child(tm(m.display_name, T::CAPTION, P::ink())),
                        )
                        .child(tc(mrole, T::MICRO, P::ink3())),
                    );
                }
            }
            enter_popover(box_col, vp_init.reduce_motion)
        },
    );

    let canned_popover = when(
        move || sup.canned_open.get(),
        move || {
            let item = |id: &'static str,
                        cmd: &'static str,
                        title_k: &'static str,
                        body_k: &'static str| {
                ui_pressable(id, move || {
                    batch(|| {
                        sup.composer_draft.set(store.t(body_k).to_string());
                        sup.pending_mention_ids.set(Vec::new());
                        sup.canned_open.set(false);
                    });
                })
                .w_full()
                .min_h(move || px(if is_touch_or_compact() { 44.0 } else { 36.0 }))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(R::SM))
                .hover(|s| s.bg(P::subtle()))
                .flex_col()
                .gap(px(2.0))
                .child(tmono(
                    format!("{cmd} · {}", store.t(title_k)),
                    T::CAPTION,
                    P::accent(),
                ))
                .child(tc(store.t(body_k), T::MICRO, P::ink2()).truncate())
            };
            let card = ui_col(2.0)
                .w_full()
                .mb(px(6.0))
                .p(px(6.0))
                .rounded(px(12.0))
                .bg(P::menu_surface())
                .border_1()
                .border_color(P::line_strong())
                .shadow_md()
                .child(
                    tsb(store.t("supportCannedRepliesTitle"), T::MICRO, P::ink3())
                        .px(px(8.0))
                        .py(px(4.0)),
                )
                .child(item(
                    "support-canned-pricing",
                    "/pricing",
                    "supportCannedPricingTitle",
                    "supportCannedPricingBody",
                ))
                .child(item(
                    "support-canned-widget",
                    "/widget",
                    "supportCannedWidgetTitle",
                    "supportCannedWidgetBody",
                ))
                .child(item(
                    "support-canned-sso",
                    "/sso",
                    "supportCannedSsoTitle",
                    "supportCannedSsoBody",
                ));
            enter_popover(card, vp_init.reduce_motion)
        },
    );

    // Directly reuse main chat full searchable Emoji Picker popover on desktop
    let emoji_pop = when(
        move || !mobile && sup.emoji_picker_open.get(),
        move || {
            let vp_now = store.viewport.get_untracked();
            overlay()
                .anchor(&box_ref)
                .placement(Placement::Top)
                .align(Align::Start)
                .offset(Points(8.0))
                .margin(Points(12.0))
                .on_press_outside(move |_: &Point<Points>| sup.emoji_picker_open.set(false))
                .on_cancel(move |_: &()| {
                    store.mark_escape_consumed();
                    sup.emoji_picker_open.set(false);
                })
                .child(crate::emoji_picker::desktop_emoji_popover_surface(
                    store, vp_now,
                ))
        },
    );

    let pending_atts_bar = when(
        move || sup.is_uploading_attachment() || !sup.pending_attachments.with(Vec::is_empty),
        move || {
            let mut row = ui_row(6.0).w_full().flex_wrap().px(px(12.0)).pt(px(8.0));
            if sup.is_uploading_attachment() {
                row = row.child(pill_badge(
                    store.t("supportAttachmentUploading").to_string(),
                    P::accent_soft(),
                    P::accent(),
                ));
            }
            for att in sup.pending_attachments.get() {
                let aid = att.id;
                row = row.child(
                    ui_row(5.0)
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .child(tide_icon(
                            if att.is_image { I::Image } else { I::Paperclip },
                            12.0,
                            P::accent(),
                        ))
                        .child(
                            tm(att.file_name, T::MICRO, P::ink())
                                .max_w(px(140.0))
                                .truncate(),
                        )
                        .child(
                            ui_pressable(&format!("support-rm-att-{aid}"), move || {
                                sup.pending_attachments.update(|list| {
                                    list.retain(|x| x.id != aid);
                                });
                            })
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(R::FULL))
                            .items_center()
                            .justify_center()
                            .child(tide_icon(
                                I::Close,
                                11.0,
                                P::ink3(),
                            )),
                        ),
                );
            }
            row
        },
    );

    // Selection-aware multiline Markdown formatting (`oarchat_markdown::apply_markdown`),
    // matching main chat `composer_editor.rs` + keyboard shortcuts (`mod+b/i/e`, `mod+enter`).
    let init_draft = sup.composer_draft.get_untracked();
    let init_u16 = init_draft.encode_utf16().count();
    let last_input_text: Stored<String> = stored(init_draft);
    let local_sel: Signal<(usize, usize)> = signal((init_u16, init_u16));
    let has_native_sel: Stored<bool> = stored(false);
    let last_native_sel: Stored<(usize, usize)> = stored((init_u16, init_u16));
    let controlled_sel: Signal<(u32, u32)> = signal((init_u16 as u32, init_u16 as u32));
    let focused = signal(false);
    effect(move || {
        let sel = local_sel.get();
        if sel != last_native_sel.get() {
            last_native_sel.replace(sel);
            controlled_sel.set((sel.0 as u32, sel.1 as u32));
        }
    });
    // Keep `local_sel` / `has_native_sel` synchronized whenever `sup.composer_draft` is
    // programmatically replaced or appended (mentions, canned replies, quotes, emoji picker,
    // or draft clear after send) without touching `controlled_sel` during normal typing.
    effect(move || {
        let cur = sup.composer_draft.get();
        if last_input_text.with(|prev| prev != &cur) {
            let end = cur.encode_utf16().count();
            last_input_text.replace(cur);
            has_native_sel.replace(false);
            last_native_sel.replace((end, end));
            local_sel.set((end, end));
            controlled_sel.set((end as u32, end as u32));
        }
    });

    let apply_md_mode = move |mode: MarkdownMode| {
        let cur = sup.composer_draft.get_untracked();
        let mut sel = if has_native_sel.get() {
            local_sel.get_untracked()
        } else {
            let e = cur.encode_utf16().count();
            (e, e)
        };
        if sel == (0, 0) && !cur.is_empty() {
            let e = cur.encode_utf16().count();
            sel = (e, e);
        }
        let r = oarchat_markdown::apply_markdown(&cur, sel.0, sel.1, mode);
        last_input_text.replace(r.message.clone());
        has_native_sel.replace(true);
        batch(|| {
            sup.composer_draft.set(r.message);
            local_sel.set((r.sel_start_u16, r.sel_end_u16));
        });
        input_ref.focus();
    };

    // Optional compact Markdown formatting bar toggled via `Aa` on desktop
    let fmt_bar = when(
        move || !mobile && sup.formatting_bar_open.get(),
        move || {
            let mk_fmt = |id: &'static str, ic: I, tip_k: &'static str, mode: MarkdownMode| {
                ui_pressable(id, move || apply_md_mode(mode))
                    .w(px(26.0))
                    .h(px(24.0))
                    .rounded(px(R::XS))
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(row_hover_wash()))
                    .tooltip(oarchat_tooltip(move || SharedString::from(store.tr(tip_k))))
                    .child(tide_icon(ic, 13.0, P::ink2()))
            };
            ui_row(2.0)
                .w_full()
                .px(px(12.0))
                .py(px(4.0))
                .border_b_1()
                .border_color(P::line())
                .items_center()
                .child(mk_fmt(
                    "support-fmt-bold",
                    I::Bold,
                    "bold",
                    MarkdownMode::Bold,
                ))
                .child(mk_fmt(
                    "support-fmt-italic",
                    I::Italic,
                    "italic",
                    MarkdownMode::Italic,
                ))
                .child(mk_fmt(
                    "support-fmt-code",
                    I::Code,
                    "inlineCode",
                    MarkdownMode::Code,
                ))
        },
    );

    let ph_reactive = move || {
        if is_internal() {
            store.tr("supportInternalPlaceholder")
        } else {
            let raw_name = sup.sessions.with(|list| {
                list.iter()
                    .find(|x| x.id == sid)
                    .map(|x| x.visitor_name.clone())
                    .unwrap_or_default()
            });
            let vname = display_visitor_name(store, &raw_name);
            store.tr_args("supportReplyPlaceholder", &[("name", &vname)])
        }
    };

    let is_touch_kb = vp_init.is_touch;
    let body_sz = vp_init.chat_body_size();
    let body_lh = vp_init.chat_line_height_px();
    let key_opts = KeyOptions {
        when: When::Always,
        for_focus: true,
        ..Default::default()
    };
    let composer_shortcuts = when(
        move || focused.get() && !composing.get(),
        move || {
            on_key_with("mod+b", key_opts, move |_| {
                apply_md_mode(MarkdownMode::Bold)
            });
            on_key_with("mod+i", key_opts, move |_| {
                apply_md_mode(MarkdownMode::Italic)
            });
            on_key_with("mod+e", key_opts, move |_| {
                apply_md_mode(MarkdownMode::Code)
            });
            on_key_with("mod+enter", key_opts, move |_| {
                if !composing.get_untracked() {
                    send_now();
                }
            });
            view()
        },
    );

    // Multiline editor matching main chat's `Shift+Enter` newline, `store.enter_to_send`,
    // `Cmd/Ctrl+Enter`, and CJK IME `commit_composition()` guarantees.
    let composer_input = view().w_full().child(composer_shortcuts).child(
        input()
            .test_id("support-composer-input")
            .element_ref(&input_ref)
            .multiline(true)
            .w_full()
            .min_h(px(if mobile { 36.0 } else { 42.0 }))
            .max_h(px(140.0))
            .px(px(8.0))
            .py(px(4.0))
            .bg(P::transparent())
            .text_size(px(body_sz))
            .line_height(px(body_lh))
            .text_color(P::ink())
            .value(move || sup.composer_draft.get())
            .selected_range(move || controlled_sel.get())
            .placeholder(ph_reactive)
            .submit_behavior(move || {
                if !is_touch_kb
                    && store.enter_to_send.get()
                    && !sup.canned_open.get()
                    && !sup.mention_picker_open.get()
                {
                    SubmitBehavior::Submit
                } else {
                    SubmitBehavior::Newline
                }
            })
            .on_focus(move |_: &()| focused.set(true))
            .on_blur(move |_: &()| focused.set(false))
            .on_change(move |v: &str| {
                last_input_text.replace(v.to_string());
                sup.composer_draft.set(v.to_string());
            })
            .on_selection_change(move |sel: &nsh_core::element::Selection| {
                let ns = (sel.start as usize, sel.end as usize);
                has_native_sel.replace(true);
                last_native_sel.replace(ns);
                if local_sel.get_untracked() != ns {
                    local_sel.set(ns);
                }
            })
            .on_composition_change(move |c: &nsh_core::element::Composition| {
                composing.set(c.composing);
            })
            .on_submit(move |_: &str| {
                if !is_touch_kb
                    && !composing.get_untracked()
                    && !sup.canned_open.get_untracked()
                    && !sup.mention_picker_open.get_untracked()
                    && store.enter_to_send.get_untracked()
                {
                    send_now();
                }
            }),
    );

    // Calm recessed mode pill bar (no harsh full-width horizontal split line)
    let mode_bar = ui_row(8.0)
        .w_full()
        .px(px(10.0))
        .pt(px(7.0))
        .pb(px(2.0))
        .items_center()
        .justify_between()
        .child(
            ui_row(2.0)
                .p(px(2.0))
                .rounded(px(R::SM))
                .bg(move || {
                    if is_internal() {
                        P::amber_soft()
                    } else if mobile {
                        P::well()
                    } else {
                        P::subtle()
                    }
                })
                .items_center()
                .child(mode_tab(
                    "support-mode-public",
                    SupportComposerMode::Public,
                    I::Chat,
                    "supportPublicReplyTab",
                ))
                .child(mode_tab(
                    "support-mode-internal",
                    SupportComposerMode::Internal,
                    I::Lock,
                    "supportInternalNoteTab",
                )),
        )
        .child(when(
            move || !mobile && store.viewport.get().width >= 520.0,
            move || {
                tc(
                    move || {
                        if is_internal() {
                            store.tr("supportInternalNoteHint")
                        } else {
                            store.tr("supportPublicReplyHint")
                        }
                    },
                    T::MICRO,
                    move || {
                        if is_internal() {
                            P::amber_text()
                        } else {
                            P::ink3()
                        }
                    },
                )
                .truncate()
            },
        ));

    let mention_focus_ref = input_ref;
    let tool_sz = move || {
        px(if mobile || is_touch_or_compact() {
            40.0
        } else {
            26.0
        })
    };
    let attach_btn = if mobile {
        ui_pressable("support-attach-btn", move || {
            pick_and_upload_support_attachment(store);
        })
        .w(px(40.0))
        .h(px(40.0))
        .rounded(px(R::SM))
        .items_center()
        .justify_center()
        .hover(|s| s.bg(row_hover_wash()))
        .tooltip(oarchat_tooltip(store.t("supportAttachBtnTooltip")))
        .child(tide_icon(I::Plus, 17.5, P::ink2()))
    } else {
        // Matches main chat circular 26x26 `+` attach trigger
        ui_pressable("support-attach-btn", move || {
            pick_and_upload_support_attachment(store);
        })
        .w(px(26.0))
        .h(px(26.0))
        .rounded(px(R::FULL))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_center()
        .hover(|s| s.bg(P::well()).border_color(P::line_strong()))
        .tooltip(oarchat_tooltip(store.t("supportAttachBtnTooltip")))
        .child(tide_icon(I::Plus, 14.5, P::ink2()))
    };

    let slash_btn = ui_pressable("support-canned-toggle", move || {
        sup.mention_picker_open.set(false);
        sup.emoji_picker_open.set(false);
        sup.canned_open.set(!sup.canned_open.get_untracked());
    })
    .w(tool_sz)
    .h(tool_sz)
    .rounded(px(if mobile { R::SM } else { R::XS }))
    .bg(move || {
        if sup.canned_open.get() {
            P::subtle()
        } else {
            P::transparent()
        }
    })
    .items_center()
    .justify_center()
    .hover(|s| s.bg(row_hover_wash()))
    .tooltip(oarchat_tooltip(store.t("supportCannedRepliesTitle")))
    .child(tmono("/", if mobile { 15.0 } else { 13.0 }, P::ink2()).font_weight(FontWeight::BOLD));

    let aa_btn = when(
        move || !mobile,
        move || {
            ui_pressable("support-format-btn", move || {
                sup.formatting_bar_open
                    .set(!sup.formatting_bar_open.get_untracked());
            })
            .w(tool_sz)
            .h(tool_sz)
            .rounded(px(R::XS))
            .bg(move || {
                if sup.formatting_bar_open.get() {
                    P::accent_soft()
                } else {
                    P::transparent()
                }
            })
            .items_center()
            .justify_center()
            .hover(|s| s.bg(row_hover_wash()))
            .tooltip(oarchat_tooltip(move || {
                SharedString::from(store.tr(if sup.formatting_bar_open.get() {
                    "hideFormatting"
                } else {
                    "showFormatting"
                }))
            }))
            .child(tsb("Aa", 12.0, move || {
                if sup.formatting_bar_open.get() {
                    P::accent()
                } else {
                    P::ink3()
                }
            }))
        },
    );

    let mention_btn = when(can_public, move || {
        ui_pressable("support-mention-internal-btn", move || {
            sup.composer_mode.set(SupportComposerMode::Internal);
            sup.canned_open.set(false);
            sup.emoji_picker_open.set(false);
            let cur = sup.composer_draft.get_untracked();
            if !cur.ends_with('@') {
                let next = if cur.is_empty() || cur.ends_with(' ') {
                    format!("{cur}@")
                } else {
                    format!("{cur} @")
                };
                sup.composer_draft.set(next);
            }
            sup.mention_query.set(String::new());
            sup.mention_picker_open.set(true);
            mention_focus_ref.focus();
        })
        .w(tool_sz)
        .h(tool_sz)
        .rounded(px(if mobile { R::SM } else { R::XS }))
        .bg(move || {
            if sup.mention_picker_open.get() {
                P::amber_soft()
            } else {
                P::transparent()
            }
        })
        .items_center()
        .justify_center()
        .hover(|s| s.bg(row_hover_wash()))
        .tooltip(oarchat_tooltip(store.t("supportMentionInternalBtnTooltip")))
        .child(tide_icon(
            I::At,
            if mobile { 17.0 } else { 14.0 },
            move || {
                if is_internal() {
                    P::amber_text()
                } else {
                    P::ink2()
                }
            },
        ))
    });

    let emoji_btn = ui_pressable("support-emoji-btn", move || {
        sup.canned_open.set(false);
        sup.mention_picker_open.set(false);
        if mobile {
            batch(|| {
                store.emoji_target_message_id.set(None);
                store.emoji_picker_for_thread.set(false);
                store.emoji_picker_for_status.set(false);
                store.emoji_search_query.set(String::new());
                store.emoji_category.set(0);
                store.overlay.set(Some(ActiveOverlay::EmojiPicker));
            });
        } else {
            let next = !sup.emoji_picker_open.get_untracked();
            if next {
                batch(|| {
                    store.emoji_target_message_id.set(None);
                    store.emoji_picker_for_thread.set(false);
                    store.emoji_picker_for_status.set(false);
                    store.emoji_search_query.set(String::new());
                    store.emoji_category.set(0);
                });
            }
            sup.emoji_picker_open.set(next);
        }
    })
    .w(tool_sz)
    .h(tool_sz)
    .rounded(px(if mobile { R::SM } else { R::XS }))
    .bg(move || {
        if !mobile && sup.emoji_picker_open.get() {
            P::accent_soft()
        } else {
            P::transparent()
        }
    })
    .items_center()
    .justify_center()
    .hover(|s| s.bg(row_hover_wash()))
    .tooltip(oarchat_tooltip(move || {
        SharedString::from(store.tr("emoji"))
    }))
    .child(tide_icon(
        I::Smile,
        if mobile { 17.5 } else { 14.5 },
        move || {
            if !mobile && sup.emoji_picker_open.get() {
                P::accent()
            } else {
                P::ink2()
            }
        },
    ));

    let can_send = move || {
        composing.get()
            || sup.composer_draft.with(|d| !d.trim().is_empty())
            || !sup.pending_attachments.with(Vec::is_empty)
    };
    let is_uploading = move || sup.sending_message.get() || sup.is_uploading_attachment();
    // Directly reuse main chat iconic circular `↑` send orb (`brand_surface` for public, `amber` for internal note)
    let send_orb = crate::attachments::render_composer_send_button_toned(
        "support-send-btn",
        store,
        can_send,
        is_uploading,
        || false,
        is_internal,
        mobile,
        send_now,
    );

    let kbd_hint = when(
        move || !mobile && store.viewport.get().width >= 600.0,
        move || {
            tc(
                move || {
                    if store.enter_to_send.get() {
                        store.tr("nshComposerHint")
                    } else {
                        store.tr("modEnterToSend")
                    }
                },
                T::MICRO,
                P::ink3(),
            )
            .truncate()
        },
    );

    let foot_bar = ui_row(8.0)
        .w_full()
        .pl(px(if mobile { 6.0 } else { 10.0 }))
        .pr(px(if mobile { 4.0 } else { 8.0 }))
        .pt(px(2.0))
        .pb(px(if mobile { 4.0 } else { 8.0 }))
        .items_center()
        .justify_between()
        .child(
            ui_row(if mobile { 0.0 } else { 4.0 })
                .items_center()
                .child(attach_btn)
                .child(slash_btn)
                .child(aa_btn)
                .child(mention_btn)
                .child(emoji_btn),
        )
        .child(ui_row(8.0).items_center().child(kbd_hint).child(send_orb));

    let card = ui_col(0.0)
        .element_ref(&box_ref)
        .w_full()
        .rounded(px(R::LG))
        .bg(move || {
            if is_internal() {
                P::amber_soft()
            } else if mobile {
                P::subtle()
            } else {
                P::surface()
            }
        })
        .border_1()
        .border_color(move || {
            if is_internal() {
                P::amber_border()
            } else {
                P::line_strong()
            }
        })
        .transition()
        .focus_within(|s| s.border_color(P::accent_border()))
        .overflow_hidden()
        .child(mode_bar)
        .child(fmt_bar)
        .child(pending_atts_bar)
        .child(view().px(px(6.0)).py(px(2.0)).child(composer_input))
        .child(foot_bar);

    if mobile {
        // Matches main chat `mobile-composer-container`
        let mob_pb = move || {
            let kb = keyboard_height().0.max(0.0);
            let sb = store.viewport_chrome_memo.get().safe_bottom.max(0.0);
            px(if kb > 0.0 { kb + 8.0 } else { 10.0 + sb })
        };
        ui_col(0.0)
            .flex_shrink_0()
            .w_full()
            .bg(P::surface())
            .border_t_1()
            .border_color(P::line())
            .pl(move || px(12.0 + store.viewport_chrome_memo.get().safe_left))
            .pr(move || px(12.0 + store.viewport_chrome_memo.get().safe_right))
            .pt(px(8.0))
            .pb(mob_pb)
            .child(mention_popover)
            .child(canned_popover)
            .child(card)
    } else {
        ui_col(0.0)
            .flex_shrink_0()
            .w_full()
            .px(px(18.0))
            .pt(px(6.0))
            .pb(px(14.0))
            .child(mention_popover)
            .child(canned_popover)
            .child(emoji_pop)
            .child(card.shadow_sm())
    }
}

fn visitor_inspector_body(
    store: ClientStore,
    s: &SupportSessionDto,
    is_mobile_sheet: bool,
) -> View {
    let sup = store.support;
    let loc = store.locale.get();
    let kv_row = |k: String, v: String, mono: bool| {
        ui_row(8.0)
            .w_full()
            .items_start()
            .justify_between()
            .child(tc(k, T::CAPTION, P::ink3()).flex_shrink_0())
            .child(if mono {
                tmono(v, T::MICRO, P::ink())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_right()
                    .truncate()
            } else {
                tm(v, T::CAPTION, P::ink())
                    .flex_1()
                    .min_w(px(0.0))
                    .text_right()
                    .truncate()
            })
    };

    let has_email = !s.visitor_email.trim().is_empty();
    let email_str = if has_email {
        s.visitor_email.clone()
    } else {
        store.t("supportInspectorNoEmail").to_string()
    };
    let auth_str = if s.verified {
        store.t("supportInspectorAuthHmac").to_string()
    } else {
        store.t("supportInspectorAuthAnon").to_string()
    };
    let assignee_name = agent_name_for(store, s.assignee_id);
    let assignee_display = assignee_name
        .clone()
        .unwrap_or_else(|| store.t("supportUnassignedLabel").to_string());
    let vname = display_visitor_name(store, &s.visitor_name);
    let created_str = format_search_timestamp(loc, s.created_at, Utc::now(), false);

    // 1. Unified Identity (single clickable copyable email — zero duplication!)
    let mut name_row = ui_row(6.0).w_full().min_w(px(0.0)).items_center().child(
        tsb(vname.clone(), T::BODY_MOBILE, P::ink())
            .line_height(px(20.0))
            .truncate(),
    );
    if s.verified {
        name_row = name_row.child(pill_badge(
            store.t("supportVisitorVerified").to_string(),
            P::accent_soft(),
            P::accent(),
        ));
    } else {
        name_row = name_row.child(pill_badge(
            store.t("supportInspectorLeadBadge").to_string(),
            P::subtle(),
            P::ink2(),
        ));
    }

    let email_el: AnyElement = if has_email {
        let email_copy = s.visitor_email.clone();
        ui_pressable("support-inspector-copy-email", move || {
            copy_clip(
                store,
                email_copy.clone(),
                "supportInspectorEmailCopiedToast",
            );
        })
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .py(px(1.0))
        .rounded(px(R::XS))
        .hover(|st| st.bg(row_hover_wash()))
        .tooltip(oarchat_tooltip(store.t("supportInspectorCopyEmailTooltip")))
        .child(tc(email_str, T::CAPTION, P::ink2()).truncate())
        .child(tide_icon(I::Copy, 11.5, P::ink3()))
        .into_element()
    } else {
        tc(email_str, T::CAPTION, P::ink3())
            .truncate()
            .into_element()
    };

    let identity_hdr = ui_row(10.0)
        .w_full()
        .items_center()
        .child(visitor_avatar_view(&vname, 38.0, Some(s.visitor_online)))
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(name_row)
                .child(email_el),
        );

    let assignee_pill: AnyElement = if sup.can_reply_publicly() {
        let mut pill = ui_pressable("support-inspector-assignee-pill", move || {
            if is_mobile_sheet {
                sup.mobile_inspector_sheet_open.set(false);
                sup.mobile_assignee_sheet_open.set(true);
            } else {
                sup.desktop_assignee_menu_open
                    .set(!sup.desktop_assignee_menu_open.get_untracked());
            }
        })
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .px(px(7.0))
        .py(px(2.0))
        .min_h(px(if is_mobile_sheet { 32.0 } else { 24.0 }))
        .rounded(px(R::XS))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .hover(|st| st.bg(row_hover_wash()).border_color(P::line_strong()));
        if let Some(ref aname) = assignee_name {
            pill = pill.child(agent_avatar_view(
                store,
                s.assignee_id,
                aname,
                16.0,
                true,
                false,
            ));
        }
        pill.child(tm(assignee_display, T::CAPTION, P::ink()).truncate())
            .child(tide_icon(I::ChevronDown, 11.0, P::ink3()))
            .into_element()
    } else {
        tm(assignee_display, T::CAPTION, P::ink())
            .truncate()
            .into_element()
    };

    let identity_meta = ui_col(7.0)
        .w_full()
        .child(
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    tc(store.t("supportInspectorAssignee"), T::CAPTION, P::ink3()).flex_shrink_0(),
                )
                .child(assignee_pill),
        )
        .child(kv_row(
            store.t("supportInspectorAuthMethod").to_string(),
            auth_str,
            false,
        ))
        .child(
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    tc(store.t("supportInspectorCreatedAt"), T::CAPTION, P::ink3()).flex_shrink_0(),
                )
                .child(tm(created_str, T::CAPTION, P::ink()).tabular_nums()),
        );

    let identity_section = ui_col(12.0)
        .w_full()
        .child(identity_hdr)
        .child(identity_meta);

    let wrap_section = |inner: View| -> View {
        if is_mobile_sheet {
            oarchat_sheet_inset_card(SheetSurfaceTone::Ceramic, view().p(px(14.0)).child(inner))
        } else {
            inner
        }
    };

    let mut out = ui_col(if is_mobile_sheet { 12.0 } else { 16.0 })
        .w_full()
        .child(wrap_section(identity_section));

    // 2. Inline Interactive Tags (add/remove persisted via PATCH /support/sessions/:id)
    let can_edit_tags = sup.can_reply_publicly();
    if !s.tags.is_empty() || can_edit_tags {
        let sid_tag = s.id;
        let existing_tags = s.tags.clone();
        let mut tags_row =
            s.tags
                .iter()
                .enumerate()
                .fold(ui_row(6.0).w_full().flex_wrap(), |r, (idx, tag)| {
                    if can_edit_tags {
                        let tags_after: Vec<String> = existing_tags
                            .iter()
                            .enumerate()
                            .filter(|&(i, _)| i != idx)
                            .map(|(_, t)| t.clone())
                            .collect();
                        let chip = ui_row(4.0)
                            .flex_shrink_0()
                            .pl(px(8.0))
                            .pr(px(5.0))
                            .py(px(2.0))
                            .rounded(px(R::FULL))
                            .bg(P::accent_soft())
                            .items_center()
                            .child(tsb(tag.clone(), T::MICRO, P::accent()).line_height(px(15.0)))
                            .child(
                                ui_pressable(&format!("support-rm-tag-{idx}"), move || {
                                    update_support_session(
                                        store,
                                        sid_tag,
                                        UpdateSupportSessionRequest {
                                            tags: Some(tags_after.clone()),
                                            ..Default::default()
                                        },
                                        Some("supportTagsUpdatedToast"),
                                    );
                                })
                                .w(px(16.0))
                                .h(px(16.0))
                                .rounded(px(R::FULL))
                                .items_center()
                                .justify_center()
                                .hover(|st| st.bg(P::accent_soft_hover()))
                                .tooltip(oarchat_tooltip(store.t("supportRemoveTagTooltip")))
                                .child(tide_icon(
                                    I::Close,
                                    10.0,
                                    P::accent(),
                                )),
                            );
                        r.child(chip)
                    } else {
                        r.child(pill_badge(tag.clone(), P::accent_soft(), P::accent()))
                    }
                });

        if can_edit_tags {
            let tags_for_add = existing_tags.clone();
            let add_slot = dynamic(move || {
                if !sup.adding_tag.get() {
                    return ui_pressable("support-add-tag-trigger", move || {
                        sup.tag_draft.set(String::new());
                        sup.adding_tag.set(true);
                    })
                    .px(px(8.0))
                    .py(px(2.0))
                    .min_h(px(if is_mobile_sheet { 32.0 } else { 23.0 }))
                    .rounded(px(R::FULL))
                    .border_1()
                    .border_color(P::line_strong())
                    .hover(|st| st.bg(P::accent_soft()).border_color(P::accent_border()))
                    .items_center()
                    .justify_center()
                    .child(
                        tm(store.t("supportInspectorAddTagBtn"), T::MICRO, P::ink3())
                            .line_height(px(15.0)),
                    )
                    .into_element();
                }
                let tag_iref = element_ref();
                let tag_composing = signal(false);
                let base_tags = tags_for_add.clone();
                let commit_tag = move || {
                    tag_iref.commit_composition();
                    tag_composing.set(false);
                    let raw = sup.tag_draft.get_untracked();
                    let clean = raw.trim().to_string();
                    batch(|| {
                        sup.adding_tag.set(false);
                        sup.tag_draft.set(String::new());
                    });
                    if clean.is_empty() || base_tags.iter().any(|t| t == &clean) {
                        return;
                    }
                    let mut next = base_tags.clone();
                    next.push(clean);
                    update_support_session(
                        store,
                        sid_tag,
                        UpdateSupportSessionRequest {
                            tags: Some(next),
                            ..Default::default()
                        },
                        Some("supportTagsUpdatedToast"),
                    );
                };
                let commit_submit = commit_tag.clone();
                let tag_inp = input()
                    .test_id("support-tag-input")
                    .element_ref(&tag_iref)
                    .flex_1()
                    .min_w(px(76.0))
                    .h(px(if is_mobile_sheet { 32.0 } else { 24.0 }))
                    .px(px(8.0))
                    .rounded(px(R::SM))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::accent_border())
                    .text_size(px(T::MICRO))
                    .text_color(P::ink())
                    .value(move || sup.tag_draft.get())
                    .placeholder(move || store.tr("supportInspectorAddTagPlaceholder"))
                    .on_change(move |v: &str| sup.tag_draft.set(v.to_string()))
                    .on_composition_change(move |c: &nsh_core::element::Composition| {
                        tag_composing.set(c.composing);
                    })
                    .on_submit(move |_: &str| {
                        if !tag_composing.get_untracked() {
                            commit_submit();
                        }
                    });
                ui_row(4.0)
                    .w_full()
                    .items_center()
                    .child(tag_inp)
                    .child(
                        ui_pressable("support-tag-save-btn", commit_tag)
                            .w(px(if is_mobile_sheet { 36.0 } else { 24.0 }))
                            .h(px(if is_mobile_sheet { 32.0 } else { 24.0 }))
                            .rounded(px(R::SM))
                            .bg(P::accent_soft())
                            .border_1()
                            .border_color(P::accent_border())
                            .hover(|st| st.bg(P::subtle()))
                            .items_center()
                            .justify_center()
                            .child(tide_icon(I::Check, 12.0, P::accent())),
                    )
                    .child(
                        ui_pressable("support-tag-cancel-btn", move || {
                            batch(|| {
                                sup.adding_tag.set(false);
                                sup.tag_draft.set(String::new());
                            });
                        })
                        .w(px(if is_mobile_sheet { 36.0 } else { 24.0 }))
                        .h(px(if is_mobile_sheet { 32.0 } else { 24.0 }))
                        .rounded(px(R::SM))
                        .hover(|st| st.bg(row_hover_wash()))
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::Close, 12.0, P::ink3())),
                    )
                    .into_element()
            });
            tags_row = tags_row.child(add_slot);
        }

        let tags_sec = ui_col(8.0)
            .w_full()
            .child(ui_eyebrow(store.t("supportInspectorTags"), P::ink3()))
            .child(tags_row);
        if !is_mobile_sheet {
            out = out.child(ui_divider());
        }
        out = out.child(wrap_section(tags_sec));
    }

    // 3. Visual Page Journey Micro-Timeline
    if !s.page_trail.is_empty() {
        let trail_count = s.page_trail.len();
        let trail_rows =
            s.page_trail
                .iter()
                .enumerate()
                .fold(ui_col(0.0).w_full(), |col, (idx, item)| {
                    let is_last = idx + 1 == trail_count;
                    let dot = view()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(R::FULL))
                        .bg(if item.current {
                            P::accent()
                        } else {
                            P::surface()
                        })
                        .border_1()
                        .border_color(if item.current { P::accent() } else { P::ink4() });
                    let rail = ui_col(0.0)
                        .w(px(12.0))
                        .items_center()
                        .flex_shrink_0()
                        .pt(px(5.0))
                        .child(dot)
                        .child(when(
                            move || !is_last,
                            move || {
                                view()
                                    .w(px(1.0))
                                    .h(px(14.0))
                                    .mt(px(2.0))
                                    .bg(P::line_strong())
                            },
                        ));
                    let row = ui_row(8.0)
                        .w_full()
                        .items_start()
                        .justify_between()
                        .pb(px(if is_last { 0.0 } else { 4.0 }))
                        .child(
                            ui_row(8.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .items_start()
                                .child(rail)
                                .child(
                                    tmono(
                                        item.path.clone(),
                                        T::MICRO,
                                        if item.current { P::accent() } else { P::ink2() },
                                    )
                                    .font_weight(if item.current {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate(),
                                ),
                        )
                        .child(
                            tc(format_utc_hhmm_to_local(&item.time), T::MICRO, P::ink3())
                                .tabular_nums(),
                        );
                    col.child(row)
                });

        let trail_hdr = ui_row(8.0)
            .w_full()
            .items_center()
            .justify_between()
            .child(ui_eyebrow(store.t("supportInspectorTrail"), P::ink3()))
            .child(
                tc(
                    store.tr_args(
                        "supportInspectorTrailPages",
                        &[("count", &trail_count.to_string())],
                    ),
                    T::MICRO,
                    P::ink3(),
                )
                .tabular_nums(),
            );
        let trail_sec = ui_col(8.0).w_full().child(trail_hdr).child(trail_rows);
        if !is_mobile_sheet {
            out = out.child(ui_divider());
        }
        out = out.child(wrap_section(trail_sec));
    }

    // 4. Human-Readable Device & Environment (zero clipping; raw UA in tooltip)
    let ua_summary = summarize_user_agent(&s.device);
    let ua_raw = s.device.trim().to_string();
    let device_val: AnyElement = if !ua_raw.is_empty() && ua_raw != ua_summary {
        let raw_tip = store.tr_args("supportInspectorRawUaTooltip", &[("ua", &ua_raw)]);
        view()
            .flex_1()
            .min_w(px(0.0))
            .flex_row()
            .justify_end()
            .tooltip(oarchat_tooltip(raw_tip))
            .child(tm(ua_summary, T::CAPTION, P::ink()).truncate())
            .into_element()
    } else {
        tm(ua_summary, T::CAPTION, P::ink())
            .flex_1()
            .min_w(px(0.0))
            .text_right()
            .truncate()
            .into_element()
    };

    let ref_short = display_referrer_short(&s.referrer);
    let ref_raw = s.referrer.trim().to_string();
    let ref_val: AnyElement = if ref_raw.starts_with("https://") || ref_raw.starts_with("http://") {
        let open_u = ref_raw.clone();
        ui_pressable("support-inspector-referrer", move || {
            store.open_safe_external_url(&open_u);
        })
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .justify_end()
        .tooltip(oarchat_tooltip(ref_raw))
        .child(tm(ref_short, T::CAPTION, P::accent()).truncate())
        .into_element()
    } else {
        tm(ref_short, T::CAPTION, P::ink())
            .flex_1()
            .min_w(px(0.0))
            .text_right()
            .truncate()
            .into_element()
    };

    let env_sec = ui_col(8.0)
        .w_full()
        .child(ui_eyebrow(store.t("supportInspectorDevice"), P::ink3()))
        .child(
            ui_col(7.0)
                .w_full()
                .child(kv_row(
                    store.t("supportInspectorPage").to_string(),
                    s.current_page.clone(),
                    true,
                ))
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            tc(store.t("supportInspectorReferrer"), T::CAPTION, P::ink3())
                                .flex_shrink_0(),
                        )
                        .child(ref_val),
                )
                .child(kv_row(
                    store.t("supportInspectorLocation").to_string(),
                    if s.location.trim().is_empty() {
                        "—".to_string()
                    } else {
                        s.location.clone()
                    },
                    false,
                ))
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            tc(store.t("supportInspectorDevice"), T::CAPTION, P::ink3())
                                .flex_shrink_0(),
                        )
                        .child(device_val),
                ),
        );
    if !is_mobile_sheet {
        out = out.child(ui_divider());
    }
    out.child(wrap_section(env_sec))
}

fn chat_column_view(store: ClientStore, mobile: bool) -> View {
    let sup = store.support;
    // Outer `dynamic` ONLY switches when `active_session_id` changes so toggling composer mode,
    // inspector drawer, or assignee dropdown NEVER rebuilds the message scroll container.
    let body = dynamic(move || {
        let _loc = store.locale.get();
        let Some(sid) = sup.active_session_id.get() else {
            return ui_col(8.0)
                .flex_1()
                .size_full()
                .items_center()
                .justify_center()
                .p(px(32.0))
                .child(tide_icon(I::Headset, 32.0, P::ink4()))
                .child(tsb(store.t("supportNoSessionTitle"), T::SUBHEAD, P::ink2()))
                .child(tc(store.t("supportNoSessionSub"), T::CAPTION, P::ink3()));
        };

        let header = dynamic(move || {
            let vp = store.viewport.get();
            let session = sup
                .sessions
                .with(|list| list.iter().find(|s| s.id == sid).cloned());
            let Some(s) = session else {
                return view();
            };

            let vname = display_visitor_name(store, &s.visitor_name);
            let is_resolved = s.status == SupportSessionStatus::Resolved;
            let can_public = sup.can_reply_publicly();
            let assignee_name = agent_name_for(store, s.assignee_id);
            let assignee_label = assignee_name
                .clone()
                .unwrap_or_else(|| store.t("supportUnassignedLabel").to_string());

            let status_txt = if s.visitor_online {
                store.t("supportVisitorBrowsing")
            } else {
                store.t("supportVisitorOffline")
            };
            let sub_text = if mobile || s.location.trim().is_empty() {
                format!("{status_txt} · {}", s.current_page)
            } else {
                format!("{status_txt} · {} · {}", s.current_page, s.location.trim())
            };

            let status_dot = view()
                .flex_shrink_0()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(R::FULL))
                .bg(if s.visitor_online {
                    P::green_dot()
                } else {
                    P::ink4()
                });

            let sub_row = ui_row(5.0)
                .w_full()
                .min_w(px(0.0))
                .items_center()
                .child(status_dot)
                .child(tc(sub_text, T::CAPTION, P::ink3()).truncate());

            if mobile {
                // Mobile L3 top bar (1:1 mobile_channel_chat_page_view): Back + Title + Info + More
                let hdr_left = ui_row(4.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(
                        ui_pressable("support-mobile-chat-back", move || {
                            sup.dismiss_all_popovers();
                            store.pop_mobile_screen(move || {
                                sup.mobile_chat_open.set(false);
                            });
                        })
                        .w(px(44.0))
                        .h(px(44.0))
                        .flex_shrink_0()
                        .rounded(px(R::MD))
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::ArrowLeft, 19.0, P::ink())),
                    )
                    .child(
                        ui_col(1.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                tsb(vname, T::BODY_MOBILE, P::ink())
                                    .line_height(px(20.0))
                                    .truncate(),
                            )
                            .child(sub_row),
                    );

                let mut hdr_right = ui_row(0.0).flex_shrink_0().items_center().child(
                    ui_pressable("support-mobile-info-btn", move || {
                        sup.mobile_inspector_sheet_open.set(true);
                    })
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(R::MD))
                    .items_center()
                    .justify_center()
                    .tooltip(oarchat_tooltip(store.t("supportInspectorTitle")))
                    .child(tide_icon(I::Info, 19.0, P::ink2())),
                );
                if can_public {
                    hdr_right = hdr_right.child(
                        ui_pressable("support-header-assignee-btn", move || {
                            sup.mobile_assignee_sheet_open.set(true);
                        })
                        .w(px(44.0))
                        .h(px(44.0))
                        .rounded(px(R::MD))
                        .items_center()
                        .justify_center()
                        .tooltip(oarchat_tooltip(store.t("supportMoreActionsTooltip")))
                        .child(tide_icon(I::MoreHoriz, 19.0, P::ink2())),
                    );
                }

                let top_bar = ui_row(4.0)
                    .w_full()
                    .h(move || {
                        px(K_MOBILE_TOP_BAR_HEIGHT + store.viewport_chrome_memo.get().safe_top)
                    })
                    .pt(move || px(store.viewport_chrome_memo.get().safe_top))
                    .pl(move || px(4.0 + store.viewport_chrome_memo.get().safe_left))
                    .pr(move || px(6.0 + store.viewport_chrome_memo.get().safe_right))
                    .bg(P::surface())
                    .border_b_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_between()
                    .child(hdr_left)
                    .child(hdr_right);

                if !can_public {
                    return top_bar;
                }

                // Reuses main chat `mobile-pinned-strip` pattern: assignee pill + compact Resolve CTA
                let strip_label = match assignee_name.as_deref() {
                    Some(aname) => store.tr_args("supportMobileAssigneePrefix", &[("name", aname)]),
                    None => store.t("supportUnassignedLabel").to_string(),
                };
                let mut assign_pill = ui_pressable("support-mobile-strip-assignee", move || {
                    sup.mobile_assignee_sheet_open.set(true);
                })
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(36.0))
                .px(px(4.0))
                .rounded(px(R::FULL))
                .hover(|st| st.bg(row_hover_wash()))
                .flex_row()
                .items_center()
                .gap(px(6.0));
                if let Some(ref aname) = assignee_name {
                    assign_pill = assign_pill.child(agent_avatar_view(
                        store,
                        s.assignee_id,
                        aname,
                        20.0,
                        true,
                        false,
                    ));
                }
                assign_pill = assign_pill
                    .child(tm(strip_label, T::CAPTION, P::ink2()).truncate())
                    .child(tide_icon(I::ChevronDown, 12.0, P::ink3()));

                let resolve_action = move || {
                    let next_status = if is_resolved {
                        SupportSessionStatus::Open
                    } else {
                        SupportSessionStatus::Resolved
                    };
                    update_support_session(
                        store,
                        sid,
                        UpdateSupportSessionRequest {
                            status: Some(next_status),
                            ..Default::default()
                        },
                        Some(if is_resolved {
                            "supportSessionReopenedToast"
                        } else {
                            "supportSessionResolvedToast"
                        }),
                    );
                };
                let resolve_pill = ui_pressable("support-resolve-btn", resolve_action)
                    .flex_shrink_0()
                    .min_h(px(32.0))
                    .px(px(11.0))
                    .rounded(px(R::FULL))
                    .bg(if is_resolved {
                        P::surface()
                    } else {
                        P::accent_soft()
                    })
                    .border_1()
                    .border_color(if is_resolved {
                        P::line_strong()
                    } else {
                        P::accent_border()
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(tide_icon(
                        if is_resolved { I::RotateCcw } else { I::Check },
                        13.0,
                        if is_resolved { P::ink2() } else { P::accent() },
                    ))
                    .child(tsb(
                        if is_resolved {
                            store.t("supportMobileReopenShort")
                        } else {
                            store.t("supportMobileResolveShort")
                        },
                        T::MICRO,
                        if is_resolved { P::ink2() } else { P::accent() },
                    ));

                let context_strip = ui_row(8.0)
                    .w_full()
                    .min_h(px(44.0))
                    .pl(move || px(12.0 + store.viewport_chrome_memo.get().safe_left))
                    .pr(move || px(12.0 + store.viewport_chrome_memo.get().safe_right))
                    .py(px(4.0))
                    .bg(P::subtle())
                    .border_b_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_between()
                    .child(assign_pill)
                    .child(resolve_pill);

                return ui_col(0.0).w_full().child(top_bar).child(context_strip);
            }

            // Desktop 52px Chat Header (1:1 channel_island_header)
            let mut title_row = ui_row(6.0).w_full().min_w(px(0.0)).items_center().child(
                tsb(vname.clone(), T::BODY_DESKTOP, P::ink())
                    .line_height(px(20.0))
                    .truncate(),
            );
            if s.verified {
                title_row = title_row.child(pill_badge(
                    store.t("supportVisitorVerified").to_string(),
                    P::accent_soft(),
                    P::accent(),
                ));
            }
            if is_resolved {
                title_row = title_row.child(pill_badge(
                    store.t("supportSessionResolved").to_string(),
                    P::green_soft(),
                    P::green_text(),
                ));
            }

            let hdr_left = ui_row(10.0)
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .child(visitor_avatar_view(&vname, 32.0, Some(s.visitor_online)))
                .child(
                    ui_col(1.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(title_row)
                        .child(sub_row),
                );

            let mut hdr_right = ui_row(6.0).flex_shrink_0().items_center();

            if can_public {
                let menu_open = sup.desktop_assignee_menu_open.get();
                let mut assignee_btn = ui_pressable("support-header-assignee-btn", move || {
                    sup.desktop_assignee_menu_open
                        .set(!sup.desktop_assignee_menu_open.get_untracked());
                })
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .max_w(px(184.0))
                .h(px(30.0))
                .pl(px(if assignee_name.is_some() { 6.0 } else { 10.0 }))
                .pr(px(9.0))
                .rounded(px(R::SM))
                .bg(if menu_open {
                    P::accent_soft()
                } else {
                    P::subtle()
                })
                .border_1()
                .border_color(if menu_open {
                    P::accent_border()
                } else {
                    P::line()
                })
                .hover(|st| st.bg(row_hover_wash()).border_color(P::line_strong()));
                if let Some(ref aname) = assignee_name {
                    assignee_btn = assignee_btn.child(agent_avatar_view(
                        store,
                        s.assignee_id,
                        aname,
                        18.0,
                        true,
                        false,
                    ));
                }
                assignee_btn = assignee_btn
                    .child(
                        tm(
                            assignee_label,
                            T::CAPTION,
                            if menu_open { P::accent() } else { P::ink2() },
                        )
                        .truncate(),
                    )
                    .child(tide_icon(
                        I::ChevronDown,
                        12.5,
                        if menu_open { P::accent() } else { P::ink3() },
                    ));
                hdr_right = hdr_right.child(assignee_btn);
            }

            // Active-state inspector toggle matching main chat `header_tool_btn`
            let inspector_active = if vp.width < 1180.0 {
                sup.narrow_inspector_drawer_open.get()
            } else {
                sup.inspector_open.get()
            };
            hdr_right = hdr_right.child(
                ui_pressable("support-desktop-inspector-toggle", move || {
                    if store.viewport.get_untracked().width < 1180.0 {
                        sup.narrow_inspector_drawer_open
                            .set(!sup.narrow_inspector_drawer_open.get_untracked());
                    } else {
                        sup.inspector_open.set(!sup.inspector_open.get_untracked());
                    }
                })
                .w(px(30.0))
                .h(px(30.0))
                .rounded(px(R::SM))
                .bg(if inspector_active {
                    P::accent_soft()
                } else {
                    P::transparent()
                })
                .border_1()
                .border_color(if inspector_active {
                    P::accent_border()
                } else {
                    P::transparent()
                })
                .items_center()
                .justify_center()
                .hover(move |st| {
                    st.bg(if inspector_active {
                        P::accent_soft()
                    } else {
                        P::subtle()
                    })
                })
                .tooltip(oarchat_tooltip(store.t("supportInspectorToggleTooltip")))
                .child(tide_icon(
                    I::Columns,
                    15.0,
                    if inspector_active {
                        P::accent()
                    } else {
                        P::ink2()
                    },
                )),
            );

            // Single Primary CTA in the viewport (Resolve / Reopen)
            if can_public {
                let resolve_action = move || {
                    let next_status = if is_resolved {
                        SupportSessionStatus::Open
                    } else {
                        SupportSessionStatus::Resolved
                    };
                    update_support_session(
                        store,
                        sid,
                        UpdateSupportSessionRequest {
                            status: Some(next_status),
                            ..Default::default()
                        },
                        Some(if is_resolved {
                            "supportSessionReopenedToast"
                        } else {
                            "supportSessionResolvedToast"
                        }),
                    );
                };
                let esc_vname = vname.clone();
                let esc_preview = s.last_message_preview.clone();
                hdr_right = hdr_right
                    .child(oarchat_action_button(
                        "support-escalate-issue-btn",
                        Some(I::Issues),
                        store.t("issuesEscalateToIssue"),
                        BVar::Ghost,
                        vp,
                        true,
                        false,
                        false,
                        move || {
                            crate::issues_api::open_escalate_from_support(
                                store,
                                sid,
                                esc_vname.clone(),
                                esc_preview.clone(),
                            );
                        },
                    ))
                    .child(oarchat_action_button(
                        "support-resolve-btn",
                        Some(if is_resolved {
                            I::RotateCcw
                        } else {
                            I::CheckCircle
                        }),
                        if is_resolved {
                            store.t("supportReopenBtn")
                        } else {
                            store.t("supportResolveBtn")
                        },
                        if is_resolved {
                            BVar::Secondary
                        } else {
                            BVar::Soft
                        },
                        vp,
                        true,
                        false,
                        false,
                        resolve_action,
                    ));
            }

            ui_row(10.0)
                .w_full()
                .h(px(52.0))
                .px(px(18.0))
                .border_b_1()
                .border_color(P::line())
                .items_center()
                .justify_between()
                .child(hdr_left)
                .child(hdr_right)
        });

        // Project messages with 1:1 main chat date dividers + 5-min consecutive sender grouping
        let rows_memo = computed(move || {
            let loc = store.locale.get();
            let now = Utc::now();
            sup.messages_by_session.with(|m| {
                let list = m.get(&sid).map(Vec::as_slice).unwrap_or(&[]);
                let mut out = Vec::with_capacity(list.len());
                let mut prev_day = None;
                for (idx, msg) in list.iter().enumerate() {
                    let prev = idx.checked_sub(1).and_then(|i| list.get(i));
                    let cur_day = msg.created_at.with_timezone(&Local).date_naive();
                    let date_label = if prev_day != Some(cur_day) {
                        prev_day = Some(cur_day);
                        Some(format_date_divider(loc, msg.created_at, now))
                    } else {
                        None
                    };
                    let collapsed_sender =
                        date_label.is_none() && should_collapse_support_message(prev, msg);
                    let first_after_group = !collapsed_sender && date_label.is_none() && idx > 0;
                    out.push(SupportRowDisplay {
                        msg: msg.clone(),
                        date_label,
                        collapsed_sender,
                        first_after_group,
                    });
                }
                out
            })
        });
        let list_ref = element_ref();
        let scrolled_up = signal(false);
        let zero_unread = signal(0u32);
        let stream_list = list(
            move || rows_memo.with(|v| v.len()),
            move |pos: Position| {
                let rm = computed(move || rows_memo.with(|v| v.get(pos.index()).cloned()));
                view()
                    .w_full()
                    .px(px(if mobile { 8.0 } else { 12.0 }))
                    .child(dynamic(move || {
                        rm.get().map_or_else(view, |r| message_item_view(store, &r))
                    }))
            },
        )
        .test_id("support-message-list")
        .element_ref(&list_ref)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll_reactive(move || store.viewport_flags_memo.get().is_compact_shell)
        .estimated_item_size(px(62.0))
        .follow_end(px(64.0))
        .follow_end_animated(move || !store.reduce_motion_memo.get())
        .on_scroll(move |ev: &ScrollEvent| {
            let dist = (ev.content_size.height.0 - (ev.offset.y.0 + ev.size.height.0)).max(0.0);
            let up = dist > 140.0;
            if scrolled_up.get_untracked() != up {
                scrolled_up.set(up);
            }
        })
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT));

        // Directly reuse main chat frosted scroll-to-bottom orb when scrolled up.
        let scroll_fab = when(
            move || scrolled_up.get(),
            move || {
                crate::message_stream::render_scroll_to_bottom_fab(
                    store,
                    "support-scroll-to-bottom-pill",
                    crate::message_stream::ScrollToBottomScope::Channel,
                    zero_unread,
                    move || {
                        let len = rows_memo.with_untracked(|v| v.len());
                        scrolled_up.set(false);
                        if len > 0 {
                            let anim = !store.reduce_motion_memo.get_untracked();
                            list_ref.scroll_to_index(
                                (len - 1) as u32,
                                Percentage(1.0),
                                px(0.0),
                                anim,
                            );
                        }
                    },
                )
            },
        );
        let stream = view()
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden()
            .flex_col()
            .child(stream_list)
            .child(scroll_fab);

        let resolved_notice = when(
            move || {
                sup.sessions.with(|list| {
                    list.iter()
                        .any(|s| s.id == sid && s.status == SupportSessionStatus::Resolved)
                })
            },
            move || {
                ui_row(6.0)
                    .w_full()
                    .px(px(16.0))
                    .py(px(6.0))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::CheckCircle, 13.0, P::green_text()))
                    .child(tc(
                        store.t("supportSessionResolvedNotice"),
                        T::MICRO,
                        P::ink3(),
                    ))
            },
        );

        // Desktop inline Assignee dropdown popover (with real agent avatars + Return to pool)
        let desktop_assignee_overlay = when(
            move || !mobile && sup.desktop_assignee_menu_open.get(),
            move || {
                let agents = sup
                    .config
                    .with(|c| c.as_ref().map(|x| x.agents.clone()).unwrap_or_default());
                let cur_assignee = sup.sessions.with(|list| {
                    list.iter()
                        .find(|x| x.id == sid)
                        .and_then(|x| x.assignee_id)
                });
                let mut menu_items = ui_col(2.0)
                    .w_full()
                    .child(
                        ui_pressable("support-hdr-unassign", move || {
                            sup.desktop_assignee_menu_open.set(false);
                            update_support_session(
                                store,
                                sid,
                                UpdateSupportSessionRequest {
                                    assignee_id: Some(None),
                                    ..Default::default()
                                },
                                Some("supportReturnedToPoolToast"),
                            );
                        })
                        .w_full()
                        .px(px(9.0))
                        .py(px(8.0))
                        .rounded(px(R::SM))
                        .hover(|st| st.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(tm(store.t("supportReturnToPoolBtn"), T::CAPTION, P::ink2()))
                        .child(when(
                            move || cur_assignee.is_none(),
                            move || tide_icon(I::Check, 13.0, P::accent()),
                        )),
                    )
                    .child(ui_divider());
                for a in agents {
                    let aid = a.user_id;
                    let selected = cur_assignee == Some(aid);
                    menu_items = menu_items.child(
                        ui_pressable(&format!("support-hdr-assign-{aid}"), move || {
                            sup.desktop_assignee_menu_open.set(false);
                            update_support_session(
                                store,
                                sid,
                                UpdateSupportSessionRequest {
                                    assignee_id: Some(Some(aid)),
                                    ..Default::default()
                                },
                                Some("supportSessionAssignedToast"),
                            );
                        })
                        .w_full()
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(R::SM))
                        .hover(|st| st.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(8.0)
                                .items_center()
                                .child(agent_avatar_view(
                                    store,
                                    Some(aid),
                                    &a.display_name,
                                    20.0,
                                    true,
                                    false,
                                ))
                                .child(tm(a.display_name, T::CAPTION, P::ink()))
                                .child(view().w(px(6.0)).h(px(6.0)).rounded(px(R::FULL)).bg(
                                    if a.duty_online {
                                        P::green_dot()
                                    } else {
                                        P::ink4()
                                    },
                                )),
                        )
                        .child(when(
                            move || selected,
                            move || tide_icon(I::Check, 13.0, P::accent()),
                        )),
                    );
                }

                let menu = view()
                    .w(px(236.0))
                    .p(px(5.0))
                    .rounded(px(12.0))
                    .bg(P::menu_surface())
                    .border_1()
                    .border_color(P::line_strong())
                    .shadow_md()
                    .overflow_hidden()
                    .flex_col()
                    .child(
                        scroll()
                            .w_full()
                            .max_h(px(300.0))
                            .bounces(false)
                            .oarchat_vertical_scroll(false)
                            .child(menu_items),
                    );

                let rm = store.viewport.get_untracked().reduce_motion;
                view()
                    .absolute()
                    .inset_0()
                    .child(
                        ui_pressable("support-assignee-backdrop", move || {
                            sup.desktop_assignee_menu_open.set(false);
                        })
                        .absolute()
                        .inset_0(),
                    )
                    .child(
                        view()
                            .absolute()
                            .top(px(50.0))
                            .right(px(18.0))
                            .child(enter_popover(menu, rm)),
                    )
            },
        );

        // Medium desktop (600..1179pt) slide-over Visitor Inspector Drawer (closed by default)
        let medium_inspector_drawer = when(
            move || {
                !mobile
                    && sup.narrow_inspector_drawer_open.get()
                    && store.viewport.get().width < 1180.0
            },
            move || {
                let content = dynamic(move || {
                    let session = sup
                        .sessions
                        .with(|list| list.iter().find(|s| s.id == sid).cloned());
                    match session {
                        Some(s) => visitor_inspector_body(store, &s, false),
                        None => view(),
                    }
                });
                view()
                    .absolute()
                    .inset_0()
                    .flex_row()
                    .justify_end()
                    .child(
                        ui_pressable("support-medium-inspector-backdrop", move || {
                            sup.narrow_inspector_drawer_open.set(false);
                        })
                        .absolute()
                        .inset_0()
                        .bg(P::backdrop()),
                    )
                    .child(
                        ui_col(0.0)
                            .relative()
                            .w(move || px((store.viewport.get().width - 24.0).clamp(240.0, 300.0)))
                            .h_full()
                            .bg(P::surface())
                            .border_l_1()
                            .border_color(P::line_strong())
                            .child(
                                ui_row(8.0)
                                    .w_full()
                                    .h(px(52.0))
                                    .px(px(16.0))
                                    .border_b_1()
                                    .border_color(P::line())
                                    .items_center()
                                    .justify_between()
                                    .child(tsb(
                                        move || store.tr("supportInspectorTitle"),
                                        T::SUBHEAD,
                                        P::ink(),
                                    ))
                                    .child(
                                        ui_pressable("support-medium-inspector-close", move || {
                                            sup.narrow_inspector_drawer_open.set(false);
                                        })
                                        .w(px(30.0))
                                        .h(px(30.0))
                                        .rounded(px(R::SM))
                                        .items_center()
                                        .justify_center()
                                        .hover(|st| st.bg(row_hover_wash()))
                                        .child(tide_icon(
                                            I::Close,
                                            14.0,
                                            P::ink2(),
                                        )),
                                    ),
                            )
                            .child(
                                scroll()
                                    .flex_1()
                                    .min_h(px(0.0))
                                    .w_full()
                                    .bounces(false)
                                    .oarchat_vertical_scroll(false)
                                    .child(view().p(px(16.0)).child(content)),
                            ),
                    )
            },
        );

        // Mobile Visitor Inspector Bottom Sheet — directly reuses `oarchat_bottom_sheet_overlay`
        let mobile_inspector_sheet = when(
            move || mobile && sup.mobile_inspector_sheet_open.get(),
            move || {
                let vp_cur = store.viewport.get_untracked();
                let content = dynamic(move || {
                    let session = sup
                        .sessions
                        .with(|list| list.iter().find(|s| s.id == sid).cloned());
                    match session {
                        Some(s) => visitor_inspector_body(store, &s, true),
                        None => view(),
                    }
                });
                let spec = BottomSheetSpec::new("support-mobile-inspector-sheet")
                    .header(SheetHeader::title_only(
                        store.t("supportInspectorTitle"),
                        None,
                        Some("support-mobile-inspector-close".to_string()),
                        store.t("supportCloseSheetBtn"),
                    ))
                    .custom_card(content);
                oarchat_bottom_sheet_overlay(
                    Some("support-mobile-inspector-backdrop"),
                    Some("support-mobile-inspector-scrim"),
                    spec,
                    vp_cur,
                    move || {
                        let ch = store.viewport_chrome_memo.get();
                        (ch.safe_left, ch.safe_right, ch.safe_bottom)
                    },
                    move || sup.mobile_inspector_sheet_open.set(false),
                )
            },
        );

        // Mobile native `oarchat_modal_sheet` Session Actions & Assignee Picker
        let mobile_assignee_sheet = when(
            move || mobile && sup.mobile_assignee_sheet_open.get(),
            move || {
                let vp_cur = store.viewport.get_untracked();
                let is_resolved_now = sup.sessions.with(|list| {
                    list.iter()
                        .any(|s| s.id == sid && s.status == SupportSessionStatus::Resolved)
                });
                let agents = sup
                    .config
                    .with(|c| c.as_ref().map(|x| x.agents.clone()).unwrap_or_default());
                let mut actions = vec![
                    ContextMenuAction {
                        id: "__toggle_resolve__".to_string(),
                        label: if is_resolved_now {
                            store.t("supportReopenBtn").to_string()
                        } else {
                            store.t("supportResolveBtn").to_string()
                        },
                        danger: false,
                        divider_before: false,
                    },
                    ContextMenuAction {
                        id: "__unassign__".to_string(),
                        label: store.t("supportReturnToPoolBtn").to_string(),
                        danger: false,
                        divider_before: true,
                    },
                ];
                for (idx, a) in agents.into_iter().enumerate() {
                    actions.push(ContextMenuAction {
                        id: a.user_id.to_string(),
                        label: a.display_name,
                        danger: false,
                        divider_before: idx == 0,
                    });
                }
                oarchat_modal_sheet(
                    "support-mobile-assignee-sheet",
                    store.t("supportAssignAgentTitle"),
                    &actions,
                    store.t("cancel"),
                    vp_cur,
                    move |selected_id| {
                        sup.mobile_assignee_sheet_open.set(false);
                        if selected_id == "__toggle_resolve__" {
                            let next_status = if is_resolved_now {
                                SupportSessionStatus::Open
                            } else {
                                SupportSessionStatus::Resolved
                            };
                            update_support_session(
                                store,
                                sid,
                                UpdateSupportSessionRequest {
                                    status: Some(next_status),
                                    ..Default::default()
                                },
                                Some(if is_resolved_now {
                                    "supportSessionReopenedToast"
                                } else {
                                    "supportSessionResolvedToast"
                                }),
                            );
                        } else if selected_id == "__unassign__" {
                            update_support_session(
                                store,
                                sid,
                                UpdateSupportSessionRequest {
                                    assignee_id: Some(None),
                                    ..Default::default()
                                },
                                Some("supportReturnedToPoolToast"),
                            );
                        } else if let Ok(uid) = Uuid::parse_str(&selected_id) {
                            update_support_session(
                                store,
                                sid,
                                UpdateSupportSessionRequest {
                                    assignee_id: Some(Some(uid)),
                                    ..Default::default()
                                },
                                Some("supportSessionAssignedToast"),
                            );
                        }
                    },
                    move || sup.mobile_assignee_sheet_open.set(false),
                )
            },
        );

        let msg_error_banner = dynamic(move || {
            let Some(err) = sup.messages_error.get() else {
                return view();
            };
            view()
                .w_full()
                .px(px(14.0))
                .pt(px(8.0))
                .child(oarchat_dialog_banner(
                    "support-messages-error-banner",
                    err,
                    BTone::Error,
                ))
        });

        ui_col(0.0)
            .relative()
            .flex_1()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .bg(P::surface())
            .child(header)
            .child(msg_error_banner)
            .child(stream)
            .child(resolved_notice)
            .child(composer_view(store, sid, mobile))
            .child(medium_inspector_drawer)
            .child(desktop_assignee_overlay)
            .child(mobile_inspector_sheet)
            .child(mobile_assignee_sheet)
    });
    if mobile {
        view().flex_1().min_h(px(0.0)).w_full().child(body)
    } else {
        view().flex_1().min_w(px(0.0)).h_full().child(body)
    }
}

/// Mobile Level-2 Queue screen (`MobileRoute::Rail` when `RailView::Support`).
pub fn support_mobile_queue_screen(store: ClientStore) -> View {
    let header = ui_row(8.0)
        .w_full()
        .h(move || px(K_MOBILE_TOP_BAR_HEIGHT + store.viewport_chrome_memo.get().safe_top))
        .pt(move || px(store.viewport_chrome_memo.get().safe_top))
        .pl(move || px(6.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(12.0 + store.viewport_chrome_memo.get().safe_right))
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .items_center()
        .justify_between()
        .child(
            ui_row(6.0)
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .child(
                    ui_pressable("support-mobile-queue-back", move || {
                        store.support.dismiss_all_popovers();
                        store.pop_mobile_screen(move || {
                            store.support.mobile_chat_open.set(false);
                            store.rail_view.set(RailView::Home);
                        });
                    })
                    .w(px(44.0))
                    .h(px(44.0))
                    .flex_shrink_0()
                    .rounded(px(R::MD))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::ArrowLeft, 18.0, P::ink())),
                )
                .child(
                    tsb(move || store.tr("railLiveSupport"), T::TITLE, P::ink())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                ),
        )
        .child(
            ui_row(6.0)
                .flex_shrink_0()
                .items_center()
                .child(
                    ui_pressable("support-mobile-refresh-btn", move || {
                        fetch_support_sessions(store);
                    })
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(R::MD))
                    .items_center()
                    .justify_center()
                    .tooltip(oarchat_tooltip(store.t("supportRefreshBtn")))
                    .child(tide_icon(I::RefreshCw, 16.0, P::ink2())),
                )
                .child(duty_toggle_chip(store, "support-mobile-duty-chip")),
        );

    ui_col(0.0)
        .size_full()
        .bg(P::canvas())
        .child(header)
        .child(
            ui_col(8.0)
                .w_full()
                .pl(move || px(12.0 + store.viewport_chrome_memo.get().safe_left))
                .pr(move || px(12.0 + store.viewport_chrome_memo.get().safe_right))
                .pt(px(10.0))
                .pb(px(8.0))
                .child(queue_search_bar(store, true))
                .child(queue_filter_bar(store)),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .pl(move || px(12.0 + store.viewport_chrome_memo.get().safe_left))
                .pr(move || px(12.0 + store.viewport_chrome_memo.get().safe_right))
                .pb(move || px(14.0 + store.viewport_chrome_memo.get().safe_bottom.max(0.0)))
                .child(queue_list_view(store, true)),
        )
}

/// Mobile Level-3 Support Chat screen (`MobileRoute::SupportChat`).
pub fn support_mobile_chat_screen(store: ClientStore) -> View {
    ui_col(0.0)
        .size_full()
        .bg(P::surface())
        .child(chat_column_view(store, true))
}

fn hydrate_support_workbench_if_needed(store: ClientStore) {
    let sup = store.support;
    let is_compact_init = store.viewport_flags_memo.get_untracked().is_compact_shell;
    let sessions_empty = sup.sessions.with_untracked(Vec::is_empty);
    let active_sid = sup.active_session_id.get_untracked();
    let needs_desktop_hydrate = !is_compact_init
        && (active_sid.is_none()
            || active_sid.is_some_and(|sid| {
                !sup.messages_by_session
                    .with_untracked(|m| m.contains_key(&sid))
                    || (sup.can_reply_publicly_untracked()
                        && sup.sessions.with_untracked(|list| {
                            list.iter().any(|s| s.id == sid && s.unread_count > 0)
                        }))
            }));
    if (sessions_empty || needs_desktop_hydrate) && !sup.loading_sessions.get_untracked() {
        fetch_support_sessions(store);
    }
}

fn render_support_queue_sidebar(
    store: ClientStore,
    docked_on_canvas: bool,
    top_inset: f32,
) -> View {
    let sup = store.support;
    let touch = store.viewport.get_untracked().is_touch;
    let queue_sidebar_w = move || {
        let w = store.viewport.get().width;
        px(if w < 840.0 {
            224.0
        } else if w < 1024.0 {
            252.0
        } else {
            276.0
        })
    };
    let header_row = ui_row(8.0)
        .w_full()
        .px(px(4.0))
        .min_h(px(if docked_on_canvas { 44.0 } else { 36.0 }))
        .items_center()
        .justify_between()
        .window_drag(docked_on_canvas && !touch)
        .child(tsb(move || store.tr("railLiveSupport"), T::TITLE, P::ink()))
        .child(
            ui_row(4.0)
                .items_center()
                .child(
                    ui_pressable("support-desktop-refresh-btn", move || {
                        fetch_support_sessions(store);
                    })
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(R::SM))
                    .items_center()
                    .justify_center()
                    .hover(|st| st.bg(row_hover_wash()))
                    .tooltip(oarchat_tooltip(store.t("supportRefreshBtn")))
                    .child(tide_icon(I::RefreshCw, 13.0, P::ink2())),
                )
                .child(duty_toggle_chip(store, "support-desktop-duty-chip")),
        );

    let footer_row = ui_row(8.0)
        .w_full()
        .pt(px(8.0))
        .px(px(4.0))
        .border_t_1()
        .border_color(P::line())
        .items_center()
        .justify_between()
        .child(tc(
            move || {
                let cnt = sup
                    .config
                    .with(|c| c.as_ref().map_or(0, |x| x.agents.len()));
                store.tr_args("supportAgentsCount", &[("count", &cnt.to_string())])
            },
            T::CAPTION,
            P::ink3(),
        ))
        .child(when(
            move || {
                sup.config
                    .with(|c| c.as_ref().is_some_and(|x| x.can_manage))
            },
            move || {
                ui_pressable("support-open-settings-btn", move || {
                    store.open_settings_section_direct(SettingsSection::LiveSupport);
                })
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(R::SM))
                .hover(|s| s.bg(row_hover_wash()))
                .child(tm(
                    move || store.tr("supportConfigureBtn"),
                    T::CAPTION,
                    P::ink2(),
                ))
            },
        ));

    let base = ui_col(0.0)
        .test_id("support-desktop-queue-sidebar")
        .flex_shrink_0()
        .w(queue_sidebar_w)
        .h_full()
        .gap(px(8.0));
    let styled = if docked_on_canvas {
        // Rests seamlessly on the outer `P::canvas()` beside the Left Icon Rail
        // (matching Home's Channel Sidebar) so the white chat Floating Island sits
        // cleanly to its right with zero hollow canvas-on-canvas corner border.
        base.bg(P::canvas())
            .pt(px(top_inset))
            .pl(px(4.0))
            .pr(px(10.0))
            .pb(px(10.0))
    } else {
        base.border_r_1()
            .border_color(P::line())
            .bg(P::sheet_bg())
            .p(px(10.0))
    };

    styled
        .child(header_row)
        .child(queue_search_bar(store, false))
        .child(queue_filter_bar(store))
        .child(queue_list_view(store, false))
        .child(footer_row)
}

fn render_support_inspector_col(store: ClientStore) -> impl IntoElement {
    let sup = store.support;
    when(
        move || {
            sup.inspector_open.get()
                && store.viewport.get().width >= 1180.0
                && sup.active_session_id.get().is_some()
        },
        move || {
            let content = dynamic(move || {
                let active_id = sup.active_session_id.get();
                let session = active_id.and_then(|id| {
                    sup.sessions
                        .with(|list| list.iter().find(|s| s.id == id).cloned())
                });
                match session {
                    Some(s) => visitor_inspector_body(store, &s, false),
                    None => view(),
                }
            });
            ui_col(0.0)
                .flex_shrink_0()
                .w(px(300.0))
                .h_full()
                .border_l_1()
                .border_color(P::line())
                .bg(P::surface())
                .child(
                    ui_row(8.0)
                        .w_full()
                        .h(px(52.0))
                        .px(px(16.0))
                        .border_b_1()
                        .border_color(P::line())
                        .items_center()
                        .justify_between()
                        .child(tsb(
                            move || store.tr("supportInspectorTitle"),
                            T::SUBHEAD,
                            P::ink(),
                        ))
                        .child(
                            ui_pressable("support-inspector-close-btn", move || {
                                sup.inspector_open.set(false);
                            })
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded(px(R::SM))
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(row_hover_wash()))
                            .child(tide_icon(
                                I::Close,
                                14.0,
                                P::ink3(),
                            )),
                        ),
                )
                .child(
                    scroll()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .child(view().p(px(16.0)).child(content)),
                )
        },
    )
}

/// Borderless canvas queue sidebar mounted beside the Left Icon Rail on Desktop
/// Flat Floating Island shell (matching Home's `workspace_channel_sidebar`).
pub fn support_desktop_queue_sidebar(store: ClientStore, top_inset: f32) -> View {
    render_support_queue_sidebar(store, true, top_inset)
}

/// Pure ceramic-surface (`P::surface()`) chat + visitor inspector hosted inside
/// `desktop-floating-island` when `support_desktop_queue_sidebar` is docked beside it.
pub fn support_desktop_chat_island(store: ClientStore) -> View {
    hydrate_support_workbench_if_needed(store);
    ui_row(0.0)
        .key("support-desktop-workbench")
        .size_full()
        .bg(P::surface())
        .child(chat_column_view(store, false))
        .child(render_support_inspector_col(store))
}

/// Unified Support Workbench rendered inside `rail_workspace_view` on Compact / Book / Tabletop.
pub fn support_pane_view(store: ClientStore) -> View {
    let sup = store.support;
    hydrate_support_workbench_if_needed(store);

    view().size_full().child(dynamic(move || {
        if store.viewport_flags_memo.get().is_compact_shell {
            if sup.mobile_chat_open.get() {
                return support_mobile_chat_screen(store).key("support-compact-chat");
            }
            return support_mobile_queue_screen(store).key("support-compact-queue");
        }

        ui_row(0.0)
            .key("support-desktop-workbench")
            .size_full()
            .bg(P::surface())
            .child(render_support_queue_sidebar(store, false, 0.0))
            .child(chat_column_view(store, false))
            .child(render_support_inspector_col(store))
    }))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::state::LocalePreference;
    use chrono::Utc;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use oarchat_protocol::support::{
        SupportAgentDto, SupportConfigDto, SupportPageTrailItem, SupportRoutingMode,
        SupportWidgetPosition,
    };
    use oarchat_ui::ViewportProfile;

    fn fixture_support_config(ws_id: Uuid, agent_id: Uuid) -> SupportConfigDto {
        SupportConfigDto {
            workspace_id: ws_id,
            enabled: true,
            can_manage: true,
            is_agent: true,
            has_mentioned_sessions: false,
            my_duty_online: true,
            open_unread_count: 1,
            unassigned_count: 1,
            site_key: "oc_live_headless_demo".to_string(),
            brand_name: "Acme Live Support".to_string(),
            greeting: "Hello from Acme!".to_string(),
            response_hint: "Replies in 2 min".to_string(),
            position: SupportWidgetPosition::Right,
            require_prechat: true,
            custom_launcher: false,
            style_preset: "oarchat".to_string(),
            custom_css: crate::support_state::SupportClientState::preset_css("brand-emerald")
                .to_string(),
            allowed_domains: vec!["acme.example".to_string()],
            routing_mode: SupportRoutingMode::Pool,
            primary_agent_id: None,
            agents: vec![SupportAgentDto {
                user_id: agent_id,
                display_name: "Alice".to_string(),
                avatar_file_id: None,
                role: "owner".to_string(),
                title: Some("Lead".to_string()),
                duty_online: true,
                is_primary: false,
            }],
            has_hmac_secret: true,
            hmac_secret: Some("oc_sec_headless_secret_123456".to_string()),
        }
    }

    #[component]
    fn SupportSettings320Fixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("desktop_light"));
        store.set_locale_preference(LocalePreference::En);
        let vp = ViewportProfile {
            width: 320.0,
            is_touch: true,
            text_scale: 1.3,
            reduce_motion: true,
            ..ViewportProfile::default()
        };
        store.viewport.set(vp);
        let ws_id = store.active_workspace_id.get_untracked();
        let uid = store
            .current_user_id
            .get_untracked()
            .unwrap_or_else(Uuid::new_v4);
        store
            .support
            .apply_config(fixture_support_config(ws_id, uid), true);

        scroll().size_full().bounces(false).child(
            view()
                .p(px(12.0))
                .child(live_support_settings_section(store)),
        )
    }

    #[component]
    fn SupportWorkbenchFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("desktop_light"));
        store.set_locale_preference(LocalePreference::En);
        let ws_id = store.active_workspace_id.get_untracked();
        let uid = store
            .current_user_id
            .get_untracked()
            .unwrap_or_else(Uuid::new_v4);
        let sid = Uuid::new_v4();
        store
            .support
            .apply_config(fixture_support_config(ws_id, uid), true);
        store.support.sessions.set(vec![SupportSessionDto {
            id: sid,
            workspace_id: ws_id,
            visitor_name: "Visitor One".to_string(),
            visitor_email: "v1@acme.example".to_string(),
            verified: true,
            status: SupportSessionStatus::Open,
            assignee_id: None,
            unread_count: 1,
            visitor_online: true,
            current_page: "/pricing".to_string(),
            page_full: "https://acme.example/pricing".to_string(),
            referrer: "https://google.com".to_string(),
            device: "macOS Chrome".to_string(),
            location: "en-US".to_string(),
            tags: vec!["Enterprise".to_string()],
            page_trail: vec![SupportPageTrailItem {
                path: "/pricing".to_string(),
                time: "10:00".to_string(),
                current: true,
            }],
            last_message_preview: "Need SSO details".to_string(),
            last_message_at: Utc::now(),
            created_at: Utc::now(),
        }]);
        store.support.active_session_id.set(Some(sid));
        store.support.messages_by_session.update(|map| {
            map.insert(
                sid,
                vec![SupportMessageDto {
                    id: Uuid::new_v4(),
                    session_id: sid,
                    workspace_id: ws_id,
                    sender_kind: SupportSenderKind::Internal,
                    agent_user_id: Some(uid),
                    author_name: "Alice".to_string(),
                    body: "Line one @Bob check pricing\nLine two preserved".to_string(),
                    attachments: Vec::new(),
                    mentioned_user_ids: Vec::new(),
                    is_internal: true,
                    created_at: Utc::now(),
                }],
            );
        });
        support_pane_view(store)
    }

    #[test]
    fn split_line_mention_segments_preserves_exact_spaces_and_punctuation() {
        let segs = split_line_mention_segments("Hi  @Alice, please check  @Bob!");
        assert_eq!(
            segs,
            vec![
                ("Hi  ", false),
                ("@Alice", true),
                (", please check  ", false),
                ("@Bob!", true),
            ]
        );
    }

    #[test]
    fn support_settings_renders_cleanly_at_320px_and_130_percent_text_scale() {
        let mut cfg = EngineConfig::new(windowed_root::<SupportSettings320Fixture>());
        cfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut app = Headless::start(cfg).expect("start SupportSettings320Fixture");
        app.wait_for("text:Live Widget Preview")
            .expect("live widget preview card rendered at 320px / 130% scale");
        app.wait_for("text:Identity Verification Secret (HMAC-SHA256)")
            .expect("HMAC secret card rendered at 320px / 130% scale");
    }

    #[test]
    fn support_workbench_renders_unassigned_without_placeholder_leak_and_keeps_newlines() {
        let mut cfg = EngineConfig::new(windowed_root::<SupportWorkbenchFixture>());
        cfg.viewport = Size::new(Points(1200.0), Points(760.0));
        let mut app = Headless::start(cfg).expect("start SupportWorkbenchFixture");
        app.wait_for("text:Unassigned")
            .expect("unassigned session header shows Unassigned label");
        app.wait_for("text:@Bob")
            .expect("internal note mention badge rendered");
        app.wait_for("text:Line two preserved")
            .expect("internal note second line preserved after newline");
        let snapshot = app.screen().texts().join("\n");
        assert!(
            !snapshot.contains("{name}"),
            "unassigned header must never leak raw {{name}} placeholder, saw:\n{snapshot}"
        );
    }

    #[component]
    fn SupportWorkbenchMediumFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("desktop_light"));
        store.set_locale_preference(LocalePreference::En);
        store.viewport.set(ViewportProfile {
            width: 900.0,
            ..ViewportProfile::default()
        });
        let ws_id = store.active_workspace_id.get_untracked();
        let uid = store
            .current_user_id
            .get_untracked()
            .unwrap_or_else(Uuid::new_v4);
        let sid = Uuid::new_v4();
        store
            .support
            .apply_config(fixture_support_config(ws_id, uid), true);
        store.support.sessions.set(vec![SupportSessionDto {
            id: sid,
            workspace_id: ws_id,
            visitor_name: "Medium Visitor".to_string(),
            visitor_email: "m@acme.example".to_string(),
            verified: false,
            status: SupportSessionStatus::Open,
            assignee_id: None,
            unread_count: 0,
            visitor_online: true,
            current_page: "/docs".to_string(),
            page_full: "https://acme.example/docs".to_string(),
            referrer: String::new(),
            device: "macOS".to_string(),
            location: "en-US".to_string(),
            tags: Vec::new(),
            page_trail: Vec::new(),
            last_message_preview: "Hello from medium width".to_string(),
            last_message_at: Utc::now(),
            created_at: Utc::now(),
        }]);
        store.support.active_session_id.set(Some(sid));
        support_pane_view(store)
    }

    #[component]
    fn SupportMobileChat320Fixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("desktop_light"));
        store.set_locale_preference(LocalePreference::En);
        store.viewport.set(ViewportProfile {
            width: 320.0,
            is_touch: true,
            text_scale: 1.3,
            reduce_motion: true,
            ..ViewportProfile::default()
        });
        let ws_id = store.active_workspace_id.get_untracked();
        let uid = store
            .current_user_id
            .get_untracked()
            .unwrap_or_else(Uuid::new_v4);
        let sid = Uuid::new_v4();
        store
            .support
            .apply_config(fixture_support_config(ws_id, uid), true);
        store.support.sessions.set(vec![SupportSessionDto {
            id: sid,
            workspace_id: ws_id,
            visitor_name: "Very Long Mobile Visitor Name For Overflow Check".to_string(),
            visitor_email: "mobile@acme.example".to_string(),
            verified: true,
            status: SupportSessionStatus::Open,
            assignee_id: None,
            unread_count: 0,
            visitor_online: true,
            current_page: "/enterprise/pricing".to_string(),
            page_full: "https://acme.example/enterprise/pricing".to_string(),
            referrer: String::new(),
            device: "iOS".to_string(),
            location: "en-US".to_string(),
            tags: Vec::new(),
            page_trail: Vec::new(),
            last_message_preview: "Checking mobile layout".to_string(),
            last_message_at: Utc::now(),
            created_at: Utc::now(),
        }]);
        store.support.active_session_id.set(Some(sid));
        store.support.mobile_chat_open.set(true);
        support_pane_view(store)
    }

    #[test]
    fn support_workbench_medium_width_does_not_open_inspector_drawer_by_default() {
        let mut cfg = EngineConfig::new(windowed_root::<SupportWorkbenchMediumFixture>());
        cfg.viewport = Size::new(Points(900.0), Points(760.0));
        let mut app = Headless::start(cfg).expect("start SupportWorkbenchMediumFixture");
        app.wait_for("text:Medium Visitor")
            .expect("medium width workbench renders active visitor");
        let snapshot = app.screen().texts().join("\n");
        assert!(
            !snapshot.contains("Visitor Context"),
            "inspector drawer must default to closed on < 1180pt viewports, saw:\n{snapshot}"
        );
    }

    #[test]
    fn support_mobile_chat_renders_cleanly_at_320px_and_130_percent_text_scale() {
        let mut cfg = EngineConfig::new(windowed_root::<SupportMobileChat320Fixture>());
        cfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut app = Headless::start(cfg).expect("start SupportMobileChat320Fixture");
        app.wait_for("text:Very Long Mobile Visitor Name For Overflow Check")
            .expect("mobile chat renders header at 320px / 130% scale");
    }

    #[test]
    fn summarizes_raw_user_agents_and_preserves_concise_labels() {
        assert_eq!(
            summarize_user_agent(
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
            ),
            "macOS · Chrome 131"
        );
        assert_eq!(
            summarize_user_agent(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0.0.0 Safari/537.36 Edg/131.0.0.0"
            ),
            "Windows · Edge 131"
        );
        assert_eq!(
            summarize_user_agent(
                "Mozilla/5.0 (iPhone; CPU iPhone OS 18_2 like Mac OS X) AppleWebKit/605.1.15 Version/18.2 Mobile/15E148 Safari/604.1"
            ),
            "iOS · Safari 18"
        );
        assert_eq!(summarize_user_agent("macOS Chrome"), "macOS Chrome");
        assert_eq!(summarize_user_agent(""), "—");
    }

    #[test]
    fn collapses_consecutive_public_messages_within_five_minutes_only() {
        let sid = Uuid::new_v4();
        let ws = Uuid::new_v4();
        let base = chrono::TimeZone::with_ymd_and_hms(&Utc, 2026, 6, 15, 12, 0, 0).unwrap();
        let mk =
            |kind: SupportSenderKind, author: &str, agent: Option<Uuid>, internal: bool, dt| {
                SupportMessageDto {
                    id: Uuid::new_v4(),
                    session_id: sid,
                    workspace_id: ws,
                    sender_kind: kind,
                    agent_user_id: agent,
                    author_name: author.to_string(),
                    body: "hello".to_string(),
                    attachments: Vec::new(),
                    mentioned_user_ids: Vec::new(),
                    is_internal: internal,
                    created_at: dt,
                }
            };
        let v1 = mk(SupportSenderKind::Visitor, "alice", None, false, base);
        let v2 = mk(
            SupportSenderKind::Visitor,
            "alice",
            None,
            false,
            base + chrono::Duration::seconds(90),
        );
        let v3 = mk(
            SupportSenderKind::Visitor,
            "alice",
            None,
            false,
            base + chrono::Duration::seconds(360),
        );
        let note = mk(
            SupportSenderKind::Internal,
            "bob",
            Some(Uuid::new_v4()),
            true,
            base + chrono::Duration::seconds(100),
        );
        assert!(should_collapse_support_message(Some(&v1), &v2));
        assert!(!should_collapse_support_message(Some(&v1), &v3));
        assert!(!should_collapse_support_message(Some(&v1), &note));
        assert!(!should_collapse_support_message(Some(&note), &v2));
    }

    #[test]
    fn converts_utc_page_trail_hhmm_to_local_with_midnight_wrap() {
        assert_eq!(format_utc_hhmm_with_offset("08:37", 8 * 3600), "16:37");
        assert_eq!(format_utc_hhmm_with_offset("22:15", 8 * 3600), "06:15");
        assert_eq!(format_utc_hhmm_with_offset("01:10", -5 * 3600), "20:10");
        assert_eq!(format_utc_hhmm_with_offset("invalid", 8 * 3600), "invalid");
    }
}
