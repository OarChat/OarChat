//! 1:1 Quiet Precision v5.0 (Tide Slate) Workspace Plan & Billing settings view.
//! Mirrors the reference Flutter `BillingPage` across desktop, tablet, mobile,
//! and ultra-compact (`320px @ 130%`) viewports while upholding the single
//! primary CTA restraint (`AGENTS.md`).

use crate::state::{ClientStore, SettingsSection};
use crate::{live_api, live_api_ext};
use nsh_core::prelude::*;
use oarchat_i18n::formatters::format_local_date;
use oarchat_protocol::billing::{BillingOfferDto, WorkspaceBillingDto};
use oarchat_theme::TideRadius as R;
use oarchat_ui::{
    OarChatButtonVariant as BVar, TideAdaptivePalette as P, TideIcon as I, ViewportProfile,
    oarchat_action_button, skeleton_pulse, tide_icon, ui_col, ui_divider, ui_pressable, ui_row,
    ui_txt,
};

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

pub(crate) fn billing_plan_label(store: ClientStore, raw_tier: &str) -> Option<String> {
    let tier = raw_tier.trim().to_ascii_lowercase();
    if tier.is_empty() {
        return None;
    }
    Some(match tier.as_str() {
        "free" => store.tr("settingsBillingPlanFree"),
        "team" => store.tr("settingsBillingPlanTeam"),
        "business" => store.tr("settingsBillingPlanBusiness"),
        "pro" => store.tr("settingsBillingPlanLegacyPro"),
        "enterprise" => store.tr("settingsBillingPlanLegacyEnterprise"),
        "official" => store.tr("settingsBillingPlanOfficial"),
        "push_relay_addon" => store.tr("settingsBillingPushRelayTitle"),
        "self_hosted_pro" => "Self-Hosted Pro".to_string(),
        "self_hosted_business" => "Self-Hosted Business".to_string(),
        _ => tier.to_ascii_uppercase(),
    })
}

pub(crate) fn format_billing_money(currency: &str, amount_display: &str) -> String {
    let code = currency.trim().to_ascii_uppercase();
    let trimmed = amount_display.trim();
    let clean = trimmed.strip_suffix(".00").unwrap_or(trimmed);
    let prefix = match code.as_str() {
        "USD" | "" => "$",
        "EUR" => "€",
        "GBP" => "£",
        "JPY" | "CNY" => "¥",
        _ => return format!("{code} {clean}"),
    };
    format!("{prefix}{clean}")
}

pub(crate) fn format_storage_bytes(bytes: i64) -> String {
    if bytes <= 0 {
        return "0 B".to_string();
    }
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    const TB: f64 = GB * 1024.0;
    let b = bytes as f64;
    if b >= TB {
        let val = b / TB;
        if val >= 10.0 || (val - val.round()).abs() < 1e-9 {
            format!("{val:.0} TB")
        } else {
            format!("{val:.1} TB")
        }
    } else if b >= GB {
        let val = b / GB;
        if (val - val.round()).abs() < 1e-9 {
            format!("{val:.0} GB")
        } else {
            format!("{val:.1} GB")
        }
    } else if b >= MB {
        let val = b / MB;
        if val >= 100.0 || (val - val.round()).abs() < 1e-9 {
            format!("{val:.0} MB")
        } else {
            format!("{val:.1} MB")
        }
    } else if b >= KB {
        format!("{:.0} KB", (b / KB).round())
    } else {
        format!("{bytes} B")
    }
}

pub(crate) fn format_upload_limit_label(bytes: i64) -> String {
    const GIB: i64 = 1024 * 1024 * 1024;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes >= GIB && bytes % GIB == 0 {
        return format!("{} GB", bytes / GIB);
    }
    let mb = ((bytes as f64 / MIB).round() as i64).clamp(1, 100_000);
    format!("{mb} MB")
}

fn billing_currency(billing: &WorkspaceBillingDto) -> String {
    if let Some(first) = billing.offers.first() {
        let c = first.currency.trim();
        if !c.is_empty() {
            return c.to_ascii_uppercase();
        }
    }
    if let Some(sub) = billing.subscription.as_ref() {
        let c = sub.currency.trim();
        if !c.is_empty() {
            return c.to_ascii_uppercase();
        }
    }
    "USD".to_string()
}

fn is_test_mode(billing: &WorkspaceBillingDto) -> bool {
    matches!(
        billing.environment.trim().to_ascii_lowercase().as_str(),
        "test" | "sandbox"
    )
}

fn offer_by_code<'a>(billing: &'a WorkspaceBillingDto, code: &str) -> Option<&'a BillingOfferDto> {
    billing.offers.iter().find(|o| o.code == code)
}

fn subscription_status_label(store: ClientStore, billing: &WorkspaceBillingDto) -> String {
    if billing.self_hosted_unrestricted {
        return store.tr("settingsBillingStatusSelfHosted");
    }
    match billing.lifecycle_status.as_str() {
        "trialing" => return store.tr("settingsBillingStatusTrialing"),
        "grace_period" => return store.tr("settingsBillingStatusGracePeriod"),
        "read_only_frozen" => return store.tr("settingsBillingStatusFrozen"),
        "sponsored" => return store.tr("settingsBillingStatusSponsored"),
        _ => {}
    }
    let Some(sub) = billing.subscription.as_ref() else {
        return if billing.plan_tier == "free" {
            store.tr("settingsBillingStatusFree")
        } else {
            store.tr("settingsBillingStatusActive")
        };
    };
    match sub.status.as_str() {
        "active" => store.tr("settingsBillingStatusActive"),
        "canceling" => store.tr("settingsBillingStatusCanceling"),
        "past_due" => store.tr("settingsBillingStatusPastDue"),
        "canceled" => store.tr("settingsBillingStatusCanceled"),
        other => other.to_string(),
    }
}

fn resolved_is_yearly(store: ClientStore, billing: &WorkspaceBillingDto) -> bool {
    store.billing_user_selected_yearly.get().unwrap_or_else(|| {
        billing
            .subscription
            .as_ref()
            .is_none_or(|s| s.billing_period == "yearly")
    })
}

fn active_founding_offer(
    billing: &WorkspaceBillingDto,
    is_yearly: bool,
) -> Option<&BillingOfferDto> {
    if is_yearly {
        offer_by_code(billing, "team_founding_yearly")
            .filter(|o| o.available)
            .or_else(|| offer_by_code(billing, "team_founding").filter(|o| o.available))
    } else {
        offer_by_code(billing, "team_founding")
            .filter(|o| o.available)
            .or_else(|| offer_by_code(billing, "team_founding_yearly").filter(|o| o.available))
    }
}

fn billing_content_width(vp: ViewportProfile, is_compact_shell: bool) -> f32 {
    if is_compact_shell {
        (vp.width - 32.0).max(200.0)
    } else {
        (vp.width - 228.0 - 96.0).clamp(240.0, 820.0)
    }
}

fn billing_card_shell(narrow_viewport: bool) -> View {
    let mut card = view()
        .w_full()
        .rounded(px(if narrow_viewport { R::LG } else { R::MD }))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .flex_col();
    if narrow_viewport {
        card = card.shadow_sm();
    }
    card
}

fn status_pill(
    id: &str,
    label: impl IntoReactive<SharedString>,
    bg: AdaptiveColor,
    fg: AdaptiveColor,
) -> View {
    let mut v = view()
        .flex_shrink_0()
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .child(tsb(label, 11.5, fg).line_height(px(14.0)).tabular_nums());
    if !id.is_empty() {
        v = v.test_id(id);
    }
    v
}

fn notice_banner(
    id: &str,
    icon: I,
    title: String,
    badge: Option<String>,
    body: String,
    colors: (AdaptiveColor, AdaptiveColor),
    narrow_viewport: bool,
) -> View {
    let (stripe_color, icon_color) = colors;
    let mut title_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(tsb(title, 13.0, P::ink()).line_height(px(18.0)));
    if let Some(b) = badge {
        title_row = title_row.child(status_pill("", b, P::amber_soft(), P::amber_text()));
    }
    let copy = ui_col(3.0)
        .flex_1()
        .min_w(px(0.0))
        .child(title_row)
        .child(tc(body, 12.5, P::ink2()).line_height(px(18.0)));

    let content = view()
        .flex_1()
        .min_w(px(0.0))
        .pl(px(12.0))
        .pr(px(14.0))
        .py(px(11.0))
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .child(
            view()
                .flex_shrink_0()
                .pt(px(2.0))
                .child(tide_icon(icon, 15.0, icon_color)),
        )
        .child(copy);

    let mut card = view()
        .test_id(id)
        .w_full()
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .flex_row()
        .items_stretch()
        .child(view().flex_shrink_0().w(px(3.0)).bg(stripe_color))
        .child(content);
    if narrow_viewport {
        card = card.shadow_sm();
    }
    card
}

