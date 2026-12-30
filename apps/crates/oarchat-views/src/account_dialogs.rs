//! 1:1 Flutter-aligned Account Settings dialogs & adaptive sheets for both
//! Desktop (`>= 600pt`) and Mobile/Compact (`< 600pt` / touch).

use crate::state::{ActiveOverlay as AO, ClientStore, DeviceSessionItem, reactive_avatar};
use crate::{live_api, live_api_ext as ext, media};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, NaiveTime, TimeZone, Utc};
use nsh_core::element::{ImageSrc, input};
use nsh_core::geometry::relative;
use nsh_core::prelude::*;
use oarchat_i18n::formatters::format_local_short_datetime;
use oarchat_theme::{
    PRESET_AVATARS, TideFontFamilies as F, TideRadius as R, TideTypography as T,
    preset_avatar_by_id,
};
use oarchat_ui::{
    BottomSheetSpec, OarChatButtonVariant as V, OarChatDialogBannerTone as BTone,
    OarChatDialogIconTone as ITone, OarChatScrollExt, SheetBadgeTone, SheetHeader, SheetRow,
    TideAdaptivePalette as P, TideIcon as I, ViewportProfile, enter_modal_sheet, fade_backdrop,
    oarchat_action_button, oarchat_bottom_sheet_overlay, oarchat_confirm_dialog,
    oarchat_dialog_banner, oarchat_dialog_esc_hint, oarchat_dialog_field, oarchat_rich_dialog,
    oarchat_rich_dialog_reactive, oarchat_tooltip, preset_avatar_svg_view, skeleton_pulse,
    tide_icon, ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
};

const QUICK_STATUS_EMOJIS: [&str; 6] = ["💤", "🌴", "🎧", "🍵", "🚫", "✨"];
const MAX_NAME_LEN: usize = 40;
const MAX_TITLE_LEN: usize = 32;
const MAX_STATUS_LEN: usize = 60;

fn center_v(v: View) -> View {
    v.items_center().justify_center()
}

fn txt(c: impl IntoReactive<SharedString>, sz: f32, col: AdaptiveColor) -> Text {
    text(c)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .text_color(col)
}

fn footer_pair(p: ViewportProfile, left: View, right: View) -> View {
    if p.is_compact_overlay() {
        ui_row(8.0)
            .w_full()
            .child(view().flex_1().min_w(px(0.0)).child(left))
            .child(view().flex_1().min_w(px(0.0)).child(right))
    } else {
        ui_row(8.0).child(left).child(right)
    }
}

#[allow(clippy::too_many_arguments)]
fn icon_text_field_with_ref(
    id: &str,
    sig: Signal<String>,
    placeholder: String,
    prefix_icon: Option<I>,
    p: ViewportProfile,
    masked: bool,
    mono: bool,
    input_ref: Option<ElementRef>,
    is_disabled: impl Fn() -> bool + Copy + 'static,
    has_error: impl Fn() -> bool + Copy + 'static,
    on_change_extra: impl Fn(&str) + 'static,
    on_submit: impl Fn() + 'static,
) -> View {
    let touch = p.is_touch || p.is_compact_overlay();
    let min_h = if touch { 44.0 } else { 40.0 };
    let mut inp = input()
        .test_id(id)
        .flex_1()
        .min_w(px(0.0))
        .value(move || sig.get())
        .placeholder(placeholder)
        .masked(masked)
        .disabled(is_disabled)
        .text_size(px(if touch {
            T::BODY_MOBILE
        } else {
            T::BODY_DESKTOP
        }))
        .text_color(P::ink())
        .on_change(move |v: &str| {
            sig.set(v.to_string());
            on_change_extra(v);
        });
    if masked {
        inp = inp
            .auto_correct(false)
            .on_submit(move |_: &str| on_submit());
    } else {
        let iref = input_ref.unwrap_or_else(element_ref);
        let composing = signal(false);
        let rk = iref;
        inp = inp
            .element_ref(&iref)
            .on_composition_change(move |c: &Composition| composing.set(c.composing))
            .on_submit(move |_: &str| {
                if !composing.get_untracked() {
                    rk.commit_composition();
                    composing.set(false);
                    on_submit();
                }
            });
    }
    if mono {
        inp = inp.font_family(F::MONO);
    }
    let mut box_v = ui_row(8.0)
        .w_full()
        .min_h(px(min_h))
        .px(px(12.0))
        .rounded(px(if touch { R::MD } else { R::SM }))
        .bg(P::surface())
        .border_1()
        .border_color(move || {
            if has_error() {
                P::red()
            } else {
                P::line_strong()
            }
        })
        .opacity(move || if is_disabled() { 0.6_f32 } else { 1.0_f32 })
        .transition()
        .focus_within(|s| s.border_color(P::accent()));
    if let Some(ic) = prefix_icon {
        box_v = box_v.child(view().flex_shrink_0().child(tide_icon(ic, 15.0, P::ink3())));
    }
    box_v.child(inp)
}

#[allow(clippy::too_many_arguments)]
fn icon_text_field(
    id: &str,
    sig: Signal<String>,
    placeholder: String,
    prefix_icon: Option<I>,
    p: ViewportProfile,
    masked: bool,
    mono: bool,
    is_disabled: impl Fn() -> bool + Copy + 'static,
    has_error: impl Fn() -> bool + Copy + 'static,
    on_change_extra: impl Fn(&str) + 'static,
    on_submit: impl Fn() + 'static,
) -> View {
    icon_text_field_with_ref(
        id,
        sig,
        placeholder,
        prefix_icon,
        p,
        masked,
        mono,
        None,
        is_disabled,
        has_error,
        on_change_extra,
        on_submit,
    )
}

// ============================================================================
// 1. Edit Display Name Dialog (`_NameDialog`)
// ============================================================================

pub fn overlay_edit_profile_name(s: ClientStore, p: ViewportProfile) -> View {
    let compact = p.is_compact_overlay();
    let name_ref = element_ref();
    let on_close = move || {
        if !s.profile_edit_busy.get_untracked() {
            s.profile_edit_error.set(None);
            s.overlay.set(None);
        }
    };
    let on_save = move || {
        if !s.profile_edit_busy.get_untracked() {
            name_ref.commit_composition();
            live_api::update_live_display_name(s, s.profile_edit_input.get_untracked());
        }
    };
    let counter = dynamic(move || {
        let len = s.profile_edit_input.with(|v| v.chars().count());
        let col = if len > MAX_NAME_LEN {
            P::red()
        } else {
            P::ink3()
        };
        txt(format!("{len} / {MAX_NAME_LEN}"), T::MICRO, col).tabular_nums()
    });
    let field = oarchat_dialog_field(
        s.t("settingsAccountDisplayName"),
        Some(counter),
        icon_text_field_with_ref(
            "profile-name-input",
            s.profile_edit_input,
            s.tr("settingsAccountDisplayName"),
            Some(I::User),
            p,
            false,
            false,
            Some(name_ref),
            move || s.profile_edit_busy.get(),
            move || s.profile_edit_error.with(Option::is_some),
            move |_| {
                if s.profile_edit_error.with_untracked(Option::is_some) {
                    s.profile_edit_error.set(None);
                }
            },
            on_save,
        ),
    );
    let err_slot = dynamic(move || {
        s.profile_edit_error.get().map_or_else(view, |msg| {
            view().w_full().pt(px(12.0)).child(oarchat_dialog_banner(
                "profile-name-error",
                msg,
                BTone::Error,
            ))
        })
    });
    let body = ui_col(0.0).w_full().child(field).child(err_slot);
    let footer = dynamic(move || {
        let busy = s.profile_edit_busy.get();
        let cancel_b = oarchat_action_button(
            "profile-name-cancel",
            None,
            s.t("cancel"),
            V::Secondary,
            p,
            !busy,
            compact,
            false,
            on_close,
        );
        let save_b = oarchat_action_button(
            "profile-name-save",
            None,
            s.t("save"),
            V::Primary,
            p,
            !busy,
            compact,
            false,
            on_save,
        );
        footer_pair(p, cancel_b, save_b)
    });
    oarchat_rich_dialog_reactive(
        "dialog-edit-profile-name",
        Some((I::Badge, ITone::Neutral)),
        s.t("settingsAccountEditName"),
        None,
        420.0,
        p,
        move || !s.profile_edit_busy.get(),
        on_close,
        body,
        None,
        footer,
    )
}

// ============================================================================
// 2. Edit Job Title Dialog (`_TitleDialog`)
// ============================================================================

pub fn overlay_edit_profile_title(s: ClientStore, p: ViewportProfile) -> View {
    let has_existing = s.normalized_user_title_untracked().is_some();
    let compact = p.is_compact_overlay();
    let title_ref = element_ref();
    let on_close = move || {
        if !s.profile_edit_busy.get_untracked() {
            s.profile_edit_error.set(None);
            s.overlay.set(None);
        }
    };
    let on_save = move || {
        if !s.profile_edit_busy.get_untracked() {
            title_ref.commit_composition();
            live_api::update_live_title(s, s.profile_edit_input.get_untracked());
        }
    };
    let on_clear = move || {
        if !s.profile_edit_busy.get_untracked() {
            live_api::update_live_title(s, String::new());
        }
    };
    let counter = dynamic(move || {
        let len = s
            .profile_edit_input
            .with(|v| live_api::normalize_profile_title(v).chars().count());
        let col = if len > MAX_TITLE_LEN {
            P::red()
        } else {
            P::ink3()
        };
        txt(format!("{len} / {MAX_TITLE_LEN}"), T::MICRO, col).tabular_nums()
    });
    let field = oarchat_dialog_field(
        s.t("settingsAccountTitleLabel"),
        Some(counter),
        icon_text_field_with_ref(
            "profile-title-input",
            s.profile_edit_input,
            s.tr("settingsAccountTitleHint"),
            Some(I::Badge),
            p,
            false,
            false,
            Some(title_ref),
            move || s.profile_edit_busy.get(),
            move || s.profile_edit_error.with(Option::is_some),
            move |_| {
                if s.profile_edit_error.with_untracked(Option::is_some) {
                    s.profile_edit_error.set(None);
                }
            },
            on_save,
        ),
    );
    let err_slot = dynamic(move || {
        s.profile_edit_error.get().map_or_else(view, |msg| {
            view().w_full().pt(px(12.0)).child(oarchat_dialog_banner(
                "profile-title-error",
                msg,
                BTone::Error,
            ))
        })
    });
    let body = ui_col(0.0).w_full().child(field).child(err_slot);
    let sub = Some(
        txt(s.t("settingsAccountTitleSubtitle"), 12.0, P::ink3())
            .line_height(px(18.0))
            .into_element(),
    );
    let lead = has_existing.then(|| {
        dynamic(move || {
            let busy = s.profile_edit_busy.get();
            oarchat_action_button(
                "profile-title-clear",
                None,
                s.t("settingsAccountTitleClear"),
                V::Ghost,
                p,
                !busy,
                compact,
                false,
                on_clear,
            )
        })
    });
    let footer = dynamic(move || {
        let busy = s.profile_edit_busy.get();
        let cancel_b = oarchat_action_button(
            "profile-title-cancel",
            None,
            s.t("cancel"),
            V::Secondary,
            p,
            !busy,
            compact,
            false,
            on_close,
        );
        let save_b = oarchat_action_button(
            "profile-title-save",
            None,
            s.t("save"),
            V::Primary,
            p,
            !busy,
            compact,
            false,
            on_save,
        );
        footer_pair(p, cancel_b, save_b)
    });
    oarchat_rich_dialog_reactive(
        "dialog-edit-profile-title",
        Some((I::Badge, ITone::Neutral)),
        s.t("settingsAccountTitleEdit"),
        sub,
        420.0,
        p,
        move || !s.profile_edit_busy.get(),
        on_close,
        body,
        lead,
        footer,
    )
}

// ============================================================================
// 3. Adaptive Custom Status Editor (Desktop Dialog + Mobile Bottom Sheet)
// ============================================================================

fn compute_status_expiry(key: &str, existing: Option<DateTime<Utc>>) -> Option<DateTime<Utc>> {
    let now_utc = Utc::now();
    match key {
        "keep" => existing.filter(|e| *e > now_utc),
        "30m" => Some(now_utc + ChronoDuration::minutes(30)),
        "1h" => Some(now_utc + ChronoDuration::hours(1)),
        "today" => {
            let local_now = Local::now();
            let tomorrow = local_now.date_naive() + ChronoDuration::days(1);
            let naive_dt = tomorrow.and_time(NaiveTime::MIN);
            Local
                .from_local_datetime(&naive_dt)
                .earliest()
                .map(|dt| dt.with_timezone(&Utc))
                .or_else(|| Some(now_utc + ChronoDuration::hours(12)))
        }
        "week" => {
            let local_now = Local::now();
            let days_to_sunday = (7 - local_now.weekday().number_from_monday()) as i64;
            let end_time = NaiveTime::from_hms_opt(23, 59, 59).unwrap_or(NaiveTime::MIN);
            let target_day = local_now.date_naive() + ChronoDuration::days(days_to_sunday);
            let candidate = Local
                .from_local_datetime(&target_day.and_time(end_time))
                .earliest()
                .map(|dt| dt.with_timezone(&Utc));
            match candidate {
                Some(dt) if dt > now_utc => Some(dt),
                _ => {
                    let next_week = local_now.date_naive() + ChronoDuration::days(7);
                    Local
                        .from_local_datetime(&next_week.and_time(end_time))
                        .earliest()
                        .map(|dt| dt.with_timezone(&Utc))
                        .or_else(|| Some(now_utc + ChronoDuration::days(7)))
                }
            }
        }
        _ => None,
    }
}

fn status_expiry_preview_label(
    s: ClientStore,
    key: &str,
    existing: Option<DateTime<Utc>>,
) -> String {
    let locale = s.locale.get();
    match key {
        "keep" => match existing {
            Some(dt) => s.tr_args(
                "settingsAccountStatusClearAt",
                &[("time", &format_local_short_datetime(locale, dt))],
            ),
            None => s.tr("settingsAccountStatusNoExpiry"),
        },
        "30m" => s.tr_args(
            "settingsAccountStatusClearAfter",
            &[("duration", s.t("settingsAccountStatus30m"))],
        ),
        "1h" => s.tr_args(
            "settingsAccountStatusClearAfter",
            &[("duration", s.t("settingsAccountStatus1h"))],
        ),
        "today" => s.tr("settingsAccountStatusClearToday"),
        "week" => s.tr("settingsAccountStatusClearThisWeek"),
        _ => s.tr("settingsAccountStatusNoExpiry"),
    }
}

fn status_preview_subtitle(
    s: ClientStore,
    em: &str,
    tx: &str,
    expiry_key: &str,
    existing: Option<DateTime<Utc>>,
) -> String {
    let (e, t) = (em.trim(), tx.trim());
    if e.is_empty() && t.is_empty() {
        return s.tr("settingsAccountStatusSubtitleDefault");
    }
    let part = match (e.is_empty(), t.is_empty()) {
        (false, false) => format!("{e} {t}"),
        (false, true) => e.to_string(),
        _ => t.to_string(),
    };
    let exp = status_expiry_preview_label(s, expiry_key, existing);
    format!("{part} · {exp}")
}

