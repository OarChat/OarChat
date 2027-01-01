//! Scheduled Messages & `/remind` Manager and Custom Schedule Dialog (Desktop & Mobile).

use crate::integrations_api;
use crate::state::{ActiveOverlay, ClientStore};
use nsh_core::prelude::*;
use oarchat_i18n::formatters::format_local_short_datetime;
use oarchat_protocol::ScheduledMessageDto;
use oarchat_theme::{OpsToastTone, TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, TideAdaptivePalette as P, TideIcon as I, ViewportProfile,
    oarchat_button, oarchat_confirm_dialog, oarchat_dialog, oarchat_input, oarchat_switch,
    oarchat_textarea, tide_icon, ui_col, ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

fn recurrence_label(store: ClientStore, rec: &str) -> String {
    match rec {
        "daily" => store.tr("schedulesRecurrenceDaily"),
        "weekdays" => store.tr("schedulesRecurrenceWeekdays"),
        "weekly" => store.tr("schedulesRecurrenceWeekly"),
        "monthly" => store.tr("schedulesRecurrenceMonthly"),
        _ => store.tr("schedulesRecurrenceNone"),
    }
}

fn render_schedule_row(store: ClientStore, item: ScheduledMessageDto, p: ViewportProfile) -> View {
    let touch = p.is_touch;
    let loc = store.locale.get_untracked();
    let sid = item.id;
    let is_paused = item.status == "paused";
    let is_failed = item.status == "failed";
    let when_str = format_local_short_datetime(loc, item.next_run_at);
    let rec_str = recurrence_label(store, &item.recurrence);

    let mut meta = ui_row(6.0)
        .w_full()
        .flex_wrap()
        .items_center()
        .child(
            ui_row(4.0)
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .items_center()
                .child(tide_icon(I::Hash, 10.5, P::ink3()))
                .child(ui_txt(
                    item.channel_name.clone(),
                    11.0,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                )),
        )
        .child(
            ui_row(4.0)
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(P::accent_soft())
                .border_1()
                .border_color(P::accent_border())
                .items_center()
                .child(tide_icon(I::Clock, 10.5, P::accent()))
                .child(
                    ui_txt(when_str, 11.0, FontWeight::MEDIUM, P::accent()).font_family(F::MONO),
                ),
        )
        .child(
            view()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .child(ui_txt(rec_str, 11.0, FontWeight::MEDIUM, P::ink3())),
        );

    if item.target_ephemeral_user_id.is_some() {
        meta = meta.child(
            ui_row(3.0)
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .items_center()
                .child(tide_icon(I::EyeOff, 10.0, P::ink3()))
                .child(ui_txt(
                    store.t("schedulesTargetSelf"),
                    11.0,
                    FontWeight::MEDIUM,
                    P::ink3(),
                )),
        );
    }
    if is_paused {
        meta = meta.child(
            view()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(P::amber_soft())
                .border_1()
                .border_color(P::amber_border())
                .child(ui_txt(
                    store.t("schedulesPausedBadge"),
                    11.0,
                    FontWeight::SEMIBOLD,
                    P::amber_text(),
                )),
        );
    } else if is_failed {
        meta = meta.child(
            view()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(P::red_soft())
                .border_1()
                .border_color(P::red())
                .child(ui_txt(
                    store.t("schedulesFailedBadge"),
                    11.0,
                    FontWeight::SEMIBOLD,
                    P::red(),
                )),
        );
    }

    let send_now_btn = oarchat_button(
        &format!("sched-send-now-{sid}"),
        store.t("schedulesSendNow"),
        V::Secondary,
        p,
        move || integrations_api::send_scheduled_message_now(store, sid),
    );
    let pause_btn = oarchat_button(
        &format!("sched-pause-{sid}"),
        store.t(if is_paused {
            "schedulesResume"
        } else {
            "schedulesPause"
        }),
        V::Ghost,
        p,
        move || integrations_api::toggle_pause_scheduled_message(store, sid, !is_paused),
    );
    let del_btn = oarchat_button(
        &format!("sched-del-{sid}"),
        store.t("cancel"),
        V::Ghost,
        p,
        move || {
            store
                .overlay
                .set(Some(ActiveOverlay::ConfirmDeleteScheduled {
                    schedule_id: sid,
                }));
        },
    );

    let mut actions = ui_row(6.0)
        .w_full()
        .flex_wrap()
        .justify_end()
        .child(send_now_btn)
        .child(pause_btn)
        .child(del_btn);
    if touch {
        actions = actions.pt(px(2.0));
    }

    ui_col(8.0)
        .test_id(&format!("schedule-row-{sid}"))
        .w_full()
        .p(px(12.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(meta)
        .child(
            text(item.text)
                .text_size(px(13.0))
                .line_height(px(20.0))
                .text_color(P::ink()),
        )
        .child(actions)
}

/// Centered rich dialog listing all queued one-shot and recurring scheduled messages.
pub(crate) fn overlay_scheduled_messages(store: ClientStore, p: ViewportProfile) -> View {
    let list_view = dynamic(move || {
        let _loc = store.locale.get();
        let all = store.scheduled_messages.get();
        if all.is_empty() {
            return ui_col(6.0)
                .test_id("schedules-empty-state")
                .w_full()
                .py(px(28.0))
                .px(px(12.0))
                .items_center()
                .child(tide_icon(I::Clock, 28.0, P::ink4()))
                .child(ui_txt(
                    store.t("schedulesEmptyTitle"),
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                ))
                .child(
                    text(store.t("schedulesEmptySub"))
                        .text_size(px(T::CAPTION))
                        .line_height(px(18.0))
                        .text_color(P::ink3()),
                );
        }
        let once: Vec<ScheduledMessageDto> = all
            .iter()
            .filter(|x| x.recurrence == "none")
            .cloned()
            .collect();
        let rec: Vec<ScheduledMessageDto> = all
            .iter()
            .filter(|x| x.recurrence != "none")
            .cloned()
            .collect();
        let mut col = ui_col(12.0).w_full();
        if !once.is_empty() {
            col = col.child(ui_txt(
                store.t("schedulesSectionOnce"),
                11.0,
                FontWeight::SEMIBOLD,
                P::ink3(),
            ));
            for item in once {
                col = col.child(render_schedule_row(store, item, p));
            }
        }
        if !rec.is_empty() {
            col = col.child(ui_txt(
                store.t("schedulesSectionRecurring"),
                11.0,
                FontWeight::SEMIBOLD,
                P::ink3(),
            ));
            for item in rec {
                col = col.child(render_schedule_row(store, item, p));
            }
        }
        col
    });

    let body = list_view;

    let new_btn = oarchat_button(
        "schedules-new-btn",
        store.t("schedulesNewButton"),
        V::Primary,
        p,
        move || {
            let cid = store.active_channel_id.get_untracked();
            let (when, _) = integrations_api::preset_schedule_time(1);
            store.schedule_draft_text.set(String::new());
            store.schedule_draft_when.set(
                when.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string(),
            );
            store.schedule_draft_recurrence.set("none".to_string());
            store.schedule_draft_ephemeral.set(false);
            store.overlay.set(Some(ActiveOverlay::ScheduleComposer {
                channel_id: cid,
                parent_id: None,
            }));
        },
    );
    let close_btn = oarchat_button(
        "schedules-close-btn",
        store.t("done"),
        V::Secondary,
        p,
        move || store.overlay.set(None),
    );
    let footer = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .justify_end()
        .child(close_btn)
        .child(new_btn);

    oarchat_dialog(
        "dialog-scheduled-messages",
        store.t("schedulesTitle"),
        Some(store.t("schedulesSubtitle")),
        p,
        body,
        footer,
    )
}

/// Custom date, recurrence, and ephemeral visibility scheduler modal.
pub(crate) fn overlay_schedule_composer(
    store: ClientStore,
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    p: ViewportProfile,
) -> View {
    let touch = p.is_touch;
    let msg_input = oarchat_textarea(
        "schedule-composer-text",
        store.schedule_draft_text,
        store.t("scheduleFieldMessageHint"),
        p,
        76.0,
        180.0,
    )
    .w_full();
    let when_input = oarchat_input(
        "schedule-composer-when",
        store.schedule_draft_when,
        "2026-05-01 09:00",
        p,
        false,
    );

    let rec_options: [(&'static str, &'static str); 5] = [
        ("none", "schedulesRecurrenceNone"),
        ("daily", "schedulesRecurrenceDaily"),
        ("weekdays", "schedulesRecurrenceWeekdays"),
        ("weekly", "schedulesRecurrenceWeekly"),
        ("monthly", "schedulesRecurrenceMonthly"),
    ];
    let mut rec_chips = view().w_full().flex_row().flex_wrap().gap(px(6.0));
    for (val, key) in rec_options {
        let val_s = val.to_string();
        let val_chk = val.to_string();
        let chip = ui_pressable(&format!("sched-rec-{val}"), move || {
            store.schedule_draft_recurrence.set(val_s.clone());
        })
        .min_h(px([32.0, 44.0][touch as usize]))
        .px(px(12.0))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border(px(1.5))
        .border_color(move || {
            if store.schedule_draft_recurrence.with(|r| r == &val_chk) {
                P::selection_border()
            } else {
                P::line()
            }
        })
        .items_center()
        .justify_center()
        .child(ui_txt(store.t(key), 12.0, FontWeight::MEDIUM, P::ink()));
        rec_chips = rec_chips.child(chip);
    }

    let eph_row = ui_row(10.0)
        .w_full()
        .min_h(px([36.0, 44.0][touch as usize]))
        .justify_between()
        .items_center()
        .child(
            ui_txt(
                store.t("scheduleFieldEphemeral"),
                13.0,
                FontWeight::MEDIUM,
                P::ink(),
            )
            .flex_1(),
        )
        .child(oarchat_switch(
            "schedule-composer-ephemeral-toggle",
            store.schedule_draft_ephemeral,
            move |_| {},
        ));

    let body = ui_col(12.0)
        .w_full()
        .child(
            ui_col(4.0)
                .w_full()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .justify_between()
                        .items_center()
                        .child(ui_txt(
                            store.t("scheduleFieldMessage"),
                            12.0,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(crate::composer::render_quiet_char_counter(
                            store,
                            "schedule-composer-char-counter",
                            store.schedule_draft_text,
                            touch,
                        )),
                )
                .child(msg_input),
        )
        .child(
            ui_col(4.0)
                .w_full()
                .child(ui_txt(
                    store.t("scheduleFieldWhen"),
                    12.0,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(when_input),
        )
        .child(
            ui_col(4.0)
                .w_full()
                .child(ui_txt(
                    store.t("scheduleFieldRecurrence"),
                    12.0,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(rec_chips),
        )
        .child(eph_row);

    let on_submit = move || {
        if store.schedule_draft_busy.get_untracked() {
            return;
        }
        let text = store.schedule_draft_text.get_untracked().trim().to_string();
        if text.is_empty() {
            return;
        }
        let max_chars = store.effective_max_message_chars_untracked();
        if text.chars().count() > max_chars {
            let max_s = crate::state::format_grouped_usize(max_chars);
            store.show_toast(
                store.tr_args("composerOverLimitToast", &[("max", &max_s)]),
                OpsToastTone::Warning,
            );
            return;
        }
        let raw_when = store.schedule_draft_when.get_untracked();
        let Some(when_utc) = integrations_api::parse_local_datetime_input(&raw_when) else {
            store.show_toast(store.tr("scheduleFieldWhen"), OpsToastTone::Warning);
            return;
        };
        if when_utc <= chrono::Utc::now() {
            let loc = store.locale.get_untracked();
            store.show_toast(
                oarchat_i18n::api_error_text::api_error_text(loc, "schedule_time_in_past", None),
                OpsToastTone::Warning,
            );
            return;
        }
        let rec = store.schedule_draft_recurrence.get_untracked();
        let eph = store.schedule_draft_ephemeral.get_untracked();
        integrations_api::create_scheduled_message_with_origin(
            store,
            channel_id,
            parent_id,
            text,
            when_utc,
            rec,
            eph,
            false,
            integrations_api::ScheduleCreateOrigin::ScheduleComposerDialog,
        );
    };

    let cancel = oarchat_button(
        "schedule-composer-cancel",
        store.t("cancel"),
        V::Secondary,
        p,
        move || {
            if !store.schedule_draft_busy.get_untracked() {
                store.overlay.set(None);
            }
        },
    );
    let submit = oarchat_button(
        "schedule-composer-submit",
        store.t("create"),
        V::Primary,
        p,
        on_submit,
    );
    let footer = ui_row(8.0)
        .w_full()
        .justify_end()
        .child(cancel)
        .child(submit);

    oarchat_dialog(
        "dialog-schedule-composer",
        store.t("scheduleDialogTitle"),
        Some(store.t("scheduleDialogSub")),
        p,
        body,
        footer,
    )
}

pub(crate) fn overlay_confirm_delete_scheduled(
    store: ClientStore,
    schedule_id: Uuid,
    p: ViewportProfile,
) -> View {
    oarchat_confirm_dialog(
        "dialog-confirm-delete-scheduled",
        store.t("schedulesDeleteConfirmTitle"),
        store.t("schedulesDeleteConfirmBody"),
        store.t("cancel"),
        store.t("delete"),
        true,
        p,
        move || store.overlay.set(Some(ActiveOverlay::ScheduledMessages)),
        move || {
            integrations_api::delete_scheduled_message(store, schedule_id);
            store.overlay.set(Some(ActiveOverlay::ScheduledMessages));
        },
    )
}