fn loading_skeleton(narrow_viewport: bool) -> View {
    let sk_bar = |w_rel: f32, h_px: f32, rad: f32| {
        view()
            .w(relative(w_rel))
            .h(px(h_px))
            .rounded(px(rad))
            .bg(P::well())
    };
    let hero_sk = billing_card_shell(narrow_viewport).child(
        ui_col(12.0)
            .w_full()
            .p(px(16.0))
            .child(sk_bar(0.42, 18.0, R::SM))
            .child(sk_bar(0.65, 12.0, R::SM))
            .child(ui_divider())
            .child(sk_bar(1.0, 6.0, R::FULL))
            .child(sk_bar(1.0, 48.0, R::MD)),
    );
    let plan_sk = billing_card_shell(narrow_viewport).child(
        ui_col(10.0)
            .w_full()
            .p(px(16.0))
            .child(sk_bar(0.36, 16.0, R::SM))
            .child(sk_bar(0.55, 24.0, R::SM))
            .child(sk_bar(0.88, 12.0, R::SM))
            .child(sk_bar(0.80, 12.0, R::SM))
            .child(sk_bar(1.0, 36.0, R::MD)),
    );
    skeleton_pulse(
        ui_col(14.0)
            .test_id("billing-loading-skeleton")
            .w_full()
            .child(hero_sk)
            .child(plan_sk),
        false,
    )
}

fn quota_metric_strip(horizontal: bool, items: [(&str, String, String); 3]) -> View {
    let mut strip = view()
        .test_id("billing-quota-strip")
        .w_full()
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .px(px(12.0))
        .py(px(10.0));

    if horizontal {
        strip = strip.flex_row().items_stretch();
        for (idx, (val_id, label, value)) in items.into_iter().enumerate() {
            if idx > 0 {
                strip = strip.child(view().flex_shrink_0().w(px(1.0)).mx(px(12.0)).bg(P::line()));
            }
            let val_txt = tsb(value, 13.0, P::ink())
                .test_id(val_id)
                .line_height(px(18.0))
                .tabular_nums()
                .truncate();
            let col = ui_col(3.0)
                .flex_1()
                .min_w(px(0.0))
                .justify_center()
                .child(tc(label, 11.5, P::ink3()).line_height(px(15.0)).truncate())
                .child(val_txt);
            strip = strip.child(col);
        }
    } else {
        strip = strip.flex_col();
        for (idx, (val_id, label, value)) in items.into_iter().enumerate() {
            if idx > 0 {
                strip = strip.child(view().w_full().py(px(6.0)).child(ui_divider()));
            }
            let val_txt = tsb(value, 13.0, P::ink())
                .test_id(val_id)
                .line_height(px(18.0))
                .tabular_nums();
            let row = view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap(px(8.0))
                .child(tc(label, 12.0, P::ink3()).line_height(px(16.0)))
                .child(val_txt);
            strip = strip.child(row);
        }
    }
    strip
}

fn build_hero_overview_card(
    store: ClientStore,
    billing: &WorkspaceBillingDto,
    vp: ViewportProfile,
    content_w: f32,
    narrow_viewport: bool,
    touch: bool,
    busy_action: Option<&str>,
) -> View {
    let locale = store.locale.get();
    let sub = billing.subscription.as_ref();
    let usage = &billing.usage;
    let status_label = subscription_status_label(store, billing);
    let (status_bg, status_fg) = match billing.lifecycle_status.as_str() {
        "read_only_frozen" => (P::red_soft(), P::red()),
        "grace_period" => (P::amber_soft(), P::amber_text()),
        "trialing" => (P::subtle(), P::ink2()),
        "sponsored" => (P::green_soft(), P::green()),
        _ => {
            let is_warning =
                sub.is_some_and(|s| matches!(s.status.as_str(), "past_due" | "canceling"));
            if is_warning {
                (P::amber_soft(), P::amber_text())
            } else {
                (P::green_soft(), P::green())
            }
        }
    };
    let can_open_portal = billing.can_manage_billing
        && billing.billing_enabled
        && (sub.is_some() || !billing.addons.is_empty());
    let currency = billing_currency(billing);

    let lifecycle_hint = match billing.lifecycle_status.as_str() {
        "trialing" => billing.trial_ends_at.map(|dt| {
            let date_str = format_local_date(locale, dt);
            store.tr_args("settingsBillingTrialEndsOn", &[("date", &date_str)])
        }),
        "grace_period" => billing.grace_ends_at.map(|dt| {
            let date_str = format_local_date(locale, dt);
            store.tr_args("settingsBillingGraceEndsOn", &[("date", &date_str)])
        }),
        "read_only_frozen" => billing.frozen_at.map(|dt| {
            let date_str = format_local_date(locale, dt);
            store.tr_args("settingsBillingFrozenSince", &[("date", &date_str)])
        }),
        "sponsored" => Some(store.tr("settingsBillingSponsoredNote")),
        _ => None,
    };

    let period_hint = lifecycle_hint.or_else(|| {
        sub.and_then(|s| s.current_period_end).map(|dt| {
            let date_str = format_local_date(locale, dt);
            if sub.is_some_and(|s| s.status == "canceling") {
                store.tr_args("settingsBillingEndsOn", &[("date", &date_str)])
            } else {
                store.tr_args("settingsBillingRenewsOn", &[("date", &date_str)])
            }
        })
    });

    let ratio = if usage.storage_quota_bytes > 0 {
        (usage.storage_used_bytes as f32 / usage.storage_quota_bytes as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let bar_color = if ratio >= 0.95 {
        P::red()
    } else if ratio >= 0.85 {
        P::amber()
    } else {
        P::accent()
    };

    let active_members_s = usage.active_members.to_string();
    let member_text = match usage.seat_limit {
        None => store.tr_args(
            "settingsBillingMembersUnlimited",
            &[("count", &active_members_s)],
        ),
        Some(limit) => {
            let limit_s = limit.to_string();
            store.tr_args(
                "settingsBillingMembersLimited",
                &[("count", &active_members_s), ("limit", &limit_s)],
            )
        }
    };
    let active_wh_s = usage.active_webhooks.to_string();
    let limit_wh_s = usage.webhook_limit.to_string();
    let webhooks_text = store.tr_args(
        "settingsBillingWebhooksSummary",
        &[("used", &active_wh_s), ("limit", &limit_wh_s)],
    );
    let max_file_text = format_upload_limit_label(usage.max_upload_bytes);

    let wide_hero = content_w >= 600.0;
    let inner_hero_w = (content_w - if wide_hero { 36.0 } else { 32.0 }).max(160.0);
    let stack_header_trailing = inner_hero_w < 340.0
        || (inner_hero_w < 400.0 && vp.text_scale >= 1.2)
        || (can_open_portal && inner_hero_w < 440.0);
    let use_horizontal_metrics = inner_hero_w >= 320.0 && vp.text_scale < 1.25;

    let plan_title = if billing.self_hosted_unrestricted {
        store.tr("settingsBillingPlanSelfHosted")
    } else {
        billing_plan_label(store, &billing.raw_plan_tier)
            .or_else(|| billing_plan_label(store, &billing.plan_tier))
            .unwrap_or_else(|| store.tr("settingsBillingPlanFree"))
    };

    let mut title_wrap = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(
            tb(plan_title, if wide_hero { 19.0 } else { 18.0 }, P::ink())
                .test_id("billing-current-plan-name")
                .line_height(px(24.0)),
        )
        .child(status_pill(
            "billing-status-pill",
            status_label,
            status_bg,
            status_fg,
        ));
    if billing.founding_lock {
        let founding_offer = offer_by_code(billing, "team_founding");
        let fp = format_billing_money(
            founding_offer.map_or(currency.as_str(), |o| o.currency.as_str()),
            founding_offer.map_or("19.00", |o| o.price_display.as_str()),
        );
        title_wrap = title_wrap.child(status_pill(
            "billing-founding-badge",
            store.tr_args("settingsBillingFoundingBadge", &[("price", &fp)]),
            P::accent_soft(),
            P::accent(),
        ));
    }

    let mut hero_title_group = ui_col(4.0).flex_1().min_w(px(0.0)).child(title_wrap);
    if billing.self_hosted_unrestricted {
        hero_title_group = hero_title_group.child(
            tc(
                store.tr("settingsBillingSelfHostedHeroBody"),
                12.5,
                P::ink2(),
            )
            .line_height(px(18.0)),
        );
    } else if let Some(hint) = period_hint {
        hero_title_group = hero_title_group.child(
            tc(hint, 12.5, P::ink2())
                .test_id("billing-period-hint")
                .line_height(px(18.0)),
        );
    } else if wide_hero && billing.plan_tier == "free" {
        hero_title_group = hero_title_group.child(
            tc(store.tr("settingsBillingFreeTagline"), 12.5, P::ink3()).line_height(px(18.0)),
        );
    }
    if let Some(pending) = sub
        .and_then(|s| s.pending_plan_tier.as_deref())
        .filter(|s| !s.trim().is_empty())
    {
        let pending_name =
            billing_plan_label(store, pending).unwrap_or_else(|| pending.to_string());
        hero_title_group = hero_title_group.child(
            tc(
                store.tr_args("settingsBillingPendingSwitch", &[("plan", &pending_name)]),
                12.5,
                P::accent(),
            )
            .test_id("billing-pending-switch")
            .line_height(px(18.0)),
        );
    }

    let btn_vp = ViewportProfile {
        is_touch: touch,
        ..vp
    };
    let header_trailing: Option<View> = if can_open_portal {
        let portal_enabled = busy_action.is_none();
        Some(oarchat_action_button(
            "billing-portal-btn",
            Some(I::ExternalLink),
            store.t("settingsBillingManagePortal"),
            BVar::Secondary,
            btn_vp,
            portal_enabled,
            stack_header_trailing,
            false,
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                live_api_ext::open_billing_portal(store);
            },
        ))
    } else {
        None
    };

    let header_block = match header_trailing {
        Some(trailing) if !stack_header_trailing => ui_row(12.0)
            .w_full()
            .justify_between()
            .child(hero_title_group)
            .child(view().flex_shrink_0().child(trailing)),
        Some(trailing) => ui_col(12.0)
            .w_full()
            .child(hero_title_group)
            .child(trailing),
        None => hero_title_group,
    };

    // Storage bar block
    let used_s = format_storage_bytes(usage.storage_used_bytes);
    let quota_s = format_storage_bytes(usage.storage_quota_bytes);
    let storage_summary = store.tr_args(
        "settingsBillingStorageSummary",
        &[("used", &used_s), ("quota", &quota_s)],
    );
    let fill_ratio = if usage.storage_used_bytes <= 0 {
        0.0
    } else {
        ratio.clamp(0.02, 1.0)
    };
    let mut track = view()
        .w_full()
        .h(px(6.0))
        .rounded(px(R::FULL))
        .bg(P::well())
        .overflow_hidden();
    if fill_ratio > 0.0 {
        track = track.child(
            view()
                .h_full()
                .w(relative(fill_ratio))
                .rounded(px(R::FULL))
                .bg(bar_color),
        );
    }

    let mut storage_block = ui_col(8.0)
        .w_full()
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap(px(8.0))
                .child(
                    tm(store.tr("settingsBillingStorageLabel"), 12.5, P::ink())
                        .line_height(px(18.0)),
                )
                .child(
                    tm(storage_summary, 12.5, P::ink2())
                        .test_id("billing-storage-summary")
                        .tabular_nums()
                        .line_height(px(18.0)),
                ),
        )
        .child(track);
    if usage.extra_storage_packs > 0 {
        let packs_s = usage.extra_storage_packs.to_string();
        let pack_gb = usage.extra_storage_pack_gb.max(1).to_string();
        storage_block = storage_block.child(view().w_full().items_start().child(status_pill(
            "billing-extra-packs-pill",
            store.tr_args(
                "settingsBillingExtraStoragePacks",
                &[("packs", &packs_s), ("gb", &pack_gb)],
            ),
            P::accent_soft(),
            P::accent(),
        )));
    }

    let quota_metrics = quota_metric_strip(
        use_horizontal_metrics,
        [
            (
                "billing-max-upload-label",
                store.tr("settingsBillingMaxFileLabel"),
                max_file_text,
            ),
            (
                "billing-members-label",
                store.tr("settingsBillingMembersLabel"),
                member_text,
            ),
            (
                "billing-webhooks-label",
                store.tr("settingsBillingWebhooksLabel"),
                webhooks_text,
            ),
        ],
    );

    let metrics_area = if wide_hero {
        ui_row(18.0)
            .w_full()
            .child(view().w(relative(0.44)).min_w(px(0.0)).child(storage_block))
            .child(view().flex_1().min_w(px(0.0)).child(quota_metrics))
    } else {
        ui_col(12.0)
            .w_full()
            .child(storage_block)
            .child(quota_metrics)
    };

    billing_card_shell(narrow_viewport)
        .test_id("billing-hero-card")
        .child(
            ui_col(14.0)
                .w_full()
                .p(px(if wide_hero { 18.0 } else { 16.0 }))
                .child(header_block)
                .child(ui_divider())
                .child(metrics_area),
        )
}

