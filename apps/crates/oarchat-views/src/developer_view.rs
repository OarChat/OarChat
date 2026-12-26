//! Workspace Settings → Developer & Automation (`SettingsSection::Developer`):
//! - Tab 0: Bots & REST API (channel-scoped tokens defaulting to 0 channels, one-time token modal, curl playground)
//! - Tab 1: Custom Slash Commands (HTTPS + HMAC-SHA256 callbacks, one-time signing secret modal, latency/status badges)

use crate::integrations_api;
use crate::state::{ActiveOverlay, ClientStore};
use nsh_core::prelude::*;
use oarchat_protocol::{
    ALL_BOT_SCOPES, BOT_SCOPE_MESSAGES_WRITE, CustomSlashCommandDto, WorkspaceBotDto,
};
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    ViewportProfile, oarchat_button, oarchat_confirm_dialog, oarchat_dialog, oarchat_input,
    oarchat_switch, tide_icon, ui_col, ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

fn copy_with_toast(store: ClientStore, val: String, toast: String) {
    store.copy_text_with_toast(val, toast);
}

fn bot_curl_snippet(store: ClientStore, tab: u8) -> String {
    let base = store.api_base_url.get_untracked();
    let api = base.trim_end_matches('/');
    let ch_id = store.active_channel_id.get_untracked();
    match tab {
        0 => format!(
            "curl -X POST {api}/v1/bot/messages \\\n  -H \"Authorization: Bearer oar_bot_live_...\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"channel_id\":\"{ch_id}\",\"text\":\"Release ready\",\"card\":{{\"template\":\"kv_summary\",\"title\":\"Deploy v1.2\",\"fields\":[{{\"label\":\"Env\",\"value\":\"prod\"}}]}}}}'"
        ),
        1 => format!(
            "curl -X POST {api}/v1/bot/files \\\n  -H \"Authorization: Bearer oar_bot_live_...\" \\\n  -F \"channel_id={ch_id}\" \\\n  -F \"text=Daily traffic report\" \\\n  -F \"file=@report.pdf\""
        ),
        _ => format!(
            "curl -X POST {api}/v1/bot/messages \\\n  -H \"Authorization: Bearer oar_bot_live_...\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"channel_id\":\"{ch_id}\",\"ephemeral_user_id\":\"<USER_UUID>\",\"text\":\"Only visible to you\"}}'"
        ),
    }
}

