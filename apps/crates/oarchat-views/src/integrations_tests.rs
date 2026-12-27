//! Comprehensive headless E2E & regression tests for all 7 OarChat V1.0–V1.2
//! Integrations & Automation capabilities across Desktop (`1280×800`) and
//! Mobile (`320×680 @ 130%` text scale, English zero-CJK & `>= 44pt` touch targets).

use crate::state::WebhookItem;
use crate::{
    ActiveOverlay, ChatMessageItem, ClientStore, SettingsSection, active_overlay_layer,
    message_composer, message_stream, settings_view,
};
use chrono::Utc;
use nsh_core::prelude::*;
use nsh_engine::EngineConfig;
use nsh_testing::{Headless, windowed_root};
use oarchat_i18n::Locale;
use oarchat_protocol::{
    CARD_TEMPLATE_ACTION_CARD, CARD_TEMPLATE_KPI_METRIC, CARD_TEMPLATE_KV_SUMMARY,
    CARD_TEMPLATE_STATUS_ALERT, CardActionButtonDto, CardFieldDto, CardKpiItemDto,
    CardStatusItemDto, CustomSlashCommandDto, EmailMessageMetaDto, StructuredCardDto,
    WsServerEvent,
};
use oarchat_ui::ViewportProfile;
use uuid::Uuid;