fn billing_cycle_segmented(
    store: ClientStore,
    is_yearly: bool,
    expanded: bool,
    touch: bool,
) -> View {
    let min_h = if touch || expanded { 44.0 } else { 30.0 };
    let pad_x = if expanded { 8.0 } else { 14.0 };
    let make_opt = |id: &str, selected: bool, target_yearly: bool, inner: View| {
        let mut opt = center_v(
            ui_pressable(id, move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                store.billing_user_selected_yearly.set(Some(target_yearly));
                store.billing_yearly.set(target_yearly);
            })
            .min_h(px(min_h))
            .px(px(pad_x))
            .py(px(6.0))
            .rounded(px(R::SM))
            .bg(if selected {
                P::active_pill()
            } else {
                P::transparent()
            })
            .border_1()
            .border_color(if selected {
                P::line()
            } else {
                P::transparent()
            })
            .hover(move |s| {
                s.bg(if selected {
                    P::active_pill()
                } else {
                    P::subtle()
                })
            }),
        )
        .child(inner);
        if selected {
            opt = opt.shadow_sm();
        }
        if expanded {
            opt.flex_1().min_w(px(0.0))
        } else {
            opt.flex_shrink_0()
        }
    };

    let monthly_lbl = ui_txt(
        store.tr("settingsBillingCycleMonthly"),
        13.0,
        if !is_yearly {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        },
        if !is_yearly { P::ink() } else { P::ink2() },
    )
    .truncate();

    let yearly_lbl = ui_txt(
        store.tr("settingsBillingCycleYearly"),
        13.0,
        if is_yearly {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        },
        if is_yearly { P::ink() } else { P::ink2() },
    )
    .truncate();
    let save_pill = view()
        .flex_shrink_0()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(P::green_soft())
        .child(
            tsb(store.tr("settingsBillingCycleSaveBadge"), 11.0, P::green())
                .line_height(px(13.0))
                .tabular_nums(),
        );
    let yearly_inner = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .child(yearly_lbl)
        .child(save_pill);

    let mut wrap = ui_row(3.0)
        .test_id("billing-cycle-segmented")
        .p(px(3.0))
        .rounded(px(R::MD))
        .bg(P::well())
        .border_1()
        .border_color(P::line())
        .child(make_opt(
            "billing-cycle-monthly",
            !is_yearly,
            false,
            view().child(monthly_lbl),
        ))
        .child(make_opt(
            "billing-cycle-yearly",
            is_yearly,
            true,
            yearly_inner,
        ));
    if expanded {
        wrap = wrap.w_full();
    }
    wrap
}

#[allow(clippy::too_many_arguments)]
fn founding_lock_banner(
    store: ClientStore,
    wide: bool,
    title: String,
    body: String,
    cta_label: String,
    offer_code: String,
    enabled: bool,
    btn_vp: ViewportProfile,
) -> View {
    let icon_box = center_v(
        view()
            .flex_shrink_0()
            .w(px(32.0))
            .h(px(32.0))
            .rounded(px(R::SM))
            .bg(P::surface())
            .border_1()
            .border_color(P::accent_border()),
    )
    .child(tide_icon(I::Sparkles, 15.0, P::accent()));

    let copy = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_start()
        .gap(px(12.0))
        .child(icon_box)
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(tsb(title, 13.5, P::ink()).line_height(px(19.0)))
                .child(tc(body, 12.5, P::ink2()).line_height(px(18.0))),
        );

    let overlay_open = store.overlay.get().is_some();
    let cta = oarchat_action_button(
        "billing-cta-founding",
        None,
        cta_label,
        if overlay_open {
            BVar::Secondary
        } else {
            BVar::Primary
        },
        btn_vp,
        enabled,
        !wide,
        false,
        move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            live_api_ext::open_billing_checkout_code(store, offer_code.clone());
        },
    );

    let card = view()
        .test_id("billing-founding-card")
        .w_full()
        .p(px(if wide { 16.0 } else { 14.0 }))
        .rounded(px(R::LG))
        .bg(P::selection_card_bg())
        .border(px(1.5))
        .border_color(P::selection_border());

    if wide {
        card.flex_row()
            .items_center()
            .gap(px(16.0))
            .child(copy)
            .child(view().flex_shrink_0().child(cta))
    } else {
        card.flex_col().gap(px(12.0)).child(copy).child(cta)
    }
}