pub fn overlay_custom_status(s: ClientStore, p: ViewportProfile) -> View {
    // Support direct `store.overlay.set(Some(AO::CustomStatusSheet))` (e.g. headless fixtures)
    // as well as `store.open_custom_status_editor()` and round-trips through `EmojiPicker`.
    if s.status_draft_expiry_key.with_untracked(String::is_empty) {
        let active = s.active_user_status_untracked();
        batch(|| match active {
            Some((em, tx, exp)) => {
                s.status_draft_emoji.set(em);
                s.status_draft_text.set(tx);
                s.status_draft_existing_expiry.set(exp);
                s.status_draft_expiry_key.set(if exp.is_some() {
                    "keep".into()
                } else {
                    "never".into()
                });
            }
            None => {
                s.status_draft_emoji.set(String::new());
                s.status_draft_text.set(String::new());
                s.status_draft_existing_expiry.set(None);
                s.status_draft_expiry_key.set("never".into());
            }
        });
    }

    let mobile = p.is_compact_overlay();
    let touch = p.is_touch || mobile;
    let has_current = s.active_user_status_untracked().is_some();
    let existing_exp = s.status_draft_existing_expiry.get_untracked();
    let locale = s.locale.get_untracked();
    let emoji_lead_ref = element_ref();
    let more_btn_ref = element_ref();
    let status_input_ref = element_ref();
    let status_composing = signal(false);
    let emoji_anchor_slot: Signal<u8> = signal(0);

    let on_close = move || {
        if !s.status_editor_busy.get_untracked() {
            emoji_anchor_slot.set(0);
            s.close_overlay();
        }
    };
    let on_save = move || {
        if s.status_editor_busy.get_untracked() {
            return;
        }
        status_input_ref.commit_composition();
        status_composing.set(false);
        let em = s.status_draft_emoji.get_untracked();
        let tx = s.status_draft_text.get_untracked();
        let key = s.status_draft_expiry_key.get_untracked();
        let ex = s.status_draft_existing_expiry.get_untracked();
        let exp = compute_status_expiry(&key, ex);
        ext::save_custom_status(s, em, tx, exp);
    };
    let on_clear = move || {
        if s.status_editor_busy.get_untracked() {
            return;
        }
        ext::save_custom_status(s, String::new(), String::new(), None);
    };
    let open_emoji_picker = move |slot: u8| {
        if s.status_editor_busy.get_untracked() {
            return;
        }
        if mobile {
            batch(|| {
                s.emoji_search_query.set(String::new());
                s.emoji_picker_for_status.set(true);
                s.overlay.set(Some(AO::EmojiPicker));
            });
        } else if s.emoji_picker_for_status.get_untracked()
            && emoji_anchor_slot.get_untracked() == slot
        {
            batch(|| {
                s.emoji_picker_for_status.set(false);
                s.emoji_search_query.set(String::new());
                emoji_anchor_slot.set(0);
            });
        } else {
            batch(|| {
                s.emoji_search_query.set(String::new());
                emoji_anchor_slot.set(slot);
                s.emoji_picker_for_status.set(true);
            });
        }
    };
    let open_input_emoji = move || open_emoji_picker(1);
    let open_more_emoji = move || open_emoji_picker(2);

    // Form Body (shared 100% Desktop + Mobile)
    let counter = dynamic(move || {
        let len = s.status_draft_text.with(|t| t.chars().count());
        let col = if len > MAX_STATUS_LEN {
            P::red()
        } else {
            P::ink3()
        };
        txt(
            format!("{len} / {MAX_STATUS_LEN}"),
            T::scaled(T::MICRO, p.text_scale),
            col,
        )
        .line_height(px(T::scaled_line_height(15.0, p.text_scale)))
        .test_id("account-status-counter")
        .tabular_nums()
    });
    let clear_btn_sz = if touch { 44.0 } else { 32.0 };
    let emoji_lead = center_v(
        ui_pressable("account-status-input-emoji", open_input_emoji)
            .element_ref(&emoji_lead_ref)
            .flex_shrink_0()
            .w(px(clear_btn_sz))
            .h(px(clear_btn_sz))
            .rounded(px(R::SM))
            .opacity(move || {
                if s.status_editor_busy.get() {
                    0.55_f32
                } else {
                    1.0_f32
                }
            }),
    )
    .tooltip(oarchat_tooltip(s.t("settingsAccountStatusChooseEmoji")))
    .child(center_v(
        view()
            .w(px(32.0))
            .h(px(32.0))
            .rounded(px(R::SM))
            .bg(P::status_badge_bg())
            .border_1()
            .border_color(P::line())
            .hover(|st| st.bg(P::well()))
            .child(dynamic(move || {
                let em = s.status_draft_emoji.get();
                if em.trim().is_empty() {
                    tide_icon(I::Smile, 16.0, P::ink3())
                } else {
                    view().child(text(em).text_size(px(18.0)).line_height(px(20.0)))
                }
            })),
    ));
    let txt_inp = input()
        .element_ref(&status_input_ref)
        .test_id("custom-status-input")
        .flex_1()
        .min_w(px(0.0))
        .bg(P::transparent())
        .value(move || s.status_draft_text.get())
        .placeholder(s.tr("settingsAccountStatusHint"))
        .disabled(move || s.status_editor_busy.get())
        .text_size(px(T::scaled(
            if touch {
                T::BODY_MOBILE
            } else {
                T::BODY_DESKTOP
            },
            p.text_scale,
        )))
        .text_color(move || {
            if s.status_editor_busy.get() {
                P::ink3()
            } else {
                P::ink()
            }
        })
        .on_composition_change(move |c: &Composition| status_composing.set(c.composing))
        .on_change(move |v: &str| {
            s.status_draft_text.set(v.to_string());
            if s.status_editor_error.with_untracked(Option::is_some) {
                s.status_editor_error.set(None);
            }
        })
        .on_submit(move |_: &str| {
            if !status_composing.get_untracked() {
                on_save();
            }
        });
    let clear_draft = when(
        move || {
            !s.status_editor_busy.get()
                && (!s.status_draft_text.with(String::is_empty)
                    || !s.status_draft_emoji.with(String::is_empty))
        },
        move || {
            center_v(
                ui_pressable("account-status-input-clear", move || {
                    batch(|| {
                        s.status_draft_text.set(String::new());
                        s.status_draft_emoji.set(String::new());
                        s.status_editor_error.set(None);
                    });
                })
                .flex_shrink_0()
                .w(px(clear_btn_sz))
                .h(px(clear_btn_sz))
                .rounded(px(R::SM)),
            )
            .tooltip(oarchat_tooltip(s.t("close")))
            .child(center_v(
                view()
                    .w(px(18.0))
                    .h(px(18.0))
                    .rounded(px(R::FULL))
                    .bg(P::ink4())
                    .child(tide_icon(I::Close, 11.0, P::surface())),
            ))
        },
    );
    let input_wrap = ui_row(6.0)
        .w_full()
        .min_h(px(if touch { 48.0 } else { 44.0 }))
        .pl(px(if touch { 4.0 } else { 6.0 }))
        .pr(px(if touch { 4.0 } else { 8.0 }))
        .rounded(px(R::MD))
        .bg(move || {
            if s.status_editor_busy.get() {
                P::subtle()
            } else {
                P::surface()
            }
        })
        .border_1()
        .border_color(move || {
            if s.status_editor_error.with(Option::is_some) {
                P::red()
            } else {
                P::line_strong()
            }
        })
        .transition()
        .focus_within(|st| st.border_color(P::accent()))
        .child(emoji_lead)
        .child(txt_inp)
        .child(clear_draft);
    let status_field =
        oarchat_dialog_field(s.t("settingsAccountStatusLabel"), Some(counter), input_wrap);

    // Single-row quick emoji bar (ceramic selection border, never solid dark fill!)
    let tile_h = if touch { 44.0 } else { 40.0 };
    let emoji_gap = if touch { 6.0 } else { 8.0 };
    let emoji_bar = dynamic(move || {
        let cur_em = s.status_draft_emoji.get();
        let busy = s.status_editor_busy.get();
        let vp_w = s.viewport.get().width;
        let has_custom = !cur_em.is_empty() && !QUICK_STATUS_EMOJIS.contains(&cur_em.as_str());
        let item_count = QUICK_STATUS_EMOJIS.len() + 1 + usize::from(has_custom);
        let avail_w = if mobile {
            (vp_w - 32.0).max(0.0)
        } else {
            ((vp_w - 40.0).min(468.0) - 40.0).max(0.0)
        };
        let needed_w =
            item_count as f32 * tile_h + (item_count.saturating_sub(1) as f32) * emoji_gap;
        let scroll_emoji_bar = avail_w < needed_w;

        let mk_tile = |tid: String, glyph: String| {
            let sel = cur_em == glyph;
            let g2 = glyph.clone();
            let mut btn = if busy {
                view()
                    .test_id(&tid)
                    .role(AccessibilityRole::Button)
                    .opacity(0.6)
            } else {
                ui_pressable(&tid, move || {
                    if s.status_editor_busy.get_untracked() {
                        return;
                    }
                    let next = if s.status_draft_emoji.get_untracked() == g2 {
                        String::new()
                    } else {
                        g2.clone()
                    };
                    s.status_draft_emoji.set(next);
                    s.status_editor_error.set(None);
                })
                .hover(move |st| {
                    st.bg(if sel {
                        P::selection_card_bg()
                    } else {
                        P::subtle()
                    })
                })
            }
            .h(px(tile_h))
            .rounded(px(R::MD))
            .bg(if sel {
                P::selection_card_bg()
            } else {
                P::status_tile_bg()
            })
            .items_center()
            .justify_center()
            .child(
                text(glyph)
                    .text_size(px(if touch { 21.0 } else { 18.0 }))
                    .line_height(px(if touch { 23.0 } else { 20.0 })),
            );
            btn = if sel {
                btn.border(px(1.5))
                    .border_color(P::selection_border())
                    .shadow_xs()
            } else {
                btn.border_1().border_color(P::status_tile_border())
            };
            if scroll_emoji_bar {
                btn.flex_shrink_0().w(px(tile_h))
            } else {
                btn.flex_1().min_w(px(0.0))
            }
        };
        let mut row = ui_row(emoji_gap);
        if !scroll_emoji_bar {
            row = row.w_full();
        }
        if has_custom {
            row = row.child(mk_tile(
                "account-status-emoji-custom".into(),
                cur_em.clone(),
            ));
        }
        for (idx, glyph) in QUICK_STATUS_EMOJIS.iter().enumerate() {
            row = row.child(mk_tile(
                format!("account-status-emoji-{}", idx + 1),
                (*glyph).to_string(),
            ));
        }
        let mut more_btn = center_v(if busy {
            view()
                .test_id("account-status-emoji-more")
                .role(AccessibilityRole::Button)
                .opacity(0.6)
        } else {
            ui_pressable("account-status-emoji-more", open_more_emoji).hover(|st| st.bg(P::well()))
        })
        .element_ref(&more_btn_ref)
        .h(px(tile_h))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .tooltip(oarchat_tooltip(s.t("settingsAccountStatusMoreEmojis")))
        .child(tide_icon(
            I::Plus,
            if touch { 18.0 } else { 16.0 },
            if busy { P::ink4() } else { P::ink2() },
        ));
        more_btn = if scroll_emoji_bar {
            more_btn.flex_shrink_0().w(px(tile_h))
        } else {
            more_btn.flex_1().min_w(px(0.0))
        };
        row = row.child(more_btn);
        if scroll_emoji_bar {
            view().w_full().h(px(tile_h)).child(
                scroll()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .w_full()
                    .child(row),
            )
        } else {
            row
        }
    });

    // 2x2 Quick Presets Grid
    let presets = [
        (
            "🎧",
            "settingsAccountStatusPresetFocus",
            "1h",
            "settingsAccountStatus1h",
        ),
        (
            "📅",
            "settingsAccountStatusPresetMeeting",
            "1h",
            "settingsAccountStatus1h",
        ),
        (
            "🍵",
            "settingsAccountStatusPresetBreak",
            "30m",
            "settingsAccountStatus30m",
        ),
        (
            "🌴",
            "settingsAccountStatusPresetVacation",
            "today",
            "settingsAccountStatusToday",
        ),
    ];
    let presets_grid = dynamic(move || {
        let cur_em = s.status_draft_emoji.get();
        let cur_tx = s.status_draft_text.with(|t| t.trim().to_string());
        let busy = s.status_editor_busy.get();
        let mk_card = |idx: usize,
                       (em, lbl_k, exp_k, exp_lbl_k): (
            &'static str,
            &'static str,
            &'static str,
            &'static str,
        )| {
            let lbl = s.tr(lbl_k);
            let exp_lbl = s.tr(exp_lbl_k);
            let sel = cur_em == em && cur_tx == lbl;
            let lbl_set = lbl.clone();
            let tid = format!("account-status-preset-{idx}");
            let mut card = if busy {
                view()
                    .test_id(&tid)
                    .role(AccessibilityRole::Button)
                    .opacity(0.6)
            } else {
                ui_pressable(&tid, move || {
                    if s.status_editor_busy.get_untracked() {
                        return;
                    }
                    batch(|| {
                        s.status_draft_emoji.set(em.to_string());
                        s.status_draft_text.set(lbl_set.clone());
                        s.status_draft_expiry_key.set(exp_k.to_string());
                        s.status_editor_error.set(None);
                    });
                })
                .hover(move |st| {
                    st.bg(if sel {
                        P::selection_card_bg()
                    } else {
                        P::well()
                    })
                })
            }
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(if touch { 52.0 } else { 46.0 }))
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(R::MD))
            .bg(if sel {
                P::selection_card_bg()
            } else {
                P::subtle()
            })
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(
                view().flex_shrink_0().child(
                    text(em)
                        .text_size(px(if touch { 20.0 } else { 18.0 }))
                        .line_height(px(if touch { 22.0 } else { 20.0 })),
                ),
            )
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        ui_txt(
                            lbl,
                            T::scaled(13.0, p.text_scale),
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        )
                        .line_height(px(T::scaled_line_height(
                            if touch { 17.0 } else { 16.5 },
                            p.text_scale,
                        )))
                        .truncate(),
                    )
                    .child(
                        txt(exp_lbl, T::scaled(11.0, p.text_scale), P::ink3())
                            .line_height(px(T::scaled_line_height(14.0, p.text_scale)))
                            .truncate(),
                    ),
            );
            card = if sel {
                card.border(px(1.5))
                    .border_color(P::selection_border())
                    .shadow_xs()
            } else {
                card.border_1().border_color(P::line())
            };
            card
        };
        let r1 = ui_row(8.0)
            .w_full()
            .child(mk_card(0, presets[0]))
            .child(mk_card(1, presets[1]));
        let r2 = ui_row(8.0)
            .w_full()
            .child(mk_card(2, presets[2]))
            .child(mk_card(3, presets[3]));
        ui_col(8.0).w_full().child(r1).child(r2)
    });
    let presets_field =
        oarchat_dialog_field(s.t("settingsAccountStatusQuickPresets"), None, presets_grid);

    // Expiry pills (Quiet Precision v5.0: ceramic surface + 1.5px selection_border when selected, leaving Save as sole primary CTA; >= 44pt touch target on mobile)
    let mut expiry_opts: Vec<(&'static str, String)> = Vec::new();
    if let Some(ex) = existing_exp {
        expiry_opts.push(("keep", format_local_short_datetime(locale, ex)));
    }
    expiry_opts.push(("never", s.tr("settingsAccountStatusNoExpiry")));
    expiry_opts.push(("30m", s.tr("settingsAccountStatus30m")));
    expiry_opts.push(("1h", s.tr("settingsAccountStatus1h")));
    expiry_opts.push(("today", s.tr("settingsAccountStatusToday")));
    expiry_opts.push(("week", s.tr("settingsAccountStatusThisWeek")));
    let expiry_pills = dynamic(move || {
        let cur = s.status_draft_expiry_key.get();
        let busy = s.status_editor_busy.get();
        let mut wrap = view()
            .test_id("account-status-expiry")
            .w_full()
            .flex_row()
            .flex_wrap()
            .gap_x(px(8.0))
            .gap_y(px(if touch { 4.0 } else { 8.0 }));
        for (val, lbl) in &expiry_opts {
            let sel = cur == *val;
            let v_set = *val;
            let tid = format!("account-status-expiry-{val}");
            let pill_fs = T::scaled(if touch { 13.0 } else { 12.0 }, p.text_scale);
            let pill_lh = T::scaled_line_height(if touch { 16.0 } else { 15.0 }, p.text_scale);
            let pill_base = view()
                .min_h(px(32.0))
                .px(px(if touch { 14.0 } else { 12.0 }))
                .py(px(6.0))
                .rounded(px(R::FULL))
                .bg(if sel {
                    P::surface()
                } else {
                    P::expiry_pill_bg()
                });
            let pill_base = if sel {
                pill_base
                    .border(px(1.5))
                    .border_color(P::selection_border())
                    .shadow_2xs()
            } else {
                pill_base.border_1().border_color(P::line_strong())
            };
            let pill_visual = center_v(
                pill_base.child(
                    ui_txt(
                        lbl.clone(),
                        pill_fs,
                        if sel {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        if sel { P::ink() } else { P::ink2() },
                    )
                    .line_height(px(pill_lh)),
                ),
            );
            let btn = if touch {
                let target = if busy {
                    view()
                        .test_id(&tid)
                        .role(AccessibilityRole::Button)
                        .opacity(0.6)
                } else {
                    ui_pressable(&tid, move || {
                        if !s.status_editor_busy.get_untracked() {
                            s.status_draft_expiry_key.set(v_set.to_string());
                        }
                    })
                };
                center_v(target.min_h(px(44.0)).min_w(px(44.0)).rounded(px(R::FULL)))
                    .child(pill_visual)
            } else {
                let pill_btn = if busy {
                    view()
                        .test_id(&tid)
                        .role(AccessibilityRole::Button)
                        .opacity(0.6)
                } else {
                    ui_pressable(&tid, move || {
                        if !s.status_editor_busy.get_untracked() {
                            s.status_draft_expiry_key.set(v_set.to_string());
                        }
                    })
                    .hover(move |st| st.bg(if sel { P::surface() } else { P::subtle() }))
                };
                let pill_btn = pill_btn
                    .min_h(px(32.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(if sel {
                        P::surface()
                    } else {
                        P::expiry_pill_bg()
                    });
                let pill_btn = if sel {
                    pill_btn
                        .border(px(1.5))
                        .border_color(P::selection_border())
                        .shadow_2xs()
                } else {
                    pill_btn.border_1().border_color(P::line_strong())
                };
                center_v(pill_btn).child(
                    ui_txt(
                        lbl.clone(),
                        pill_fs,
                        if sel {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        if sel { P::ink() } else { P::ink2() },
                    )
                    .line_height(px(pill_lh)),
                )
            };
            wrap = wrap.child(btn);
        }
        wrap
    });
    let expiry_field = oarchat_dialog_field(s.t("settingsAccountStatusExpiry"), None, expiry_pills);

    let status_err = dynamic(move || {
        s.status_editor_error.get().map_or_else(view, |msg| {
            view().w_full().pt(px(12.0)).child(oarchat_dialog_banner(
                "account-status-error",
                msg,
                BTone::Error,
            ))
        })
    });
    let form_body = ui_col(0.0)
        .w_full()
        .child(ui_col(10.0).w_full().child(status_field).child(emoji_bar))
        .child(view().w_full().pt(px(16.0)).child(presets_field))
        .child(view().w_full().pt(px(16.0)).child(expiry_field))
        .child(status_err);

    let preview_fs = T::scaled(if mobile { 12.5 } else { 12.0 }, p.text_scale);
    let preview_lh = T::scaled_line_height(if mobile { 17.0 } else { 17.5 }, p.text_scale);
    let live_preview = dynamic(move || {
        let em = s.status_draft_emoji.get();
        let tx = s.status_draft_text.get();
        let ek = s.status_draft_expiry_key.get();
        let ex = s.status_draft_existing_expiry.get();
        txt(
            status_preview_subtitle(s, &em, &tx, &ek, ex),
            preview_fs,
            P::ink3(),
        )
        .test_id("account-status-preview")
        .line_height(px(preview_lh))
        .truncate()
    });

    if mobile {
        let touch_p = ViewportProfile {
            is_touch: true,
            ..p
        };
        // Native docked bottom sheet on compact/mobile viewports
        let grabber = view()
            .flex_shrink_0()
            .w_full()
            .pt(px(10.0))
            .pb(px(8.0))
            .items_center()
            .justify_center()
            .child(
                view()
                    .w(px(36.0))
                    .h(px(4.0))
                    .rounded(px(R::FULL))
                    .bg(P::line_strong()),
            );
        let hdr_badge = center_v(
            view()
                .test_id("account-status-header-badge")
                .flex_shrink_0()
                .w(px(40.0))
                .h(px(40.0))
                .rounded(px(R::MD))
                .bg(P::status_badge_bg())
                .border_1()
                .border_color(P::line())
                .child(dynamic(move || {
                    let em = s.status_draft_emoji.get();
                    if em.trim().is_empty() {
                        tide_icon(I::Smile, 20.0, P::ink())
                    } else {
                        view().child(text(em).text_size(px(21.0)).line_height(px(23.0)))
                    }
                })),
        );
        let title_col = ui_col(2.0)
            .flex_1()
            .min_w(px(0.0))
            .child(
                ui_txt(
                    s.t("settingsAccountStatusSet"),
                    T::scaled(17.0, p.text_scale),
                    FontWeight::BOLD,
                    P::ink(),
                )
                .line_height(px(T::scaled_line_height(22.0, p.text_scale)))
                .truncate(),
            )
            .child(live_preview);
        let mut hdr = ui_row(12.0)
            .test_id("sheet-custom-status-header")
            .flex_shrink_0()
            .w_full()
            .px(px(16.0))
            .pt(px(2.0))
            .pb(px(12.0))
            .child(hdr_badge)
            .child(title_col);
        if has_current {
            let clr_btn = view().flex_shrink_0().child(dynamic(move || {
                let busy = s.status_editor_busy.get();
                let btn = if busy {
                    view()
                        .test_id("custom-status-clear")
                        .role(AccessibilityRole::Button)
                        .opacity(0.45)
                } else {
                    ui_pressable("custom-status-clear", on_clear).hover(|st| st.bg(P::red_soft()))
                };
                center_v(btn.min_h(px(44.0)).px(px(8.0)).rounded(px(R::SM))).child(
                    ui_txt(
                        s.t("settingsAccountStatusClear"),
                        T::scaled(13.0, p.text_scale),
                        FontWeight::MEDIUM,
                        P::red(),
                    )
                    .line_height(px(T::scaled_line_height(18.0, p.text_scale))),
                )
            }));
            hdr = hdr.child(clr_btn);
        }
        let win_h = untracked(window).height.0;
        let short_landscape = win_h > 0.0 && win_h <= 500.0;
        let body_inner = view()
            .w_full()
            .px(px(16.0))
            .pt(px(4.0))
            .pb(px(12.0))
            .child(form_body);
        let ft = view()
            .test_id("sheet-custom-status-footer")
            .flex_shrink_0()
            .w_full()
            .child(dynamic(move || {
                let busy = s.status_editor_busy.get();
                let cancel_b = oarchat_action_button(
                    "custom-status-cancel",
                    None,
                    s.t("cancel"),
                    V::Soft,
                    touch_p,
                    !busy,
                    true,
                    false,
                    on_close,
                );
                let save_b = oarchat_action_button(
                    "custom-status-save",
                    None,
                    s.t("save"),
                    V::Primary,
                    touch_p,
                    !busy,
                    true,
                    false,
                    on_save,
                );
                ui_row(12.0)
                    .w_full()
                    .px(px(16.0))
                    .pt(px(8.0))
                    .pb(move || {
                        let kb = keyboard_height().0.max(0.0);
                        let sb = s.viewport_chrome_memo.get().safe_bottom.max(0.0);
                        px(if kb > 0.0 { 10.0 } else { 14.0 + sb })
                    })
                    .child(view().flex_1().min_w(px(0.0)).child(cancel_b))
                    .child(view().flex_1().min_w(px(0.0)).child(save_b))
            }));
        let sheet = view()
            .test_id("sheet-custom-status")
            .relative()
            .w_full()
            .max_h(relative(if short_landscape { 1.0 } else { 0.88 }))
            .rounded_tl(px(24.0))
            .rounded_tr(px(24.0))
            .bg(P::menu_surface())
            .border_t_1()
            .border_color(P::menu_border())
            .shadow_lg()
            .overflow_hidden()
            .flex_col()
            .on_press(|_: &()| {});
        let sheet = if short_landscape {
            sheet.child(
                scroll()
                    .test_id("sheet-custom-status-body-scroll")
                    .w_full()
                    .flex_shrink(1.0)
                    .min_h(px(0.0))
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                    .child(
                        view()
                            .w_full()
                            .flex_col()
                            .child(grabber)
                            .child(hdr)
                            .child(body_inner)
                            .child(ft),
                    ),
            )
        } else {
            let sc_body = scroll()
                .test_id("sheet-custom-status-body-scroll")
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .child(body_inner);
            sheet.child(grabber).child(hdr).child(sc_body).child(ft)
        };
        let sheet = enter_modal_sheet(sheet.relative(), p.reduce_motion);
        let scrim = fade_backdrop(
            view()
                .test_id("custom-status-sheet-scrim")
                .absolute()
                .inset_0()
                .bg(P::backdrop())
                .on_press(move |_: &()| on_close()),
            p.reduce_motion,
        );
        return view()
            .absolute()
            .inset_0()
            .pt(move || px(s.viewport_chrome_memo.get().safe_top))
            .pl(move || px(s.viewport_chrome_memo.get().safe_left))
            .pr(move || px(s.viewport_chrome_memo.get().safe_right))
            .pb(move || px(keyboard_height().0.max(0.0)))
            .flex_col()
            .justify_end()
            .child(scrim)
            .child(sheet);
    }

    // Desktop: centered OarChatDialog with anchored emoji picker popover
    let lead = if has_current {
        Some(
            dynamic(move || {
                let busy = s.status_editor_busy.get();
                oarchat_action_button(
                    "custom-status-clear",
                    None,
                    s.t("settingsAccountStatusClear"),
                    V::DangerSoft,
                    p,
                    !busy,
                    false,
                    false,
                    on_clear,
                )
                .min_h(px(if touch { 44.0 } else { 34.0 }))
                .px(px(10.0))
            })
            .into_element(),
        )
    } else if !touch {
        Some(oarchat_dialog_esc_hint(s.t("close")).into_element())
    } else {
        None
    };
    let actions = dynamic(move || {
        let busy = s.status_editor_busy.get();
        let cancel_b = oarchat_action_button(
            "custom-status-cancel",
            None,
            s.t("cancel"),
            V::Secondary,
            p,
            !busy,
            false,
            false,
            on_close,
        )
        .min_h(px(if touch { 44.0 } else { 34.0 }))
        .px(px(14.0));
        let save_b = oarchat_action_button(
            "custom-status-save",
            None,
            s.t("save"),
            V::Primary,
            p,
            !busy,
            false,
            false,
            on_save,
        )
        .min_h(px(if touch { 44.0 } else { 34.0 }))
        .px(px(16.0));
        ui_row(8.0).child(cancel_b).child(save_b)
    });
    let desktop_emoji_pop = dynamic(move || {
        if !s.emoji_picker_for_status.get() {
            return view().into_element();
        }
        let slot = emoji_anchor_slot.get();
        let anchor_ref = if slot == 1 {
            &emoji_lead_ref
        } else {
            &more_btn_ref
        };
        overlay()
            .anchor(anchor_ref)
            .placement(Placement::Bottom)
            .align(if slot == 1 { Align::Start } else { Align::End })
            .offset(Points(6.0))
            .margin(Points(12.0))
            .on_press_outside(move |_: &Point<Points>| {
                batch(|| {
                    s.emoji_picker_for_status.set(false);
                    s.emoji_search_query.set(String::new());
                    emoji_anchor_slot.set(0);
                });
            })
            .on_cancel(move |_: &()| {
                s.mark_escape_consumed();
                batch(|| {
                    s.emoji_picker_for_status.set(false);
                    s.emoji_search_query.set(String::new());
                    emoji_anchor_slot.set(0);
                });
            })
            .child(crate::emoji_picker::desktop_emoji_popover_surface(s, p))
            .into_element()
    });
    oarchat_rich_dialog_reactive(
        "sheet-custom-status",
        Some((I::Smile, ITone::Neutral)),
        s.t("settingsAccountStatusSet"),
        Some(live_preview),
        468.0,
        p,
        move || !s.status_editor_busy.get(),
        on_close,
        form_body,
        lead,
        actions,
    )
    .child(desktop_emoji_pop)
}

// ============================================================================
// 4. Avatar Picker (16 Warm Ceramic Portraits) + Custom Photo Crop + Action Sheet
// ============================================================================

fn pick_custom_avatar_photo(s: ClientStore) {
    let sgen = crate::local_cache::current_session_generation();
    let me_id = s.current_user_id.get_untracked();
    let mut pick_req = nsh_core::picker::PickRequest::default();
    pick_req.max_dimension = Some(nsh_core::prelude::DevicePixels(2048));
    let pick_fut = pick_images(pick_req);
    live_api::spawn_app(async move {
        let picked = pick_fut.await;
        let is_still_open = || {
            crate::local_cache::current_session_generation() == sgen
                && s.current_user_id.get_untracked() == me_id
                && s.overlay.get_untracked() == Some(AO::AvatarCrop)
        };
        if !is_still_open() {
            return;
        }
        let Some(img) = picked.into_iter().next() else {
            return;
        };
        let err_sig = if s.avatar_crop_preview_uri.with_untracked(Option::is_some) {
            s.avatar_crop_error
        } else {
            s.avatar_picker_error
        };
        if img.status == nsh_core::picker::PickedStatus::TooLarge {
            let lim = crate::billing_view::format_upload_limit_label(
                crate::state::MAX_AVATAR_SOURCE_BYTES as i64,
            );
            err_sig.set(Some(s.tr_args("fileTooLarge", &[("limit", &lim)])));
            return;
        }
        if img.status != nsh_core::picker::PickedStatus::Read {
            return;
        }
        let raw = img.data.bytes().to_vec();
        if raw.len() as u64 > crate::state::MAX_AVATAR_SOURCE_BYTES {
            let lim = crate::billing_view::format_upload_limit_label(
                crate::state::MAX_AVATAR_SOURCE_BYTES as i64,
            );
            err_sig.set(Some(s.tr_args("fileTooLarge", &[("limit", &lim)])));
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let (raw, puri, dims) = {
            let m = img.mime.clone();
            blocking(move || {
                let d = media::probe_image_dimensions(&raw).map(|(w, h)| (w as u32, h as u32));
                let u = media::bytes_to_data_uri(&m, &raw);
                (raw, u, d)
            })
            .await
            .unwrap_or_else(|_| (Vec::new(), String::new(), None))
        };
        #[cfg(target_arch = "wasm32")]
        let (puri, dims) = (
            live_api::bytes_to_blob_object_url(&img.mime, &raw)
                .unwrap_or_else(|| media::bytes_to_data_uri(&img.mime, &raw)),
            media::probe_image_dimensions(&raw).map(|(w, h)| (w as u32, h as u32)),
        );
        if !is_still_open() {
            crate::state::revoke_blob_url_if_needed(&puri);
            return;
        }
        batch(|| {
            s.set_avatar_crop_preview_uri((!puri.is_empty()).then(|| SharedString::from(puri)));
            s.avatar_crop_bytes.set(Some((img.name, img.mime, raw)));
            s.avatar_crop_dims.set(dims);
            s.avatar_crop_zoom.set(1.0);
            s.avatar_crop_pan_x.set(0.0);
            s.avatar_crop_pan_y.set(0.0);
            s.avatar_crop_rotation_turns.set(0);
            s.avatar_crop_error.set(None);
            s.avatar_picker_error.set(None);
        });
    });
}

fn apply_cropped_avatar(s: ClientStore) {
    if s.avatar_crop_busy.get_untracked() {
        return;
    }
    let Some((cn, mime, raw)) = s.avatar_crop_bytes.get_untracked() else {
        return;
    };
    let nm = if cn.trim().is_empty() {
        "avatar.png".to_string()
    } else {
        cn
    };
    if s.is_live_connected_untracked() {
        ext::upload_avatar_image(s, nm, mime, raw);
        return;
    }
    let sgen = crate::local_cache::current_session_generation();
    let me_id = s.current_user_id.get_untracked();
    let (z, pxo, pyo, turns) = (
        s.avatar_crop_zoom.get_untracked(),
        s.avatar_crop_pan_x.get_untracked(),
        s.avatar_crop_pan_y.get_untracked(),
        s.avatar_crop_rotation_turns.get_untracked(),
    );
    batch(|| {
        s.avatar_crop_busy.set(true);
        s.avatar_crop_error.set(None);
    });
    live_api::spawn_app(async move {
        let is_still_valid = || {
            crate::local_cache::current_session_generation() == sgen
                && s.current_user_id.get_untracked() == me_id
        };
        let crop = media::crop_avatar_to_png_async(raw, z, pxo, pyo, turns, 512).await;
        if !is_still_valid() {
            return;
        }
        let Some(crop_bytes) = crop.filter(|b| !b.is_empty()) else {
            batch(|| {
                s.avatar_crop_busy.set(false);
                s.avatar_crop_error.set(Some(s.tr("avatarDecodeFailed")));
            });
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let uri = blocking(move || media::bytes_to_data_uri("image/png", &crop_bytes))
            .await
            .unwrap_or_default();
        #[cfg(target_arch = "wasm32")]
        let uri = live_api::bytes_to_blob_object_url("image/png", &crop_bytes)
            .unwrap_or_else(|| media::bytes_to_data_uri("image/png", &crop_bytes));
        if !is_still_valid() {
            crate::state::revoke_blob_url_if_needed(&uri);
            return;
        }
        batch(|| {
            s.avatar_crop_busy.set(false);
            s.avatar_crop_bytes.set(None);
            s.avatar_crop_dims.set(None);
            s.set_avatar_crop_preview_uri(None);
            if !uri.is_empty() {
                s.current_avatar_preset.set(None);
                s.current_user_avatar_url.set(Some(uri));
            }
            s.close_overlay_if(|ov| matches!(ov, AO::AvatarCrop));
        });
        s.toast_ok("avatarUpdatedToast");
    });
}

pub fn overlay_avatar_picker_or_crop(s: ClientStore, p: ViewportProfile) -> View {
    view().absolute().inset_0().child(dynamic(move || {
        if let Some(puri) = s.avatar_crop_preview_uri.get() {
            render_avatar_crop_dialog(s, p, puri).key("avatar-crop-mode")
        } else {
            render_preset_avatar_picker_dialog(s, p).key("avatar-preset-mode")
        }
    }))
}

fn render_preset_avatar_picker_dialog(s: ClientStore, p: ViewportProfile) -> View {
    let narrow = p.is_compact_overlay() || p.width < 520.0;
    let stack_upload = p.width < 360.0;
    let has_custom = s.has_custom_avatar_untracked();
    let preview_sz = if narrow { 48.0 } else { 54.0 };
    let effective_selected_id = computed(move || {
        let cur = s.avatar_picker_selected_id.get();
        if preset_avatar_by_id(&cur).is_some() {
            cur
        } else {
            PRESET_AVATARS[0].id.to_string()
        }
    });

    let on_close = move || {
        if !s.avatar_picker_busy.get_untracked() {
            s.close_overlay();
        }
    };
    let on_apply = move || {
        if !s.avatar_picker_busy.get_untracked() {
            let pid = s.avatar_picker_selected_id.get_untracked();
            let pid = if preset_avatar_by_id(&pid).is_some() {
                pid
            } else {
                PRESET_AVATARS[0].id.to_string()
            };
            ext::apply_preset_avatar(s, pid);
        }
    };

    let preview_tile = view()
        .relative()
        .flex_shrink_0()
        .w(px(preview_sz))
        .h(px(preview_sz))
        .child(
            view()
                .w(px(preview_sz))
                .h(px(preview_sz))
                .rounded(px((preview_sz * 0.28).round()))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .overflow_hidden()
                .child(dynamic(move || {
                    let sel_id = effective_selected_id.get();
                    let sel = preset_avatar_by_id(&sel_id).unwrap_or(&PRESET_AVATARS[0]);
                    preset_avatar_svg_view(sel, preview_sz)
                })),
        )
        .child(
            view()
                .absolute()
                .right(px(-2.0))
                .bottom(px(-2.0))
                .w(px(11.0))
                .h(px(11.0))
                .rounded(px(R::FULL))
                .bg(P::green_dot())
                .border_2()
                .border_color(P::canvas()),
        );
    let upload_btn = dynamic(move || {
        let busy = s.avatar_picker_busy.get();
        oarchat_action_button(
            "avatar-upload-custom",
            Some(I::Camera),
            s.t("avatarPickerUploadPhoto"),
            V::Secondary,
            p,
            !busy,
            stack_upload,
            false,
            move || pick_custom_avatar_photo(s),
        )
    });
    let ident_col = ui_col(2.0)
        .flex_1()
        .min_w(px(0.0))
        .child(
            ui_txt(
                move || {
                    let display_name = s.current_user_name.get();
                    if display_name.trim().is_empty() {
                        s.tr("avatarPickerTitle")
                    } else {
                        display_name
                    }
                },
                if narrow { 15.0 } else { 14.0 },
                FontWeight::SEMIBOLD,
                P::ink(),
            )
            .truncate(),
        )
        .child(txt(s.t("avatarPickerPreviewHint"), T::CAPTION, P::ink3()).truncate());
    let preview_card = {
        let card = view()
            .w_full()
            .p(px(if narrow { 12.0 } else { 14.0 }))
            .rounded(px(R::MD))
            .bg(P::canvas())
            .border_1()
            .border_color(P::line());
        if stack_upload {
            card.flex_col()
                .gap(px(10.0))
                .child(ui_row(12.0).w_full().child(preview_tile).child(ident_col))
                .child(upload_btn)
        } else {
            card.flex_row()
                .items_center()
                .gap(px(12.0))
                .child(preview_tile)
                .child(ident_col)
                .child(view().flex_shrink_0().child(upload_btn))
        }
    };

    // 4x4 grid of all 16 Warm Ceramic portraits (ceramic surface + 1.5px selection border + check badge)
    // Keep all 16 SVG tiles permanently mounted and update only selection ring + badge reactively
    // so tapping a portrait never remounts the dialog, scrim, or SVG artwork.
    let (tile_sz, grid_gap): (f32, f32) = if p.width < 360.0 {
        (50.0, 6.0)
    } else if narrow {
        (64.0, 8.0)
    } else {
        (84.0, 10.0)
    };
    let row_gap = (grid_gap - 4.0).max(2.0);
    let mut grid = ui_col(row_gap).w_full().test_id("avatar-picker-grid");
    for chunk in PRESET_AVATARS.chunks(4) {
        let mut row = ui_row(grid_gap).w_full().justify_between();
        for preset in chunk {
            let pid = preset.id;
            let is_sel = computed(move || effective_selected_id.with(|id| id == pid));
            let outer_rad = (tile_sz * 0.26).round();
            let sel_inner_sz = tile_sz - 6.0;
            let unsel_inner_sz = tile_sz - 2.0;
            let sel_inner_rad = (sel_inner_sz * 0.25).round();
            let unsel_inner_rad = (unsel_inner_sz * 0.25).round();
            let src = ImageSrc::svg_markup(preset.svg_markup());
            let inner = view()
                .w(move || {
                    px(if is_sel.get() {
                        sel_inner_sz
                    } else {
                        unsel_inner_sz
                    })
                })
                .h(move || {
                    px(if is_sel.get() {
                        sel_inner_sz
                    } else {
                        unsel_inner_sz
                    })
                })
                .rounded(move || {
                    px(if is_sel.get() {
                        sel_inner_rad
                    } else {
                        unsel_inner_rad
                    })
                })
                .bg(P::canvas())
                .overflow_hidden()
                .child(
                    svg(src)
                        .w(move || {
                            px(if is_sel.get() {
                                sel_inner_sz
                            } else {
                                unsel_inner_sz
                            })
                        })
                        .h(move || {
                            px(if is_sel.get() {
                                sel_inner_sz
                            } else {
                                unsel_inner_sz
                            })
                        }),
                );
            let tile_box = center_v(
                ui_pressable(&format!("avatar-preset-{pid}"), move || {
                    if !s.avatar_picker_busy.get_untracked() {
                        s.trigger_haptic(nsh_core::Haptic::Selection);
                        s.avatar_picker_selected_id.set(pid.to_string());
                        s.avatar_picker_error.set(None);
                    }
                })
                .w(px(tile_sz))
                .h(px(tile_sz))
                .rounded(px(outer_rad))
                .bg(move || {
                    if is_sel.get() {
                        P::surface()
                    } else {
                        P::transparent()
                    }
                })
                .border_1()
                .border_color(move || {
                    if is_sel.get() {
                        P::transparent()
                    } else {
                        P::line()
                    }
                })
                .hover(move |st| {
                    st.border_color(if is_sel.get_untracked() {
                        P::transparent()
                    } else {
                        P::line_strong()
                    })
                }),
            )
            .child(inner);
            let sel_ring = when(
                move || is_sel.get(),
                move || {
                    view()
                        .absolute()
                        .inset_0()
                        .rounded(px(outer_rad))
                        .border_2()
                        .border_color(P::selection_border())
                        .pointer_events(PointerEvents::None)
                },
            );
            let sel_badge = when(
                move || is_sel.get(),
                move || {
                    center_v(
                        view()
                            .test_id(&format!("avatar-preset-{pid}-badge"))
                            .absolute()
                            .top(px(-4.0))
                            .right(px(-4.0))
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(R::FULL))
                            .bg(P::brand_surface())
                            .border_2()
                            .border_color(P::surface())
                            .pointer_events(PointerEvents::None),
                    )
                    .child(tide_icon(I::Check, 11.5, P::on_brand()))
                },
            );
            let tile_anchor = view()
                .relative()
                .w(px(tile_sz))
                .h(px(tile_sz))
                .child(tile_box)
                .child(sel_ring)
                .child(sel_badge);
            let tile_wrap = view()
                .flex_1()
                .pt(px(4.0))
                .items_center()
                .justify_center()
                .child(tile_anchor);
            row = row.child(tile_wrap);
        }
        grid = grid.child(row);
    }

    let err_slot = dynamic(move || {
        s.avatar_picker_error.get().map_or_else(view, |msg| {
            view().w_full().pt(px(12.0)).child(oarchat_dialog_banner(
                "avatar-picker-error-banner",
                msg,
                BTone::Error,
            ))
        })
    });
    let body = ui_col(0.0)
        .w_full()
        .child(preview_card)
        .child(err_slot)
        .child(view().w_full().pt(px(8.0)).child(grid));

    let sub = (!narrow).then(|| {
        txt(s.t("avatarPickerSubtitle"), 12.0, P::ink3())
            .line_height(px(18.0))
            .into_element()
    });
    let lead = has_custom.then(|| {
        dynamic(move || {
            let busy = s.avatar_picker_busy.get();
            oarchat_action_button(
                "avatar-picker-reset-default",
                None,
                s.t("avatarPickerResetDefault"),
                V::Ghost,
                p,
                !busy,
                narrow,
                false,
                move || s.overlay.set(Some(AO::ConfirmRemoveAvatar)),
            )
        })
        .into_element()
    });
    let footer = dynamic(move || {
        let busy = s.avatar_picker_busy.get();
        let cancel_b = oarchat_action_button(
            "avatar-crop-close",
            None,
            s.t("cancel"),
            V::Secondary,
            p,
            !busy,
            narrow,
            false,
            on_close,
        );
        let confirm_b = oarchat_action_button(
            "avatar-picker-confirm",
            None,
            s.t("avatarPickerUseAvatar"),
            V::Primary,
            p,
            !busy,
            narrow,
            false,
            on_apply,
        );
        footer_pair(p, cancel_b, confirm_b)
    });
    oarchat_rich_dialog_reactive(
        "dialog-avatar-crop",
        None,
        s.t("avatarPickerTitle"),
        sub,
        if narrow { 480.0 } else { 424.0 },
        p,
        move || !s.avatar_picker_busy.get(),
        on_close,
        body,
        lead,
        footer,
    )
}

fn render_avatar_crop_dialog(s: ClientStore, p: ViewportProfile, puri: SharedString) -> View {
    let compact = p.is_compact_overlay();
    let frame_sz = if compact { 148.0 } else { 168.0 };
    let on_close = move || {
        if !s.avatar_crop_busy.get_untracked() {
            s.close_overlay();
        }
    };
    let on_back_to_picker = move || {
        if !s.avatar_crop_busy.get_untracked() {
            batch(|| {
                s.set_avatar_crop_preview_uri(None);
                s.avatar_crop_bytes.set(None);
                s.avatar_crop_dims.set(None);
                s.avatar_crop_error.set(None);
            });
        }
    };

    let puri_prev = puri.clone();
    let fallback_dims = s.avatar_crop_bytes.with_untracked(|b| {
        b.as_ref().and_then(|(_, _, raw)| {
            media::probe_image_dimensions(raw).map(|(w, h)| (w as u32, h as u32))
        })
    });
    let preview_layout = computed(move || {
        let src_dims = s.avatar_crop_dims.get().or(fallback_dims);
        media::compute_avatar_crop_preview_layout(
            src_dims,
            frame_sz,
            s.avatar_crop_zoom.get(),
            s.avatar_crop_pan_x.get(),
            s.avatar_crop_pan_y.get(),
            s.avatar_crop_rotation_turns.get(),
        )
    });
    let pinch_ratio = animated_value(1.0);
    // Keep 1:1 tracking across [1.0, 4.0] so releasing a zoom-in pinch never jumps.
    let live_pinch_scale = pinch_ratio.interpolate(&[0.25, 1.0, 4.0], &[0.45, 1.0, 4.0]);
    let pinching: Stored<bool> = stored(false);
    let pinch_start_zoom: Stored<f32> = stored(1.0);
    let pinch_consumed_touch: Stored<bool> = stored(false);
    let pan_prev: Stored<Option<(f32, f32)>> = stored(None);
    let drag_anchor: Stored<Option<(f32, f32)>> = stored(None);

    let apply_crop_pan = move |dx: f32, dy: f32| {
        if s.avatar_crop_busy.get_untracked() || (dx.abs() <= 0.01 && dy.abs() <= 0.01) {
            return;
        }
        let src_dims = s.avatar_crop_dims.get_untracked().or(fallback_dims);
        let (nx, ny) = media::apply_avatar_crop_screen_pan(
            src_dims,
            frame_sz,
            s.avatar_crop_zoom.get_untracked(),
            s.avatar_crop_pan_x.get_untracked(),
            s.avatar_crop_pan_y.get_untracked(),
            s.avatar_crop_rotation_turns.get_untracked(),
            dx,
            dy,
        );
        batch(|| {
            s.avatar_crop_pan_x.set(nx);
            s.avatar_crop_pan_y.set(ny);
        });
    };

    let img = image(puri)
        .test_id("avatar-crop-preview-img")
        .absolute()
        .left(move || px(preview_layout.get().left))
        .top(move || px(preview_layout.get().top))
        .w(move || px(preview_layout.get().img_w))
        .h(move || px(preview_layout.get().img_h))
        .object_fit(ResizeMode::Cover)
        .rotate(move || deg(preview_layout.get().rotate_deg));
    #[allow(unused_mut)]
    let mut viewport_box = view()
        .test_id("avatar-crop-stage")
        .relative()
        .w(px(frame_sz))
        .h(px(frame_sz))
        .overflow_hidden()
        .cursor(Cursor::Grab)
        .pinch_value(&pinch_ratio)
        .on_pinch_start(move |_: &GestureEvent| {
            if s.avatar_crop_busy.get_untracked() {
                return;
            }
            pinching.replace(true);
            pinch_start_zoom.replace(s.avatar_crop_zoom.get_untracked());
            pan_prev.replace(None);
            drag_anchor.replace(None);
        })
        .on_pinch_end(move |ev: &GestureEvent| {
            let was_pinching = pinching.replace(false);
            if !was_pinching {
                pinch_ratio.set(1.0);
                return;
            }
            if !s.avatar_crop_busy.get_untracked() && ev.value.is_finite() && ev.value > 0.0 {
                let next_zoom = (pinch_start_zoom.get() * ev.value).clamp(1.0, 4.0);
                s.avatar_crop_zoom.set(next_zoom);
            }
            pinch_ratio.set(1.0);
        })
        .on_wheel(move |ev: &WheelEvent| {
            if s.avatar_crop_busy.get_untracked() {
                return;
            }
            let dy = ev.delta.points(px(28.0)).y.0;
            if dy.abs() > 0.1 {
                let factor = if dy < 0.0 { 1.10 } else { 0.91 };
                let next_zoom = (s.avatar_crop_zoom.get_untracked() * factor).clamp(1.0, 4.0);
                s.avatar_crop_zoom.set(next_zoom);
            }
        })
        .on_press(move |ev: &PressEvent| {
            if s.avatar_crop_busy.get_untracked() || pinching.get() || ev.clicks < 2 {
                return;
            }
            let cur = s.avatar_crop_zoom.get_untracked();
            batch(|| {
                if cur > 1.05 {
                    s.avatar_crop_zoom.set(1.0);
                    s.avatar_crop_pan_x.set(0.0);
                    s.avatar_crop_pan_y.set(0.0);
                } else {
                    s.avatar_crop_zoom.set(2.0);
                }
            });
        })
        .child(
            view()
                .relative()
                .size_full()
                .bind_scale(&live_pinch_scale)
                .child(img),
        );
    if p.is_touch {
        viewport_box = viewport_box
            .claim_touches(nsh_core::element::TouchClaim::on_pan(
                nsh_core::PanActivation::default(),
            ))
            .on_responder_move(move |ev: &nsh_core::element::ResponderEvent| {
                if pinching.get() || ev.gesture.active_touches >= 2 {
                    pinch_consumed_touch.replace(true);
                    pan_prev.replace(None);
                    return;
                }
                if pinch_consumed_touch.get() {
                    return;
                }
                let cur_delta = (ev.gesture.delta.x.0, ev.gesture.delta.y.0);
                let (dx, dy) = match pan_prev.with(|prev| *prev) {
                    Some((px_d, py_d)) => (cur_delta.0 - px_d, cur_delta.1 - py_d),
                    None => cur_delta,
                };
                pan_prev.replace(Some(cur_delta));
                apply_crop_pan(dx, dy);
            })
            .on_responder_release(move |_: &nsh_core::element::ResponderEvent| {
                pinch_consumed_touch.replace(false);
                pan_prev.replace(None);
            })
            .on_responder_terminate(move |_: &nsh_core::element::ResponderEvent| {
                pinch_consumed_touch.replace(false);
                pan_prev.replace(None);
            });
    } else {
        viewport_box = viewport_box
            .on_press_down(move |ev: &PressEvent| {
                if !s.avatar_crop_busy.get_untracked() {
                    drag_anchor.replace(Some((ev.page_position.x.0, ev.page_position.y.0)));
                }
            })
            .on_mouse_move(move |ev: &MouseEvent| {
                if ev.pressed_button.is_none() {
                    drag_anchor.replace(None);
                    return;
                }
                if let Some((lx, ly)) = drag_anchor.with(|a| *a) {
                    let (dx, dy) = (ev.page_position.x.0 - lx, ev.page_position.y.0 - ly);
                    drag_anchor.replace(Some((ev.page_position.x.0, ev.page_position.y.0)));
                    apply_crop_pan(dx, dy);
                }
            })
            .on_mouse_up(move |_: &MouseEvent| {
                drag_anchor.replace(None);
            });
    }
    #[cfg(any(
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        viewport_box = viewport_box.on_pinch(move |ev: &PinchEvent| {
            if s.avatar_crop_busy.get_untracked() {
                return;
            }
            let factor = (1.0 + ev.delta.0).clamp(0.5, 2.0);
            let next_zoom = (s.avatar_crop_zoom.get_untracked() * factor).clamp(1.0, 4.0);
            s.avatar_crop_zoom.set(next_zoom);
        });
    }
    let stage = view()
        .rounded(px((frame_sz * 0.28).round()))
        .bg(P::canvas())
        .overflow_hidden()
        .border_2()
        .border_color(P::selection_border())
        .child(viewport_box);

    let readout = txt(
        move || {
            let deg_val = (s.avatar_crop_rotation_turns.get().rem_euclid(4)) * 90;
            format!(
                "{} {:.2}x · {} {:.0}% · {} {:.0}% · {}°",
                s.t("avatarCropZoomLabel"),
                s.avatar_crop_zoom.get(),
                s.t("avatarCropPanXLabel"),
                s.avatar_crop_pan_x.get() * 100.0,
                s.t("avatarCropPanYLabel"),
                s.avatar_crop_pan_y.get() * 100.0,
                deg_val,
            )
        },
        T::MICRO,
        P::ink3(),
    )
    .font_family(F::MONO)
    .tabular_nums();

    let ctrls = dynamic(move || {
        let busy = s.avatar_crop_busy.get();
        let step = |id: &str, lbl: &'static str, sig: Signal<f32>, d: f32, lo: f32, hi: f32| {
            oarchat_action_button(
                id,
                None,
                lbl,
                V::Secondary,
                p,
                !busy,
                false,
                false,
                move || sig.set((sig.get_untracked() + d).clamp(lo, hi)),
            )
        };
        let rotate_btn = oarchat_action_button(
            "avatar-crop-rotate",
            Some(I::RotateCcw),
            s.t("avatarCropRotateLeft"),
            V::Secondary,
            p,
            !busy,
            false,
            false,
            move || {
                s.avatar_crop_rotation_turns
                    .set((s.avatar_crop_rotation_turns.get_untracked() + 1).rem_euclid(4))
            },
        );
        let reset_btn = oarchat_action_button(
            "avatar-crop-reset",
            None,
            s.t("avatarCropReset"),
            V::Ghost,
            p,
            !busy,
            false,
            false,
            move || {
                batch(|| {
                    s.avatar_crop_zoom.set(1.0);
                    s.avatar_crop_pan_x.set(0.0);
                    s.avatar_crop_pan_y.set(0.0);
                    s.avatar_crop_rotation_turns.set(0);
                });
            },
        );
        view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .justify_center()
            .gap(px(6.0))
            .child(step(
                "avatar-crop-zoom-out",
                "-",
                s.avatar_crop_zoom,
                -0.25,
                1.0,
                4.0,
            ))
            .child(step(
                "avatar-crop-zoom-in",
                "+",
                s.avatar_crop_zoom,
                0.25,
                1.0,
                4.0,
            ))
            .child(step(
                "avatar-crop-pan-left",
                "←",
                s.avatar_crop_pan_x,
                -0.15,
                -1.0,
                1.0,
            ))
            .child(step(
                "avatar-crop-pan-right",
                "→",
                s.avatar_crop_pan_x,
                0.15,
                -1.0,
                1.0,
            ))
            .child(step(
                "avatar-crop-pan-up",
                "↑",
                s.avatar_crop_pan_y,
                -0.15,
                -1.0,
                1.0,
            ))
            .child(step(
                "avatar-crop-pan-down",
                "↓",
                s.avatar_crop_pan_y,
                0.15,
                -1.0,
                1.0,
            ))
            .child(rotate_btn)
            .child(reset_btn)
    });

    // Live chat preview card
    let mini_img = image(puri_prev)
        .w(px(36.0))
        .h(px(36.0))
        .object_fit(ResizeMode::Cover)
        .rotate(move || deg((s.avatar_crop_rotation_turns.get().rem_euclid(4) * -90) as f32));
    let preview_row = ui_row(10.0)
        .w_full()
        .p(px(10.0))
        .rounded(px(R::MD))
        .bg(P::canvas())
        .border_1()
        .border_color(P::line())
        .child(
            view()
                .flex_shrink_0()
                .w(px(36.0))
                .h(px(36.0))
                .rounded(px(10.0))
                .overflow_hidden()
                .border_1()
                .border_color(P::line())
                .child(mini_img),
        )
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    ui_txt(
                        move || s.current_user_name.get(),
                        T::SUBHEAD,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )
                    .truncate(),
                )
                .child(txt(s.t("avatarCropSampleMessage"), T::CAPTION, P::ink3()).truncate()),
        );

    let err_slot = dynamic(move || {
        s.avatar_crop_error.get().map_or_else(view, |msg| {
            view().w_full().pt(px(12.0)).child(oarchat_dialog_banner(
                "avatar-crop-error",
                msg,
                BTone::Error,
            ))
        })
    });
    let body = ui_col(0.0)
        .test_id("avatar-crop-editor")
        .w_full()
        .items_center()
        .child(
            ui_col(12.0)
                .w_full()
                .items_center()
                .child(stage)
                .child(readout)
                .child(ctrls)
                .child(preview_row),
        )
        .child(err_slot);
    let lead = Some(
        dynamic(move || {
            let busy = s.avatar_crop_busy.get();
            oarchat_action_button(
                "avatar-crop-choose-another",
                Some(I::Image),
                s.t("avatarCropChooseAnother"),
                V::Secondary,
                p,
                !busy,
                compact,
                false,
                move || pick_custom_avatar_photo(s),
            )
        })
        .into_element(),
    );
    let footer = dynamic(move || {
        let busy = s.avatar_crop_busy.get();
        let cancel_b = oarchat_action_button(
            "avatar-crop-close",
            None,
            s.t("cancel"),
            V::Secondary,
            p,
            !busy,
            compact,
            false,
            on_back_to_picker,
        );
        let apply_b = oarchat_action_button(
            "avatar-crop-apply-upload",
            None,
            s.t("avatarCropSaveAction"),
            V::Primary,
            p,
            !busy,
            compact,
            false,
            move || apply_cropped_avatar(s),
        );
        footer_pair(p, cancel_b, apply_b)
    });
    let sub = Some(
        txt(s.t("avatarCropDescription"), 12.0, P::ink3())
            .line_height(px(18.0))
            .into_element(),
    );
    oarchat_rich_dialog_reactive(
        "dialog-avatar-crop",
        Some((I::Camera, ITone::Neutral)),
        s.t("avatarCropTitle"),
        sub,
        480.0,
        p,
        move || !s.avatar_crop_busy.get(),
        on_close,
        body,
        lead,
        footer,
    )
}

pub fn overlay_avatar_action_sheet(s: ClientStore, p: ViewportProfile) -> View {
    let close = move || s.overlay.set(None);
    let name = s.current_user_name.get_untracked();
    let av_url = s.current_user_avatar_url.get_untracked();
    let av_thumb = reactive_avatar(s, &name, av_url.as_deref(), 40.0, false, None);

    let spec = BottomSheetSpec::new("sheet-avatar-actions")
        .header(SheetHeader::with_thumb(
            av_thumb,
            if name.trim().is_empty() {
                s.tr("settingsAccountChangeAvatar")
            } else {
                name
            },
            Some(s.tr("avatarSheetSubtitle")),
            Some("avatar-sheet-cancel".to_string()),
            s.tr("cancel"),
        ))
        .group(vec![
            SheetRow::action(
                "avatar-sheet-view-full",
                I::Eye,
                s.tr("avatarViewFullAction"),
                move || {
                    s.overlay.set(None);
                    s.open_own_avatar_full_preview();
                },
            )
            .with_subtitle(s.tr("avatarViewFullSub")),
            SheetRow::action(
                "avatar-sheet-change",
                I::Camera,
                s.tr("settingsAccountChangeAvatar"),
                move || {
                    s.overlay.set(None);
                    s.open_avatar_picker();
                },
            )
            .with_badge_tone(SheetBadgeTone::Accent)
            .with_subtitle(s.tr("avatarChangeSub")),
        ])
        .group(vec![SheetRow::danger(
            "avatar-sheet-remove",
            I::Trash,
            s.tr("avatarRemoveAction"),
            move || {
                s.overlay.set(Some(AO::ConfirmRemoveAvatar));
            },
        )]);

    oarchat_bottom_sheet_overlay(
        None,
        Some("avatar-sheet-scrim"),
        spec,
        p,
        move || {
            let c = s.viewport_chrome_memo.get();
            (c.safe_left, c.safe_right, c.safe_bottom)
        },
        close,
    )
}

pub fn overlay_confirm_remove_avatar(s: ClientStore, p: ViewportProfile) -> View {
    oarchat_confirm_dialog(
        "confirm-remove-avatar",
        s.t("avatarRemoveConfirmTitle"),
        s.t("avatarRemoveConfirmMessage"),
        s.t("cancel"),
        s.t("avatarRemoveAction"),
        true,
        p,
        move || s.overlay.set(None),
        move || ext::clear_live_avatar(s),
    )
}

// ============================================================================
// 5. Email Verification Dialog (`_EmailVerificationDialog`)
// ============================================================================

pub fn overlay_verify_email(s: ClientStore, p: ViewportProfile) -> View {
    let compact = p.is_compact_overlay();
    let touch = p.is_touch || compact;
    let on_close = move || {
        if !s.email_verify_busy.get_untracked() {
            s.close_overlay();
        }
    };
    let on_submit = move || {
        if s.email_verify_busy.get_untracked() {
            return;
        }
        if s.pending_email_verify_refresh.get_untracked() {
            ext::refresh_current_user_email_status(s);
        } else {
            let raw = s.verify_code_input.get_untracked();
            if !raw.trim().is_empty() {
                ext::confirm_email_verify(s, raw);
            }
        }
    };

    let sub = Some(
        txt(s.t("nshVerifyEmailOtpSub"), 12.0, P::ink3())
            .line_height(px(18.0))
            .into_element(),
    );

    let email_pill = when(
        move || !s.live_mode.get() || s.is_live_connected(),
        move || {
            let send_btn = dynamic(move || {
                let busy = s.email_verify_busy.get();
                let awaiting_refresh = s.pending_email_verify_refresh.get();
                let cooldown = s.email_verify_cooldown_secs.get();
                let can_send = !busy && !awaiting_refresh && cooldown == 0;
                let lbl = if cooldown > 0 {
                    s.tr_args(
                        "nshAuthResendCountdown",
                        &[("seconds", &cooldown.to_string())],
                    )
                } else {
                    s.tr("settingsAccountSendVerificationCode")
                };
                let b = ui_pressable("resend-verify-code", move || {
                    if !s.email_verify_busy.get_untracked()
                        && !s.pending_email_verify_refresh.get_untracked()
                        && s.email_verify_cooldown_secs.get_untracked() == 0
                    {
                        ext::send_email_verify_code(s);
                    }
                })
                .flex_shrink_0()
                .px(px(8.0))
                .min_h(px(if touch { 44.0 } else { 26.0 }))
                .rounded(px(R::XS))
                .cursor(if can_send {
                    Cursor::Pointer
                } else {
                    Cursor::Default
                })
                .hover(move |st| {
                    st.bg(if can_send {
                        P::accent_soft()
                    } else {
                        P::transparent()
                    })
                })
                .active(|st| st.opacity(0.76))
                .items_center()
                .justify_center();
                b.child(
                    ui_txt(
                        lbl,
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        if can_send { P::accent() } else { P::ink3() },
                    )
                    .tabular_nums(),
                )
            });
            let em_left = ui_row(8.0)
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(
                    view()
                        .flex_shrink_0()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(R::FULL))
                        .bg(move || {
                            if s.email_verify_cooldown_secs.get() > 0 {
                                P::green_dot()
                            } else {
                                P::amber()
                            }
                        }),
                )
                .child(
                    ui_txt(
                        move || s.current_user_email.get(),
                        12.0,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
                );
            ui_row(8.0)
                .w_full()
                .px(px(12.0))
                .py(px(if touch { 4.0 } else { 8.0 }))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .justify_between()
                .child(em_left)
                .child(send_btn)
        },
    );

    let is_legacy_link = computed(move || {
        s.verify_code_input
            .with(|v| crate::auth::is_long_recovery_link_token(v))
    });
    let code_section = dynamic(move || {
        if is_legacy_link.get() {
            oarchat_dialog_banner(
                "verify-email-link-loaded",
                s.tr("nshVerifyEmailLinkLoaded"),
                BTone::Success,
            )
            .key("verify-legacy-link")
        } else {
            let full = move || s.verify_code_input.with(|c| c.len() == 6);
            let hint_k = ["nshVerifyOtpHint", "nshAuthEmailCodeFilled"];
            let hint = ui_txt(
                move || s.t(hint_k[full() as usize]),
                11.0,
                FontWeight::MEDIUM,
                P::ink3(),
            )
            .text_color(move || [P::ink3(), P::green()][full() as usize]);
            let tiles = crate::auth::email_otp_tiles(
                "verify-otp-tile",
                "verify-code-input",
                s.verify_code_input,
                p,
                move || s.email_verify_busy.get() || s.pending_email_verify_refresh.get(),
                move || {
                    if s.email_verify_feedback.with_untracked(Option::is_some) {
                        s.email_verify_feedback.set(None);
                    }
                },
                on_submit,
            );
            oarchat_dialog_field(
                s.t("nshAuthEmailCodeLabel"),
                Some(view().child(hint).into_element()),
                tiles,
            )
            .key("verify-otp-grid")
        }
    });

    let feedback_slot = dynamic(move || {
        let awaiting_refresh = s.pending_email_verify_refresh.get();
        let eff_msg = s
            .email_verify_feedback
            .get()
            .or_else(|| awaiting_refresh.then(|| (s.tr("emailVerifyRefreshPending"), true)));
        eff_msg.map_or_else(view, |(msg, err)| {
            view().w_full().child(oarchat_dialog_banner(
                "verify-email-feedback",
                msg,
                if err { BTone::Error } else { BTone::Success },
            ))
        })
    });
    let body = ui_col(12.0)
        .w_full()
        .child(email_pill)
        .child(code_section)
        .child(feedback_slot);

    let footer = dynamic(move || {
        let busy = s.email_verify_busy.get();
        let awaiting_refresh = s.pending_email_verify_refresh.get();
        let code_ready = s.verify_code_input.with(|v| {
            crate::auth::is_long_recovery_link_token(v)
                || v.chars().filter(char::is_ascii_digit).count() == 6
        });
        let can_submit = !busy && (awaiting_refresh || code_ready);
        let submit_lbl = if awaiting_refresh {
            s.t("retryRefreshStatus")
        } else {
            s.t("verify")
        };
        let cancel_b = oarchat_action_button(
            "verify-cancel",
            None,
            s.t("cancel"),
            V::Secondary,
            p,
            !busy,
            compact,
            false,
            on_close,
        );
        let submit_b = oarchat_action_button(
            "verify-submit",
            None,
            submit_lbl,
            V::Primary,
            p,
            can_submit,
            compact,
            false,
            on_submit,
        );
        footer_pair(p, cancel_b, submit_b)
    });
    oarchat_rich_dialog_reactive(
        "dialog-verify-email",
        Some((I::Mail, ITone::Neutral)),
        s.t("verifyEmail"),
        sub,
        448.0,
        p,
        move || !s.email_verify_busy.get(),
        on_close,
        body,
        None,
        footer,
    )
}

/// Centered two-step 6-digit email OTP password reset dialog (+ direct recovery link mode).
pub fn overlay_forgot_password(s: ClientStore, p: ViewportProfile) -> View {
    let compact = p.is_compact_overlay();
    let touch = p.is_touch || compact;
    let fh = if touch { 46.0 } else { 42.0 };
    let fr = if touch { 11.0 } else { R::MD };
    let bsz = if touch {
        T::BODY_MOBILE
    } else {
        T::BODY_DESKTOP
    };

    let on_close = move || {
        if !s.forgot_reset_busy.get_untracked() && !s.forgot_reset_sending.get_untracked() {
            s.close_overlay();
        }
    };
    let on_send_code = move || {
        ext::send_password_reset_code(s, s.auth_email.get_untracked());
    };
    let on_submit_reset = move || {
        ext::confirm_password_reset(
            s,
            s.auth_reset_token.get_untracked(),
            s.password_new_input.get_untracked(),
            s.forgot_reset_confirm_pw.get_untracked(),
        );
    };

    let mode_memo = computed(move || {
        let is_recovery = s
            .auth_reset_token
            .with(|t| crate::auth::is_long_recovery_link_token(t));
        if is_recovery {
            2u8 // recovery link direct mode
        } else if s.forgot_reset_step.get() >= 2 {
            1u8 // step 2: 6-digit OTP + new password + confirm
        } else {
            0u8 // step 1: enter email
        }
    });

    let feedback_slot = move || {
        dynamic(move || {
            s.forgot_reset_feedback
                .get()
                .map_or_else(view, |(msg, is_err)| {
                    let go_reg = when(
                        move || s.forgot_reset_go_register.get(),
                        move || {
                            let b = ui_pressable("forgot-go-register-btn", move || {
                                s.close_overlay();
                                batch(|| {
                                    s.auth_status_banner.set(None);
                                    s.auth_status_banner_is_error.set(false);
                                    s.auth_status_banner_go_signin.set(false);
                                    s.auth_register_step.set(1);
                                    s.auth_stage.set(crate::state::AuthStage::Register);
                                });
                            })
                            .flex_shrink_0()
                            .px(px(8.0))
                            .py(px(4.0))
                            .min_h(px(if touch { 44.0 } else { 26.0 }))
                            .rounded(px(R::XS))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line_strong())
                            .hover(|st| st.bg(P::subtle()))
                            .active(|st| st.opacity(0.76))
                            .items_center()
                            .justify_center();
                            b.child(ui_txt(
                                s.t("nshAuthGoRegisterNow"),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            ))
                        },
                    );
                    let fg_col = if is_err {
                        P::red_text()
                    } else {
                        P::green_text()
                    };
                    let icon = if is_err {
                        I::AlertCircle
                    } else {
                        I::CheckCircle
                    };
                    let lead = view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .items_start()
                        .gap(px(8.0))
                        .child(
                            view()
                                .flex_shrink_0()
                                .pt(px(1.5))
                                .child(tide_icon(icon, 15.0, fg_col)),
                        )
                        .child(
                            text(msg)
                                .flex_1()
                                .min_w(px(0.0))
                                .text_size(px(T::CAPTION))
                                .line_height(px(18.0))
                                .text_color(fg_col),
                        );
                    let row = ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(lead)
                        .child(go_reg);
                    view()
                        .test_id("forgot-reset-feedback")
                        .w_full()
                        .px(px(11.0))
                        .py(px(8.0))
                        .rounded(px(R::SM))
                        .bg(if is_err {
                            P::red_soft()
                        } else {
                            P::green_soft()
                        })
                        .border_1()
                        .border_color(if is_err {
                            P::danger_border()
                        } else {
                            P::green_border()
                        })
                        .child(row)
                })
        })
    };

    let pwd_eye = move |id: &'static str, vis: Signal<bool>| {
        let sz = if touch { 44.0 } else { 28.0 };
        let tip = oarchat_tooltip(move || {
            SharedString::from(s.tr(["nshAuthShow", "nshAuthHide"][vis.get() as usize]))
        });
        let ic = dynamic(move || {
            let icon = [I::Eye, I::EyeOff][vis.get() as usize];
            tide_icon(icon, 15.0, P::ink3())
        });
        ui_pressable(id, move || vis.set(!vis.get()))
            .w(px(sz))
            .h(px(sz))
            .rounded(px(R::XS))
            .tooltip(tip)
            .hover(|st| st.bg(P::subtle()))
            .active(|st| st.opacity(0.76))
            .items_center()
            .justify_center()
            .child(ic)
    };

    let pwd_pair = move || {
        let sbar = move |i: u8| {
            view().flex_1().h(px(2.5)).rounded(px(R::FULL)).bg(move || {
                match (
                    crate::auth::eval_password_strength(&s.password_new_input.get()),
                    i,
                ) {
                    (1, 0) => P::red(),
                    (2, 0 | 1) => P::amber_text(),
                    (3, _) => P::green(),
                    _ => P::well(),
                }
            })
        };
        let sk = [
            "nshAuthPwdMinHint",
            "nshAuthPwdStrengthWeak",
            "nshAuthPwdStrengthFair",
            "nshAuthPwdStrengthStrong",
        ];
        let str_hint = ui_txt(
            move || s.t(sk[crate::auth::eval_password_strength(&s.password_new_input.get())]),
            11.0,
            FontWeight::MEDIUM,
            P::ink3(),
        );
        let new_in = input()
            .test_id("forgot-new-pw-input")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .bg(P::transparent())
            .value(move || s.password_new_input.get())
            .placeholder(s.tr("nshNewPwHint"))
            .masked(move || !s.forgot_reset_show_pw.get())
            .auto_fill(nsh_core::AutoFill::NewPassword)
            .auto_correct(false)
            .auto_capitalize(nsh_core::AutoCapitalize::None)
            .text_size(px(bsz))
            .text_color(P::ink())
            .disabled(move || s.forgot_reset_busy.get() || s.forgot_reset_sending.get())
            .on_change(move |v: &str| {
                s.password_new_input.set(v.to_string());
                if s.forgot_reset_feedback.with_untracked(Option::is_some) {
                    batch(|| {
                        s.forgot_reset_feedback.set(None);
                        s.forgot_reset_go_register.set(false);
                    });
                }
            })
            .on_submit(move |_: &str| on_submit_reset());
        let new_shell = ui_row(8.0)
            .w_full()
            .h(px(fh))
            .px(px(12.0))
            .rounded(px(fr))
            .bg(P::surface())
            .border_1()
            .border_color(P::line_strong())
            .focus_within(|st| st.border_color(P::accent()))
            .child(new_in)
            .child(pwd_eye("forgot-toggle-new-pw", s.forgot_reset_show_pw));
        let bars = view()
            .w_full()
            .flex_row()
            .gap(px(4.0))
            .child(sbar(0))
            .child(sbar(1))
            .child(sbar(2));
        let new_field = oarchat_dialog_field(
            s.t("nshNewPwHint"),
            Some(view().child(str_hint).into_element()),
            ui_col(6.0).w_full().child(new_shell).child(bars),
        );

        let cs = move || {
            let (a, b) = (s.password_new_input.get(), s.forgot_reset_confirm_pw.get());
            [0, [2, 1][(a == b) as usize]][(!b.is_empty()) as usize]
        };
        let mk = ["nshAuthPwdMatchOk", "nshAuthPwdMatchMismatch"];
        let cfm_hint = ui_txt(
            move || if cs() == 0 { "" } else { s.t(mk[cs() - 1]) },
            11.0,
            FontWeight::MEDIUM,
            P::ink3(),
        )
        .text_color(move || [P::ink3(), P::green(), P::red()][cs()]);
        let cfm_in = input()
            .test_id("forgot-confirm-pw-input")
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .bg(P::transparent())
            .value(move || s.forgot_reset_confirm_pw.get())
            .placeholder(s.tr("nshAuthConfirmPasswordPlaceholder"))
            .masked(move || !s.forgot_reset_show_confirm.get())
            .auto_fill(nsh_core::AutoFill::NewPassword)
            .auto_correct(false)
            .auto_capitalize(nsh_core::AutoCapitalize::None)
            .text_size(px(bsz))
            .text_color(P::ink())
            .disabled(move || s.forgot_reset_busy.get() || s.forgot_reset_sending.get())
            .on_change(move |v: &str| {
                s.forgot_reset_confirm_pw.set(v.to_string());
                if s.forgot_reset_feedback.with_untracked(Option::is_some) {
                    batch(|| {
                        s.forgot_reset_feedback.set(None);
                        s.forgot_reset_go_register.set(false);
                    });
                }
            })
            .on_submit(move |_: &str| on_submit_reset());
        let cfm_shell = ui_row(8.0)
            .w_full()
            .h(px(fh))
            .px(px(12.0))
            .rounded(px(fr))
            .bg(P::surface())
            .border_1()
            .border_color(move || [P::line_strong(), P::green(), P::red()][cs()])
            .focus_within(|st| st.border_color(P::accent()))
            .child(cfm_in)
            .child(pwd_eye(
                "forgot-toggle-confirm-pw",
                s.forgot_reset_show_confirm,
            ));
        let cfm_field = oarchat_dialog_field(
            s.t("nshAuthConfirmPasswordLabel"),
            Some(view().child(cfm_hint).into_element()),
            cfm_shell,
        );
        ui_col(12.0).w_full().child(new_field).child(cfm_field)
    };

    let sub = Some(
        dynamic(move || {
            let k = match mode_memo.get() {
                2 => "nshResetPwRecoverySub",
                1 => "nshResetPwStep2Sub",
                _ => "nshResetPwStep1Sub",
            };
            txt(s.t(k), 12.0, P::ink3()).line_height(px(18.0))
        })
        .into_element(),
    );

    let body = dynamic(move || match mode_memo.get() {
        0 => {
            let em_in = input()
                .test_id("forgot-email-input")
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .bg(P::transparent())
                .value(move || s.auth_email.get())
                .placeholder("name@company.com".to_string())
                .keyboard_type(nsh_core::KeyboardType::Email)
                .auto_fill(nsh_core::AutoFill::Email)
                .auto_capitalize(nsh_core::AutoCapitalize::None)
                .auto_correct(false)
                .text_size(px(bsz))
                .text_color(P::ink())
                .disabled(move || s.forgot_reset_sending.get() || s.forgot_reset_busy.get())
                .on_change(move |v: &str| {
                    s.auth_email.set(v.to_string());
                    if s.forgot_reset_feedback.with_untracked(Option::is_some) {
                        batch(|| {
                            s.forgot_reset_feedback.set(None);
                            s.forgot_reset_go_register.set(false);
                        });
                    }
                })
                .on_submit(move |_: &str| on_send_code());
            let em_shell = ui_row(8.0)
                .w_full()
                .h(px(fh))
                .px(px(12.0))
                .rounded(px(fr))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .focus_within(|st| st.border_color(P::accent()))
                .child(em_in);
            let em_field = oarchat_dialog_field(s.t("nshAuthWorkEmail"), None, em_shell);
            let have_code_row = {
                let b = ui_pressable("forgot-have-code-btn", move || {
                    if s.forgot_reset_sending.get_untracked() || s.forgot_reset_busy.get_untracked()
                    {
                        return;
                    }
                    let em = s.auth_email.get_untracked().trim().to_string();
                    if em.is_empty() {
                        s.forgot_reset_feedback
                            .set(Some((s.tr("nshAuthNeedEmail"), true)));
                        return;
                    }
                    if !crate::live_api::is_valid_lookup_email(&em) {
                        s.forgot_reset_feedback
                            .set(Some((s.tr("nshAuthNeedValidEmail"), true)));
                        return;
                    }
                    batch(|| {
                        s.forgot_reset_feedback.set(None);
                        s.forgot_reset_go_register.set(false);
                        s.forgot_reset_step.set(2);
                    });
                })
                .px(px(8.0))
                .ml(px(-8.0))
                .min_h(px(if touch { 44.0 } else { 28.0 }))
                .rounded(px(R::XS))
                .hover(|st| st.bg(P::accent_soft()))
                .active(|st| st.opacity(0.76))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(ui_txt(
                    s.t("nshResetPwHaveCode"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::accent(),
                ));
                view().w_full().flex_row().items_center().child(b)
            };
            ui_col(12.0)
                .w_full()
                .child(em_field)
                .child(have_code_row)
                .child(feedback_slot())
                .key("forgot-step-1")
        }
        1 => {
            let back = ui_pressable("forgot-back-btn", move || {
                if !s.forgot_reset_busy.get_untracked() && !s.forgot_reset_sending.get_untracked() {
                    batch(|| {
                        s.forgot_reset_req_seq
                            .set(s.forgot_reset_req_seq.get_untracked().wrapping_add(1));
                        s.forgot_reset_feedback.set(None);
                        s.forgot_reset_go_register.set(false);
                        s.auth_reset_token.set(String::new());
                        s.forgot_reset_step.set(1);
                    });
                }
            })
            .ml(px(-6.0))
            .px(px(6.0))
            .min_h(px(if touch { 44.0 } else { 26.0 }))
            .rounded(px(R::XS))
            .hover(|st| st.bg(P::subtle()))
            .active(|st| st.opacity(0.76))
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(tide_icon(I::ArrowLeft, 14.0, P::ink2()))
            .child(ui_txt(
                s.t("nshAuthChangeEmail"),
                12.0,
                FontWeight::MEDIUM,
                P::ink2(),
            ));
            let steps = ui_row(6.0)
                .child(
                    ui_row(4.0)
                        .child(
                            view()
                                .w(px(18.0))
                                .h(px(3.0))
                                .rounded(px(R::FULL))
                                .bg(P::accent_border()),
                        )
                        .child(
                            view()
                                .w(px(18.0))
                                .h(px(3.0))
                                .rounded(px(R::FULL))
                                .bg(P::accent()),
                        ),
                )
                .child(ui_txt("2 / 2", 11.0, FontWeight::MEDIUM, P::ink3()).tabular_nums());
            let top_nav = ui_row(8.0)
                .w_full()
                .justify_between()
                .child(back)
                .child(steps);

            let resend_btn = dynamic(move || {
                let sending = s.forgot_reset_sending.get();
                let busy = s.forgot_reset_busy.get();
                let cur_em = s.auth_email.get().trim().to_ascii_lowercase();
                let cd_em = s.forgot_reset_cooldown_email.get();
                let raw_cd = s.forgot_reset_cooldown_secs.get();
                let cd = if raw_cd > 0 && (cd_em.is_empty() || cd_em == cur_em) {
                    raw_cd
                } else {
                    0
                };
                let can_send = !sending && !busy && cd == 0;
                let lbl = if sending {
                    s.tr("nshAuthSendingCode")
                } else if cd > 0 {
                    s.tr_args("nshAuthResendCountdown", &[("seconds", &cd.to_string())])
                } else {
                    s.tr("nshAuthResendCode")
                };
                ui_pressable("forgot-send-btn", move || {
                    let cur_em_u = s.auth_email.get_untracked().trim().to_ascii_lowercase();
                    let cd_em_u = s.forgot_reset_cooldown_email.get_untracked();
                    let cd_active = s.forgot_reset_cooldown_secs.get_untracked() > 0
                        && (cd_em_u.is_empty() || cd_em_u == cur_em_u);
                    if !s.forgot_reset_sending.get_untracked()
                        && !s.forgot_reset_busy.get_untracked()
                        && !cd_active
                    {
                        on_send_code();
                    }
                })
                .flex_shrink_0()
                .px(px(8.0))
                .min_h(px(if touch { 44.0 } else { 26.0 }))
                .rounded(px(R::XS))
                .cursor(if can_send {
                    Cursor::Pointer
                } else {
                    Cursor::Default
                })
                .hover(move |st| {
                    st.bg(if can_send {
                        P::accent_soft()
                    } else {
                        P::transparent()
                    })
                })
                .active(|st| st.opacity(0.76))
                .items_center()
                .justify_center()
                .child(
                    ui_txt(
                        lbl,
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        if can_send { P::accent() } else { P::ink3() },
                    )
                    .tabular_nums(),
                )
            });
            let email_pill = ui_row(8.0)
                .w_full()
                .px(px(12.0))
                .py(px(if touch { 4.0 } else { 8.0 }))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .justify_between()
                .child(
                    ui_row(8.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .child(
                            view()
                                .flex_shrink_0()
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded(px(R::FULL))
                                .bg(P::green_dot()),
                        )
                        .child(
                            ui_txt(
                                move || s.auth_email.get(),
                                12.0,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            )
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                        ),
                )
                .child(resend_btn);

            let full = move || s.auth_reset_token.with(|c| c.len() == 6);
            let hint_k = ["nshVerifyOtpHint", "nshAuthEmailCodeFilled"];
            let otp_hint = ui_txt(
                move || s.t(hint_k[full() as usize]),
                11.0,
                FontWeight::MEDIUM,
                P::ink3(),
            )
            .text_color(move || [P::ink3(), P::green()][full() as usize]);
            let otp_tiles = crate::auth::email_otp_tiles(
                "forgot-otp-tile",
                "forgot-token-input",
                s.auth_reset_token,
                p,
                move || s.forgot_reset_busy.get() || s.forgot_reset_sending.get(),
                move || {
                    if s.forgot_reset_feedback.with_untracked(Option::is_some) {
                        batch(|| {
                            s.forgot_reset_feedback.set(None);
                            s.forgot_reset_go_register.set(false);
                        });
                    }
                },
                on_submit_reset,
            );
            let otp_field = oarchat_dialog_field(
                s.t("nshAuthEmailCodeLabel"),
                Some(view().child(otp_hint).into_element()),
                otp_tiles,
            );

            ui_col(12.0)
                .w_full()
                .child(top_nav)
                .child(email_pill)
                .child(otp_field)
                .child(pwd_pair())
                .child(feedback_slot())
                .key("forgot-step-2")
        }
        _ => ui_col(12.0)
            .w_full()
            .child(oarchat_dialog_banner(
                "forgot-recovery-banner",
                s.tr("nshResetPwRecoveryBanner"),
                BTone::Success,
            ))
            .child(pwd_pair())
            .child(feedback_slot())
            .key("forgot-recovery"),
    });

    let footer = dynamic(move || {
        let mode = mode_memo.get();
        let sending = s.forgot_reset_sending.get();
        let busy = s.forgot_reset_busy.get();
        let cur_em = s.auth_email.get().trim().to_ascii_lowercase();
        let cd_em = s.forgot_reset_cooldown_email.get();
        let raw_cd = s.forgot_reset_cooldown_secs.get();
        let cd = if raw_cd > 0 && (cd_em.is_empty() || cd_em == cur_em) {
            raw_cd
        } else {
            0
        };
        let cancel_b = oarchat_action_button(
            "forgot-cancel",
            None,
            s.t("cancel"),
            V::Secondary,
            p,
            !sending && !busy,
            compact,
            false,
            on_close,
        );
        let primary_b = if mode == 0 {
            let lbl = if sending {
                s.tr("nshAuthSendingCode")
            } else if cd > 0 {
                s.tr_args("nshAuthResendCountdown", &[("seconds", &cd.to_string())])
            } else {
                s.tr("nshSendResetCode")
            };
            oarchat_action_button(
                "forgot-send-btn",
                None,
                lbl,
                V::Primary,
                p,
                !sending && !busy && cd == 0,
                compact,
                false,
                on_send_code,
            )
        } else {
            let lbl = if mode == 2 {
                s.t("resetPassword")
            } else {
                s.t("nshResetPwSubmit")
            };
            oarchat_action_button(
                "forgot-submit",
                None,
                lbl,
                V::Primary,
                p,
                !sending && !busy,
                compact,
                false,
                on_submit_reset,
            )
        };
        footer_pair(p, cancel_b, primary_b)
    });

    oarchat_rich_dialog_reactive(
        "dialog-forgot-password",
        Some((I::KeyRound, ITone::Neutral)),
        s.t("nshResetPwTitle"),
        sub,
        448.0,
        p,
        move || !s.forgot_reset_busy.get() && !s.forgot_reset_sending.get(),
        on_close,
        body,
        None,
        footer,
    )
}

// ============================================================================
// 6. Change Password Dialog (`_PasswordDialog`: Unverified Guard + Verified OTP)
// ============================================================================

pub fn overlay_change_password(s: ClientStore, p: ViewportProfile) -> View {
    view().absolute().inset_0().child(dynamic(move || {
        let verified = s.current_user_email_verified.get();
        render_change_password_inner(s, p, verified).key(if verified {
            "change-pw-verified"
        } else {
            "change-pw-unverified"
        })
    }))
}

fn render_change_password_inner(s: ClientStore, p: ViewportProfile, verified: bool) -> View {
    let email = s.current_user_email.get_untracked();
    let compact = p.is_compact_overlay();
    let sub = Some(
        txt(
            s.t("settingsAccountChangePasswordSubtitle"),
            12.0,
            P::ink3(),
        )
        .line_height(px(18.0))
        .into_element(),
    );

    if !verified {
        let on_close = move || s.overlay.set(None);
        let msg = s.tr_args(
            "settingsAccountChangePasswordVerifyFirst",
            &[("email", &email)],
        );
        let body = oarchat_dialog_banner("account-password-unverified-banner", msg, BTone::Info);
        let cancel_b = oarchat_action_button(
            "pw-cancel",
            None,
            s.t("cancel"),
            V::Secondary,
            p,
            true,
            compact,
            false,
            on_close,
        );
        let verify_b = oarchat_action_button(
            "pw-go-verify-email",
            None,
            s.t("settingsAccountGoVerifyEmail"),
            V::Primary,
            p,
            true,
            compact,
            false,
            move || s.open_verify_email_dialog(true),
        );
        return oarchat_rich_dialog(
            "dialog-change-password",
            Some((I::KeyRound, ITone::Neutral)),
            s.t("settingsAccountChangePassword"),
            sub,
            432.0,
            p,
            true,
            on_close,
            body,
            None,
            footer_pair(p, cancel_b, verify_b),
        );
    }

    let on_close = move || {
        if !s.password_busy.get_untracked() && !s.password_sending_code.get_untracked() {
            batch(|| {
                s.password_current_input.set(String::new());
                s.password_new_input.set(String::new());
                s.password_confirm_input.set(String::new());
                s.password_code_input.set(String::new());
                s.password_error.set(None);
                s.password_info.set(None);
                s.overlay.set(None);
            });
        }
    };
    let clear_err = move |_: &str| {
        if s.password_error.with_untracked(Option::is_some) {
            s.password_error.set(None);
        }
    };
    let on_save = move || {
        if !s.password_busy.get_untracked() {
            ext::confirm_password_change(
                s,
                s.password_current_input.get_untracked(),
                s.password_new_input.get_untracked(),
                s.password_confirm_input.get_untracked(),
                s.password_code_input.get_untracked(),
            );
        }
    };

    let verified_strip = ui_row(8.0)
        .test_id("account-password-verified-email-strip")
        .w_full()
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(
            view()
                .flex_shrink_0()
                .w(px(8.0))
                .h(px(8.0))
                .rounded(px(R::FULL))
                .bg(P::green()),
        )
        .child(
            ui_txt(
                s.tr_args("settingsAccountVerifiedEmailStrip", &[("email", &email)]),
                12.0,
                FontWeight::MEDIUM,
                P::ink2(),
            )
            .flex_1()
            .min_w(px(0.0))
            .truncate(),
        );

    let f_cur = oarchat_dialog_field(
        s.t("settingsAccountCurrentPassword"),
        None,
        icon_text_field(
            "pw-current-input",
            s.password_current_input,
            s.tr("settingsAccountCurrentPassword"),
            None,
            p,
            true,
            false,
            move || s.password_busy.get(),
            || false,
            clear_err,
            || {},
        ),
    );
    let f_new = oarchat_dialog_field(
        s.t("settingsAccountNewPassword"),
        None,
        icon_text_field(
            "pw-new-input",
            s.password_new_input,
            s.tr("settingsAccountNewPassword"),
            None,
            p,
            true,
            false,
            move || s.password_busy.get(),
            || false,
            clear_err,
            || {},
        ),
    );
    let f_cfm = oarchat_dialog_field(
        s.t("settingsAccountConfirmPassword"),
        None,
        icon_text_field(
            "pw-confirm-input",
            s.password_confirm_input,
            s.tr("settingsAccountConfirmPassword"),
            None,
            p,
            true,
            false,
            move || s.password_busy.get(),
            || false,
            clear_err,
            || {},
        ),
    );

    let stack_code = p.width < 340.0 || (p.width < 380.0 && p.text_scale >= 1.2);
    let code_inp = icon_text_field(
        "pw-code-input",
        s.password_code_input,
        s.tr("settingsAccountEmailVerificationCodeHint"),
        None,
        p,
        false,
        true,
        move || s.password_busy.get(),
        || false,
        move |raw: &str| {
            let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).take(6).collect();
            if digits != raw {
                s.password_code_input.set(digits);
            }
            if s.password_error.with_untracked(Option::is_some) {
                s.password_error.set(None);
            }
        },
        on_save,
    );
    let send_btn = dynamic(move || {
        let sending = s.password_sending_code.get();
        let busy = s.password_busy.get();
        let cooldown = s.password_cooldown_secs.get();
        let send_lbl = if cooldown > 0 {
            s.tr_args(
                "settingsAccountResendCodeCountdown",
                &[("seconds", &cooldown.to_string())],
            )
        } else {
            s.tr("settingsAccountSendVerificationCode")
        };
        oarchat_action_button(
            "pw-send-code",
            None,
            send_lbl,
            V::Secondary,
            p,
            !sending && !busy && cooldown == 0,
            stack_code,
            false,
            move || ext::send_password_change_code(s),
        )
    });
    let code_ctrl = if stack_code {
        ui_col(8.0).w_full().child(code_inp).child(send_btn)
    } else {
        ui_row(8.0)
            .w_full()
            .child(view().flex_1().min_w(px(0.0)).child(code_inp))
            .child(view().flex_shrink_0().child(send_btn))
    };
    let f_code = oarchat_dialog_field(s.t("settingsAccountEmailVerificationCode"), None, code_ctrl);

    let banner_slot = dynamic(move || {
        if let Some(msg) = s.password_error.get() {
            oarchat_dialog_banner("account-password-error-banner", msg, BTone::Error)
        } else if let Some(msg) = s.password_info.get() {
            oarchat_dialog_banner("account-password-code-sent-banner", msg, BTone::Success)
        } else {
            view()
        }
    });
    let body = ui_col(12.0)
        .w_full()
        .child(verified_strip)
        .child(f_cur)
        .child(f_new)
        .child(f_cfm)
        .child(f_code)
        .child(banner_slot);

    let footer = dynamic(move || {
        let busy = s.password_busy.get();
        let cancel_b = oarchat_action_button(
            "pw-cancel",
            None,
            s.t("cancel"),
            V::Secondary,
            p,
            !busy,
            compact,
            false,
            on_close,
        );
        let save_b = oarchat_action_button(
            "pw-submit",
            None,
            s.t("settingsAccountChangePasswordConfirmCta"),
            V::Primary,
            p,
            !busy,
            compact,
            false,
            on_save,
        );
        footer_pair(p, cancel_b, save_b)
    });
    oarchat_rich_dialog_reactive(
        "dialog-change-password",
        Some((I::KeyRound, ITone::Neutral)),
        s.t("settingsAccountChangePassword"),
        sub,
        432.0,
        p,
        move || !s.password_busy.get() && !s.password_sending_code.get(),
        on_close,
        body,
        None,
        footer,
    )
}