fn render_bot_card(store: ClientStore, bot: WorkspaceBotDto, p: ViewportProfile) -> View {
    let bid = bot.id;
    let bname = bot.name.clone();
    let emoji = bot.icon_emoji.clone().unwrap_or_else(|| "🤖".to_string());
    let ch_badge = store.tr_args(
        "devBotChannelCountBadge",
        &[("count", &bot.channel_ids.len().to_string())],
    );

    let av = view()
        .flex_shrink_0()
        .w(px(36.0))
        .h(px(36.0))
        .rounded(px(R::MD))
        .bg(P::accent_soft())
        .border_1()
        .border_color(P::accent_border())
        .items_center()
        .justify_center()
        .child(text(emoji).text_size(px(18.0)));

    let mut scope_row = view().w_full().flex_row().flex_wrap().gap(px(5.0));
    scope_row = scope_row.child(
        view()
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .bg(P::accent_soft())
            .border_1()
            .border_color(P::accent_border())
            .child(ui_txt(ch_badge, 10.5, FontWeight::SEMIBOLD, P::accent())),
    );
    for sc in &bot.scopes {
        scope_row = scope_row.child(
            view()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .child(
                    ui_txt(sc.clone(), 10.5, FontWeight::MEDIUM, P::ink3()).font_family(F::MONO),
                ),
        );
    }

    let info = ui_col(4.0)
        .flex_1()
        .min_w(px(0.0))
        .child(
            ui_row(6.0)
                .flex_wrap()
                .items_center()
                .child(ui_txt(
                    bot.name.clone(),
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                ))
                .child(
                    ui_txt(
                        format!("{}…", bot.token_prefix),
                        11.0,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    )
                    .font_family(F::MONO),
                ),
        )
        .child(scope_row);

    let edit_bot = bot.clone();
    let edit_btn = oarchat_button(
        &format!("dev-bot-edit-{bid}"),
        store.t("devBotEdit"),
        V::Secondary,
        p,
        move || {
            store.bot_form_name.set(edit_bot.name.clone());
            store
                .bot_form_emoji
                .set(edit_bot.icon_emoji.clone().unwrap_or_default());
            store.bot_form_desc.set(edit_bot.description.clone());
            store.bot_form_scopes.set(edit_bot.scopes.clone());
            store.bot_form_channel_ids.set(edit_bot.channel_ids.clone());
            store.bot_form_enabled.set(edit_bot.enabled);
            store
                .overlay
                .set(Some(ActiveOverlay::EditBot { bot_id: bid }));
        },
    );
    let bname_rot = bname.clone();
    let rotate_btn = oarchat_button(
        &format!("dev-bot-rotate-{bid}"),
        store.t("devBotRotateToken"),
        V::Secondary,
        p,
        move || {
            store
                .overlay
                .set(Some(ActiveOverlay::ConfirmRotateBotToken {
                    bot_id: bid,
                    name: bname_rot.clone(),
                }));
        },
    );
    let revoke_btn = oarchat_button(
        &format!("dev-bot-revoke-{bid}"),
        store.t("devBotRevoke"),
        V::Ghost,
        p,
        move || {
            store.overlay.set(Some(ActiveOverlay::ConfirmRevokeBot {
                bot_id: bid,
                name: bname.clone(),
            }));
        },
    );

    ui_row(12.0)
        .test_id(&format!("dev-bot-card-{bid}"))
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .p(px(14.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .child(
            ui_row(10.0)
                .flex_1()
                .min_w(px(200.0))
                .items_center()
                .child(av)
                .child(info),
        )
        .child(
            ui_row(6.0)
                .flex_shrink_0()
                .flex_wrap()
                .child(edit_btn)
                .child(rotate_btn)
                .child(revoke_btn),
        )
}

fn render_slash_card(store: ClientStore, cmd: CustomSlashCommandDto, p: ViewportProfile) -> View {
    let cid = cmd.id;
    let cname = cmd.command.clone();
    let mut top = ui_row(8.0).w_full().flex_wrap().items_center().child(
        ui_txt(
            format!("/{}", cmd.command),
            T::SUBHEAD,
            FontWeight::BOLD,
            P::ink(),
        )
        .font_family(F::MONO),
    );
    if !cmd.usage_hint.trim().is_empty() {
        top = top.child(
            ui_txt(cmd.usage_hint.clone(), 11.5, FontWeight::MEDIUM, P::ink3())
                .font_family(F::MONO),
        );
    }
    if let (Some(ms), Some(code)) = (cmd.last_latency_ms, cmd.last_status_code) {
        let lbl = store.tr_args(
            "devSlashLatencyBadge",
            &[("ms", &ms.to_string()), ("code", &code.to_string())],
        );
        let ok = (200..300).contains(&code);
        top = top.child(
            view()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(if ok { P::green_soft() } else { P::red_soft() })
                .border_1()
                .border_color(if ok { P::green_border() } else { P::red() })
                .child(
                    ui_txt(
                        lbl,
                        10.5,
                        FontWeight::SEMIBOLD,
                        if ok { P::green_text() } else { P::red() },
                    )
                    .font_family(F::MONO),
                ),
        );
    }

    let info = ui_col(4.0)
        .flex_1()
        .min_w(px(200.0))
        .child(top)
        .child(
            text(cmd.description.clone())
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(P::ink2()),
        )
        .child(
            ui_txt(
                cmd.callback_url.clone(),
                11.0,
                FontWeight::MEDIUM,
                P::ink3(),
            )
            .font_family(F::MONO)
            .truncate(),
        );

    let edit_cmd = cmd.clone();
    let edit_btn = oarchat_button(
        &format!("dev-slash-edit-{cid}"),
        store.t("devSlashEdit"),
        V::Secondary,
        p,
        move || {
            store.slash_form_cmd.set(edit_cmd.command.clone());
            store.slash_form_desc.set(edit_cmd.description.clone());
            store.slash_form_hint.set(edit_cmd.usage_hint.clone());
            store.slash_form_url.set(edit_cmd.callback_url.clone());
            store.slash_form_ephemeral.set(edit_cmd.default_ephemeral);
            store.slash_form_enabled.set(edit_cmd.enabled);
            store
                .overlay
                .set(Some(ActiveOverlay::EditSlashCommand { command_id: cid }));
        },
    );
    let cname_rot = cname.clone();
    let rot_btn = oarchat_button(
        &format!("dev-slash-rotate-{cid}"),
        store.t("devSlashRotateSecret"),
        V::Secondary,
        p,
        move || {
            store
                .overlay
                .set(Some(ActiveOverlay::ConfirmRotateSlashSecret {
                    command_id: cid,
                    command: cname_rot.clone(),
                }));
        },
    );
    let del_btn = oarchat_button(
        &format!("dev-slash-del-{cid}"),
        store.t("delete"),
        V::Ghost,
        p,
        move || {
            store
                .overlay
                .set(Some(ActiveOverlay::ConfirmDeleteSlashCommand {
                    command_id: cid,
                    command: cname.clone(),
                }));
        },
    );

    ui_row(12.0)
        .test_id(&format!("dev-slash-card-{cid}"))
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .p(px(14.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .child(info)
        .child(
            ui_row(6.0)
                .flex_shrink_0()
                .flex_wrap()
                .child(edit_btn)
                .child(rot_btn)
                .child(del_btn),
        )
}

/// Main Workspace Settings → Developer & Automation body (Desktop & Mobile shared).
pub(crate) fn developer_section(store: ClientStore) -> View {
    let p = store.viewport.get_untracked();
    let touch = p.is_touch;

    let tab_btn = move |idx: u8, id: &'static str, key: &'static str| {
        ui_pressable(id, move || store.developer_tab.set(idx))
            .min_h(px([34.0, 44.0][touch as usize]))
            .px(px(14.0))
            .rounded(px(R::MD))
            .bg(move || {
                if store.developer_tab.get() == idx {
                    P::surface()
                } else {
                    P::transparent()
                }
            })
            .border(px(1.5))
            .border_color(move || {
                if store.developer_tab.get() == idx {
                    P::selection_border()
                } else {
                    P::transparent()
                }
            })
            .items_center()
            .justify_center()
            .child(
                text(store.t(key))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || {
                        if store.developer_tab.get() == idx {
                            P::ink()
                        } else {
                            P::ink3()
                        }
                    }),
            )
    };

    let tab_bar = ui_row(6.0)
        .w_full()
        .flex_wrap()
        .p(px(4.0))
        .rounded(px(R::LG))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(tab_btn(0, "dev-tab-bots", "devTabBots"))
        .child(tab_btn(1, "dev-tab-slash", "devTabSlashCommands"));

    let content = dynamic(move || {
        let _loc = store.locale.get();
        let tab = store.developer_tab.get();
        if tab == 0 {
            let bots = store.workspace_bots.get();
            let create_btn = oarchat_button(
                "dev-create-bot-btn",
                store.t("devCreateBotBtn"),
                V::Primary,
                p,
                move || {
                    store.bot_form_name.set(String::new());
                    store.bot_form_emoji.set("🤖".to_string());
                    store.bot_form_desc.set(String::new());
                    store
                        .bot_form_scopes
                        .set(vec![BOT_SCOPE_MESSAGES_WRITE.to_string()]);
                    // Security invariant: NEVER pre-select all channels — start at 0!
                    store.bot_form_channel_ids.set(Vec::new());
                    store.overlay.set(Some(ActiveOverlay::CreateBot));
                },
            );
            let mut col = ui_col(12.0)
                .w_full()
                .child(ui_row(8.0).w_full().justify_end().child(create_btn));
            if bots.is_empty() {
                col = col.child(
                    ui_col(6.0)
                        .test_id("dev-bots-empty")
                        .w_full()
                        .p(px(24.0))
                        .rounded(px(R::LG))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .child(tide_icon(I::Bot, 28.0, P::ink4()))
                        .child(ui_txt(
                            store.t("devBotEmptyTitle"),
                            T::SUBHEAD,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        ))
                        .child(
                            text(store.t("devBotEmptySub"))
                                .text_size(px(T::CAPTION))
                                .line_height(px(18.0))
                                .text_color(P::ink3()),
                        ),
                );
            } else {
                for b in bots {
                    col = col.child(render_bot_card(store, b, p));
                }
            }

            // Quick-start curl box
            let curl_tab = store.developer_curl_tab.get();
            let snippet = bot_curl_snippet(store, curl_tab);
            let snippet_cp = snippet.clone();
            let mk_ctab = move |idx: u8, key: &'static str| {
                ui_pressable(&format!("dev-curl-tab-{idx}"), move || {
                    store.developer_curl_tab.set(idx)
                })
                .min_h(px([28.0, 44.0][touch as usize]))
                .px(px(10.0))
                .rounded(px(R::SM))
                .bg(if curl_tab == idx {
                    P::surface()
                } else {
                    P::transparent()
                })
                .border_1()
                .border_color(if curl_tab == idx {
                    P::line_strong()
                } else {
                    P::transparent()
                })
                .items_center()
                .justify_center()
                .child(ui_txt(store.t(key), 11.5, FontWeight::MEDIUM, P::ink2()))
            };
            let curl_box = ui_col(8.0)
                .test_id("dev-bot-curl-box")
                .w_full()
                .p(px(14.0))
                .rounded(px(R::LG))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(
                    ui_row(8.0)
                        .w_full()
                        .flex_wrap()
                        .justify_between()
                        .items_center()
                        .child(ui_txt(
                            store.t("devBotCurlHeading"),
                            12.5,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        ))
                        .child(oarchat_button(
                            "dev-curl-copy-btn",
                            store.t("nshCodeCopy"),
                            V::Secondary,
                            p,
                            move || {
                                copy_with_toast(
                                    store,
                                    snippet_cp.clone(),
                                    store.tr("nshToastCopiedCode"),
                                );
                            },
                        )),
                )
                .child(
                    ui_row(4.0)
                        .flex_wrap()
                        .child(mk_ctab(0, "devBotCurlTabMessage"))
                        .child(mk_ctab(1, "devBotCurlTabFile"))
                        .child(mk_ctab(2, "devBotCurlTabEphemeral")),
                )
                .child(
                    view()
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(R::SM))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            text(snippet)
                                .font_family(F::MONO)
                                .text_size(px(11.5))
                                .line_height(px(17.0))
                                .text_color(P::ink2())
                                .selectable(true),
                        ),
                );
            col.child(curl_box)
        } else {
            let cmds = store.custom_slash_commands.get();
            let create_btn = oarchat_button(
                "dev-create-slash-btn",
                store.t("devCreateSlashBtn"),
                V::Primary,
                p,
                move || {
                    store.slash_form_cmd.set(String::new());
                    store.slash_form_desc.set(String::new());
                    store.slash_form_hint.set(String::new());
                    store.slash_form_url.set("https://".to_string());
                    store.slash_form_ephemeral.set(true);
                    store.overlay.set(Some(ActiveOverlay::CreateSlashCommand));
                },
            );
            let mut col = ui_col(12.0)
                .w_full()
                .child(ui_row(8.0).w_full().justify_end().child(create_btn));
            if cmds.is_empty() {
                col = col.child(
                    ui_col(6.0)
                        .test_id("dev-slash-empty")
                        .w_full()
                        .p(px(24.0))
                        .rounded(px(R::LG))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .child(tide_icon(I::Code, 28.0, P::ink4()))
                        .child(ui_txt(
                            store.t("devSlashEmptyTitle"),
                            T::SUBHEAD,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        ))
                        .child(
                            text(store.t("devSlashEmptySub"))
                                .text_size(px(T::CAPTION))
                                .line_height(px(18.0))
                                .text_color(P::ink3()),
                        ),
                );
            } else {
                for c in cmds {
                    col = col.child(render_slash_card(store, c, p));
                }
            }
            col
        }
    });

    ui_col(16.0)
        .test_id("settings-section-developer")
        .w_full()
        .child(tab_bar)
        .child(content)
}