struct PlanCardSpec {
    card_id: &'static str,
    title: String,
    price: String,
    period_suffix: String,
    sub_price: Option<String>,
    tagline: String,
    badge: Option<(String, bool)>,
    features: Vec<String>,
    upcoming_note: Option<String>,
    highlighted: bool,
    current: bool,
    primary_cta: bool,
    equal_height: bool,
    current_status_footer: Option<String>,
    action: Option<(&'static str, String, bool, String)>,
    confirm_forfeit_founding: Option<(String, String)>,
}

fn plan_card(
    store: ClientStore,
    spec: PlanCardSpec,
    narrow_viewport: bool,
    touch: bool,
    btn_vp: ViewportProfile,
) -> View {
    let mut header = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .justify_between()
        .items_center()
        .gap(px(8.0))
        .child(tb(spec.title, 15.5, P::ink()).line_height(px(21.0)));
    if let Some((badge_lbl, accent)) = spec.badge {
        let (bg, fg) = if accent {
            (P::accent_soft(), P::accent())
        } else {
            (P::subtle(), P::ink2())
        };
        header = header.child(status_pill("", badge_lbl, bg, fg));
    }

    let price_left = view()
        .flex_row()
        .items_end()
        .gap(px(4.0))
        .child(
            tb(spec.price, 25.0, P::ink())
                .tabular_nums()
                .line_height(px(28.0)),
        )
        .child(
            tc(spec.period_suffix, 12.5, P::ink3())
                .pb(px(2.0))
                .line_height(px(18.0)),
        );
    let mut price_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .justify_between()
        .items_end()
        .gap(px(8.0))
        .child(price_left);
    if let Some(sub) = spec.sub_price {
        price_row = price_row.child(
            tc(sub, 11.5, P::ink3())
                .pb(px(2.0))
                .tabular_nums()
                .line_height(px(16.0)),
        );
    }

    let check_color = if spec.highlighted {
        P::accent()
    } else {
        P::ink2()
    };
    let mut feat_col = ui_col(8.0).w_full();
    for feat in spec.features {
        feat_col = feat_col.child(
            view()
                .w_full()
                .flex_row()
                .items_start()
                .gap(px(8.0))
                .child(view().flex_shrink_0().pt(px(2.0)).child(tide_icon(
                    I::Check,
                    14.0,
                    check_color,
                )))
                .child(
                    tc(feat, 12.5, P::ink())
                        .flex_1()
                        .min_w(px(0.0))
                        .line_height(px(18.0)),
                ),
        );
    }

    let mut body = view()
        .w_full()
        .flex_1()
        .flex_col()
        .p(px(16.0))
        .child(header)
        .child(view().w_full().pt(px(10.0)).child(price_row))
        .child(
            view()
                .w_full()
                .pt(px(6.0))
                .child(tc(spec.tagline, 12.5, P::ink2()).line_height(px(18.0))),
        )
        .child(view().w_full().py(px(12.0)).child(ui_divider()))
        .child(feat_col);

    if let Some(note) = spec.upcoming_note {
        body = body.child(
            view()
                .w_full()
                .pt(px(10.0))
                .flex_row()
                .items_start()
                .gap(px(8.0))
                .child(view().flex_shrink_0().pt(px(2.0)).child(tide_icon(
                    I::Clock,
                    13.0,
                    P::ink3(),
                )))
                .child(
                    tc(note, 11.5, P::ink3())
                        .flex_1()
                        .min_w(px(0.0))
                        .line_height(px(16.5)),
                ),
        );
    }

    if spec.action.is_some() || spec.current_status_footer.is_some() {
        if spec.equal_height {
            body = body.child(view().flex_1().min_h(px(0.0)));
        }
        let forfeit_guard = spec.confirm_forfeit_founding;
        let overlay_open = store.overlay.get().is_some();
        let footer = if let Some((act_id, act_label, enabled, plan_code)) = spec.action {
            oarchat_action_button(
                act_id,
                None,
                act_label,
                if spec.primary_cta && !overlay_open {
                    BVar::Primary
                } else {
                    BVar::Secondary
                },
                btn_vp,
                enabled,
                true,
                false,
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    if let Some((ref founding_price, ref target_plan_label)) = forfeit_guard {
                        store.overlay.set(Some(
                            crate::state::ActiveOverlay::ConfirmForfeitFoundingLock {
                                plan_code: plan_code.clone(),
                                founding_price: founding_price.clone(),
                                target_plan_label: target_plan_label.clone(),
                            },
                        ));
                    } else {
                        live_api_ext::open_billing_checkout_code(store, plan_code.clone());
                    }
                },
            )
        } else {
            let status_txt = spec.current_status_footer.unwrap_or_default();
            center_v(
                view()
                    .w_full()
                    .min_h(px(if touch { 44.0 } else { 36.0 }))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(if touch { R::MD } else { R::SM }))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line()),
            )
            .child(tm(status_txt, 12.5, P::ink3()).line_height(px(17.0)))
        };
        body = body.child(view().w_full().pt(px(16.0)).child(footer));
    }

    let mut card = view()
        .test_id(spec.card_id)
        .w_full()
        .rounded(px(R::LG))
        .bg(if spec.highlighted {
            P::selection_card_bg()
        } else {
            P::surface()
        })
        .overflow_hidden()
        .flex_col()
        .child(body);
    if spec.highlighted {
        card = card.border(px(1.5)).border_color(P::selection_border());
    } else {
        card = card.border_1().border_color(if spec.current {
            P::line_strong()
        } else {
            P::line()
        });
    }
    if narrow_viewport {
        card = card.shadow_sm();
    }
    if spec.equal_height {
        card.flex_1().min_w(px(0.0))
    } else {
        card
    }
}