// ============================================================================
// 7. Active Sessions / Login Devices Dialog (`_SessionsDialog`)
// ============================================================================

fn session_platform_icon(it: &DeviceSessionItem) -> I {
    let plat = it.platform.to_ascii_lowercase();
    let name = it.device_name.to_ascii_lowercase();
    if matches!(plat.as_str(), "ios" | "android") {
        return I::Smartphone;
    }
    if plat == "macos" {
        return I::Laptop;
    }
    if matches!(plat.as_str(), "windows" | "linux") {
        return I::Monitor;
    }
    if plat == "web" {
        return I::Globe;
    }
    if name.contains("iphone")
        || name.contains("ipad")
        || name.contains("android")
        || name.contains("ios")
    {
        return I::Smartphone;
    }
    if name.contains("mac") {
        return I::Laptop;
    }
    if name.contains("windows") || name.contains("linux") {
        return I::Monitor;
    }
    if name.contains("web") || name.contains("chrome") || name.contains("safari") {
        return I::Globe;
    }
    I::Devices
}

fn session_subtitle(s: ClientStore, it: &DeviceSessionItem) -> String {
    let locale = s.locale.get();
    let last_active = it.last_used_at.map(|dt| {
        s.tr_args(
            "settingsAccountSessionLastActive",
            &[("time", &format_local_short_datetime(locale, dt))],
        )
    });
    let ip = it.ip.trim();
    match (last_active, !ip.is_empty() && ip != "-") {
        (Some(la), true) => format!("{la} · {ip}"),
        (Some(la), false) => la,
        (None, true) => ip.to_string(),
        (None, false) => "—".to_string(),
    }
}