#[test]
fn integrations_all_seven_capabilities_desktop_e2e() {
    #[component]
    fn DesktopIntegrationsFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("desktop_light"));
        store.viewport.set(ViewportProfile {
            width: 1280.0,
            is_touch: false,
            text_scale: 1.0,
            reduce_motion: true,
            ..ViewportProfile::default()
        });
        store.locale.set(Locale::ZhCn);
        let ch_id = {
            let cur = store.active_channel_id.get_untracked();
            if cur.is_nil() {
                let first = store
                    .channels
                    .with_untracked(|cs| cs.first().map(|c| c.id).unwrap_or_else(Uuid::new_v4));
                store.active_channel_id.set(first);
                first
            } else {
                cur
            }
        };
        let ws_id = store.active_workspace_id.get_untracked();
        let me_id = store
            .current_user_id
            .get_untracked()
            .unwrap_or_else(Uuid::new_v4);

        // Seed 1 webhook for test-send verification
        let hook_id = Uuid::new_v4();
        store.channel_webhooks.set(vec![WebhookItem {
            id: hook_id,
            channel_id: ch_id,
            name: "CI Alerts".to_string(),
            url: "https://chat.example.com/hooks/omh_demo123".to_string(),
            created_at: "2026-05-01".to_string(),
        }]);

        // Seed 1 custom slash command `/deploy`
        let deploy_cmd_id = Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);
        store.custom_slash_commands.set(vec![CustomSlashCommandDto {
            id: deploy_cmd_id,
            workspace_id: ws_id,
            command: "deploy".to_string(),
            description: "Trigger release pipeline".to_string(),
            usage_hint: "<env>".to_string(),
            callback_url: "https://ops.example.com/slash/deploy".to_string(),
            default_ephemeral: true,
            enabled: true,
            has_signing_secret: true,
            last_latency_ms: Some(142),
            last_status_code: Some(200),
            created_at: Utc::now(),
        }]);

        // Seed 4 messages representing all 4 structured cards + 1 inbound Email card
        let now = Utc::now();
        let id_kv = Uuid::new_v4();
        let id_status = Uuid::new_v4();
        let id_kpi = Uuid::new_v4();
        let id_action = Uuid::new_v4();
        let id_email = Uuid::new_v4();

        store.structured_cards.update(|m| {
            m.insert(
                id_kv,
                StructuredCardDto {
                    template: CARD_TEMPLATE_KV_SUMMARY.to_string(),
                    tone: Some("accent".to_string()),
                    title: "PR 1420 Merged".to_string(),
                    subtitle: Some("Rust backend + NSH client".to_string()),
                    badge: Some("MERGED".to_string()),
                    url: Some("https://github.com/OarChat/OarChat/pull/142".to_string()),
                    fields: vec![
                        CardFieldDto {
                            label: "Repo".into(),
                            value: "OarChat".into(),
                        },
                        CardFieldDto {
                            label: "Author".into(),
                            value: "Alice".into(),
                        },
                    ],
                    ..Default::default()
                },
            );
            m.insert(
                id_status,
                StructuredCardDto {
                    template: CARD_TEMPLATE_STATUS_ALERT.to_string(),
                    tone: Some("warning".to_string()),
                    title: "EU Cluster Health".to_string(),
                    status_items: vec![
                        CardStatusItemDto {
                            label: "API".into(),
                            value: "99.98%".into(),
                            tone: "green".into(),
                        },
                        CardStatusItemDto {
                            label: "Queue".into(),
                            value: "420ms".into(),
                            tone: "amber".into(),
                        },
                    ],
                    ..Default::default()
                },
            );
            m.insert(
                id_kpi,
                StructuredCardDto {
                    template: CARD_TEMPLATE_KPI_METRIC.to_string(),
                    tone: Some("success".to_string()),
                    title: "Daily Growth".to_string(),
                    kpis: vec![
                        CardKpiItemDto {
                            label: "Signups".into(),
                            value: "1,284".into(),
                            delta: Some("+18%".into()),
                            delta_tone: Some("positive".into()),
                        },
                        CardKpiItemDto {
                            label: "Error Rate".into(),
                            value: "0.02%".into(),
                            delta: Some("-0.01%".into()),
                            delta_tone: Some("positive".into()),
                        },
                    ],
                    ..Default::default()
                },
            );
            m.insert(
                id_action,
                StructuredCardDto {
                    template: CARD_TEMPLATE_ACTION_CARD.to_string(),
                    tone: Some("accent".to_string()),
                    title: "Production Deploy Approval".to_string(),
                    fields: vec![CardFieldDto {
                        label: "Release".into(),
                        value: "v1.2.0".into(),
                    }],
                    actions: vec![
                        CardActionButtonDto {
                            id: "approve".into(),
                            label: "Approve".into(),
                            style: "primary".into(),
                        },
                        CardActionButtonDto {
                            id: "reject".into(),
                            label: "Reject".into(),
                            style: "secondary".into(),
                        },
                    ],
                    ..Default::default()
                },
            );
        });
        store.email_metas.update(|m| {
            m.insert(
                id_email,
                EmailMessageMetaDto {
                    from_email: "client@acme.com".to_string(),
                    from_name: "Acme Procurement".to_string(),
                    to_address: "ch-support@in.oarchat.mail".to_string(),
                    subject: "Invoice 9080 Confirmation".to_string(),
                    external_message_id: Some("<inv-908@acme.com>".to_string()),
                    provider: "postmark".to_string(),
                    stripped_quotes_count: 1,
                    can_reply: true,
                },
            );
        });
        store.message_icon_emojis.update(|m| {
            m.insert(id_kv, "🚀".to_string());
        });

        let mk_msg =
            |id: Uuid, seq: i64, sender: &str, body: &str, webhook: bool| ChatMessageItem {
                id,
                client_key: Some(id),
                seq,
                channel_id: ch_id,
                parent_id: None,
                sender_id: (!webhook).then_some(me_id),
                sender_name: sender.to_string(),
                sender_title: None,
                sender_avatar_url: None,
                is_webhook: webhook,
                reply_to: None,
                body: body.to_string(),
                created_at: now,
                date_group: "Today".to_string(),
                edited: false,
                edited_at: None,
                pinned: false,
                saved: false,
                pending_outbox: false,
                reply_count: 0,
                reactions: Vec::new(),
                attachments: Vec::new(),
            };
        store.messages.set(vec![
            mk_msg(id_kv, 101, "GitHub", "Merged PR 1420", true),
            mk_msg(id_status, 102, "Monitor", "Status snapshot", true),
            mk_msg(id_kpi, 103, "Metrics", "Morning report", true),
            mk_msg(id_action, 104, "Deploy Bot", "Needs sign-off", true),
            mk_msg(
                id_email,
                105,
                "Acme Procurement",
                "Please confirm invoice 9080.",
                true,
            ),
        ]);

        let status = signal(String::from("idle"));

        let run_slash_and_ws = move || {
            // 1. WS Ephemeral delivery
            let eph_id = Uuid::new_v4();
            store.apply_ws_event(WsServerEvent::MessageEphemeral {
                id: eph_id,
                channel_id: ch_id,
                target_user_id: me_id,
                sender_name: "OarChat".to_string(),
                icon_emoji: Some("⚡".to_string()),
                text: "Private WS receipt".to_string(),
                card: None,
                created_at: Utc::now(),
            });
            assert!(
                store
                    .ephemeral_messages
                    .with_untracked(|l| l.iter().any(|e| e.id == eph_id)),
                "WsServerEvent::MessageEphemeral must append to in-memory ephemeral list"
            );

            // 2. Built-in /status, /dnd, /note, /remind, and custom /deploy
            store.composer_draft.set("/status Deep Focus".to_string());
            assert!(store.try_send_composer(true));
            assert!(store.composer_draft.get_untracked().is_empty());

            store.composer_draft.set("/dnd 45m".to_string());
            assert!(store.try_send_composer(true));
            assert!(store.focus_mode.with_untracked(|f| f.until.is_some()));

            store
                .composer_draft
                .set("/note Internal staff-only update".to_string());
            assert!(store.try_send_composer(true));
            assert!(
                !store.internal_only_msg_ids.with_untracked(|s| s.is_empty()),
                "/note must mark posted message as internal_only"
            );

            store
                .composer_draft
                .set("/remind 15m Verify rollout".to_string());
            assert!(store.try_send_composer(true));
            assert_eq!(
                store.scheduled_messages.with_untracked(Vec::len),
                1,
                "/remind must create a scheduled reminder"
            );

            store.composer_draft.set("/deploy prod".to_string());
            assert!(store.try_send_composer(true));

            // 3. Action card button click resolves atomically
            crate::integrations_api::invoke_card_action(store, id_action, "approve".to_string());
            let resolved = store
                .structured_cards
                .with_untracked(|m| m.get(&id_action).and_then(|c| c.resolved.clone()));
            assert!(resolved.is_some(), "action card click must resolve state");

            // 4. Webhook test send delivers a status card
            let before_cnt = store.messages.with_untracked(Vec::len);
            crate::integrations_api::test_channel_webhook(store, hook_id);
            assert_eq!(store.messages.with_untracked(Vec::len), before_cnt + 1);

            // 5. Email inline reply sends & increments thread reply count
            crate::integrations_api::send_email_reply(
                store,
                ch_id,
                id_email,
                "client@acme.com".to_string(),
                "Confirmed, processing today.".to_string(),
            );
            let email_replies = store.messages.with_untracked(|all| {
                all.iter()
                    .find(|m| m.id == id_email)
                    .map(|m| m.reply_count)
                    .unwrap_or(0)
            });
            assert_eq!(
                email_replies, 1,
                "email reply must thread under parent email card"
            );

            status.set("all_7_verified".to_string());
        };

        view()
            .size_full()
            .relative()
            .flex_col()
            .child(
                view()
                    .flex_row()
                    .gap(px(6.0))
                    .child(
                        oarchat_ui::ui_pressable("btn-run-all-7", run_slash_and_ws)
                            .child(text("run7")),
                    )
                    .child(
                        oarchat_ui::ui_pressable("btn-open-webhooks", move || {
                            store.overlay.set(Some(ActiveOverlay::ChannelWebhooks));
                        })
                        .child(text("hooks")),
                    )
                    .child(
                        oarchat_ui::ui_pressable("btn-open-schedules", move || {
                            store.overlay.set(Some(ActiveOverlay::ScheduledMessages));
                        })
                        .child(text("sched")),
                    )
                    .child(
                        oarchat_ui::ui_pressable("btn-open-dev", move || {
                            store.settings_section.set(SettingsSection::Developer);
                            store.settings_open.set(true);
                        })
                        .child(text("dev")),
                    )
                    .child(text(move || status.get())),
            )
            .child(when(
                move || !store.settings_open.get(),
                move || {
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .flex_col()
                        .child(message_stream(store))
                        .child(message_composer(store))
                },
            ))
            .child(when(
                move || store.settings_open.get(),
                move || {
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(settings_view(store))
                },
            ))
            .child(active_overlay_layer(store))
    }

    let mut cfg = EngineConfig::new(windowed_root::<DesktopIntegrationsFixture>());
    cfg.viewport = Size::new(Points(1280.0), Points(800.0));
    let mut app = Headless::start(cfg).expect("start desktop integrations fixture");
    app.wait_for("id:btn-run-all-7").expect("fixture ready");
    app.wait_for("PR 1420 Merged")
        .expect("kv_summary card rendered");
    app.wait_for("EU Cluster Health")
        .expect("status_alert card rendered");
    app.wait_for("1,284").expect("kpi_metric card rendered");
    app.wait_for("Production Deploy Approval")
        .expect("action_card rendered");
    app.wait_for("Invoice 9080 Confirmation")
        .expect("email card rendered");

    // Execute all 7 interactive workflows
    app.press("id:btn-run-all-7").expect("trigger workflows");
    app.wait_for("all_7_verified")
        .expect("all 7 backend/client workflows succeeded");
    app.wait_for("id:ephemeral-messages-dock")
        .expect("ephemeral dock mounted");
    app.wait_for("id:channel-scheduled-banner")
        .expect("channel scheduled banner visible");
    app.wait_for("id:card-action-resolved-pill")
        .expect("action card resolved pill rendered");

    // Verify Channel Integrations 2-tab dialog (Webhooks + Email-to-Channel)
    app.press("id:btn-open-webhooks")
        .expect("open channel integrations");
    app.wait_for("id:channel-integrations-tab-email")
        .expect("email tab visible");
    app.press("id:channel-integrations-tab-email")
        .expect("switch to email tab");
    app.wait_for("id:channel-email-inbox-address")
        .expect("channel email address displayed");
    app.press("id:webhooks-close")
        .expect("close channel integrations");

    // Verify Scheduled Messages Manager
    app.press("id:btn-open-schedules")
        .expect("open schedules manager");
    app.wait_for("Verify rollout")
        .expect("scheduled reminder visible in manager");
    app.press("id:schedules-close-btn")
        .expect("close schedules manager");

    // Verify Developer & Automation Settings (Option B: 2-tab underline bar, Human & AI docs drawer,
    // form validation, one-time credentials with signing secret, and Custom Slash Commands)
    app.press("id:btn-open-dev")
        .expect("open developer settings");
    app.wait_for("id:settings-section-developer")
        .expect("developer section mounted");
    app.wait_for("id:dev-copy-ai-header-btn")
        .expect("header Copy for AI button visible");
    app.wait_for("id:dev-open-docs-header-btn")
        .expect("header Docs button visible");

    // Open Desktop Right Slide-Over Docs & AI Spec Drawer and verify Human <-> AI (.md) modes
    app.press("id:dev-open-docs-header-btn")
        .expect("open desktop docs drawer");
    app.wait_for("id:dev-docs-drawer")
        .expect("docs slide-over drawer mounted");
    app.press("id:dev-docs-mode-ai")
        .expect("switch docs drawer to AI Markdown mode");
    app.wait_for("id:dev-docs-ai-markdown")
        .expect("AI Markdown llms.txt preview rendered");
    let ai_md_texts = app.screen().texts().join(" ");
    assert!(
        ai_md_texts.contains("OARCHAT_BOT_TOKEN") && ai_md_texts.contains("X-OarChat-Signature"),
        "AI spec preview must contain redacted env var guidance and HMAC signature header"
    );
    app.press("id:dev-docs-drawer-close")
        .expect("close desktop docs drawer");

    app.wait_for("id:dev-create-bot-btn")
        .expect("new bot CTA visible");
    app.press("id:dev-create-bot-btn")
        .expect("open create bot dialog");
    app.wait_for("id:dialog-create-bot")
        .expect("create bot dialog mounted");
    let expected_zero_ch =
        oarchat_i18n::t_args(Locale::ZhCn, "devBotChannelsLabel", &[("count", "0")]);
    app.wait_for(&expected_zero_ch)
        .expect("bot channel allowlist defaults to 0 selected");
    // Verify Quiet Precision Bot Avatar & Emoji Picker: select Emoji -> Clear button appears ->
    // 1-click Reset removes Emoji cleanly (fixes un-deletable raw emoji input bug!)
    app.wait_for("id:bot-avatar-preview")
        .expect("bot avatar preview tile visible");
    app.wait_for("id:bot-avatar-upload-btn")
        .expect("bot avatar upload button visible");
    app.press("id:bot-avatar-emoji-toggle")
        .expect("open inline bot emoji picker");
    app.wait_for("id:bot-emoji-picker-panel")
        .expect("bot emoji picker panel expanded");
    app.press("id:bot-emoji-opt-0")
        .expect("select first curated bot emoji");
    app.wait_for("id:bot-avatar-clear-btn")
        .expect("1-click clear/reset button must appear after selecting emoji");
    app.press("id:bot-avatar-clear-btn")
        .expect("click 1-click reset button to remove bot emoji");
    assert!(
        app.screen()
            .layout("id:bot-avatar-clear-btn")
            .expect("query clear btn after reset")
            .is_none(),
        "clear button must disappear after resetting bot avatar to default"
    );
    // Empty submit must show inline validation error rather than silently doing nothing
    app.press("id:create-bot-submit")
        .expect("submit empty bot form to trigger validation");
    let expected_bot_err = oarchat_i18n::t(Locale::ZhCn, "devErrBotNameRequired");
    app.wait_for(expected_bot_err)
        .expect("inline bot name validation error must appear");
    app.press("id:create-bot-cancel")
        .expect("close create bot dialog");
    app.press("id:dev-tab-slash")
        .expect("switch to custom slash commands tab");
    app.wait_for("/deploy")
        .expect("registered custom slash command rendered");
    app.wait_for("id:dev-slash-hmac-box")
        .expect("HMAC-SHA256 verification reference visible on slash commands tab");

    // Verify Edit Slash Command dialog + destructive Rotate Secret confirmation dialog
    let deploy_cmd_id = Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);
    app.press(&format!("id:dev-slash-edit-{deploy_cmd_id}"))
        .expect("open edit slash command dialog");
    app.wait_for("id:dialog-edit-slash-command")
        .expect("edit slash command dialog mounted");
    app.press("id:edit-slash-cancel")
        .expect("close edit slash command dialog");
    app.press(&format!("id:dev-slash-rotate-{deploy_cmd_id}"))
        .expect("open destructive rotate slash secret confirm");
    app.wait_for("id:dialog-confirm-rotate-slash")
        .expect("destructive rotate slash secret confirm mounted");
}