fn build_plan_selection_section(
    store: ClientStore,
    billing: &WorkspaceBillingDto,
    vp: ViewportProfile,
    content_w: f32,
    narrow_viewport: bool,
    touch: bool,
    busy_action: Option<&str>,
) -> View {
    let is_yearly = resolved_is_yearly(store, billing);
    let founding_offer = active_founding_offer(billing, is_yearly)
        .or_else(|| offer_by_code(billing, "team_founding"));
    let team_code = if is_yearly {
        "team_yearly"
    } else {
        "team_monthly"
    };
    let business_code = if is_yearly {
        "business_yearly"
    } else {
        "business_monthly"
    };
    let team_offer = offer_by_code(billing, team_code);
    let business_offer = offer_by_code(billing, business_code);
    let addon_offer = offer_by_code(billing, "storage_100gb_monthly");
    let currency = billing_currency(billing);

    let has_founding_lock = billing.founding_lock && billing.plan_tier == "team";
    let founding_price = format_billing_money(
        founding_offer.map_or(currency.as_str(), |o| o.currency.as_str()),
        founding_offer.map_or("19.00", |o| o.price_display.as_str()),
    );
    let team_currency = team_offer.map_or(currency.as_str(), |o| o.currency.as_str());
    let team_price = if has_founding_lock && !is_yearly {
        founding_price.clone()
    } else {
        format_billing_money(
            team_currency,
            if is_yearly {
                team_offer
                    .and_then(|o| o.monthly_equivalent_display.as_deref())
                    .unwrap_or("24.00")
            } else {
                team_offer.map_or("29.00", |o| o.price_display.as_str())
            },
        )
    };
    let team_yearly_total = if has_founding_lock && !is_yearly {
        Some(store.tr_args(
            "settingsBillingFoundingBadge",
            &[("price", &founding_price)],
        ))
    } else {
        is_yearly.then(|| {
            let amt = format_billing_money(
                team_currency,
                team_offer.map_or("288.00", |o| o.price_display.as_str()),
            );
            store.tr_args("settingsBillingBilledYearly", &[("amount", &amt)])
        })
    };
    let team_storage_gb = team_offer.and_then(|o| o.storage_gb).unwrap_or(100);
    let team_max_file_mb = team_offer.and_then(|o| o.max_file_mb).unwrap_or(250);

    let business_currency = business_offer.map_or(currency.as_str(), |o| o.currency.as_str());
    let business_price = format_billing_money(
        business_currency,
        if is_yearly {
            business_offer
                .and_then(|o| o.monthly_equivalent_display.as_deref())
                .unwrap_or("79.00")
        } else {
            business_offer.map_or("99.00", |o| o.price_display.as_str())
        },
    );
    let business_yearly_total = is_yearly.then(|| {
        let amt = format_billing_money(
            business_currency,
            business_offer.map_or("948.00", |o| o.price_display.as_str()),
        );
        store.tr_args("settingsBillingBilledYearly", &[("amount", &amt)])
    });
    let business_storage_gb = business_offer.and_then(|o| o.storage_gb).unwrap_or(500);
    let business_max_file_mb = business_offer.and_then(|o| o.max_file_mb).unwrap_or(500);

    let pack_gb = billing.usage.extra_storage_pack_gb.max(1);
    let pack_price = format_billing_money(
        addon_offer.map_or(currency.as_str(), |o| o.currency.as_str()),
        addon_offer.map_or("5.00", |o| o.price_display.as_str()),
    );

    let emphasis = plan_card_emphasis(billing, is_yearly);
    let is_current_free = billing.plan_tier == "free"
        && !matches!(
            billing.lifecycle_status.as_str(),
            "trialing" | "read_only_frozen"
        );
    let is_current_team = emphasis.is_current_team;
    let is_current_business = emphasis.is_current_business;
    let free_storage_gb = if billing.free_storage_gb > 0 {
        billing.free_storage_gb
    } else {
        5
    };
    let free_max_file_mb = if billing.free_max_file_mb > 0 {
        billing.free_max_file_mb
    } else {
        20
    };

    let can_buy_team = !is_current_team
        && billing.can_manage_billing
        && billing.billing_enabled
        && team_offer.is_some_and(|o| o.available);
    let can_buy_business = !is_current_business
        && billing.can_manage_billing
        && billing.billing_enabled
        && business_offer.is_some_and(|o| o.available);
    let can_buy_founding = billing.can_manage_billing && billing.billing_enabled;

    let btn_vp = ViewportProfile {
        is_touch: touch,
        ..vp
    };

    let storage_feat = |gb: i64, mb: i64| {
        let gbs = gb.to_string();
        let mbs = mb.to_string();
        store.tr_args(
            "settingsBillingFeatureStorageDynamic",
            &[("storageGb", &gbs), ("maxFileMb", &mbs)],
        )
    };
    let pack_gb_s = pack_gb.to_string();
    let cycle_suffix = if is_yearly {
        store.tr("settingsBillingCycleYearly")
    } else {
        store.tr("settingsBillingCycleMonthly")
    };

    let build_free = |equal_height: bool| {
        plan_card(
            store,
            PlanCardSpec {
                card_id: "billing-plan-card-free",
                title: store.tr("settingsBillingPlanFree"),
                price: store.tr("settingsBillingFreeForeverPrice"),
                period_suffix: store.tr("settingsBillingPerMonth"),
                sub_price: Some(store.tr("settingsBillingStatusFree")),
                tagline: store.tr("settingsBillingFreeTagline"),
                badge: is_current_free.then(|| (store.tr("settingsBillingCurrentBadge"), false)),
                features: vec![
                    store.tr("settingsBillingFeatureUnlimitedHistory"),
                    storage_feat(free_storage_gb, free_max_file_mb),
                    store.tr("settingsBillingFeatureFreeNotifications"),
                ],
                upcoming_note: None,
                highlighted: false,
                current: is_current_free,
                primary_cta: false,
                equal_height,
                current_status_footer: Some(if is_current_free {
                    store.tr("settingsBillingCurrentInUse")
                } else {
                    store.tr("settingsBillingStatusFree")
                }),
                action: None,
                confirm_forfeit_founding: None,
            },
            narrow_viewport,
            touch,
            btn_vp,
        )
    };

    let build_team = |equal_height: bool| {
        let team_title = store.tr("settingsBillingPlanTeam");
        let team_target_label = format!("{team_title} ({cycle_suffix})");
        plan_card(
            store,
            PlanCardSpec {
                card_id: "billing-plan-card-team",
                title: team_title,
                price: team_price.clone(),
                period_suffix: store.tr("settingsBillingPerMonth"),
                sub_price: team_yearly_total.clone(),
                tagline: store.tr("settingsBillingTeamTagline"),
                badge: if is_current_team {
                    Some((store.tr("settingsBillingCurrentBadge"), false))
                } else if emphasis.team_recommended {
                    Some((store.tr("settingsBillingRecommended"), true))
                } else {
                    None
                },
                features: vec![
                    store.tr("settingsBillingFeatureUnlimitedHistory"),
                    storage_feat(team_storage_gb, team_max_file_mb),
                    store.tr_args(
                        "settingsBillingFeatureTeamAddons",
                        &[("packGb", &pack_gb_s), ("packPrice", &pack_price)],
                    ),
                ],
                upcoming_note: None,
                highlighted: emphasis.team_highlighted,
                current: is_current_team,
                primary_cta: emphasis.team_primary_cta,
                equal_height,
                current_status_footer: is_current_team
                    .then(|| store.tr("settingsBillingCurrentInUse")),
                action: (!is_current_team).then(|| {
                    (
                        "billing-cta-team",
                        if billing.plan_tier == "free"
                            || matches!(
                                billing.lifecycle_status.as_str(),
                                "trialing" | "read_only_frozen"
                            )
                        {
                            store.tr("settingsBillingCtaUpgradeTeam")
                        } else {
                            store.tr("settingsBillingCtaSwitchPlan")
                        },
                        can_buy_team && busy_action.is_none(),
                        team_code.to_string(),
                    )
                }),
                confirm_forfeit_founding: has_founding_lock
                    .then(|| (founding_price.clone(), team_target_label)),
            },
            narrow_viewport,
            touch,
            btn_vp,
        )
    };

    let build_business = |equal_height: bool| {
        let business_title = store.tr("settingsBillingPlanBusiness");
        let business_target_label = format!("{business_title} ({cycle_suffix})");
        plan_card(
            store,
            PlanCardSpec {
                card_id: "billing-plan-card-business",
                title: business_title,
                price: business_price.clone(),
                period_suffix: store.tr("settingsBillingPerMonth"),
                sub_price: business_yearly_total.clone(),
                tagline: store.tr("settingsBillingBusinessTagline"),
                badge: if is_current_business {
                    Some((store.tr("settingsBillingCurrentBadge"), false))
                } else if emphasis.business_recommended {
                    Some((store.tr("settingsBillingRecommended"), true))
                } else {
                    None
                },
                features: vec![
                    store.tr("settingsBillingFeatureUnlimitedHistory"),
                    storage_feat(business_storage_gb, business_max_file_mb),
                    store.tr("settingsBillingFeatureBusinessLive"),
                ],
                upcoming_note: None,
                highlighted: emphasis.business_highlighted,
                current: is_current_business,
                primary_cta: emphasis.business_primary_cta,
                equal_height,
                current_status_footer: is_current_business
                    .then(|| store.tr("settingsBillingCurrentInUse")),
                action: (!is_current_business).then(|| {
                    (
                        "billing-cta-business",
                        if billing.plan_tier == "free"
                            || matches!(
                                billing.lifecycle_status.as_str(),
                                "trialing" | "read_only_frozen"
                            )
                        {
                            store.tr("settingsBillingCtaUpgradeBusiness")
                        } else {
                            store.tr("settingsBillingCtaSwitchPlan")
                        },
                        can_buy_business && busy_action.is_none(),
                        business_code.to_string(),
                    )
                }),
                confirm_forfeit_founding: has_founding_lock
                    .then(|| (founding_price.clone(), business_target_label)),
            },
            narrow_viewport,
            touch,
            btn_vp,
        )
    };

    let wide_header = content_w >= 560.0;
    let wide_grid = content_w >= 680.0;

    let section_title =
        tsb(store.tr("settingsBillingCycleGroup"), 12.5, P::ink3()).line_height(px(18.0));
    let cycle_control = billing_cycle_segmented(store, is_yearly, !wide_header, touch);

    let header_block = if wide_header {
        ui_row(12.0)
            .w_full()
            .justify_between()
            .child(section_title)
            .child(cycle_control)
    } else {
        ui_col(8.0)
            .w_full()
            .child(
                view()
                    .w_full()
                    .px(px(if narrow_viewport { 4.0 } else { 0.0 }))
                    .child(section_title),
            )
            .child(cycle_control)
    };

    let mut root = ui_col(12.0)
        .test_id("billing-plan-selection")
        .w_full()
        .child(header_block);

    if emphasis.show_founding
        && let Some(active_fo) = active_founding_offer(billing, is_yearly)
    {
        let rem_s = billing.founding_lock_remaining.to_string();
        let cap_s = billing.founding_lock_cap.to_string();
        let active_price = format_billing_money(&active_fo.currency, &active_fo.price_display);
        let is_fo_yearly = active_fo.billing_period == "yearly";
        let (title_key, cta_key) = if is_fo_yearly {
            (
                "settingsBillingFoundingYearlyBannerTitle",
                "settingsBillingFoundingYearlyCta",
            )
        } else {
            (
                "settingsBillingFoundingBannerTitle",
                "settingsBillingFoundingCta",
            )
        };
        root = root.child(founding_lock_banner(
            store,
            wide_header,
            store.tr_args(
                title_key,
                &[
                    ("price", &active_price),
                    ("remaining", &rem_s),
                    ("cap", &cap_s),
                ],
            ),
            store.tr_args("settingsBillingFoundingBannerBody", &[("cap", &cap_s)]),
            store.tr_args(cta_key, &[("price", &active_price)]),
            active_fo.code.clone(),
            can_buy_founding && busy_action.is_none(),
            btn_vp,
        ));
    }

    let plans_layout = if wide_grid {
        view()
            .test_id("billing-plans-grid")
            .w_full()
            .flex_row()
            .items_stretch()
            .gap(px(12.0))
            .child(build_free(true))
            .child(build_team(true))
            .child(build_business(true))
    } else {
        ui_col(12.0)
            .test_id("billing-plans-stack")
            .w_full()
            .child(build_team(false))
            .child(build_business(false))
            .child(build_free(false))
    };

    root.child(plans_layout)
}