pub fn overlay_manage_sessions(s: ClientStore, p: ViewportProfile) -> View {
    let narrow = p.is_compact_overlay();
    let touch = p.is_touch || narrow;
    let is_busy = move || {
        s.sessions_loading.get()
            || s.sessions_revoking_others.get()
            || s.sessions_revoking_ids.with(|set| !set.is_empty())
    };
    let on_close = move || {
        if !s.sessions_loading.get_untracked()
            && !s.sessions_revoking_others.get_untracked()
            && s.sessions_revoking_ids.with_untracked(|set| set.is_empty())
        {
            s.close_overlay();
        }
    };

    let body = dynamic(move || {
        let loading = s.sessions_loading.get();
        let err = s.sessions_error.get();
        let revoking_others = s.sessions_revoking_others.get();
        let revoking_ids = s.sessions_revoking_ids.get();
        let sessions = s.active_sessions.get();
        let current_sessions: Vec<DeviceSessionItem> =
            sessions.iter().filter(|it| it.current).cloned().collect();
        let other_sessions: Vec<DeviceSessionItem> =
            sessions.iter().filter(|it| !it.current).cloned().collect();
        let has_other = !other_sessions.is_empty();

        let section_lbl = |lbl: String| {
            view().w_full().pl(px(2.0)).pb(px(8.0)).child(ui_txt(
                lbl,
                T::CAPTION,
                FontWeight::SEMIBOLD,
                P::ink3(),
            ))
        };
        let current_badge = || {
            ui_row(5.0)
                .flex_shrink_0()
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(R::FULL))
                .bg(P::green_soft())
                .child(
                    view()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(P::green()),
                )
                .child(ui_txt(
                    s.t("settingsAccountSessionCurrentBadge"),
                    11.0,
                    FontWeight::SEMIBOLD,
                    P::green(),
                ))
        };

        let mut body = ui_col(0.0).w_full();
        if let Some(ref msg) = err {
            body = body.child(view().w_full().pb(px(12.0)).child(oarchat_dialog_banner(
                "sessions-error-banner",
                msg.clone(),
                BTone::Error,
            )));
        }
        if loading {
            let sk_row = |tw: f32, sw: f32, show_btn: bool| {
                let mut r = ui_row(12.0)
                    .w_full()
                    .px(px(14.0))
                    .py(px(12.0))
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(38.0))
                            .h(px(38.0))
                            .rounded(px(10.0))
                            .bg(P::well()),
                    )
                    .child(
                        ui_col(6.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                view()
                                    .w(relative(tw))
                                    .h(px(12.0))
                                    .rounded(px(4.5))
                                    .bg(P::well()),
                            )
                            .child(
                                view()
                                    .w(relative(sw))
                                    .h(px(10.0))
                                    .rounded(px(4.0))
                                    .bg(P::subtle()),
                            ),
                    );
                if show_btn {
                    r = r.child(
                        view()
                            .flex_shrink_0()
                            .w(px(54.0))
                            .h(px(26.0))
                            .rounded(px(R::SM))
                            .bg(P::subtle()),
                    );
                }
                r
            };
            let card = ui_col(0.0)
                .w_full()
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .overflow_hidden()
                .child(sk_row(0.48, 0.76, false))
                .child(ui_divider())
                .child(sk_row(0.42, 0.68, true))
                .child(ui_divider())
                .child(sk_row(0.56, 0.72, true));
            let sk = ui_col(10.0)
                .test_id("sessions-loading-skeleton")
                .w_full()
                .py(px(4.0))
                .child(
                    view()
                        .w(px(88.0))
                        .h(px(11.0))
                        .rounded(px(4.0))
                        .bg(P::well()),
                )
                .child(card);
            body = body.child(skeleton_pulse(sk, p.reduce_motion));
        } else if sessions.is_empty() {
            body = body.child(center_v(view().w_full().py(px(24.0))).child(txt(
                s.t("settingsAccountSessionsEmpty"),
                T::SUBHEAD,
                P::ink3(),
            )));
        } else {
            if !current_sessions.is_empty() {
                body = body.child(section_lbl(s.tr("settingsAccountSessionsCurrentSection")));
                for (idx, it) in current_sessions.iter().enumerate() {
                    let title = it.display_title(s.t("settingsAccountSessionUnknownDevice"));
                    let sub = session_subtitle(s, it);
                    let ic_box = center_v(
                        view()
                            .flex_shrink_0()
                            .w(px(38.0))
                            .h(px(38.0))
                            .rounded(px(10.0))
                            .bg(P::accent_soft()),
                    )
                    .child(tide_icon(
                        session_platform_icon(it),
                        18.0,
                        P::accent(),
                    ));
                    let title_el = if narrow {
                        view()
                            .w_full()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(ui_txt(
                                title,
                                T::BODY_DESKTOP,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            ))
                            .child(current_badge())
                    } else {
                        view().w_full().child(
                            ui_txt(title, T::BODY_DESKTOP, FontWeight::SEMIBOLD, P::ink())
                                .truncate(),
                        )
                    };
                    let info = ui_col(3.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(title_el)
                        .child(txt(sub, T::CAPTION, P::ink3()).tabular_nums().truncate());
                    let mut card = ui_row(12.0)
                        .test_id(&format!("account-session-tile-{}", it.id))
                        .w_full()
                        .px(px(if narrow { 12.0 } else { 14.0 }))
                        .py(px(if narrow { 12.0 } else { 13.0 }))
                        .rounded(px(R::MD))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::accent_border())
                        .child(ic_box)
                        .child(info);
                    if !narrow {
                        card = card.child(current_badge());
                    }
                    if idx > 0 {
                        card = card.mt(px(8.0));
                    }
                    body = body.child(card);
                }
            }
            if has_other {
                let gap_top = if current_sessions.is_empty() {
                    0.0
                } else {
                    16.0
                };
                let other_hdr = view().w_full().pt(px(gap_top)).child(section_lbl(s.tr_args(
                    "settingsAccountSessionsOtherSection",
                    &[("count", &other_sessions.len().to_string())],
                )));
                let mut group = view()
                    .test_id("account-sessions-other-group")
                    .w_full()
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .overflow_hidden()
                    .flex_col();
                for (idx, it) in other_sessions.iter().enumerate() {
                    if idx > 0 {
                        group = group.child(
                            view()
                                .w_full()
                                .pl(px(if narrow { 60.0 } else { 62.0 }))
                                .child(ui_divider()),
                        );
                    }
                    let sid = it.id.clone();
                    let title = it.display_title(s.t("settingsAccountSessionUnknownDevice"));
                    let dev_for_cfm = title.clone();
                    let sub = session_subtitle(s, it);
                    let is_revoking = revoking_ids.contains(&sid);
                    let ic_box = center_v(
                        view()
                            .flex_shrink_0()
                            .w(px(36.0))
                            .h(px(36.0))
                            .rounded(px(10.0))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line()),
                    )
                    .child(tide_icon(
                        session_platform_icon(it),
                        17.0,
                        P::ink2(),
                    ));
                    let info = ui_col(3.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(ui_txt(title, 13.0, FontWeight::SEMIBOLD, P::ink()).truncate())
                        .child(txt(sub, T::CAPTION, P::ink3()).tabular_nums().truncate());
                    let btn_vp = ViewportProfile {
                        is_touch: touch,
                        ..p
                    };
                    let revoke_btn = oarchat_action_button(
                        &format!("revoke-sess-{sid}"),
                        None,
                        s.t("settingsAccountSessionRevoke"),
                        V::DangerSoft,
                        btn_vp,
                        !revoking_others && !is_revoking,
                        false,
                        true,
                        move || {
                            s.overlay.set(Some(AO::ConfirmRevokeSession {
                                session_id: sid.clone(),
                                device_label: dev_for_cfm.clone(),
                            }));
                        },
                    );
                    let row = ui_row(10.0)
                        .test_id(&format!("account-session-tile-{}", it.id))
                        .w_full()
                        .px(px(if narrow { 12.0 } else { 14.0 }))
                        .py(px(if narrow { 10.0 } else { 11.0 }))
                        .hover(|st| st.bg(P::well()))
                        .child(ic_box)
                        .child(info)
                        .child(view().flex_shrink_0().child(revoke_btn));
                    group = group.child(row);
                }
                body = body.child(other_hdr).child(group);
            }
        }
        body
    });

    let lead = (!narrow).then(|| {
        dynamic(move || {
            let busy = is_busy();
            let has_other = s.active_sessions.with(|xs| xs.iter().any(|it| !it.current));
            if !has_other {
                return view();
            }
            oarchat_action_button(
                "sessions-revoke-others",
                Some(I::LogOut),
                s.t("settingsAccountSessionsRevokeOthers"),
                V::DangerSoft,
                p,
                !busy,
                false,
                false,
                move || s.overlay.set(Some(AO::ConfirmRevokeOtherSessions)),
            )
        })
        .into_element()
    });
    let actions = dynamic(move || {
        let loading = s.sessions_loading.get();
        let has_err = s.sessions_error.with(Option::is_some);
        let busy = is_busy();
        let done_b = oarchat_action_button(
            "sessions-close",
            None,
            s.t("settingsAccountSessionsDone"),
            V::Secondary,
            p,
            !busy,
            narrow,
            false,
            on_close,
        );
        let main_acts = if has_err && !loading {
            let retry_b = oarchat_action_button(
                "sessions-retry",
                None,
                s.t("settingsBillingRetry"),
                V::Secondary,
                p,
                !busy,
                narrow,
                false,
                move || live_api::fetch_active_sessions(s),
            );
            footer_pair(p, retry_b, done_b)
        } else {
            done_b
        };
        if narrow {
            let has_other = s.active_sessions.with(|xs| xs.iter().any(|it| !it.current));
            if has_other {
                let revoke_others = oarchat_action_button(
                    "sessions-revoke-others",
                    Some(I::LogOut),
                    s.t("settingsAccountSessionsRevokeOthers"),
                    V::DangerSoft,
                    p,
                    !busy,
                    true,
                    false,
                    move || s.overlay.set(Some(AO::ConfirmRevokeOtherSessions)),
                );
                ui_col(10.0).w_full().child(revoke_others).child(main_acts)
            } else {
                main_acts
            }
        } else {
            main_acts
        }
    });

    let sub = Some(
        txt(s.t("settingsAccountSessionsDescription"), 12.0, P::ink3())
            .line_height(px(18.0))
            .into_element(),
    );
    oarchat_rich_dialog_reactive(
        "dialog-manage-sessions",
        Some((I::Devices, ITone::Neutral)),
        s.t("settingsAccountSessionsTitle"),
        sub,
        520.0,
        p,
        move || !is_busy(),
        on_close,
        body,
        lead,
        actions,
    )
}