/// Centered dialog to create a workspace Bot with explicit channel allowlist (default 0 selected).
pub(crate) fn overlay_create_bot(store: ClientStore, p: ViewportProfile) -> View {
    let touch = p.is_touch;
    let name_inp = oarchat_input(
        "create-bot-name-input",
        store.bot_form_name,
        store.t("devBotNameHint"),
        p,
        false,
    );
    let emoji_inp = oarchat_input(
        "create-bot-emoji-input",
        store.bot_form_emoji,
        "🤖",
        p,
        false,
    );
    let desc_inp = oarchat_input(
        "create-bot-desc-input",
        store.bot_form_desc,
        store.t("devBotDescLabel"),
        p,
        false,
    );

    let scope_chips = {
        let mut row = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        for &sc in ALL_BOT_SCOPES {
            let sc_s = sc.to_string();
            let sc_chk = sc.to_string();
            let chip = ui_pressable(&format!("bot-scope-chip-{sc}"), move || {
                store.bot_form_scopes.update(|list| {
                    if let Some(pos) = list.iter().position(|x| x == &sc_s) {
                        if list.len() > 1 {
                            list.remove(pos);
                        }
                    } else {
                        list.push(sc_s.clone());
                    }
                });
            })
            .min_h(px([32.0, 44.0][touch as usize]))
            .px(px(10.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border(px(1.5))
            .border_color(move || {
                if store
                    .bot_form_scopes
                    .with(|l| l.iter().any(|x| x == &sc_chk))
                {
                    P::selection_border()
                } else {
                    P::line()
                }
            })
            .items_center()
            .justify_center()
            .child(ui_txt(sc, 11.5, FontWeight::MEDIUM, P::ink()).font_family(F::MONO));
            row = row.child(chip);
        }
        row
    };

    let ch_picker = dynamic(move || {
        let sel_cnt = store.bot_form_channel_ids.with(Vec::len);
        let lbl = store.tr_args("devBotChannelsLabel", &[("count", &sel_cnt.to_string())]);
        let chs: Vec<(Uuid, String)> = store.channels.with(|cs| {
            cs.iter()
                .filter(|c| !c.is_direct())
                .map(|c| (c.id, c.name.clone()))
                .collect()
        });
        let mut chips = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        for (cid, cname) in chs {
            let selected = store.bot_form_channel_ids.with(|l| l.contains(&cid));
            chips = chips.child(
                ui_pressable(&format!("bot-channel-chip-{cid}"), move || {
                    store.bot_form_channel_ids.update(|list| {
                        if let Some(pos) = list.iter().position(|x| *x == cid) {
                            list.remove(pos);
                        } else {
                            list.push(cid);
                        }
                    });
                })
                .min_h(px([32.0, 44.0][touch as usize]))
                .px(px(10.0))
                .rounded(px(R::MD))
                .bg(P::surface())
                .border(px(1.5))
                .border_color(if selected {
                    P::selection_border()
                } else {
                    P::line()
                })
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(tide_icon(I::Hash, 12.0, P::ink3()))
                .child(ui_txt(cname, 12.5, FontWeight::MEDIUM, P::ink())),
            );
        }
        let mut col = ui_col(6.0)
            .w_full()
            .child(ui_txt(lbl, 12.0, FontWeight::SEMIBOLD, P::ink2()))
            .child(chips);
        if sel_cnt == 0 {
            col = col.child(
                text(store.t("devBotChannelsEmptyWarning"))
                    .text_size(px(11.5))
                    .line_height(px(16.0))
                    .text_color(P::ink3()),
            );
        }
        col
    });

    let body = scroll()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .w_full()
        .max_h(px(420.0))
        .child(
            ui_col(12.0)
                .w_full()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .child(
                            ui_col(4.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(ui_txt(
                                    store.t("devBotNameLabel"),
                                    12.0,
                                    FontWeight::SEMIBOLD,
                                    P::ink2(),
                                ))
                                .child(name_inp),
                        )
                        .child(
                            ui_col(4.0)
                                .w(px(84.0))
                                .child(ui_txt(
                                    store.t("devBotEmojiLabel"),
                                    12.0,
                                    FontWeight::SEMIBOLD,
                                    P::ink2(),
                                ))
                                .child(emoji_inp),
                        ),
                )
                .child(
                    ui_col(4.0)
                        .w_full()
                        .child(ui_txt(
                            store.t("devBotDescLabel"),
                            12.0,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(desc_inp),
                )
                .child(
                    ui_col(4.0)
                        .w_full()
                        .child(ui_txt(
                            store.t("devBotScopesLabel"),
                            12.0,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(scope_chips),
                )
                .child(ch_picker),
        );

    let footer = ui_row(8.0)
        .w_full()
        .justify_end()
        .child(oarchat_button(
            "create-bot-cancel",
            store.t("cancel"),
            V::Secondary,
            p,
            move || {
                if !store.bot_form_busy.get_untracked() {
                    store.overlay.set(None);
                }
            },
        ))
        .child(oarchat_button(
            "create-bot-submit",
            store.t("create"),
            V::Primary,
            p,
            move || integrations_api::create_workspace_bot(store),
        ));

    oarchat_dialog(
        "dialog-create-bot",
        store.t("devBotDialogTitle"),
        Some(store.t("devBotDialogSub")),
        p,
        body,
        footer,
    )
}

pub(crate) fn overlay_bot_token_once(
    store: ClientStore,
    _name: String,
    token: String,
    p: ViewportProfile,
) -> View {
    let tok_cp = token.clone();
    let body = view()
        .w_full()
        .p(px(12.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(
            text(token)
                .test_id("bot-token-once-value")
                .font_family(F::MONO)
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(P::ink())
                .selectable(true),
        );
    let footer = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .justify_end()
        .child(oarchat_button(
            "bot-token-once-done",
            store.t("devBotTokenDone"),
            V::Secondary,
            p,
            move || store.overlay.set(None),
        ))
        .child(oarchat_button(
            "bot-token-once-copy",
            store.t("devBotTokenCopy"),
            V::Primary,
            p,
            move || copy_with_toast(store, tok_cp.clone(), store.tr("devBotTokenCopiedToast")),
        ));
    oarchat_dialog(
        "dialog-bot-token-once",
        store.t("devBotTokenOnceTitle"),
        Some(store.t("devBotTokenOnceSub")),
        p,
        body,
        footer,
    )
}

pub(crate) fn overlay_confirm_rotate_bot_token(
    store: ClientStore,
    bot_id: Uuid,
    name: String,
    p: ViewportProfile,
) -> View {
    let title = store.tr_args("devBotRotateConfirmTitle", &[("name", &name)]);
    oarchat_confirm_dialog(
        "dialog-confirm-rotate-bot",
        &title,
        store.t("devBotRotateConfirmBody"),
        store.t("cancel"),
        store.t("devBotRotateToken"),
        true,
        p,
        move || store.overlay.set(None),
        move || {
            store.overlay.set(None);
            integrations_api::rotate_workspace_bot_token(store, bot_id);
        },
    )
}

pub(crate) fn overlay_edit_bot(store: ClientStore, bot_id: Uuid, p: ViewportProfile) -> View {
    let touch = p.is_touch;
    let name_inp = oarchat_input(
        "edit-bot-name-input",
        store.bot_form_name,
        store.t("devBotNameHint"),
        p,
        false,
    );
    let emoji_inp = oarchat_input("edit-bot-emoji-input", store.bot_form_emoji, "🤖", p, false);
    let desc_inp = oarchat_input(
        "edit-bot-desc-input",
        store.bot_form_desc,
        store.t("devBotDescLabel"),
        p,
        false,
    );
    let enabled_row = ui_row(10.0)
        .w_full()
        .min_h(px([36.0, 44.0][touch as usize]))
        .justify_between()
        .items_center()
        .child(
            ui_txt(
                store.t("devBotEnabledLabel"),
                13.0,
                FontWeight::MEDIUM,
                P::ink(),
            )
            .flex_1(),
        )
        .child(oarchat_switch(
            "edit-bot-enabled-toggle",
            store.bot_form_enabled,
            move |_| {},
        ));

    let scope_chips = {
        let mut row = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        for &sc in ALL_BOT_SCOPES {
            let sc_s = sc.to_string();
            let sc_chk = sc.to_string();
            let chip = ui_pressable(&format!("edit-bot-scope-chip-{sc}"), move || {
                store.bot_form_scopes.update(|list| {
                    if let Some(pos) = list.iter().position(|x| x == &sc_s) {
                        if list.len() > 1 {
                            list.remove(pos);
                        }
                    } else {
                        list.push(sc_s.clone());
                    }
                });
            })
            .min_h(px([32.0, 44.0][touch as usize]))
            .px(px(10.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border(px(1.5))
            .border_color(move || {
                if store
                    .bot_form_scopes
                    .with(|l| l.iter().any(|x| x == &sc_chk))
                {
                    P::selection_border()
                } else {
                    P::line()
                }
            })
            .items_center()
            .justify_center()
            .child(ui_txt(sc, 11.5, FontWeight::MEDIUM, P::ink()).font_family(F::MONO));
            row = row.child(chip);
        }
        row
    };

    let ch_picker = dynamic(move || {
        let sel_cnt = store.bot_form_channel_ids.with(Vec::len);
        let lbl = store.tr_args("devBotChannelsLabel", &[("count", &sel_cnt.to_string())]);
        let chs: Vec<(Uuid, String)> = store.channels.with(|cs| {
            cs.iter()
                .filter(|c| !c.is_direct())
                .map(|c| (c.id, c.name.clone()))
                .collect()
        });
        let mut chips = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        for (cid, cname) in chs {
            let selected = store.bot_form_channel_ids.with(|l| l.contains(&cid));
            chips = chips.child(
                ui_pressable(&format!("edit-bot-channel-chip-{cid}"), move || {
                    store.bot_form_channel_ids.update(|list| {
                        if let Some(pos) = list.iter().position(|x| *x == cid) {
                            list.remove(pos);
                        } else {
                            list.push(cid);
                        }
                    });
                })
                .min_h(px([32.0, 44.0][touch as usize]))
                .px(px(10.0))
                .rounded(px(R::MD))
                .bg(P::surface())
                .border(px(1.5))
                .border_color(if selected {
                    P::selection_border()
                } else {
                    P::line()
                })
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(tide_icon(I::Hash, 12.0, P::ink3()))
                .child(ui_txt(cname, 12.5, FontWeight::MEDIUM, P::ink())),
            );
        }
        ui_col(6.0)
            .w_full()
            .child(ui_txt(lbl, 12.0, FontWeight::SEMIBOLD, P::ink2()))
            .child(chips)
    });

    let body = scroll()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .w_full()
        .max_h(px(420.0))
        .child(
            ui_col(12.0)
                .w_full()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .child(
                            ui_col(4.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(ui_txt(
                                    store.t("devBotNameLabel"),
                                    12.0,
                                    FontWeight::SEMIBOLD,
                                    P::ink2(),
                                ))
                                .child(name_inp),
                        )
                        .child(
                            ui_col(4.0)
                                .w(px(84.0))
                                .child(ui_txt(
                                    store.t("devBotEmojiLabel"),
                                    12.0,
                                    FontWeight::SEMIBOLD,
                                    P::ink2(),
                                ))
                                .child(emoji_inp),
                        ),
                )
                .child(
                    ui_col(4.0)
                        .w_full()
                        .child(ui_txt(
                            store.t("devBotDescLabel"),
                            12.0,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(desc_inp),
                )
                .child(enabled_row)
                .child(
                    ui_col(4.0)
                        .w_full()
                        .child(ui_txt(
                            store.t("devBotScopesLabel"),
                            12.0,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(scope_chips),
                )
                .child(ch_picker),
        );

    let footer = ui_row(8.0)
        .w_full()
        .justify_end()
        .child(oarchat_button(
            "edit-bot-cancel",
            store.t("cancel"),
            V::Secondary,
            p,
            move || {
                if !store.bot_form_busy.get_untracked() {
                    store.overlay.set(None);
                }
            },
        ))
        .child(oarchat_button(
            "edit-bot-submit",
            store.t("save"),
            V::Primary,
            p,
            move || integrations_api::update_workspace_bot(store, bot_id),
        ));

    oarchat_dialog(
        "dialog-edit-bot",
        store.t("devBotEditTitle"),
        Some(store.t("devBotEditSub")),
        p,
        body,
        footer,
    )
}

pub(crate) fn overlay_confirm_revoke_bot(
    store: ClientStore,
    bot_id: Uuid,
    name: String,
    p: ViewportProfile,
) -> View {
    let title = store.tr_args("devBotRevokeConfirmTitle", &[("name", &name)]);
    oarchat_confirm_dialog(
        "dialog-confirm-revoke-bot",
        &title,
        store.t("devBotRevokeConfirmBody"),
        store.t("cancel"),
        store.t("devBotRevoke"),
        true,
        p,
        move || store.overlay.set(None),
        move || {
            integrations_api::revoke_workspace_bot(store, bot_id);
            store.overlay.set(None);
        },
    )
}

pub(crate) fn overlay_create_slash_command(store: ClientStore, p: ViewportProfile) -> View {
    let touch = p.is_touch;
    let cmd_inp = oarchat_input(
        "create-slash-cmd-input",
        store.slash_form_cmd,
        store.t("devSlashCommandHint"),
        p,
        false,
    );
    let desc_inp = oarchat_input(
        "create-slash-desc-input",
        store.slash_form_desc,
        store.t("devSlashDescHint"),
        p,
        false,
    );
    let hint_inp = oarchat_input(
        "create-slash-hint-input",
        store.slash_form_hint,
        store.t("devSlashUsageHintPlaceholder"),
        p,
        false,
    );
    let url_inp = oarchat_input(
        "create-slash-url-input",
        store.slash_form_url,
        "https://api.example.com/oarchat/slash",
        p,
        false,
    );

    let eph_row = ui_row(10.0)
        .w_full()
        .min_h(px([36.0, 44.0][touch as usize]))
        .justify_between()
        .items_center()
        .child(
            ui_txt(
                store.t("devSlashDefaultEphemeral"),
                13.0,
                FontWeight::MEDIUM,
                P::ink(),
            )
            .flex_1(),
        )
        .child(oarchat_switch(
            "create-slash-ephemeral-toggle",
            store.slash_form_ephemeral,
            move |_| {},
        ));

    let body = ui_col(10.0)
        .w_full()
        .child(
            ui_col(4.0)
                .w_full()
                .child(ui_txt(
                    store.t("devSlashCommandLabel"),
                    12.0,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(cmd_inp),
        )
        .child(
            ui_col(4.0)
                .w_full()
                .child(ui_txt(
                    store.t("devSlashDescLabel"),
                    12.0,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(desc_inp),
        )
        .child(
            ui_col(4.0)
                .w_full()
                .child(ui_txt(
                    store.t("devSlashUsageHintLabel"),
                    12.0,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(hint_inp),
        )
        .child(
            ui_col(4.0)
                .w_full()
                .child(ui_txt(
                    store.t("devSlashUrlLabel"),
                    12.0,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(url_inp),
        )
        .child(eph_row);

    let footer = ui_row(8.0)
        .w_full()
        .justify_end()
        .child(oarchat_button(
            "create-slash-cancel",
            store.t("cancel"),
            V::Secondary,
            p,
            move || {
                if !store.slash_form_busy.get_untracked() {
                    store.overlay.set(None);
                }
            },
        ))
        .child(oarchat_button(
            "create-slash-submit",
            store.t("create"),
            V::Primary,
            p,
            move || integrations_api::create_custom_slash_command(store),
        ));

    oarchat_dialog(
        "dialog-create-slash-command",
        store.t("devSlashDialogTitle"),
        Some(store.t("devSlashDialogSub")),
        p,
        body,
        footer,
    )
}

pub(crate) fn overlay_confirm_rotate_slash_secret(
    store: ClientStore,
    command_id: Uuid,
    command: String,
    p: ViewportProfile,
) -> View {
    let title = store.tr_args("devSlashRotateConfirmTitle", &[("command", &command)]);
    oarchat_confirm_dialog(
        "dialog-confirm-rotate-slash",
        &title,
        store.t("devSlashRotateConfirmBody"),
        store.t("cancel"),
        store.t("devSlashRotateSecret"),
        true,
        p,
        move || store.overlay.set(None),
        move || {
            store.overlay.set(None);
            integrations_api::rotate_slash_command_secret(store, command_id);
        },
    )
}

pub(crate) fn overlay_edit_slash_command(
    store: ClientStore,
    command_id: Uuid,
    p: ViewportProfile,
) -> View {
    let touch = p.is_touch;
    let cmd_name = store.slash_form_cmd.get_untracked();
    let desc_inp = oarchat_input(
        "edit-slash-desc-input",
        store.slash_form_desc,
        store.t("devSlashDescHint"),
        p,
        false,
    );
    let hint_inp = oarchat_input(
        "edit-slash-hint-input",
        store.slash_form_hint,
        store.t("devSlashUsageHintPlaceholder"),
        p,
        false,
    );
    let url_inp = oarchat_input(
        "edit-slash-url-input",
        store.slash_form_url,
        "https://api.example.com/oarchat/slash",
        p,
        false,
    );
    let eph_row = ui_row(10.0)
        .w_full()
        .min_h(px([36.0, 44.0][touch as usize]))
        .justify_between()
        .items_center()
        .child(
            ui_txt(
                store.t("devSlashDefaultEphemeral"),
                13.0,
                FontWeight::MEDIUM,
                P::ink(),
            )
            .flex_1(),
        )
        .child(oarchat_switch(
            "edit-slash-ephemeral-toggle",
            store.slash_form_ephemeral,
            move |_| {},
        ));
    let enabled_row = ui_row(10.0)
        .w_full()
        .min_h(px([36.0, 44.0][touch as usize]))
        .justify_between()
        .items_center()
        .child(
            ui_txt(
                store.t("devSlashEnabledLabel"),
                13.0,
                FontWeight::MEDIUM,
                P::ink(),
            )
            .flex_1(),
        )
        .child(oarchat_switch(
            "edit-slash-enabled-toggle",
            store.slash_form_enabled,
            move |_| {},
        ));
    let body = ui_col(10.0)
        .w_full()
        .child(
            ui_col(4.0)
                .w_full()
                .child(ui_txt(
                    store.t("devSlashDescLabel"),
                    12.0,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(desc_inp),
        )
        .child(
            ui_col(4.0)
                .w_full()
                .child(ui_txt(
                    store.t("devSlashUsageHintLabel"),
                    12.0,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(hint_inp),
        )
        .child(
            ui_col(4.0)
                .w_full()
                .child(ui_txt(
                    store.t("devSlashUrlLabel"),
                    12.0,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(url_inp),
        )
        .child(eph_row)
        .child(enabled_row);
    let footer = ui_row(8.0)
        .w_full()
        .justify_end()
        .child(oarchat_button(
            "edit-slash-cancel",
            store.t("cancel"),
            V::Secondary,
            p,
            move || {
                if !store.slash_form_busy.get_untracked() {
                    store.overlay.set(None);
                }
            },
        ))
        .child(oarchat_button(
            "edit-slash-submit",
            store.t("save"),
            V::Primary,
            p,
            move || integrations_api::update_custom_slash_command(store, command_id),
        ));
    let title = store.tr_args("devSlashEditTitle", &[("command", &cmd_name)]);
    oarchat_dialog(
        "dialog-edit-slash-command",
        &title,
        Some(store.t("devSlashEditSub")),
        p,
        body,
        footer,
    )
}

pub(crate) fn overlay_slash_secret_once(
    store: ClientStore,
    _command: String,
    secret: String,
    p: ViewportProfile,
) -> View {
    let sec_cp = secret.clone();
    let body = view()
        .w_full()
        .p(px(12.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(
            text(secret)
                .test_id("slash-secret-once-value")
                .font_family(F::MONO)
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(P::ink())
                .selectable(true),
        );
    let footer = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .justify_end()
        .child(oarchat_button(
            "slash-secret-once-done",
            store.t("done"),
            V::Secondary,
            p,
            move || store.overlay.set(None),
        ))
        .child(oarchat_button(
            "slash-secret-once-copy",
            store.t("devSlashSecretCopy"),
            V::Primary,
            p,
            move || copy_with_toast(store, sec_cp.clone(), store.tr("devSlashSecretCopiedToast")),
        ));
    oarchat_dialog(
        "dialog-slash-secret-once",
        store.t("devSlashSecretOnceTitle"),
        Some(store.t("devSlashSecretOnceSub")),
        p,
        body,
        footer,
    )
}

pub(crate) fn overlay_confirm_delete_slash_command(
    store: ClientStore,
    command_id: Uuid,
    command: String,
    p: ViewportProfile,
) -> View {
    let title = store.tr_args("devSlashDeleteConfirmTitle", &[("command", &command)]);
    let body = store.tr_args("devSlashDeleteConfirmBody", &[("command", &command)]);
    oarchat_confirm_dialog(
        "dialog-confirm-delete-slash-command",
        &title,
        &body,
        store.t("cancel"),
        store.t("delete"),
        true,
        p,
        move || store.overlay.set(None),
        move || {
            integrations_api::delete_custom_slash_command(store, command_id);
            store.overlay.set(None);
        },
    )
}