fn build_addon_section(
    store: ClientStore,
    billing: &WorkspaceBillingDto,
    vp: ViewportProfile,
    content_w: f32,
    narrow_viewport: bool,
    touch: bool,
    busy_action: Option<&str>,
) -> View {
    let is_yearly = resolved_is_yearly(store, billing);
    let addon_100_offer = if is_yearly {
        offer_by_code(billing, "storage_100gb_yearly")
            .filter(|o| o.available)
            .or_else(|| offer_by_code(billing, "storage_100gb_monthly"))
    } else {
        offer_by_code(billing, "storage_100gb_monthly")
    };
    let addon_100_code = addon_100_offer
        .map(|o| o.code.clone())
        .unwrap_or_else(|| "storage_100gb_monthly".to_string());
    let addon_100_yearly = addon_100_offer.is_some_and(|o| o.billing_period == "yearly");
    let addon_500_offer = offer_by_code(billing, "storage_500gb_monthly");
    let currency = billing_currency(billing);
    let pack_gb = billing.usage.extra_storage_pack_gb.max(1);
    let pack_gb_s = pack_gb.to_string();
    let pack_price = format_billing_money(
        addon_100_offer.map_or(currency.as_str(), |o| o.currency.as_str()),
        addon_100_offer.map_or("5.00", |o| o.price_display.as_str()),
    );
    let eligible = billing.entitlements.extra_storage_addons
        && !matches!(
            billing.lifecycle_status.as_str(),
            "trialing" | "read_only_frozen"
        );
    let addon_eligible_to_buy = eligible
        && billing.can_manage_billing
        && billing.billing_enabled
        && addon_100_offer.is_some_and(|o| o.available);
    let addon_500_eligible_to_buy = eligible
        && billing.can_manage_billing
        && billing.billing_enabled
        && addon_500_offer.is_some_and(|o| o.available);
    let wide_card = content_w >= 560.0;
    let btn_vp = ViewportProfile {
        is_touch: touch,
        ..vp
    };

    let icon_badge = center_v(
        view()
            .flex_shrink_0()
            .w(px(38.0))
            .h(px(38.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line()),
    )
    .child(tide_icon(I::Folder, 18.0, P::accent()));

    let price_pill = status_pill(
        "billing-addon-price-pill",
        store.tr_args(
            if addon_100_yearly {
                "settingsBillingAddonPriceYearly"
            } else {
                "settingsBillingAddonPrice"
            },
            &[("price", &pack_price)],
        ),
        P::subtle(),
        P::ink2(),
    );

    let trailing_or_footer = if eligible {
        oarchat_action_button(
            "billing-cta-storage-addon",
            None,
            store.tr_args("settingsBillingAddonCta", &[("gb", &pack_gb_s)]),
            BVar::Secondary,
            btn_vp,
            addon_eligible_to_buy && busy_action.is_none(),
            !wide_card,
            false,
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                live_api_ext::open_billing_checkout_code(store, addon_100_code.clone());
            },
        )
    } else {
        let lock_txt = tm(
            store.tr(if wide_card {
                "settingsBillingAddonRequiresPaidShort"
            } else {
                "settingsBillingAddonRequiresPaid"
            }),
            12.0,
            P::ink3(),
        )
        .line_height(px(16.0));
        let mut lock_box = ui_row(6.0)
            .test_id("billing-addon-locked")
            .px(px(if wide_card { 10.0 } else { 12.0 }))
            .py(px(if wide_card { 6.0 } else { 9.0 }))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(
                view()
                    .flex_shrink_0()
                    .child(tide_icon(I::Lock, 13.0, P::ink3())),
            )
            .child(if wide_card {
                lock_txt
            } else {
                lock_txt.flex_1().min_w(px(0.0))
            });
        if !wide_card {
            lock_box = lock_box.w_full();
        }
        lock_box
    };

    let title_str = store.tr_args("settingsBillingAddonTitle", &[("gb", &pack_gb_s)]);
    let desc_str = store.tr("settingsBillingAddonDescription");

    let card_inner = if wide_card {
        ui_row(14.0)
            .w_full()
            .px(px(18.0))
            .py(px(14.0))
            .child(icon_badge)
            .child(
                ui_col(3.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        view()
                            .w_full()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(tsb(title_str, 14.0, P::ink()).line_height(px(20.0)))
                            .child(price_pill),
                    )
                    .child(tc(desc_str, 12.5, P::ink3()).line_height(px(18.0))),
            )
            .child(view().flex_shrink_0().child(trailing_or_footer))
    } else {
        ui_col(10.0)
            .w_full()
            .p(px(16.0))
            .child(
                ui_row(12.0)
                    .w_full()
                    .child(icon_badge)
                    .child(
                        tsb(title_str, 14.5, P::ink())
                            .flex_1()
                            .min_w(px(0.0))
                            .line_height(px(20.0)),
                    )
                    .child(price_pill),
            )
            .child(tc(desc_str, 12.5, P::ink2()).line_height(px(18.0)))
            .child(view().w_full().pt(px(2.0)).child(trailing_or_footer))
    };

    let mut card = billing_card_shell(narrow_viewport)
        .test_id("billing-addon-card")
        .child(card_inner);

    if eligible && let Some(offer_500) = addon_500_offer {
        let p500 = format_billing_money(&offer_500.currency, &offer_500.price_display);
        let p500_pill = status_pill(
            "billing-addon-500-price-pill",
            store.tr_args("settingsBillingAddonPrice", &[("price", &p500)]),
            P::subtle(),
            P::ink2(),
        );
        let cta_500 = oarchat_action_button(
            "billing-cta-storage-500gb",
            None,
            store.tr_args("settingsBillingAddonCta", &[("gb", "500")]),
            BVar::Secondary,
            btn_vp,
            addon_500_eligible_to_buy && busy_action.is_none(),
            !wide_card,
            false,
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                live_api_ext::open_billing_checkout_code(
                    store,
                    "storage_500gb_monthly".to_string(),
                );
            },
        );
        let row_500 = if wide_card {
            ui_row(12.0)
                .w_full()
                .px(px(18.0))
                .py(px(12.0))
                .justify_between()
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            tsb(store.tr("settingsBillingAddon500Title"), 13.5, P::ink())
                                .line_height(px(19.0)),
                        )
                        .child(p500_pill),
                )
                .child(view().flex_shrink_0().child(cta_500))
        } else {
            ui_col(10.0)
                .w_full()
                .px(px(16.0))
                .py(px(14.0))
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .flex_wrap()
                        .justify_between()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            tsb(store.tr("settingsBillingAddon500Title"), 14.0, P::ink())
                                .line_height(px(20.0)),
                        )
                        .child(p500_pill),
                )
                .child(cta_500)
        };
        card = card.child(ui_divider()).child(row_500);
    }

    if wide_card {
        card
    } else {
        ui_col(8.0)
            .w_full()
            .child(
                view()
                    .w_full()
                    .px(px(if narrow_viewport { 4.0 } else { 0.0 }))
                    .child(
                        tsb(store.tr("settingsBillingAddonGroup"), 12.0, P::ink3())
                            .line_height(px(16.0)),
                    ),
            )
            .child(card)
    }
}