#[test]
fn legacy_blocks_hydrate_structured_card_and_timezone_is_detected() {
    let legacy_gh = serde_json::json!({
        "text": "[PR MERGED] Fix action card",
        "blocks": [{
            "type": "card",
            "title": "PR 2100 Merged",
            "status": "PR MERGED",
            "text": "Hardened TOCTOU lock",
            "url": "https://github.com/OarChat/OarChat/pull/2100",
            "fields": [
                { "label": "Repository", "value": "OarChat/OarChat" },
                { "label": "Author", "value": "alice" }
            ]
        }]
    });
    let card = crate::live_api::extract_structured_card_from_body(&legacy_gh)
        .expect("legacy blocks card must synthesize into StructuredCardDto");
    assert_eq!(card.template, CARD_TEMPLATE_KV_SUMMARY);
    assert_eq!(card.title, "PR 2100 Merged");
    assert_eq!(card.tone.as_deref(), Some("success"));
    assert_eq!(card.fields.len(), 2);

    let tz = crate::integrations_api::detect_client_timezone();
    assert!(!tz.is_empty());
    assert!(
        tz.contains('/') || tz == "UTC" || tz.starts_with('+') || tz.starts_with('-'),
        "unexpected detected timezone: {tz}"
    );
}

#[test]
fn integrations_mobile_320px_130pct_english_zero_cjk_and_touch_targets() {
    #[component]
    fn MobileIntegrationsFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(None);
        store.viewport.set(ViewportProfile {
            width: 320.0,
            is_touch: true,
            text_scale: 1.3,
            reduce_motion: true,
            ..ViewportProfile::default()
        });
        store.locale.set(Locale::En);
        store.settings_section.set(SettingsSection::Developer);
        store.settings_open.set(true);
        store.mobile_settings_detail_open.set(true);

        view()
            .size_full()
            .relative()
            .flex_col()
            .child(
                view()
                    .flex_row()
                    .gap(px(4.0))
                    .child(
                        oarchat_ui::ui_pressable("mob-open-sched", move || {
                            store.overlay.set(Some(ActiveOverlay::ScheduledMessages));
                        })
                        .child(text("sched")),
                    )
                    .child(
                        oarchat_ui::ui_pressable("mob-open-hooks", move || {
                            store.overlay.set(Some(ActiveOverlay::ChannelWebhooks));
                        })
                        .child(text("hooks")),
                    ),
            )
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .child(settings_view(store)),
            )
            .child(active_overlay_layer(store))
    }

    let mut cfg = EngineConfig::new(windowed_root::<MobileIntegrationsFixture>());
    cfg.viewport = Size::new(Points(320.0), Points(680.0));
    let mut app = Headless::start(cfg).expect("start mobile 320px fixture");
    app.wait_for("id:settings-section-developer")
        .expect("developer section rendered at 320px");

    let has_cjk = |s: &str| {
        s.chars().any(|c| {
            matches!(
                c as u32,
                0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x3000..=0x303F
            )
        })
    };

    // Assert English locale renders ZERO CJK characters in Developer Settings
    let dev_text = app.screen().texts().join(" ");
    assert!(
        !has_cjk(&dev_text),
        "English mobile Developer & Automation view must contain zero CJK text; got: {dev_text}"
    );

    // Assert >= 44pt mobile touch targets on Developer tabs & open Mobile Docs & AI Spec screen
    let tab_b = app
        .screen()
        .layout("id:dev-tab-bots")
        .expect("tab layout query")
        .expect("dev-tab-bots layout present")
        .bounds;
    assert!(
        tab_b.size.height.0 >= 44.0,
        "mobile dev-tab-bots must be >= 44pt tall, got {}",
        tab_b.size.height.0
    );
    app.press("id:dev-mobile-docs-btn")
        .expect("open mobile fullscreen docs & AI spec screen");
    app.wait_for("id:dev-mobile-docs-screen")
        .expect("mobile developer docs screen rendered");
    let docs_text = app.screen().texts().join(" ");
    assert!(
        !has_cjk(&docs_text),
        "English mobile Developer Docs screen must contain zero CJK text; got: {docs_text}"
    );
    app.press("id:dev-docs-mode-ai")
        .expect("switch mobile docs to AI Markdown preview");
    app.wait_for("id:dev-docs-ai-markdown")
        .expect("mobile AI Markdown preview visible");
    app.press("id:dev-mobile-docs-back")
        .expect("pop mobile developer docs screen");
    app.wait_for("id:settings-section-developer")
        .expect("returned cleanly to Developer settings detail");

    // Verify Mobile 320px @ 130% Create Bot Avatar & Emoji Picker (zero CJK + >= 44pt touch targets)
    app.press("id:dev-create-bot-btn")
        .expect("open mobile create bot dialog");
    app.wait_for("id:dialog-create-bot")
        .expect("mobile create bot dialog mounted");
    let bot_dlg_text = app.screen().texts().join(" ");
    assert!(
        !has_cjk(&bot_dlg_text),
        "English mobile Create Bot dialog must contain zero CJK text; got: {bot_dlg_text}"
    );
    for btn_id in ["id:bot-avatar-emoji-toggle", "id:bot-avatar-upload-btn"] {
        let b = app
            .screen()
            .layout(btn_id)
            .expect("bot avatar btn layout")
            .expect("bot avatar btn present")
            .bounds;
        assert!(
            b.size.height.0 >= 44.0,
            "mobile {btn_id} must be >= 44pt tall, got {}",
            b.size.height.0
        );
    }
    app.press("id:bot-avatar-emoji-toggle")
        .expect("open mobile bot emoji picker");
    app.wait_for("id:bot-emoji-picker-panel")
        .expect("mobile bot emoji picker visible");
    let em_cell_b = app
        .screen()
        .layout("id:bot-emoji-opt-0")
        .expect("emoji cell layout")
        .expect("emoji cell present")
        .bounds;
    assert!(
        em_cell_b.size.height.0 >= 44.0 && em_cell_b.size.width.0 >= 44.0,
        "mobile bot emoji cell must be >= 44x44pt, got {}x{}",
        em_cell_b.size.width.0,
        em_cell_b.size.height.0
    );
    app.press("id:bot-emoji-opt-0")
        .expect("select mobile bot emoji");
    app.wait_for("id:bot-avatar-clear-btn")
        .expect("mobile clear button visible");
    let clear_b = app
        .screen()
        .layout("id:bot-avatar-clear-btn")
        .expect("clear btn layout")
        .expect("clear btn present")
        .bounds;
    assert!(
        clear_b.size.height.0 >= 44.0,
        "mobile bot-avatar-clear-btn must be >= 44pt tall, got {}",
        clear_b.size.height.0
    );
    app.press("id:bot-avatar-clear-btn")
        .expect("reset mobile bot emoji");
    app.press("id:create-bot-cancel")
        .expect("close mobile create bot dialog");

    // Switch to Channel Integrations modal at 320px and assert zero CJK & >= 44pt tabs
    app.press("id:mob-open-hooks").expect("open hooks modal");
    app.wait_for("id:channel-integrations-tab-email")
        .expect("email tab visible");
    let hooks_text = app.screen().texts().join(" ");
    assert!(
        !has_cjk(&hooks_text),
        "English Channel Integrations modal must contain zero CJK text; got: {hooks_text}"
    );
    let email_tab_b = app
        .screen()
        .layout("id:channel-integrations-tab-email")
        .expect("email tab layout")
        .expect("email tab present")
        .bounds;
    assert!(
        email_tab_b.size.height.0 >= 44.0,
        "mobile channel-integrations-tab-email must be >= 44pt tall, got {}",
        email_tab_b.size.height.0
    );

    // Close Channel Integrations modal before opening Scheduled Messages modal
    app.press("id:webhooks-close").expect("close hooks modal");
    app.press("id:mob-open-sched")
        .expect("open scheduled messages modal");
    app.wait_for("id:schedules-empty-state")
        .expect("empty state rendered");
    let sched_text = app.screen().texts().join(" ");
    assert!(
        !has_cjk(&sched_text),
        "English Scheduled Messages modal must contain zero CJK text; got: {sched_text}"
    );
}