/// Quiet Precision slim top status strip for workspace billing lifecycle states
/// (`trialing`, `grace_period`, `read_only_frozen`). Renders an empty zero-height
/// node for `active` / `sponsored` workspaces. In iOS/Android store compliance mode,
/// NEVER renders prices, upgrade buttons, or external billing links.
pub fn workspace_lifecycle_banner(store: ClientStore) -> AnyElement {
    dynamic(move || {
        let _loc = store.locale.get();
        let vp = store.viewport.get();
        let vf = store.viewport_flags_memo.get();
        let billing_hidden = store.is_mobile_store_billing_hidden();
        let compact = vf.is_compact_shell || vp.width < 680.0;
        let is_sandbox = store.demo_sandbox_mode.get();
        let is_local_demo = !is_sandbox && store.local_demo_active.get();

        let demo_strip = if is_sandbox {
            let hours = store.demo_reset_interval_hours.get().max(1).to_string();
            let text_str = store.tr_args("demoSandboxWorkspaceBanner", &[("hours", &hours)]);
            let dot = view()
                .flex_shrink_0()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(R::FULL))
                .bg(P::accent());
            Some(
                view()
                    .test_id("demo-sandbox-banner")
                    .flex_shrink_0()
                    .w_full()
                    .px(px(if compact { 12.0 } else { 16.0 }))
                    .py(px(if compact { 8.0 } else { 7.0 }))
                    .bg(P::subtle())
                    .border_b_1()
                    .border_color(P::line())
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(dot)
                    .child(
                        tm(text_str, 12.5, P::ink2())
                            .flex_1()
                            .min_w(px(0.0))
                            .line_height(px(18.0))
                            .tabular_nums(),
                    ),
            )
        } else if is_local_demo {
            let text_str = store.tr("localDemoWorkspaceBanner");
            let dot = view()
                .flex_shrink_0()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(R::FULL))
                .bg(P::accent());
            let left = view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(dot)
                .child(
                    tm(text_str, 12.5, P::ink2())
                        .flex_1()
                        .min_w(px(0.0))
                        .line_height(px(18.0)),
                );
            let exit_btn = oarchat_action_button(
                "local-demo-exit-btn",
                None,
                store.t("localDemoExitBtn"),
                BVar::Secondary,
                vp,
                true,
                compact,
                false,
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.exit_local_demo();
                },
            );
            let mut strip = view()
                .test_id("local-demo-banner")
                .flex_shrink_0()
                .w_full()
                .px(px(if compact { 12.0 } else { 16.0 }))
                .py(px(if compact { 8.0 } else { 7.0 }))
                .bg(P::subtle())
                .border_b_1()
                .border_color(P::line());
            if compact {
                strip = strip.flex_col().gap(px(8.0)).child(left).child(exit_btn);
            } else {
                strip = strip
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(left)
                    .child(exit_btn);
            }
            Some(strip)
        } else {
            None
        };

        let billing_strip = store.workspace_billing.get().and_then(|billing| {
            let ls = billing.lifecycle_status.as_str();
            if !matches!(ls, "trialing" | "grace_period" | "read_only_frozen") {
                return None;
            }
            let locale = store.locale.get();
            let (bg, dot_color, text_color) = match ls {
                "read_only_frozen" => (P::red_soft(), P::red(), P::ink()),
                "grace_period" => (P::amber_soft(), P::amber(), P::ink()),
                _ => (P::subtle(), P::ink2(), P::ink2()),
            };

            let msg = match ls {
                "trialing" => {
                    let date_s = billing
                        .trial_ends_at
                        .map(|dt| format_local_date(locale, dt))
                        .unwrap_or_else(|| "14d".to_string());
                    if billing_hidden {
                        store.tr_args("workspaceLifecycleTrialBannerMobile", &[("date", &date_s)])
                    } else {
                        store.tr_args("workspaceLifecycleTrialBanner", &[("date", &date_s)])
                    }
                }
                "grace_period" => {
                    let date_s = billing
                        .grace_ends_at
                        .map(|dt| format_local_date(locale, dt))
                        .unwrap_or_else(|| "7d".to_string());
                    if billing_hidden {
                        store.tr_args("workspaceLifecycleGraceBannerMobile", &[("date", &date_s)])
                    } else {
                        store.tr_args("workspaceLifecycleGraceBanner", &[("date", &date_s)])
                    }
                }
                _ => {
                    if billing_hidden {
                        store.tr("workspaceLifecycleFrozenBannerMobile")
                    } else {
                        store.tr("workspaceLifecycleFrozenBanner")
                    }
                }
            };

            let dot = view()
                .flex_shrink_0()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(R::FULL))
                .bg(dot_color);

            let left = view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(dot)
                .child(
                    tm(msg, 12.5, text_color)
                        .flex_1()
                        .min_w(px(0.0))
                        .line_height(px(18.0))
                        .tabular_nums(),
                );

            let mut actions = view()
                .flex_shrink_0()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0));
            let mut has_actions = false;

            if !billing_hidden {
                let btn_vp = ViewportProfile {
                    is_touch: vp.is_touch,
                    ..vp
                };
                if ls == "read_only_frozen" && billing.can_manage_billing {
                    has_actions = true;
                    actions = actions.child(oarchat_action_button(
                        "lifecycle-banner-export-btn",
                        Some(I::Download),
                        store.t("workspaceLifecycleBannerExportAction"),
                        BVar::Secondary,
                        btn_vp,
                        true,
                        false,
                        false,
                        move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            store.open_settings_section_direct(SettingsSection::DataExport);
                        },
                    ));
                }
                if billing.can_manage_billing {
                    has_actions = true;
                    let cta_key = if ls == "read_only_frozen" {
                        "settingsBillingCtaReactivate"
                    } else {
                        "workspaceLifecycleBannerBillingAction"
                    };
                    actions = actions.child(oarchat_action_button(
                        "lifecycle-banner-billing-btn",
                        None,
                        store.t(cta_key),
                        BVar::Secondary,
                        btn_vp,
                        true,
                        false,
                        false,
                        move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            store.open_settings_section_direct(SettingsSection::Billing);
                        },
                    ));
                }
            }

            let mut strip = view()
                .test_id("workspace-lifecycle-banner")
                .flex_shrink_0()
                .w_full()
                .px(px(if compact { 12.0 } else { 16.0 }))
                .py(px(if compact { 8.0 } else { 7.0 }))
                .bg(bg)
                .border_b_1()
                .border_color(P::line());

            if has_actions {
                if compact {
                    strip = strip.flex_col().gap(px(8.0)).child(left).child(actions);
                } else {
                    strip = strip
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(left)
                        .child(actions);
                }
            } else {
                strip = strip.flex_row().items_center().child(left);
            }
            Some(strip)
        });

        let demo_tag = if is_sandbox {
            "sandbox"
        } else if is_local_demo {
            if compact {
                "local-demo-compact"
            } else {
                "local-demo"
            }
        } else {
            "none"
        };
        match (demo_strip, billing_strip) {
            (None, None) => view().key("ws-lifecycle-none"),
            (Some(sb), None) => view()
                .key(format!("ws-{demo_tag}-only"))
                .flex_shrink_0()
                .w_full()
                .flex_col()
                .child(sb),
            (None, Some(bs)) => view()
                .key(format!("ws-lifecycle-only-{}", billing_hidden as u8))
                .flex_shrink_0()
                .w_full()
                .flex_col()
                .child(bs),
            (Some(sb), Some(bs)) => view()
                .key(format!(
                    "ws-{demo_tag}-and-lifecycle-{}",
                    billing_hidden as u8
                ))
                .flex_shrink_0()
                .w_full()
                .flex_col()
                .child(sb)
                .child(bs),
        }
    })
}

pub(crate) fn billing_section(store: ClientStore) -> View {
    if store.is_mobile_store_billing_hidden() {
        return view().test_id("billing-hidden-mobile-store");
    }
    let vp = store.viewport.get();
    let vf = store.viewport_flags_memo.get();
    let _loc = store.locale.get();
    let billing_opt = store.workspace_billing.get();
    let loading = store.billing_loading.get();
    let error = store.billing_error.get();
    let busy_action = store.billing_busy_action.get();

    let content_w = billing_content_width(vp, vf.is_compact_shell);
    let narrow_viewport = vp.width < 840.0 || vf.is_compact_shell;
    let touch = vf.is_touch || vf.is_compact_overlay;
    let section_gap = if narrow_viewport { 16.0 } else { 20.0 };

    let Some(billing) = billing_opt else {
        if loading {
            return loading_skeleton(narrow_viewport);
        }
        let btn_vp = ViewportProfile {
            is_touch: touch,
            ..vp
        };
        let err_msg = error.unwrap_or_else(|| store.tr("settingsBillingLoadFailed"));
        return billing_card_shell(narrow_viewport)
            .test_id("billing-error-card")
            .child(
                ui_col(12.0)
                    .w_full()
                    .p(px(16.0))
                    .items_start()
                    .child(tc(err_msg, 13.5, P::ink2()).line_height(px(20.0)))
                    .child(oarchat_action_button(
                        "billing-retry-btn",
                        Some(I::RefreshCw),
                        store.t("settingsBillingRetry"),
                        BVar::Secondary,
                        btn_vp,
                        true,
                        false,
                        false,
                        move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            live_api::fetch_workspace_billing(store);
                        },
                    )),
            );
    };

    let test_mode = is_test_mode(&billing);
    let mut col = ui_col(section_gap).test_id("billing-section-root").w_full();

    if !billing.billing_enabled && !billing.self_hosted_unrestricted {
        col = col.child(notice_banner(
            "billing-not-configured-banner",
            I::Info,
            store.tr("settingsBillingNotConfiguredTitle"),
            test_mode.then(|| store.tr("settingsBillingTestEnvBadge")),
            store.tr("settingsBillingNotConfiguredBody"),
            if test_mode {
                (P::amber(), P::amber())
            } else {
                (P::ink3(), P::ink2())
            },
            narrow_viewport,
        ));
    } else if test_mode && !billing.self_hosted_unrestricted {
        col = col.child(notice_banner(
            "billing-test-mode-banner",
            I::Info,
            store.tr("settingsBillingTestModeTitle"),
            None,
            store.tr("settingsBillingTestModeBody"),
            (P::amber(), P::amber()),
            narrow_viewport,
        ));
    }

    col = col.child(build_hero_overview_card(
        store,
        &billing,
        vp,
        content_w,
        narrow_viewport,
        touch,
        busy_action.as_deref(),
    ));

    if billing.self_hosted_unrestricted {
        col = col.child(build_push_relay_card(
            store,
            &billing,
            vp,
            content_w,
            narrow_viewport,
            touch,
            busy_action.as_deref(),
        ));
    } else {
        col = col
            .child(build_plan_selection_section(
                store,
                &billing,
                vp,
                content_w,
                narrow_viewport,
                touch,
                busy_action.as_deref(),
            ))
            .child(build_addon_section(
                store,
                &billing,
                vp,
                content_w,
                narrow_viewport,
                touch,
                busy_action.as_deref(),
            ));
        if offer_by_code(&billing, "push_relay_monthly").is_some()
            || offer_by_code(&billing, "push_relay_yearly").is_some()
        {
            col = col.child(build_push_relay_card(
                store,
                &billing,
                vp,
                content_w,
                narrow_viewport,
                touch,
                busy_action.as_deref(),
            ));
        }
    }

    if !billing.licenses.is_empty() {
        col = col.child(build_issued_licenses_card(
            store,
            &billing,
            vp,
            narrow_viewport,
            touch,
        ));
    }

    if !billing.self_hosted_unrestricted {
        col = col.child(
            view().w_full().px(px(4.0)).child(
                tc(store.tr("settingsBillingTaxNotice"), 12.0, P::ink3())
                    .test_id("billing-tax-notice")
                    .line_height(px(17.0)),
            ),
        );
    }

    if !billing.can_manage_billing && !billing.self_hosted_unrestricted {
        col = col.child(
            view().w_full().px(px(4.0)).child(
                tc(store.tr("settingsBillingOwnerOnlyHint"), 12.5, P::ink3())
                    .test_id("billing-owner-only-hint")
                    .line_height(px(18.0)),
            ),
        );
    }

    col
}

fn build_push_relay_card(
    store: ClientStore,
    billing: &WorkspaceBillingDto,
    vp: ViewportProfile,
    content_w: f32,
    narrow_viewport: bool,
    touch: bool,
    busy_action: Option<&str>,
) -> View {
    let is_yearly = resolved_is_yearly(store, billing);
    let offer = if is_yearly {
        offer_by_code(billing, "push_relay_yearly")
            .filter(|o| o.available)
            .or_else(|| offer_by_code(billing, "push_relay_monthly"))
    } else {
        offer_by_code(billing, "push_relay_monthly")
            .or_else(|| offer_by_code(billing, "push_relay_yearly"))
    };
    let currency = billing_currency(billing);
    let price_str = format_billing_money(
        offer.map_or(currency.as_str(), |o| o.currency.as_str()),
        offer.map_or(if is_yearly { "90.00" } else { "9.00" }, |o| {
            o.price_display.as_str()
        }),
    );
    let is_yr = offer.is_some_and(|o| o.billing_period == "yearly");
    let price_pill = status_pill(
        "billing-push-relay-price-pill",
        store.tr_args(
            if is_yr {
                "settingsBillingAddonPriceYearly"
            } else {
                "settingsBillingAddonPrice"
            },
            &[("price", &price_str)],
        ),
        P::subtle(),
        P::ink2(),
    );
    let wide_card = content_w >= 560.0;
    let btn_vp = ViewportProfile {
        is_touch: touch,
        ..vp
    };
    let mut inner = ui_col(10.0)
        .w_full()
        .p(px(16.0))
        .child(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child(
                    tsb(store.tr("settingsBillingPushRelayTitle"), 14.5, P::ink())
                        .line_height(px(20.0)),
                )
                .child(price_pill),
        )
        .child(tc(store.tr("settingsBillingPushRelayDesc"), 12.5, P::ink2()).line_height(px(18.0)));
    if let Some(o) = offer
        && o.available
        && billing.billing_enabled
        && billing.can_manage_billing
    {
        let code = o.code.clone();
        let cta_label = store.tr_args("settingsBillingPushRelayCta", &[("price", &price_str)]);
        inner = inner.child(view().w_full().pt(px(2.0)).child(oarchat_action_button(
            "billing-cta-push-relay",
            None,
            cta_label,
            BVar::Secondary,
            btn_vp,
            busy_action.is_none(),
            !wide_card,
            false,
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                live_api_ext::open_billing_checkout_code(store, code.clone());
            },
        )));
    }
    billing_card_shell(narrow_viewport)
        .test_id("billing-push-relay-card")
        .child(inner)
}

fn build_issued_licenses_card(
    store: ClientStore,
    billing: &WorkspaceBillingDto,
    vp: ViewportProfile,
    narrow_viewport: bool,
    touch: bool,
) -> View {
    let locale = store.locale.get();
    let btn_vp = ViewportProfile {
        is_touch: touch,
        ..vp
    };
    let mut body = ui_col(10.0).w_full().p(px(16.0)).child(
        tsb(
            store.tr("settingsBillingIssuedLicensesTitle"),
            14.0,
            P::ink(),
        )
        .line_height(px(20.0)),
    );
    for lic in &billing.licenses {
        let exp = format_local_date(locale, lic.expires_at);
        let tier_disp = billing_plan_label(store, &lic.tier).unwrap_or_else(|| lic.tier.clone());
        let blob = lic.license_blob.clone();
        let short_jti: String = lic.jti.chars().take(12).collect();
        let row = ui_col(8.0)
            .test_id(&format!("billing-license-row-{short_jti}"))
            .w_full()
            .p(px(12.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(
                ui_row(8.0)
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .child(tm(format!("{tier_disp} · {exp}"), 13.0, P::ink()).line_height(px(18.0)))
                    .child(oarchat_action_button(
                        &format!("billing-copy-license-{short_jti}"),
                        Some(I::Copy),
                        store.t("settingsBillingCopyLicenseBtn"),
                        BVar::Secondary,
                        btn_vp,
                        true,
                        false,
                        false,
                        move || {
                            let val = blob.clone();
                            spawn(async move {
                                let res = set_clipboard_text(val).await;
                                if matches!(res, ClipboardWrite::Failed) {
                                    store.show_toast(
                                        store.tr("toastCopyFailed"),
                                        oarchat_theme::OpsToastTone::Warning,
                                    );
                                } else {
                                    store.show_toast(
                                        store.tr("settingsBillingLicenseCopiedToast"),
                                        oarchat_theme::OpsToastTone::Success,
                                    );
                                }
                            });
                        },
                    )),
            )
            .child(
                text(lic.license_blob.clone())
                    .font_family(oarchat_theme::TideFontFamilies::MONO)
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(P::ink2()),
            );
        body = body.child(row);
    }
    billing_card_shell(narrow_viewport)
        .test_id("billing-issued-licenses-card")
        .child(body)
}

fn plan_tier_rank(tier: &str) -> u8 {
    match tier.to_ascii_lowercase().as_str() {
        "business" | "enterprise" | "official" => 2,
        "team" | "pro" => 1,
        _ => 0,
    }
}

struct PlanCardEmphasis {
    show_founding: bool,
    is_current_team: bool,
    is_current_business: bool,
    team_recommended: bool,
    team_highlighted: bool,
    team_primary_cta: bool,
    business_recommended: bool,
    business_highlighted: bool,
    business_primary_cta: bool,
}

fn plan_card_emphasis(billing: &WorkspaceBillingDto, is_yearly: bool) -> PlanCardEmphasis {
    let show_founding = billing.subscription.is_none()
        && billing.lifecycle_status != "sponsored"
        && (billing.plan_tier == "free"
            || matches!(
                billing.lifecycle_status.as_str(),
                "trialing" | "read_only_frozen"
            ))
        && billing.founding_lock_remaining > 0
        && active_founding_offer(billing, is_yearly).is_some();
    let current_period = billing
        .subscription
        .as_ref()
        .map(|s| s.billing_period.as_str());
    let is_current_team = billing.plan_tier == "team"
        && !matches!(
            billing.lifecycle_status.as_str(),
            "trialing" | "read_only_frozen"
        )
        && match current_period {
            None => true,
            Some("yearly") => is_yearly,
            Some("monthly") => !is_yearly,
            Some(_) => false,
        };
    let is_current_business = billing.plan_tier == "business"
        && !matches!(
            billing.lifecycle_status.as_str(),
            "trialing" | "read_only_frozen"
        )
        && match current_period {
            None => true,
            Some("yearly") => is_yearly,
            Some("monthly") => !is_yearly,
            Some(_) => false,
        };
    let has_founding_lock = billing.founding_lock && billing.plan_tier == "team";
    let current_rank = plan_tier_rank(&billing.plan_tier);

    // Only highlight / recommend Team when upgrading from Free or switching billing cycle on a
    // non-Founding-Lock Team subscription. Never recommend switching away from Founding Lock or
    // downgrading from Business -> Team.
    let team_eligible = !has_founding_lock && current_rank <= 1;
    let team_recommended = !is_current_team && team_eligible;
    let team_highlighted = team_eligible;
    let team_primary_cta = !show_founding && team_recommended;

    // On Business, highlight / promote Business only for same-tier cycle switches (e.g. Monthly -> Yearly).
    let business_recommended = !is_current_business && current_rank == 2;
    let business_highlighted = business_recommended;
    let business_primary_cta = !show_founding && business_recommended;

    PlanCardEmphasis {
        show_founding,
        is_current_team,
        is_current_business,
        team_recommended,
        team_highlighted,
        team_primary_cta,
        business_recommended,
        business_highlighted,
        business_primary_cta,
    }
}

#[cfg(test)]
pub(crate) fn primary_cta_ids(billing: &WorkspaceBillingDto, is_yearly: bool) -> Vec<&'static str> {
    let e = plan_card_emphasis(billing, is_yearly);
    let mut out = Vec::new();
    if e.show_founding {
        out.push("billing-cta-founding");
    } else if e.team_primary_cta {
        out.push("billing-cta-team");
    } else if e.business_primary_cta {
        out.push("billing-cta-business");
    }
    out
}

#[cfg(test)]
mod i18n_regression_tests {
    use oarchat_i18n::{Locale, t};

    #[test]
    fn billing_and_lifecycle_i18n_keys_resolve_in_both_locales() {
        let keys = [
            "settingsBillingStatusFrozen",
            "settingsBillingStatusSelfHosted",
            "settingsBillingPlanSelfHosted",
            "settingsBillingSelfHostedHeroTitle",
            "settingsBillingSelfHostedHeroBody",
            "settingsBillingAddon500Title",
            "settingsBillingPushRelayTitle",
            "settingsBillingPushRelayDesc",
            "settingsBillingPushRelayCta",
            "settingsBillingIssuedLicensesTitle",
            "settingsBillingCopyLicenseBtn",
            "settingsBillingLicenseCopiedToast",
            "workspaceLifecycleTrialBanner",
            "workspaceLifecycleTrialBannerMobile",
            "workspaceLifecycleGraceBanner",
            "workspaceLifecycleGraceBannerMobile",
            "workspaceLifecycleFrozenBanner",
            "workspaceLifecycleFrozenBannerMobile",
            "workspaceLifecycleBannerExportAction",
            "workspaceLifecycleBannerBillingAction",
            "settingsBillingCtaReactivate",
        ];
        for locale in [Locale::En, Locale::ZhCn] {
            for k in keys {
                let val = t(locale, k);
                assert_ne!(
                    val, k,
                    "missing i18n translation for key `{k}` in locale {locale:?}"
                );
                assert!(!val.trim().is_empty());
            }
        }
    }
}
