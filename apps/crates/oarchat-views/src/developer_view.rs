//! Workspace Settings -> Developer & Automation (`SettingsSection::Developer`) — Option B:
//! - Minimal 2-tab underline navigation (`Bots & REST API`, `Custom Slash Commands`) + same-row primary CTA
//! - Structured two-tier credential cards with Active/Disabled status, descriptions, last-used metadata,
//!   clickable token prefixes, and danger-semantic Revoke/Delete actions (3-column 44pt bar on Mobile)
//! - Desktop Right Slide-Over Docs & AI Spec Drawer (`developer_docs_drawer_overlay`) + Mobile pushed
//!   fullscreen Docs & AI Spec screen (`mobile_developer_docs_screen`) with Human Guide <-> AI Spec (.md)
//!   toggle, real workspace context injection (secrets strictly redacted), and 4-language code examples.

use crate::integrations_api;
use crate::row_hover_wash;
use crate::state::{ActiveOverlay, ClientStore};
use nsh_core::prelude::*;
use oarchat_i18n::formatters::format_local_short_datetime;
use oarchat_protocol::{
    ALL_BOT_SCOPES, BOT_SCOPE_MESSAGES_WRITE, CustomSlashCommandDto, WorkspaceBotDto,
};
use oarchat_theme::{TideFontFamilies as F, TidePalette, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    ViewportProfile, enter_right_drawer, fade_backdrop, oarchat_button, oarchat_confirm_dialog,
    oarchat_dialog, oarchat_input, oarchat_switch, oarchat_tooltip, tide_icon, to_nsh_color,
    ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

fn copy_with_toast(store: ClientStore, val: String, toast: String) {
    store.copy_text_with_toast(val, toast);
}

fn non_dm_workspace_channels(store: ClientStore) -> Vec<(Uuid, String)> {
    store.channels.with(|cs| {
        cs.iter()
            .filter(|c| !c.is_direct())
            .map(|c| (c.id, c.name.clone()))
            .collect()
    })
}

fn non_dm_workspace_channels_untracked(store: ClientStore) -> Vec<(Uuid, String)> {
    store.channels.with_untracked(|cs| {
        cs.iter()
            .filter(|c| !c.is_direct())
            .map(|c| (c.id, c.name.clone()))
            .collect()
    })
}

/// Resolves the best valid non-DM channel ID for code examples so copied snippets never
/// embed a DM UUID or nil UUID (which always fails with `403 bot_channel_forbidden`).
fn resolve_example_channel_id(store: ClientStore) -> String {
    let non_dm = non_dm_workspace_channels(store);
    let bots = store.workspace_bots.get();
    for bot in &bots {
        for cid in &bot.channel_ids {
            if non_dm.iter().any(|(id, _)| id == cid) {
                return cid.to_string();
            }
        }
    }
    let active = store.active_channel_id.get();
    if !active.is_nil() && non_dm.iter().any(|(id, _)| *id == active) {
        return active.to_string();
    }
    if let Some((first_id, _)) = non_dm.first() {
        return first_id.to_string();
    }
    "<CHANNEL_UUID>".to_string()
}

fn resolve_example_channel_id_untracked(store: ClientStore) -> String {
    let non_dm = non_dm_workspace_channels_untracked(store);
    let bots = store.workspace_bots.get_untracked();
    for bot in &bots {
        for cid in &bot.channel_ids {
            if non_dm.iter().any(|(id, _)| id == cid) {
                return cid.to_string();
            }
        }
    }
    let active = store.active_channel_id.get_untracked();
    if !active.is_nil() && non_dm.iter().any(|(id, _)| *id == active) {
        return active.to_string();
    }
    if let Some((first_id, _)) = non_dm.first() {
        return first_id.to_string();
    }
    "<CHANNEL_UUID>".to_string()
}

fn api_base_clean(store: ClientStore) -> String {
    let base = store.api_base_url.get();
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        "https://api.oarchat.example".to_string()
    } else {
        trimmed.to_string()
    }
}

fn api_base_clean_untracked(store: ClientStore) -> String {
    let base = store.api_base_url.get_untracked();
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        "https://api.oarchat.example".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Builds a self-contained, zero-noise AI-ready Markdown (`llms.txt`) specification pre-filled
/// with this workspace's API Base URL and non-DM channel IDs. Never includes live secrets.
pub(crate) fn build_ai_developer_markdown(store: ClientStore, tracked: bool) -> String {
    let api = if tracked {
        api_base_clean(store)
    } else {
        api_base_clean_untracked(store)
    };
    let sample_ch = if tracked {
        resolve_example_channel_id(store)
    } else {
        resolve_example_channel_id_untracked(store)
    };
    let channels = if tracked {
        non_dm_workspace_channels(store)
    } else {
        non_dm_workspace_channels_untracked(store)
    };
    let ws_name = store
        .active_workspace()
        .map(|w| w.name)
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "Workspace".to_string());

    let mut ch_lines = String::new();
    if channels.is_empty() {
        ch_lines
            .push_str("  - (Create a public/private channel first and allowlist it on your Bot)\n");
    } else {
        for (cid, cname) in channels.iter().take(20) {
            ch_lines.push_str(&format!("  - `#{cname}`: `{cid}`\n"));
        }
    }

    format!(
        concat!(
            "# OarChat Developer & Automation Specification (AI-Ready)\n\n",
            "> Auto-generated for workspace **{ws_name}**.\n",
            "> Security notice: Live tokens and signing secrets are NEVER included here.\n",
            "> Always read `OARCHAT_BOT_TOKEN` (`oar_bot_live_...`) and `OARCHAT_SIGNING_SECRET` (`oar_whsec_...`) from environment variables.\n\n",
            "## 1. Base Context\n",
            "- API Base URL: `{api}`\n",
            "- Bot Auth Header: `Authorization: Bearer $OARCHAT_BOT_TOKEN`\n",
            "- Workspace Channels (verify Bot allowlist before posting; DM channels are forbidden):\n",
            "{ch_lines}\n",
            "## 2. Bot Scopes (Least Privilege, Channel-Isolated)\n",
            "- `messages:write`   - POST / PATCH / DELETE messages & thread replies in allowlisted channels\n",
            "- `files:write`      - POST multipart/form-data file uploads (max 32 MiB)\n",
            "- `ephemeral:write`  - Send user-private ephemeral messages (`ephemeral_user_id`)\n",
            "- `cards:action`     - Send/update `action_card` interactive buttons with signed callbacks\n\n",
            "## 3. Bot REST API Endpoints\n\n",
            "### 3.1 Post Message / Thread Reply / Structured Card / Ephemeral\n",
            "`POST {api}/v1/bot/messages`\n",
            "```json\n",
            "{{\n",
            "  \"channel_id\": \"{sample_ch}\",\n",
            "  \"parent_id\": null,\n",
            "  \"text\": \"Release v1.2 deployed\",\n",
            "  \"ephemeral_user_id\": null,\n",
            "  \"internal_only\": false,\n",
            "  \"attachment_file_ids\": [],\n",
            "  \"card\": {{\n",
            "    \"template\": \"kv_summary\",\n",
            "    \"tone\": \"accent\",\n",
            "    \"title\": \"Deploy v1.2\",\n",
            "    \"fields\": [\n",
            "      {{ \"label\": \"Env\", \"value\": \"production\" }},\n",
            "      {{ \"label\": \"Status\", \"value\": \"healthy\" }}\n",
            "    ]\n",
            "  }}\n",
            "}}\n",
            "```\n\n",
            "### 3.2 Edit or Delete Bot Message\n",
            "- `PATCH {api}/v1/bot/messages/{{message_id}}` - Body: `{{ \"text\"?: string, \"card\"?: StructuredCard }}`\n",
            "- `DELETE {api}/v1/bot/messages/{{message_id}}`\n\n",
            "### 3.3 Upload Attachment (`multipart/form-data`, <= 32 MiB)\n",
            "`POST {api}/v1/bot/files`\n",
            "Form fields: `channel_id` (UUID), `parent_id` (optional UUID), `text` (optional), `file` (binary).\n\n",
            "## 4. Structured Card Templates (Strictly 4 Templates)\n",
            "1. `kv_summary`   - `fields: [{{ \"label\", \"value\" }}]`\n",
            "2. `status_alert` - `status_items: [{{ \"label\", \"value\", \"tone\": \"green\"|\"amber\"|\"red\" }}]`\n",
            "3. `kpi_metric`   - `kpis: [{{ \"label\", \"value\", \"delta\"?, \"delta_tone\"?: \"positive\"|\"negative\"|\"neutral\" }}]`\n",
            "4. `action_card`  - Requires `cards:action` scope. `callback_url: \"https://...\"`, `actions: [{{ \"id\", \"label\", \"style\": \"primary\"|\"secondary\"|\"danger\" }}]` (max 2 actions, max 1 primary)\n\n",
            "## 5. Custom Slash Commands & Action Card Callbacks\n",
            "- Delivery: HTTPS POST JSON, **5s hard timeout**, 0 redirects, SSRF-blocked.\n",
            "- Verification Headers (for both Slash Commands and Bot/Webhook `action_card` callbacks):\n",
            "  - `X-OarChat-Timestamp`: Unix epoch seconds\n",
            "  - `X-OarChat-Signature`: `v0=` + lowercase hex(HMAC-SHA256(signing_secret, `\"v0:{{timestamp}}:{{raw_body}}\"`))\n",
            "- Incoming Slash Payload:\n",
            "  `{{ \"event\": \"slash_command\", \"workspace_id\", \"channel_id\", \"parent_id\", \"command\", \"text\", \"user\": {{ \"id\", \"display_name\" }}, \"response_url\" }}`\n",
            "- Incoming Card Action Payload:\n",
            "  `{{ \"event\": \"card_action\", \"workspace_id\", \"channel_id\", \"message_id\", \"action_id\", \"action_label\", \"actor\": {{ \"id\", \"display_name\" }} }}`\n",
            "- Sync Reply (HTTP 200 JSON, <= 64 KiB):\n",
            "  `{{ \"response_type\": \"ephemeral\" | \"in_channel\", \"text\": \"...\", \"card\"?: StructuredCard }}`\n",
            "- Async Deferred Reply (within 30 min, one-time token):\n",
            "  `POST {{response_url}}` with `{{ \"text\": \"...\", \"card\"?: StructuredCard, \"ephemeral\"?: true }}`\n"
        ),
        ws_name = ws_name,
        api = api,
        ch_lines = ch_lines,
        sample_ch = sample_ch,
    )
}

fn copy_ai_spec(store: ClientStore, with_prompt: bool) {
    let spec = build_ai_developer_markdown(store, false);
    if with_prompt {
        let payload = format!("{}{spec}", store.tr("devAiPromptPrefix"));
        copy_with_toast(store, payload, store.tr("devAiPromptCopiedToast"));
    } else {
        copy_with_toast(store, spec, store.tr("devAiSpecCopiedToast"));
    }
}

fn bot_curl_snippet(store: ClientStore, tab: u8) -> String {
    let api = api_base_clean(store);
    let ch_id = resolve_example_channel_id(store);
    match tab {
        0 => format!(
            "curl -X POST {api}/v1/bot/messages \\\n  -H \"Authorization: Bearer $OARCHAT_BOT_TOKEN\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"channel_id\":\"{ch_id}\",\"text\":\"Release ready\",\"card\":{{\"template\":\"kv_summary\",\"title\":\"Deploy v1.2\",\"fields\":[{{\"label\":\"Env\",\"value\":\"prod\"}}]}}}}'"
        ),
        1 => format!(
            "curl -X POST {api}/v1/bot/files \\\n  -H \"Authorization: Bearer $OARCHAT_BOT_TOKEN\" \\\n  -F \"channel_id={ch_id}\" \\\n  -F \"text=Daily traffic report\" \\\n  -F \"file=@report.pdf\""
        ),
        _ => format!(
            "curl -X POST {api}/v1/bot/messages \\\n  -H \"Authorization: Bearer $OARCHAT_BOT_TOKEN\" \\\n  -H \"Content-Type: application/json\" \\\n  -d '{{\"channel_id\":\"{ch_id}\",\"ephemeral_user_id\":\"<USER_UUID>\",\"text\":\"Only visible to you\"}}'"
        ),
    }
}

fn slash_hmac_quick_snippet() -> String {
    "# Verify X-OarChat-Signature (5s hard timeout, 0 redirects)\n\
     expected = \"v0=\" + HMAC_SHA256(os.environ[\"OARCHAT_SIGNING_SECRET\"], f\"v0:{timestamp}:{raw_body}\").hexdigest()\n\
     assert hmac.compare_digest(headers[\"X-OarChat-Signature\"], expected)"
        .to_string()
}

fn format_multi_lang_code_snippet(api: &str, ch_id: &str, lang: u8) -> String {
    match lang {
        1 => format!(
            concat!(
                "import os, hmac, hashlib, requests\n\n",
                "# 1. Post a structured card message\n",
                "requests.post(\n",
                "    \"{api}/v1/bot/messages\",\n",
                "    headers={{\"Authorization\": f\"Bearer {{os.environ['OARCHAT_BOT_TOKEN']}}\"}},\n",
                "    json={{\n",
                "        \"channel_id\": \"{ch_id}\",\n",
                "        \"text\": \"Deploy v1.2 succeeded\",\n",
                "        \"card\": {{\n",
                "            \"template\": \"kv_summary\",\n",
                "            \"title\": \"Deploy v1.2\",\n",
                "            \"fields\": [{{\"label\": \"Env\", \"value\": \"prod\"}}],\n",
                "        }},\n",
                "    }},\n",
                "    timeout=10,\n",
                ")\n\n",
                "# 2. Verify X-OarChat-Signature on Slash / Card Action callbacks\n",
                "def verify_sig(secret: str, ts: str, raw_body: bytes, sig: str) -> bool:\n",
                "    mac = hmac.new(secret.encode(), f\"v0:{{ts}}:\".encode() + raw_body, hashlib.sha256)\n",
                "    return hmac.compare_digest(sig, f\"v0={{mac.hexdigest()}}\")"
            ),
            api = api,
            ch_id = ch_id,
        ),
        2 => format!(
            concat!(
                "import crypto from \"node:crypto\";\n\n",
                "// 1. Post a structured card message (Node 20+ fetch)\n",
                "await fetch(\"{api}/v1/bot/messages\", {{\n",
                "  method: \"POST\",\n",
                "  headers: {{\n",
                "    Authorization: `Bearer ${{process.env.OARCHAT_BOT_TOKEN}}`,\n",
                "    \"Content-Type\": \"application/json\",\n",
                "  }},\n",
                "  body: JSON.stringify({{\n",
                "    channel_id: \"{ch_id}\",\n",
                "    text: \"Deploy v1.2 succeeded\",\n",
                "    card: {{\n",
                "      template: \"kv_summary\",\n",
                "      title: \"Deploy v1.2\",\n",
                "      fields: [{{ label: \"Env\", value: \"prod\" }}],\n",
                "    }},\n",
                "  }}),\n",
                "}});\n\n",
                "// 2. Verify X-OarChat-Signature (v0=hex)\n",
                "export function verifySig(secret: string, ts: string, rawBody: Buffer, sig: string) {{\n",
                "  const hex = crypto.createHmac(\"sha256\", secret)\n",
                "    .update(`v0:${{ts}}:`).update(rawBody).digest(\"hex\");\n",
                "  const actualBuf = Buffer.from(sig, \"utf8\");\n",
                "  const expectedBuf = Buffer.from(`v0=${{hex}}`, \"utf8\");\n",
                "  return expectedBuf.length === actualBuf.length && crypto.timingSafeEqual(expectedBuf, actualBuf);\n",
                "}}"
            ),
            api = api,
            ch_id = ch_id,
        ),
        _ => concat!(
            "use hmac::{Hmac, Mac};\n",
            "use sha2::Sha256;\n",
            "use subtle::ConstantTimeEq;\n\n",
            "// Verify X-OarChat-Timestamp + X-OarChat-Signature (v0=hex)\n",
            "pub fn verify_oarchat_signature(secret: &str, ts: i64, raw_body: &[u8], sig: &str) -> bool {\n",
            "    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect(\"hmac key\");\n",
            "    mac.update(format!(\"v0:{ts}:\").as_bytes());\n",
            "    mac.update(raw_body);\n",
            "    let expected = format!(\"v0={}\", hex::encode(mac.finalize().into_bytes()));\n",
            "    expected.as_bytes().ct_eq(sig.as_bytes()).into()\n",
            "}"
        )
        .to_string(),
    }
}

fn multi_lang_code_snippet(store: ClientStore, lang: u8) -> String {
    if lang == 0 {
        return bot_curl_snippet(store, 0);
    }
    let api = api_base_clean(store);
    let ch_id = resolve_example_channel_id(store);
    format_multi_lang_code_snippet(&api, &ch_id, lang)
}

fn open_create_bot_dialog(store: ClientStore) {
    batch(|| {
        store.bump_bot_form_avatar_upload_seq();
        store.bot_form_name.set(String::new());
        store.bot_form_emoji.set(String::new());
        store.bot_form_avatar_file_id.set(None);
        store.bot_form_avatar_uploading.set(false);
        store.bot_emoji_picker_open.set(false);
        store.bot_emoji_search.set(String::new());
        store.bot_form_desc.set(String::new());
        store
            .bot_form_scopes
            .set(vec![BOT_SCOPE_MESSAGES_WRITE.to_string()]);
        // Security invariant: NEVER pre-select all channels — start at 0!
        store.bot_form_channel_ids.set(Vec::new());
        store.bot_form_enabled.set(true);
        store.bot_form_error.set(None);
        store.overlay.set(Some(ActiveOverlay::CreateBot));
    });
}

fn open_create_slash_dialog(store: ClientStore) {
    batch(|| {
        store.slash_form_cmd.set(String::new());
        store.slash_form_desc.set(String::new());
        store.slash_form_hint.set(String::new());
        store.slash_form_url.set(String::new());
        store.slash_form_ephemeral.set(true);
        store.slash_form_enabled.set(true);
        store.slash_form_error.set(None);
        store.overlay.set(Some(ActiveOverlay::CreateSlashCommand));
    });
}

fn status_badge_pill(store: ClientStore, enabled: bool) -> View {
    let (bg, fg, dot, key) = if enabled {
        (
            P::green_soft(),
            P::green_text(),
            P::green_dot(),
            "devStatusActive",
        )
    } else {
        (P::subtle(), P::ink3(), P::ink4(), "devStatusDisabled")
    };
    ui_row(5.0)
        .flex_shrink_0()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .items_center()
        .child(view().w(px(6.0)).h(px(6.0)).rounded(px(R::FULL)).bg(dot))
        .child(ui_txt(store.tr(key), T::MICRO, FontWeight::MEDIUM, fg))
}

const CURATED_BOT_EMOJIS: &[&str] = &[
    "🤖", "⚡", "🚀", "🔔", "🛡️", "📊", "🧪", "🐛", "📦", "🔧", "💬", "📣", "🧭", "🧠", "🔒", "✨",
];

/// Shared Bot avatar tile rendered consistently across Developer Settings cards, Create/Edit Bot
/// previews, main message stream, and thread panels.
/// Priority: uploaded image (`avatar_file_id`) -> selected emoji -> default ceramic `I::Bot` icon.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_bot_avatar_tile(
    store: ClientStore,
    avatar_file_id: Option<Uuid>,
    emoji: Option<String>,
    sz: f32,
    radius: f32,
    enabled: bool,
    status_dot: bool,
    accent_default: bool,
) -> View {
    let clean_emoji = emoji
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let emoji_sz = (sz * 0.54).clamp(13.0, 26.0);
    let icon_sz = (sz * 0.46).clamp(12.0, 22.0);
    let (default_bg, default_border, default_fg) = if accent_default {
        (P::accent_soft(), P::accent_border(), P::accent())
    } else {
        (
            P::subtle(),
            P::line(),
            if enabled { P::ink2() } else { P::ink4() },
        )
    };

    let render_fallback = move |em: Option<&str>| -> View {
        if let Some(em) = em {
            view()
                .w(px(sz))
                .h(px(sz))
                .rounded(px(radius))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .items_center()
                .justify_center()
                .child(text(em.to_string()).text_size(px(emoji_sz)))
        } else {
            view()
                .w(px(sz))
                .h(px(sz))
                .rounded(px(radius))
                .bg(default_bg)
                .border_1()
                .border_color(default_border)
                .items_center()
                .justify_center()
                .child(tide_icon(I::Bot, icon_sz, default_fg))
        }
    };

    let core: View = if let Some(fid) = avatar_file_id {
        let av_ref = format!("file:{fid}");
        let av_retried = stored(None::<(Uuid, u64)>);
        let failed_uri = signal(None::<SharedString>);
        let av_st = computed(move || store.resolved_avatar_shared(Some(&av_ref)));
        view().w(px(sz)).h(px(sz)).child(dynamic(move || {
            let rav = av_st.get();
            let safe_src = oarchat_ui::resolve_avatar_shared_src(rav.as_ref());
            if let Some(src) = safe_src
                && failed_uri.get().as_ref() != Some(&src)
            {
                let cur_epoch = store.media_retry_epoch.get_untracked();
                let src_err = src.clone();
                view()
                    .w(px(sz))
                    .h(px(sz))
                    .rounded(px(radius))
                    .overflow_hidden()
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(
                        image(src)
                            .w(px(sz))
                            .h(px(sz))
                            .object_fit(ResizeMode::Cover)
                            .on_error(move |_: &str| {
                                failed_uri.set(Some(src_err.clone()));
                                let key = (fid, cur_epoch);
                                let already = av_retried.with(|r| {
                                    let same = *r == Some(key);
                                    *r = Some(key);
                                    same
                                });
                                if !already {
                                    store.evict_resolved_avatar_url(fid);
                                    crate::live_api::resolve_avatar_media_url_priority(
                                        store, fid, true,
                                    );
                                }
                            }),
                    )
            } else {
                render_fallback(clean_emoji.as_deref())
            }
        }))
    } else {
        render_fallback(clean_emoji.as_deref())
    };

    let mut tile = view()
        .relative()
        .flex_shrink_0()
        .w(px(sz))
        .h(px(sz))
        .child(core);

    if status_dot {
        let dot_bg = if enabled { P::green_dot() } else { P::ink4() };
        tile = tile.child(
            view()
                .absolute()
                .right(px(-2.0))
                .bottom(px(-2.0))
                .w(px(9.0))
                .h(px(9.0))
                .rounded(px(R::FULL))
                .bg(dot_bg)
                .border_2()
                .border_color(P::surface()),
        );
    }

    tile
}

fn render_bot_avatar_picker(store: ClientStore, p: ViewportProfile) -> View {
    let touch = p.is_touch;
    let btn_h = [32.0, 44.0][touch as usize];

    let preview_btn = ui_pressable("bot-avatar-preview", move || {
        if store.bot_form_avatar_uploading.get_untracked() {
            return;
        }
        let open = store.bot_emoji_picker_open.get_untracked();
        store.bot_emoji_picker_open.set(!open);
    })
    .flex_shrink_0()
    .rounded(px(R::MD))
    .opacity(move || {
        if store.bot_form_avatar_uploading.get() {
            0.55_f32
        } else {
            1.0_f32
        }
    })
    .hover(move |s| {
        s.opacity(move || {
            if store.bot_form_avatar_uploading.get() {
                0.55_f32
            } else {
                0.88_f32
            }
        })
    })
    .child(dynamic(move || {
        let fid = store.bot_form_avatar_file_id.get();
        let em = store.bot_form_emoji.get();
        let em_opt = (!em.trim().is_empty()).then_some(em);
        render_bot_avatar_tile(store, fid, em_opt, 52.0, R::MD, true, false, false)
    }));

    let emoji_toggle = dynamic(move || {
        let uploading = store.bot_form_avatar_uploading.get();
        let open = !uploading && store.bot_emoji_picker_open.get();
        ui_pressable("bot-avatar-emoji-toggle", move || {
            if store.bot_form_avatar_uploading.get_untracked() {
                return;
            }
            let cur = store.bot_emoji_picker_open.get_untracked();
            store.bot_emoji_picker_open.set(!cur);
        })
        .min_h(px(btn_h))
        .px(px(10.0))
        .rounded(px(R::MD))
        .bg(if open { P::accent_soft() } else { P::surface() })
        .border_1()
        .border_color(if open {
            P::accent_border()
        } else {
            P::line_strong()
        })
        .opacity(if uploading { 0.55_f32 } else { 1.0_f32 })
        .hover(move |s| {
            if uploading {
                s.opacity(0.55_f32)
            } else {
                s.bg(if open {
                    P::accent_soft()
                } else {
                    row_hover_wash()
                })
            }
        })
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .child(tide_icon(
            I::Smile,
            13.5,
            if open { P::accent() } else { P::ink2() },
        ))
        .child(ui_txt(
            store.tr("devBotAvatarChooseEmoji"),
            12.0,
            FontWeight::MEDIUM,
            if open { P::accent() } else { P::ink() },
        ))
    });

    let upload_btn = dynamic(move || {
        let uploading = store.bot_form_avatar_uploading.get();
        let lbl = if uploading {
            store.tr("devBotAvatarUploading")
        } else {
            store.tr("devBotAvatarUploadImage")
        };
        ui_pressable("bot-avatar-upload-btn", move || {
            crate::live_api_ext::pick_and_upload_bot_avatar(store);
        })
        .min_h(px(btn_h))
        .px(px(10.0))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .hover(|s| s.bg(row_hover_wash()))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .child(tide_icon(I::Upload, 13.5, P::ink2()))
        .child(ui_txt(lbl, 12.0, FontWeight::MEDIUM, P::ink()))
    });

    let clear_btn = when(
        move || {
            store.bot_form_avatar_file_id.get().is_some()
                || !store.bot_form_emoji.with(|s| s.trim().is_empty())
        },
        move || {
            ui_pressable("bot-avatar-clear-btn", move || {
                store.bump_bot_form_avatar_upload_seq();
                batch(|| {
                    if store.bot_form_avatar_uploading.get_untracked() {
                        store.bot_form_avatar_uploading.set(false);
                    }
                    store.bot_form_avatar_file_id.set(None);
                    store.bot_form_emoji.set(String::new());
                    store.bot_emoji_picker_open.set(false);
                });
            })
            .min_h(px(btn_h))
            .px(px(9.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .hover(|s| s.bg(P::red_soft()).border_color(P::red()))
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .child(tide_icon(I::Close, 13.0, P::ink3()))
            .child(ui_txt(
                store.tr("devBotAvatarReset"),
                12.0,
                FontWeight::MEDIUM,
                P::ink2(),
            ))
        },
    );

    let picker_panel = when(
        move || store.bot_emoji_picker_open.get(),
        move || {
            let cell_sz = [36.0, 44.0][touch as usize];
            let search_inp = oarchat_input(
                "bot-emoji-search-input",
                store.bot_emoji_search,
                store.t("devBotAvatarEmojiSearch"),
                p,
                false,
            );
            let clear_search = when(
                move || !store.bot_emoji_search.with(|s| s.trim().is_empty()),
                move || {
                    ui_pressable("bot-emoji-search-clear", move || {
                        store.bot_emoji_search.set(String::new());
                    })
                    .min_w(px([28.0, 44.0][touch as usize]))
                    .min_h(px([28.0, 44.0][touch as usize]))
                    .rounded(px(R::SM))
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(row_hover_wash()))
                    .child(tide_icon(I::Close, 13.0, P::ink3()))
                },
            );

            let grid_body = dynamic(move || {
                let q = store.bot_emoji_search.get();
                let trimmed = q.trim();
                let current_em = store.bot_form_emoji.get();
                let has_img = store.bot_form_avatar_file_id.get().is_some();

                let emojis: Vec<String> = if trimmed.is_empty() {
                    CURATED_BOT_EMOJIS
                        .iter()
                        .map(|s| (*s).to_string())
                        .collect()
                } else {
                    oarchat_i18n::emoji_catalog::emoji_catalog()
                        .search(trimmed)
                        .into_iter()
                        .take(40)
                        .map(|e| e.glyph.clone())
                        .collect()
                };

                if emojis.is_empty() {
                    return view()
                        .w_full()
                        .py(px(14.0))
                        .items_center()
                        .justify_center()
                        .child(ui_txt(
                            store.tr("devBotAvatarSearchEmpty"),
                            12.0,
                            FontWeight::NORMAL,
                            P::ink3(),
                        ));
                }

                let mut grid = view().w_full().flex_row().flex_wrap().gap(px(5.0));
                for (idx, em) in emojis.into_iter().enumerate() {
                    let is_sel = !has_img && current_em.trim() == em.as_str();
                    let em_pick = em.clone();
                    let cell = ui_pressable(&format!("bot-emoji-opt-{idx}"), move || {
                        store.bump_bot_form_avatar_upload_seq();
                        batch(|| {
                            if store.bot_form_avatar_uploading.get_untracked() {
                                store.bot_form_avatar_uploading.set(false);
                            }
                            store.bot_form_emoji.set(em_pick.clone());
                            store.bot_form_avatar_file_id.set(None);
                            store.bot_emoji_picker_open.set(false);
                            store.bot_emoji_search.set(String::new());
                        });
                    })
                    .w(px(cell_sz))
                    .h(px(cell_sz))
                    .rounded(px(R::MD))
                    .bg(if is_sel {
                        P::accent_soft()
                    } else {
                        P::surface()
                    })
                    .border_1()
                    .border_color(if is_sel {
                        P::accent_border()
                    } else {
                        P::line()
                    })
                    .hover(move |s| {
                        s.bg(if is_sel {
                            P::accent_soft()
                        } else {
                            row_hover_wash()
                        })
                    })
                    .items_center()
                    .justify_center()
                    .child(text(em).text_size(px([19.0, 21.0][touch as usize])));
                    grid = grid.child(cell);
                }

                let mut section = ui_col(6.0).w_full();
                if trimmed.is_empty() {
                    section = section.child(ui_txt(
                        store.tr("devBotAvatarCuratedLabel"),
                        11.0,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    ));
                }
                if trimmed.is_empty() {
                    section.child(grid)
                } else {
                    section.child(
                        scroll()
                            .bounces(false)
                            .oarchat_vertical_scroll(false)
                            .w_full()
                            .max_h(px(156.0))
                            .child(grid),
                    )
                }
            });

            ui_col(8.0)
                .test_id("bot-emoji-picker-panel")
                .w_full()
                .pt(px(10.0))
                .mt(px(10.0))
                .border_t_1()
                .border_color(P::line())
                .child(
                    ui_row(6.0)
                        .w_full()
                        .items_center()
                        .child(view().flex_1().min_w(px(0.0)).child(search_inp))
                        .child(clear_search),
                )
                .child(grid_body)
        },
    );

    ui_col(5.0)
        .w_full()
        .child(ui_txt(
            store.t("devBotAvatarLabel"),
            12.0,
            FontWeight::SEMIBOLD,
            P::ink2(),
        ))
        .child(
            ui_col(0.0)
                .w_full()
                .p(px(12.0))
                .rounded(px(R::MD))
                .bg(P::sheet_bg())
                .border_1()
                .border_color(P::line())
                .child(
                    ui_row(12.0)
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .child(preview_btn)
                        .child(
                            ui_col(6.0)
                                .flex_1()
                                .min_w(px(160.0))
                                .child(
                                    ui_row(6.0)
                                        .w_full()
                                        .flex_wrap()
                                        .items_center()
                                        .child(emoji_toggle)
                                        .child(upload_btn)
                                        .child(clear_btn),
                                )
                                .child(
                                    text(store.tr("devBotAvatarHint"))
                                        .text_size(px(11.0))
                                        .line_height(px(16.0))
                                        .text_color(P::ink3()),
                                ),
                        ),
                )
                .child(picker_panel),
        )
}

fn ceramic_icon_tile(icon: I, enabled: bool) -> View {
    let dot_bg = if enabled { P::green_dot() } else { P::ink4() };
    view()
        .relative()
        .flex_shrink_0()
        .w(px(36.0))
        .h(px(36.0))
        .rounded(px(10.0))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_center()
        .child(tide_icon(
            icon,
            16.5,
            if enabled { P::ink2() } else { P::ink4() },
        ))
        .child(
            view()
                .absolute()
                .right(px(-2.0))
                .bottom(px(-2.0))
                .w(px(9.0))
                .h(px(9.0))
                .rounded(px(R::FULL))
                .bg(dot_bg)
                .border_2()
                .border_color(P::surface()),
        )
}

fn render_scope_chips(scopes: &[String], max_visible: usize) -> View {
    let mut row = ui_row(5.0).flex_wrap().items_center();
    for sc in scopes.iter().take(max_visible) {
        row = row.child(
            view()
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .bg(P::subtle())
                .child(
                    ui_txt(sc.clone(), 11.0, FontWeight::MEDIUM, P::ink2()).font_family(F::MONO),
                ),
        );
    }
    if scopes.len() > max_visible {
        row = row.child(
            view()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(P::line_strong())
                .child(ui_txt(
                    format!("+{}", scopes.len() - max_visible),
                    11.0,
                    FontWeight::MEDIUM,
                    P::ink3(),
                )),
        );
    }
    row
}

fn format_bot_channel_label(store: ClientStore, channel_ids: &[Uuid]) -> (String, bool) {
    if channel_ids.is_empty() {
        return (store.tr("devBotNoChannelsBadge"), false);
    }
    if channel_ids.len() == 1 {
        let cid = channel_ids[0];
        if let Some(name) = store
            .channels
            .with(|cs| cs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
        {
            return (name, true);
        }
    }
    (
        store.tr_args(
            "devBotChannelCountBadge",
            &[("count", &channel_ids.len().to_string())],
        ),
        true,
    )
}

fn render_bot_card(
    store: ClientStore,
    bot: WorkspaceBotDto,
    p: ViewportProfile,
    is_compact: bool,
) -> View {
    let bid = bot.id;
    let bname = bot.name.clone();
    let enabled = bot.enabled;
    let pfx_val = bot.token_prefix.clone();
    let (ch_label, has_channels) = format_bot_channel_label(store, &bot.channel_ids);

    let last_used_label = match bot.last_used_at {
        Some(ts) => {
            let formatted = format_local_short_datetime(store.locale.get(), ts);
            store.tr_args("devBotLastUsedAt", &[("time", &formatted)])
        }
        None => store.tr("devBotNeverUsed"),
    };

    let pfx_chip = ui_pressable(&format!("dev-bot-prefix-{bid}"), move || {
        copy_with_toast(store, pfx_val.clone(), store.tr("devDocsCopiedTokenPrefix"));
    })
    .px(px(7.0))
    .py(px(2.0))
    .rounded(px(6.0))
    .bg(P::subtle())
    .border_1()
    .border_color(P::line())
    .hover(|s| s.border_color(P::line_strong()))
    .flex_row()
    .items_center()
    .gap(px(4.0))
    .child(
        ui_txt(
            format!("{}…", bot.token_prefix),
            11.0,
            FontWeight::MEDIUM,
            P::ink2(),
        )
        .font_family(F::MONO),
    )
    .child(tide_icon(I::Copy, 11.0, P::ink3()));

    let mut info = ui_col(5.0).flex_1().min_w(px(0.0)).child(
        ui_row(7.0)
            .w_full()
            .flex_wrap()
            .items_center()
            .child(
                ui_txt(
                    bot.name.clone(),
                    p.ui_body_size(),
                    FontWeight::SEMIBOLD,
                    if enabled { P::ink() } else { P::ink2() },
                )
                .truncate(),
            )
            .child(pfx_chip)
            .child(status_badge_pill(store, enabled)),
    );
    if !bot.description.trim().is_empty() {
        info = info.child(
            text(bot.description.clone())
                .text_size(px(T::CAPTION))
                .line_height(px(18.0))
                .text_color(P::ink2()),
        );
    }

    let ch_badge = ui_row(4.0)
        .flex_shrink_0()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(6.0))
        .bg(if has_channels {
            P::accent_soft()
        } else {
            P::subtle()
        })
        .items_center()
        .child(tide_icon(
            I::Hash,
            11.0,
            if has_channels { P::accent() } else { P::ink3() },
        ))
        .child(ui_txt(
            ch_label,
            11.0,
            FontWeight::SEMIBOLD,
            if has_channels { P::accent() } else { P::ink3() },
        ));

    let edit_bot = bot.clone();
    let on_edit = move || {
        if let Some(fid) = edit_bot.avatar_file_id {
            crate::live_api::resolve_avatar_media_url(store, fid);
        }
        batch(|| {
            store.bump_bot_form_avatar_upload_seq();
            store.bot_form_name.set(edit_bot.name.clone());
            store
                .bot_form_emoji
                .set(edit_bot.icon_emoji.clone().unwrap_or_default());
            store.bot_form_avatar_file_id.set(edit_bot.avatar_file_id);
            store.bot_form_avatar_uploading.set(false);
            store.bot_emoji_picker_open.set(false);
            store.bot_emoji_search.set(String::new());
            store.bot_form_desc.set(edit_bot.description.clone());
            store.bot_form_scopes.set(edit_bot.scopes.clone());
            store.bot_form_channel_ids.set(edit_bot.channel_ids.clone());
            store.bot_form_enabled.set(edit_bot.enabled);
            store.bot_form_error.set(None);
            store
                .overlay
                .set(Some(ActiveOverlay::EditBot { bot_id: bid }));
        });
    };
    let bname_rot = bname.clone();
    let on_rotate = move || {
        store
            .overlay
            .set(Some(ActiveOverlay::ConfirmRotateBotToken {
                bot_id: bid,
                name: bname_rot.clone(),
            }));
    };
    let on_revoke = move || {
        store.overlay.set(Some(ActiveOverlay::ConfirmRevokeBot {
            bot_id: bid,
            name: bname.clone(),
        }));
    };

    let identity = ui_row(11.0)
        .flex_1()
        .min_w(px(0.0))
        .items_start()
        .child(render_bot_avatar_tile(
            store,
            bot.avatar_file_id,
            bot.icon_emoji.clone(),
            36.0,
            10.0,
            enabled,
            true,
            false,
        ))
        .child(info);

    let meta_row = ui_row(6.0)
        .flex_1()
        .min_w(px(0.0))
        .flex_wrap()
        .items_center()
        .child(ch_badge)
        .child(render_scope_chips(
            &bot.scopes,
            if is_compact { 2 } else { 4 },
        ));

    let mut card = ui_col(0.0)
        .test_id(&format!("dev-bot-card-{bid}"))
        .w_full()
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden();

    if is_compact {
        let body = ui_col(10.0)
            .w_full()
            .p(px(14.0))
            .child(identity)
            .child(meta_row);

        let mobile_action_btn =
            |id: String, icon: I, lbl: String, danger: bool, cb: Box<dyn Fn()>| {
                ui_pressable(&id, cb)
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(44.0))
                    .px(px(6.0))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .hover(move |s| {
                        s.bg(if danger {
                            P::red_soft()
                        } else {
                            row_hover_wash()
                        })
                    })
                    .child(tide_icon(
                        icon,
                        13.5,
                        if danger { P::red() } else { P::ink2() },
                    ))
                    .child(
                        ui_txt(
                            lbl,
                            12.0,
                            FontWeight::MEDIUM,
                            if danger { P::red() } else { P::ink2() },
                        )
                        .truncate(),
                    )
            };

        let action_bar = ui_row(0.0)
            .w_full()
            .bg(P::sheet_bg())
            .border_t_1()
            .border_color(P::line())
            .child(mobile_action_btn(
                format!("dev-bot-edit-{bid}"),
                I::Edit,
                store.tr("devBotEdit"),
                false,
                Box::new(on_edit),
            ))
            .child(view().w(px(1.0)).h(px(24.0)).my(px(10.0)).bg(P::line()))
            .child(mobile_action_btn(
                format!("dev-bot-rotate-{bid}"),
                I::KeyRound,
                store.tr("devBotRotateToken"),
                false,
                Box::new(on_rotate),
            ))
            .child(view().w(px(1.0)).h(px(24.0)).my(px(10.0)).bg(P::line()))
            .child(mobile_action_btn(
                format!("dev-bot-revoke-{bid}"),
                I::Trash,
                store.tr("devBotRevoke"),
                true,
                Box::new(on_revoke),
            ));

        card = card.child(body).child(action_bar);
    } else {
        let revoke_btn = ui_pressable(&format!("dev-bot-revoke-{bid}"), on_revoke)
            .min_h(px(30.0))
            .px(px(10.0))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .hover(|s| s.bg(P::red_soft()))
            .child(ui_txt(
                store.tr("devBotRevoke"),
                12.0,
                FontWeight::MEDIUM,
                P::red(),
            ));

        let actions = ui_row(6.0)
            .flex_shrink_0()
            .items_center()
            .child(oarchat_button(
                &format!("dev-bot-edit-{bid}"),
                store.t("devBotEdit"),
                V::Secondary,
                p,
                on_edit,
            ))
            .child(oarchat_button(
                &format!("dev-bot-rotate-{bid}"),
                store.t("devBotRotateToken"),
                V::Secondary,
                p,
                on_rotate,
            ))
            .child(revoke_btn);

        let top_row = ui_row(12.0)
            .w_full()
            .p(px(14.0))
            .flex_wrap()
            .items_center()
            .justify_between()
            .child(identity)
            .child(actions);

        let footer_strip = ui_row(10.0)
            .w_full()
            .px(px(14.0))
            .py(px(9.0))
            .bg(P::sheet_bg())
            .border_t_1()
            .border_color(P::line())
            .flex_wrap()
            .items_center()
            .justify_between()
            .child(meta_row)
            .child(ui_txt(last_used_label, 11.0, FontWeight::NORMAL, P::ink3()));

        card = card.child(top_row).child(footer_strip);
    }

    card
}

fn render_slash_card(
    store: ClientStore,
    cmd: CustomSlashCommandDto,
    p: ViewportProfile,
    is_compact: bool,
) -> View {
    let cid = cmd.id;
    let cname = cmd.command.clone();
    let enabled = cmd.enabled;

    let mut top = ui_row(7.0).w_full().flex_wrap().items_center().child(
        ui_txt(
            format!("/{}", cmd.command),
            p.ui_body_size(),
            FontWeight::SEMIBOLD,
            if enabled { P::ink() } else { P::ink2() },
        )
        .font_family(F::MONO),
    );
    if !cmd.usage_hint.trim().is_empty() {
        top = top.child(
            view()
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(6.0))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(
                    ui_txt(cmd.usage_hint.clone(), 11.0, FontWeight::MEDIUM, P::ink3())
                        .font_family(F::MONO),
                ),
        );
    }
    top = top.child(status_badge_pill(store, enabled));
    if let (Some(ms), Some(code)) = (cmd.last_latency_ms, cmd.last_status_code) {
        let lbl = store.tr_args(
            "devSlashLatencyBadge",
            &[("ms", &ms.to_string()), ("code", &code.to_string())],
        );
        let ok = (200..300).contains(&code);
        top = top.child(
            view()
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(R::FULL))
                .bg(if ok { P::green_soft() } else { P::red_soft() })
                .child(
                    ui_txt(
                        lbl,
                        11.0,
                        FontWeight::MEDIUM,
                        if ok { P::green_text() } else { P::red() },
                    )
                    .font_family(F::MONO),
                ),
        );
    }

    let mut info = ui_col(5.0).flex_1().min_w(px(0.0)).child(top);
    if !cmd.description.trim().is_empty() {
        info = info.child(
            text(cmd.description.clone())
                .text_size(px(T::CAPTION))
                .line_height(px(18.0))
                .text_color(P::ink2()),
        );
    }

    let edit_cmd = cmd.clone();
    let on_edit = move || {
        batch(|| {
            store.slash_form_cmd.set(edit_cmd.command.clone());
            store.slash_form_desc.set(edit_cmd.description.clone());
            store.slash_form_hint.set(edit_cmd.usage_hint.clone());
            store.slash_form_url.set(edit_cmd.callback_url.clone());
            store.slash_form_ephemeral.set(edit_cmd.default_ephemeral);
            store.slash_form_enabled.set(edit_cmd.enabled);
            store.slash_form_error.set(None);
            store
                .overlay
                .set(Some(ActiveOverlay::EditSlashCommand { command_id: cid }));
        });
    };
    let cname_rot = cname.clone();
    let on_rotate = move || {
        store
            .overlay
            .set(Some(ActiveOverlay::ConfirmRotateSlashSecret {
                command_id: cid,
                command: cname_rot.clone(),
            }));
    };
    let on_del = move || {
        store
            .overlay
            .set(Some(ActiveOverlay::ConfirmDeleteSlashCommand {
                command_id: cid,
                command: cname.clone(),
            }));
    };

    let identity = ui_row(11.0)
        .flex_1()
        .min_w(px(0.0))
        .items_start()
        .child(ceramic_icon_tile(I::Code, enabled))
        .child(info);

    let vis_label = if cmd.default_ephemeral {
        store.tr("devSlashEphemeralBadge")
    } else {
        store.tr("devSlashPublicBadge")
    };

    let mut card = ui_col(0.0)
        .test_id(&format!("dev-slash-card-{cid}"))
        .w_full()
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden();

    if is_compact {
        let mut body = ui_col(8.0).w_full().p(px(14.0)).child(identity);
        if !cmd.callback_url.trim().is_empty() {
            body = body.child(
                ui_txt(
                    cmd.callback_url.clone(),
                    11.0,
                    FontWeight::NORMAL,
                    P::ink3(),
                )
                .font_family(F::MONO)
                .truncate(),
            );
        }

        let mobile_action_btn =
            |id: String, icon: I, lbl: String, danger: bool, cb: Box<dyn Fn()>| {
                ui_pressable(&id, cb)
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(44.0))
                    .px(px(6.0))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .hover(move |s| {
                        s.bg(if danger {
                            P::red_soft()
                        } else {
                            row_hover_wash()
                        })
                    })
                    .child(tide_icon(
                        icon,
                        13.5,
                        if danger { P::red() } else { P::ink2() },
                    ))
                    .child(
                        ui_txt(
                            lbl,
                            12.0,
                            FontWeight::MEDIUM,
                            if danger { P::red() } else { P::ink2() },
                        )
                        .truncate(),
                    )
            };

        let action_bar = ui_row(0.0)
            .w_full()
            .bg(P::sheet_bg())
            .border_t_1()
            .border_color(P::line())
            .child(mobile_action_btn(
                format!("dev-slash-edit-{cid}"),
                I::Edit,
                store.tr("devSlashEdit"),
                false,
                Box::new(on_edit),
            ))
            .child(view().w(px(1.0)).h(px(24.0)).my(px(10.0)).bg(P::line()))
            .child(mobile_action_btn(
                format!("dev-slash-rotate-{cid}"),
                I::KeyRound,
                store.tr("devSlashRotateSecret"),
                false,
                Box::new(on_rotate),
            ))
            .child(view().w(px(1.0)).h(px(24.0)).my(px(10.0)).bg(P::line()))
            .child(mobile_action_btn(
                format!("dev-slash-del-{cid}"),
                I::Trash,
                store.tr("delete"),
                true,
                Box::new(on_del),
            ));

        card = card.child(body).child(action_bar);
    } else {
        let del_btn = ui_pressable(&format!("dev-slash-del-{cid}"), on_del)
            .min_h(px(30.0))
            .px(px(10.0))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .hover(|s| s.bg(P::red_soft()))
            .child(ui_txt(
                store.tr("delete"),
                12.0,
                FontWeight::MEDIUM,
                P::red(),
            ));

        let actions = ui_row(6.0)
            .flex_shrink_0()
            .items_center()
            .child(oarchat_button(
                &format!("dev-slash-edit-{cid}"),
                store.t("devSlashEdit"),
                V::Secondary,
                p,
                on_edit,
            ))
            .child(oarchat_button(
                &format!("dev-slash-rotate-{cid}"),
                store.t("devSlashRotateSecret"),
                V::Secondary,
                p,
                on_rotate,
            ))
            .child(del_btn);

        let top_row = ui_row(12.0)
            .w_full()
            .p(px(14.0))
            .flex_wrap()
            .items_center()
            .justify_between()
            .child(identity)
            .child(actions);

        let footer_strip = ui_row(10.0)
            .w_full()
            .px(px(14.0))
            .py(px(9.0))
            .bg(P::sheet_bg())
            .border_t_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .child(
                ui_txt(
                    cmd.callback_url.clone(),
                    11.0,
                    FontWeight::NORMAL,
                    P::ink3(),
                )
                .font_family(F::MONO)
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
            )
            .child(ui_txt(vis_label, 11.0, FontWeight::NORMAL, P::ink3()));

        card = card.child(top_row).child(footer_strip);
    }

    card
}

fn render_code_block(code: String) -> View {
    view().w_full().child(
        scroll()
            .w_full()
            .bounces(false)
            .bg(P::code_surface())
            .child(
                view().p(px(12.0)).child(
                    text(code)
                        .font_family(F::MONO)
                        .text_size(px(11.0))
                        .line_height(px(18.0))
                        .text_color(P::ink2())
                        .selectable(true),
                ),
            ),
    )
}

fn render_loading_state(store: ClientStore) -> View {
    ui_row(8.0)
        .w_full()
        .p(px(20.0))
        .rounded(px(R::LG))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_center()
        .child(tide_icon(I::RefreshCw, 15.0, P::ink3()))
        .child(ui_txt(
            store.tr("devLoadingLabel"),
            T::SUBHEAD,
            FontWeight::MEDIUM,
            P::ink3(),
        ))
}

fn render_error_state(
    store: ClientStore,
    id: &'static str,
    msg: String,
    vp: ViewportProfile,
    on_retry: impl Fn() + 'static,
) -> View {
    ui_row(12.0)
        .w_full()
        .p(px(14.0))
        .rounded(px(R::LG))
        .bg(P::red_soft())
        .border_1()
        .border_color(P::danger_border())
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(180.0))
                .child(ui_txt(
                    store.tr("devLoadFailedLabel"),
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    P::red_text(),
                ))
                .child(ui_txt(msg, T::CAPTION, FontWeight::NORMAL, P::red_text())),
        )
        .child(oarchat_button(
            id,
            store.t("devRetryBtn"),
            V::Secondary,
            vp,
            on_retry,
        ))
}

/// Desktop Settings header trailing actions for `SettingsSection::Developer` (Option B):
/// `Copy for AI` (soft Tide Slate pill) + `Docs` (opens right slide-over docs drawer).
pub(crate) fn desktop_developer_header_actions(store: ClientStore) -> View {
    view().child(dynamic(move || {
        let _loc = store.locale.get();
        let docs_open = store.developer_docs_open.get();
        let copy_ai = ui_pressable("dev-copy-ai-header-btn", move || {
            copy_ai_spec(store, false);
        })
        .min_h(px(32.0))
        .px(px(12.0))
        .rounded(px(R::SM))
        .bg(P::accent_soft())
        .border_1()
        .border_color(P::accent_border())
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .hover(|s| s.opacity(0.90))
        .child(tide_icon(I::Sparkles, 13.5, P::accent()))
        .child(ui_txt(
            store.tr("devCopyForAiBtn"),
            12.0,
            FontWeight::SEMIBOLD,
            P::accent(),
        ));

        let open_docs = ui_pressable("dev-open-docs-header-btn", move || {
            let next = !store.developer_docs_open.get_untracked();
            store.developer_docs_open.set(next);
        })
        .min_h(px(32.0))
        .px(px(12.0))
        .rounded(px(R::SM))
        .bg(if docs_open { P::subtle() } else { P::surface() })
        .border_1()
        .border_color(if docs_open {
            P::accent_border()
        } else {
            P::line_strong()
        })
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .hover(|s| s.bg(row_hover_wash()))
        .child(tide_icon(
            I::BookOpen,
            13.5,
            if docs_open { P::accent() } else { P::ink2() },
        ))
        .child(ui_txt(
            store.tr("devOpenDocsBtn"),
            12.0,
            FontWeight::MEDIUM,
            if docs_open { P::accent() } else { P::ink() },
        ));

        ui_row(8.0).items_center().child(copy_ai).child(open_docs)
    }))
}

/// Mobile Settings Detail top-bar trailing actions for `SettingsSection::Developer` (Option B):
/// `Docs` icon button (`44×44`) + compact `+ New` Tide Slate button.
pub(crate) fn mobile_developer_header_actions(store: ClientStore) -> View {
    view().child(dynamic(move || {
        let _loc = store.locale.get();
        let docs_btn = ui_pressable("dev-mobile-docs-btn", move || {
            store.trigger_haptic(Haptic::Selection);
            store.developer_docs_open.set(true);
        })
        .min_w(px(44.0))
        .min_h(px(44.0))
        .rounded(px(R::MD))
        .items_center()
        .justify_center()
        .hover(|s| s.bg(row_hover_wash()))
        .tooltip(oarchat_tooltip(store.t("devOpenDocsBtn")))
        .child(tide_icon(I::BookOpen, 18.0, P::ink()));

        let new_btn = ui_pressable("dev-mobile-create-btn", move || {
            store.trigger_haptic(Haptic::Selection);
            if store.developer_tab.get_untracked() == 0 {
                open_create_bot_dialog(store);
            } else {
                open_create_slash_dialog(store);
            }
        })
        .min_h(px(36.0))
        .px(px(10.0))
        .rounded(px(R::SM))
        .bg(P::brand_surface())
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(tide_icon(I::Plus, 13.5, P::on_brand()))
        .child(ui_txt(
            store.tr("devMobileNewBtn"),
            12.0,
            FontWeight::SEMIBOLD,
            P::on_brand(),
        ));

        ui_row(4.0)
            .flex_shrink_0()
            .items_center()
            .child(docs_btn)
            .child(new_btn)
    }))
}

fn render_docs_body_sections(store: ClientStore, vp: ViewportProfile, is_mobile: bool) -> View {
    let audience = store.developer_docs_audience.get();
    let is_human = audience == 0;
    let lang = store.developer_docs_lang.get();
    let base_url = api_base_clean(store);
    let channels = non_dm_workspace_channels(store);

    // 1. AI Handoff Banner (Copy AI Spec + Copy AI Prompt)
    let ai_banner = ui_col(10.0)
        .test_id("dev-docs-ai-banner")
        .w_full()
        .p(px(14.0))
        .rounded(px(R::LG))
        .bg(P::sheet_bg())
        .border_1()
        .border_color(P::line())
        .child(
            ui_row(10.0)
                .w_full()
                .items_start()
                .child(
                    view()
                        .flex_shrink_0()
                        .w(px(34.0))
                        .h(px(34.0))
                        .rounded(px(9.0))
                        .bg(P::accent_soft())
                        .border_1()
                        .border_color(P::accent_border())
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::Sparkles, 15.0, P::accent())),
                )
                .child(
                    ui_col(4.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            ui_row(6.0)
                                .flex_wrap()
                                .items_center()
                                .child(ui_txt(
                                    store.tr("devAiHandoffTitle"),
                                    T::SUBHEAD,
                                    FontWeight::SEMIBOLD,
                                    P::ink(),
                                ))
                                .child(
                                    view()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(5.0))
                                        .bg(P::accent_soft())
                                        .child(
                                            ui_txt(
                                                "llms.txt",
                                                11.0,
                                                FontWeight::SEMIBOLD,
                                                P::accent(),
                                            )
                                            .font_family(F::MONO),
                                        ),
                                ),
                        )
                        .child(
                            text(store.tr("devAiHandoffDesc"))
                                .text_size(px(T::CAPTION))
                                .line_height(px(18.0))
                                .text_color(P::ink2()),
                        ),
                ),
        )
        .child(
            ui_row(8.0)
                .w_full()
                .flex_wrap()
                .child(oarchat_button(
                    "dev-copy-ai-spec-btn",
                    store.t("devCopyAiSpecBtn"),
                    if store.overlay.get().is_some() {
                        V::Secondary
                    } else {
                        V::Primary
                    },
                    vp,
                    move || copy_ai_spec(store, false),
                ))
                .child(oarchat_button(
                    "dev-copy-ai-prompt-btn",
                    store.t("devCopyAiPromptBtn"),
                    V::Secondary,
                    vp,
                    move || copy_ai_spec(store, true),
                )),
        );

    // 2. Human Guide <-> AI Spec (.md) Segmented Toggle + Redacted Security Badge
    let seg_h = if is_mobile || vp.is_touch { 40.0 } else { 30.0 };
    let mode_btn = |idx: u8, id: &'static str, icon: I, key: &'static str| {
        let active = audience == idx;
        let mut b = ui_pressable(id, move || store.developer_docs_audience.set(idx))
            .min_h(px(seg_h))
            .px(px(10.0))
            .rounded(px(7.0))
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .bg(if active {
                P::active_pill()
            } else {
                P::transparent()
            })
            .border_1()
            .border_color(if active { P::line() } else { P::transparent() })
            .child(tide_icon(
                icon,
                13.0,
                if active { P::accent() } else { P::ink3() },
            ))
            .child(
                ui_txt(
                    store.tr(key),
                    12.0,
                    if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    },
                    if active { P::ink() } else { P::ink2() },
                )
                .truncate(),
            );
        if is_mobile {
            b = b.flex_1().min_w(px(0.0));
        }
        b
    };

    let mut audience_bar = ui_row(2.0)
        .p(px(3.0))
        .rounded(px(R::MD))
        .bg(P::well())
        .border_1()
        .border_color(P::line())
        .child(mode_btn(
            0,
            "dev-docs-mode-human",
            I::BookOpen,
            "devDocsModeHuman",
        ))
        .child(mode_btn(
            1,
            "dev-docs-mode-ai",
            I::Sparkles,
            "devDocsModeAi",
        ));
    if is_mobile {
        audience_bar = audience_bar.w_full();
    }

    let security_pill = ui_row(5.0)
        .px(px(9.0))
        .py(px(3.0))
        .rounded(px(R::FULL))
        .bg(P::green_soft())
        .border_1()
        .border_color(P::green_border())
        .items_center()
        .child(tide_icon(I::Shield, 12.0, P::green_text()))
        .child(ui_txt(
            store.tr("devDocsRedactedBadge"),
            11.0,
            FontWeight::MEDIUM,
            P::green_text(),
        ));

    let mode_row = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(audience_bar)
        .child(security_pill);

    // 3a. AI Raw Markdown Preview Mode
    if !is_human {
        let md_text = build_ai_developer_markdown(store, true);
        let md_cp = md_text.clone();
        let md_card = ui_col(0.0)
            .test_id("dev-docs-ai-markdown")
            .w_full()
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(
                ui_row(8.0)
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .bg(P::sheet_bg())
                    .border_b_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_between()
                    .child(
                        ui_row(6.0)
                            .items_center()
                            .child(tide_icon(I::FileCode, 14.0, P::accent()))
                            .child(
                                ui_txt(
                                    "oarchat-developer-guide.md",
                                    12.0,
                                    FontWeight::SEMIBOLD,
                                    P::ink(),
                                )
                                .font_family(F::MONO),
                            ),
                    )
                    .child(oarchat_button(
                        "dev-docs-ai-copy-raw",
                        store.t("nshCodeCopy"),
                        V::Secondary,
                        vp,
                        move || {
                            copy_with_toast(store, md_cp.clone(), store.tr("devAiSpecCopiedToast"))
                        },
                    )),
            )
            .child(render_code_block(md_text));

        return ui_col(12.0)
            .w_full()
            .child(ai_banner)
            .child(mode_row)
            .child(md_card);
    }

    // 3b. Human-Readable Structured Sections
    let section_box = |num: &'static str, title_k: &'static str, content: View| {
        ui_col(0.0)
            .w_full()
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(
                ui_row(8.0)
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .bg(P::sheet_bg())
                    .border_b_1()
                    .border_color(P::line())
                    .items_center()
                    .child(
                        view()
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(6.0))
                            .bg(P::accent_soft())
                            .items_center()
                            .justify_center()
                            .child(ui_txt(num, 11.0, FontWeight::BOLD, P::accent())),
                    )
                    .child(ui_txt(
                        store.tr(title_k),
                        T::SUBHEAD,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )),
            )
            .child(view().w_full().p(px(14.0)).child(content))
    };

    // Section 1: Workspace Context & Channel IDs
    let base_cp = base_url.clone();
    let ctx_base_box = ui_col(4.0)
        .w_full()
        .p(px(10.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(ui_txt(
            store.tr("devDocsBaseUrlLabel"),
            T::MICRO,
            FontWeight::SEMIBOLD,
            P::ink3(),
        ))
        .child(
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    ui_txt(base_url, 11.0, FontWeight::MEDIUM, P::ink())
                        .font_family(F::MONO)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                )
                .child(
                    ui_pressable("dev-docs-copy-base-url", move || {
                        copy_with_toast(store, base_cp.clone(), store.tr("devDocsCopiedBaseUrl"));
                    })
                    .min_w(px(if vp.is_touch { 44.0 } else { 26.0 }))
                    .min_h(px(if vp.is_touch { 44.0 } else { 26.0 }))
                    .rounded(px(6.0))
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(row_hover_wash()))
                    .child(tide_icon(I::Copy, 12.5, P::ink2())),
                ),
        );

    let ctx_auth_box = ui_col(4.0)
        .w_full()
        .p(px(10.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(ui_txt(
            store.tr("devDocsAuthHeaderLabel"),
            T::MICRO,
            FontWeight::SEMIBOLD,
            P::ink3(),
        ))
        .child(
            ui_txt(
                "Authorization: Bearer oar_bot_live_...",
                11.0,
                FontWeight::MEDIUM,
                P::ink(),
            )
            .font_family(F::MONO),
        );

    let mut ch_chips = ui_row(6.0).w_full().flex_wrap();
    if channels.is_empty() {
        ch_chips = ch_chips.child(ui_txt(
            store.tr("devDocsNoChannelsHint"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    } else {
        for (cid, cname) in channels.iter().take(12) {
            let cid_s = cid.to_string();
            let short_id: String = cid_s.chars().take(8).collect();
            let cname_cp = cname.clone();
            ch_chips = ch_chips.child(
                ui_pressable(&format!("dev-docs-ch-{cid}"), move || {
                    copy_with_toast(
                        store,
                        cid_s.clone(),
                        store.tr_args("devDocsCopiedChannelId", &[("name", &cname_cp)]),
                    );
                })
                .min_h(px(if vp.is_touch { 44.0 } else { 28.0 }))
                .px(px(9.0))
                .rounded(px(7.0))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .hover(|s| s.border_color(P::line_strong()))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(tide_icon(I::Hash, 11.0, P::accent()))
                .child(ui_txt(cname.clone(), 11.0, FontWeight::MEDIUM, P::ink()))
                .child(
                    ui_txt(format!("{short_id}…"), 11.0, FontWeight::NORMAL, P::ink3())
                        .font_family(F::MONO),
                )
                .child(tide_icon(I::Copy, 11.0, P::ink3())),
            );
        }
    }

    let sec1_body = ui_col(10.0)
        .w_full()
        .child(ctx_base_box)
        .child(ctx_auth_box)
        .child(
            ui_col(6.0)
                .w_full()
                .child(ui_txt(
                    store.tr("devDocsChannelsLabel"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                ))
                .child(ch_chips),
        );

    // Section 2: Bot REST API Endpoints
    let ep_row = |method: &'static str,
                  bg: AdaptiveColor,
                  fg: AdaptiveColor,
                  path: &'static str,
                  scope: &'static str,
                  desc_k: &'static str| {
        ui_col(4.0)
            .w_full()
            .py(px(8.0))
            .child(
                ui_row(7.0)
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .child(
                        view()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(bg)
                            .child(ui_txt(method, 11.0, FontWeight::BOLD, fg).font_family(F::MONO)),
                    )
                    .child(ui_txt(path, 12.0, FontWeight::SEMIBOLD, P::ink()).font_family(F::MONO))
                    .child(
                        view()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded(px(5.0))
                            .bg(P::subtle())
                            .child(
                                ui_txt(scope, 11.0, FontWeight::MEDIUM, P::ink2())
                                    .font_family(F::MONO),
                            ),
                    ),
            )
            .child(
                text(store.tr(desc_k))
                    .text_size(px(T::CAPTION))
                    .line_height(px(17.0))
                    .text_color(P::ink2()),
            )
    };

    let sec2_body = ui_col(0.0)
        .w_full()
        .child(ep_row(
            "POST",
            P::accent_soft(),
            P::accent(),
            "/v1/bot/messages",
            "messages:write",
            "devDocsEpPostMsg",
        ))
        .child(ui_divider())
        .child(ep_row(
            "PATCH",
            P::amber_soft(),
            P::amber(),
            "/v1/bot/messages/{id}",
            "messages:write",
            "devDocsEpPatchMsg",
        ))
        .child(ui_divider())
        .child(ep_row(
            "DELETE",
            P::red_soft(),
            P::red_text(),
            "/v1/bot/messages/{id}",
            "messages:write",
            "devDocsEpDeleteMsg",
        ))
        .child(ui_divider())
        .child(ep_row(
            "POST",
            P::accent_soft(),
            P::accent(),
            "/v1/bot/files",
            "files:write",
            "devDocsEpUploadFile",
        ));

    // Section 3: 4 Structured Card Templates
    let tpl_card = |name: &'static str, desc_k: &'static str| {
        ui_col(4.0)
            .w_full()
            .p(px(10.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(ui_txt(name, 12.0, FontWeight::SEMIBOLD, P::ink()).font_family(F::MONO))
            .child(
                text(store.tr(desc_k))
                    .text_size(px(T::CAPTION))
                    .line_height(px(17.0))
                    .text_color(P::ink2()),
            )
    };
    let sec3_body = ui_col(8.0)
        .w_full()
        .child(tpl_card("kv_summary", "devDocsCardKvDesc"))
        .child(tpl_card("status_alert", "devDocsCardStatusDesc"))
        .child(tpl_card("kpi_metric", "devDocsCardKpiDesc"))
        .child(tpl_card("action_card", "devDocsCardActionDesc"));

    // Section 4: Slash & Card Action HMAC-SHA256 Signing
    let sec4_body = ui_col(8.0)
        .w_full()
        .child(
            text(store.tr("devDocsSlashBody"))
                .text_size(px(T::CAPTION))
                .line_height(px(19.0))
                .text_color(P::ink2()),
        )
        .child(
            view()
                .w_full()
                .rounded(px(R::SM))
                .border_1()
                .border_color(P::line())
                .overflow_hidden()
                .child(render_code_block(slash_hmac_quick_snippet())),
        );

    // Section 5: Multi-Language Examples (cURL / Python / TypeScript / Rust)
    let code_str = multi_lang_code_snippet(store, lang);
    let code_cp = code_str.clone();
    let langs: [(u8, &'static str); 4] =
        [(0, "cURL"), (1, "Python"), (2, "TypeScript"), (3, "Rust")];
    let mut lang_tabs = ui_row(2.0).items_center().flex_wrap();
    for (idx, lbl) in langs {
        let act = lang == idx;
        let mut b = ui_pressable(&format!("dev-docs-lang-{idx}"), move || {
            store.developer_docs_lang.set(idx);
        })
        .relative()
        .min_h(px(if vp.is_touch { 44.0 } else { 32.0 }))
        .px(px(10.0))
        .items_center()
        .justify_center()
        .child(ui_txt(
            lbl,
            12.0,
            if act {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if act { P::ink() } else { P::ink3() },
        ));
        if act {
            b = b.child(
                view()
                    .absolute()
                    .left(px(6.0))
                    .right(px(6.0))
                    .bottom(px(0.0))
                    .h(px(2.0))
                    .rounded(px(2.0))
                    .bg(P::brand_surface()),
            );
        }
        lang_tabs = lang_tabs.child(b);
    }

    let sec5_body = ui_col(0.0)
        .w_full()
        .rounded(px(R::MD))
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(
            ui_row(8.0)
                .w_full()
                .px(px(10.0))
                .bg(P::sheet_bg())
                .border_b_1()
                .border_color(P::line())
                .flex_wrap()
                .items_center()
                .justify_between()
                .child(lang_tabs)
                .child(view().py(px(4.0)).child(oarchat_button(
                    "dev-docs-copy-code",
                    store.t("devDocsCopyCode"),
                    V::Secondary,
                    vp,
                    move || copy_with_toast(store, code_cp.clone(), store.tr("nshToastCopiedCode")),
                ))),
        )
        .child(render_code_block(code_str));

    if is_mobile {
        // Mobile accordion layout for effortless thumb scanning at 320px..430px
        let open_acc = store.developer_docs_mobile_acc.get();
        let acc_item = |idx: u8, num: &'static str, title_k: &'static str, inner: View| {
            let expanded = open_acc == idx;
            let mut wrap = ui_col(0.0).w_full().child(
                ui_pressable(&format!("dev-mobile-docs-acc-{idx}"), move || {
                    let cur = store.developer_docs_mobile_acc.get_untracked();
                    store
                        .developer_docs_mobile_acc
                        .set(if cur == idx { 99 } else { idx });
                })
                .w_full()
                .min_h(px(50.0))
                .px(px(14.0))
                .py(px(10.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    ui_row(8.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .items_center()
                        .child(
                            view()
                                .flex_shrink_0()
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(6.0))
                                .bg(P::accent_soft())
                                .items_center()
                                .justify_center()
                                .child(ui_txt(num, 11.0, FontWeight::BOLD, P::accent())),
                        )
                        .child(
                            ui_txt(
                                store.tr(title_k),
                                T::SUBHEAD,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            )
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                        ),
                )
                .child(tide_icon(
                    if expanded {
                        I::ChevronUp
                    } else {
                        I::ChevronDown
                    },
                    15.0,
                    P::ink3(),
                )),
            );
            if expanded {
                wrap = wrap.child(view().w_full().px(px(14.0)).pb(px(14.0)).child(inner));
            }
            wrap
        };

        let acc_card = ui_col(0.0)
            .w_full()
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(acc_item(0, "1", "devDocsSecContext", sec1_body))
            .child(ui_divider())
            .child(acc_item(1, "2", "devDocsSecEndpoints", sec2_body))
            .child(ui_divider())
            .child(acc_item(2, "3", "devDocsSecCards", sec3_body))
            .child(ui_divider())
            .child(acc_item(3, "4", "devDocsSecSlash", sec4_body))
            .child(ui_divider())
            .child(acc_item(4, "5", "devDocsSecExamples", sec5_body));

        return ui_col(12.0)
            .w_full()
            .child(ai_banner)
            .child(mode_row)
            .child(acc_card);
    }

    ui_col(12.0)
        .w_full()
        .child(ai_banner)
        .child(mode_row)
        .child(section_box("1", "devDocsSecContext", sec1_body))
        .child(section_box("2", "devDocsSecEndpoints", sec2_body))
        .child(section_box("3", "devDocsSecCards", sec3_body))
        .child(section_box("4", "devDocsSecSlash", sec4_body))
        .child(section_box("5", "devDocsSecExamples", sec5_body))
}

/// Desktop Option B Right Slide-Over Developer Docs & AI Spec Drawer (mounted over the
/// Desktop Settings body so admins can inspect Bot IDs/channels side-by-side with full docs).
pub(crate) fn developer_docs_drawer_overlay(store: ClientStore) -> View {
    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(
            move || {
                store.settings_section.get() == crate::state::SettingsSection::Developer
                    && store.developer_docs_open.get()
            },
            move || {
                let rm = store.viewport.get_untracked().reduce_motion;
                let veil = AdaptiveColor::new(
                    to_nsh_color(TidePalette::light().canvas()).opacity(0.58),
                    to_nsh_color(TidePalette::dark().canvas()).opacity(0.54),
                );
                let scrim = fade_backdrop(
                    view()
                        .test_id("dev-docs-drawer-scrim")
                        .absolute()
                        .inset_0()
                        .bg(veil)
                        .on_press(move |_: &()| store.developer_docs_open.set(false)),
                    rm,
                );

                let drawer = dynamic(move || {
                    let _loc = store.locale.get();
                    let vp = store.viewport.get();
                    let drawer_w = (vp.width * 0.62).clamp(360.0, 560.0);

                    let hdr = ui_row(10.0)
                        .w_full()
                        .px(px(18.0))
                        .py(px(14.0))
                        .bg(P::sheet_bg())
                        .border_b_1()
                        .border_color(P::line())
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(8.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .items_center()
                                .child(tide_icon(I::BookOpen, 15.5, P::accent()))
                                .child(
                                    ui_txt(
                                        store.tr("devDocsTitle"),
                                        T::BODY_DESKTOP,
                                        FontWeight::SEMIBOLD,
                                        P::ink(),
                                    )
                                    .truncate(),
                                )
                                .child(
                                    view()
                                        .flex_shrink_0()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(5.0))
                                        .bg(P::accent_soft())
                                        .child(
                                            ui_txt(
                                                "llms.txt",
                                                11.0,
                                                FontWeight::SEMIBOLD,
                                                P::accent(),
                                            )
                                            .font_family(F::MONO),
                                        ),
                                ),
                        )
                        .child(
                            ui_pressable("dev-docs-drawer-close", move || {
                                store.developer_docs_open.set(false);
                            })
                            .w(px(30.0))
                            .h(px(30.0))
                            .rounded(px(R::SM))
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(row_hover_wash()))
                            .child(tide_icon(
                                I::Close,
                                15.0,
                                P::ink2(),
                            )),
                        );

                    let body = scroll()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .bounces(false)
                        .oarchat_vertical_scroll(true)
                        .child(
                            view()
                                .w_full()
                                .p(px(18.0))
                                .child(render_docs_body_sections(store, vp, false)),
                        );

                    ui_col(0.0)
                        .test_id("dev-docs-drawer")
                        .w(px(drawer_w))
                        .h_full()
                        .bg(P::surface())
                        .border_l_1()
                        .border_color(P::line_strong())
                        .shadow_lg()
                        .child(hdr)
                        .child(body)
                });

                view().absolute().inset_0().child(scrim).child(
                    view()
                        .absolute()
                        .inset_0()
                        .flex_row()
                        .justify_end()
                        .pointer_events(PointerEvents::BoxNone)
                        .child(enter_right_drawer(view().h_full().child(drawer), rm)),
                )
            },
        ))
}

/// Mobile Option B Fullscreen Pushed Developer Docs & AI Spec Screen (`MobileRoute::DeveloperDocs`).
pub fn mobile_developer_docs_screen(store: ClientStore) -> View {
    view()
        .test_id("dev-mobile-docs-screen")
        .size_full()
        .bg(P::canvas())
        .flex_col()
        .child(dynamic(move || {
            let _loc = store.locale.get();
            let vp = store.viewport.get();

            let back_btn = ui_pressable("dev-mobile-docs-back", move || {
                store.pop_mobile_screen(move || store.developer_docs_open.set(false));
            })
            .min_w(px(44.0))
            .min_h(px(44.0))
            .rounded(px(R::MD))
            .items_center()
            .justify_center()
            .child(tide_icon(I::ArrowLeft, 20.0, P::ink()));

            let copy_ai_btn = ui_pressable("dev-mobile-docs-copy-ai", move || {
                copy_ai_spec(store, false);
            })
            .min_h(px(36.0))
            .px(px(10.0))
            .rounded(px(R::SM))
            .bg(P::accent_soft())
            .border_1()
            .border_color(P::accent_border())
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(tide_icon(I::Sparkles, 13.0, P::accent()))
            .child(ui_txt(
                store.tr("devCopyForAiBtn"),
                12.0,
                FontWeight::SEMIBOLD,
                P::accent(),
            ));

            let header = ui_row(6.0)
                .w_full()
                .bg(P::surface())
                .border_b_1()
                .border_color(P::line())
                .pt(px(vp.chrome.safe_top + 6.0))
                .pb(px(8.0))
                .pl(px(8.0 + vp.chrome.safe_left))
                .pr(px(12.0 + vp.chrome.safe_right))
                .items_center()
                .child(back_btn)
                .child(
                    ui_txt(
                        store.tr("devDocsTitle"),
                        T::TITLE,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
                )
                .child(copy_ai_btn);

            let sc = scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .child(
                    view()
                        .w_full()
                        .pt(px(14.0))
                        .pl(px(14.0 + vp.chrome.safe_left))
                        .pr(px(14.0 + vp.chrome.safe_right))
                        .pb(px(24.0 + vp.chrome.safe_bottom))
                        .child(render_docs_body_sections(store, vp, true)),
                );

            ui_col(0.0).size_full().child(header).child(sc)
        }))
}

/// Main Workspace Settings -> Developer & Automation body (Option B, Desktop & Mobile shared).
pub(crate) fn developer_section(store: ClientStore) -> View {
    view()
        .test_id("settings-section-developer")
        .w_full()
        .flex_col()
        .child(dynamic(move || {
            let _loc = store.locale.get();
            let p = store.viewport.get();
            let vf = store.viewport_flags_memo.get();
            let single_col = crate::settings::settings_uses_single_column(store);
            let is_compact = vf.is_compact_shell || p.width < 680.0;
            let touch = p.is_touch || is_compact;
            let tab = store.developer_tab.get();
            let bot_cnt = store.workspace_bots.with(Vec::len);
            let slash_cnt = store.custom_slash_commands.with(Vec::len);

            // Minimal 2-Tab Underline Navigation (Stripe / Vercel Option B)
            let mk_utab = |idx: u8, id: &'static str, key: &'static str, count: usize| {
                let active = tab == idx;
                let mut b = ui_pressable(id, move || store.developer_tab.set(idx))
                    .relative()
                    .min_h(px(if touch { 44.0 } else { 38.0 }))
                    .px(px(if is_compact { 8.0 } else { 12.0 }))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .child(
                        ui_txt(
                            store.tr(key),
                            13.0,
                            if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            if active { P::ink() } else { P::ink3() },
                        )
                        .truncate(),
                    )
                    .child(
                        view()
                            .flex_shrink_0()
                            .min_w(px(18.0))
                            .h(px(18.0))
                            .px(px(5.0))
                            .rounded(px(R::FULL))
                            .bg(if active {
                                P::accent_soft()
                            } else {
                                P::subtle()
                            })
                            .items_center()
                            .justify_center()
                            .child(
                                ui_txt(
                                    count.to_string(),
                                    11.0,
                                    FontWeight::SEMIBOLD,
                                    if active { P::accent() } else { P::ink3() },
                                )
                                .tabular_nums(),
                            ),
                    );
                if active {
                    b = b.child(
                        view()
                            .absolute()
                            .left(px(if is_compact { 12.0 } else { 2.0 }))
                            .right(px(if is_compact { 12.0 } else { 2.0 }))
                            .bottom(px(0.0))
                            .h(px(2.0))
                            .rounded(px(2.0))
                            .bg(P::brand_surface()),
                    );
                }
                if single_col {
                    b = b.flex_1().min_w(px(0.0));
                }
                b
            };

            let tabs_row = ui_row(if single_col { 0.0 } else { 6.0 })
                .items_center()
                .child(mk_utab(0, "dev-tab-bots", "devTabBots", bot_cnt))
                .child(mk_utab(
                    1,
                    "dev-tab-slash",
                    "devTabSlashCommands",
                    slash_cnt,
                ));

            let bg_pri_var = if store.developer_docs_open.get() || store.overlay.get().is_some() {
                V::Secondary
            } else {
                V::Primary
            };
            let toolbar = if single_col {
                view()
                    .w_full()
                    .bg(P::surface())
                    .rounded(px(R::MD))
                    .border_1()
                    .border_color(P::line())
                    .overflow_hidden()
                    .child(tabs_row.w_full())
            } else {
                let cta = if tab == 0 {
                    oarchat_button(
                        "dev-create-bot-btn",
                        store.t("devCreateBotBtn"),
                        bg_pri_var,
                        p,
                        move || open_create_bot_dialog(store),
                    )
                } else {
                    oarchat_button(
                        "dev-create-slash-btn",
                        store.t("devCreateSlashBtn"),
                        bg_pri_var,
                        p,
                        move || open_create_slash_dialog(store),
                    )
                };
                ui_row(if is_compact { 8.0 } else { 12.0 })
                    .w_full()
                    .border_b_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .child(tabs_row)
                    .child(view().flex_shrink_0().pb(px(6.0)).child(cta))
            };

            let mut col = ui_col(14.0).w_full().child(toolbar);

            if tab == 0 {
                let bots = store.workspace_bots.get();
                let loading = store.workspace_bots_loading.get();
                let err = store.workspace_bots_error.get();

                if let Some(err_msg) = err {
                    col = col.child(render_error_state(
                        store,
                        "dev-bots-retry-btn",
                        err_msg,
                        p,
                        move || integrations_api::load_workspace_bots(store),
                    ));
                } else if loading && bots.is_empty() {
                    col = col.child(render_loading_state(store));
                } else if bots.is_empty() {
                    let mut empty_card = ui_col(8.0)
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
                            store.tr("devBotEmptyTitle"),
                            T::SUBHEAD,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        ))
                        .child(
                            text(store.tr("devBotEmptySub"))
                                .text_size(px(T::CAPTION))
                                .line_height(px(18.0))
                                .text_color(P::ink3()),
                        );
                    if single_col {
                        empty_card = empty_card.child(oarchat_button(
                            "dev-create-bot-btn",
                            store.t("devCreateBotBtn"),
                            bg_pri_var,
                            p,
                            move || open_create_bot_dialog(store),
                        ));
                    }
                    col = col.child(empty_card);
                } else {
                    for b in bots {
                        col = col.child(render_bot_card(store, b, p, is_compact));
                    }
                }

                // Single-layer compact REST API Quickstart card (zero box-in-box!)
                let curl_tab = store.developer_curl_tab.get();
                let snippet = bot_curl_snippet(store, curl_tab);
                let snippet_cp = snippet.clone();
                let ep_badge = if curl_tab == 1 {
                    "POST /v1/bot/files"
                } else {
                    "POST /v1/bot/messages"
                };
                let mk_ctab = |idx: u8, key: &'static str| {
                    let act = curl_tab == idx;
                    let mut b = ui_pressable(&format!("dev-curl-tab-{idx}"), move || {
                        store.developer_curl_tab.set(idx);
                    })
                    .relative()
                    .min_h(px(if touch { 44.0 } else { 34.0 }))
                    .px(px(10.0))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        store.tr(key),
                        12.0,
                        if act {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        if act { P::ink() } else { P::ink3() },
                    ));
                    if act {
                        b = b.child(
                            view()
                                .absolute()
                                .left(px(6.0))
                                .right(px(6.0))
                                .bottom(px(0.0))
                                .h(px(2.0))
                                .rounded(px(2.0))
                                .bg(P::brand_surface()),
                        );
                    }
                    b
                };

                let curl_card = ui_col(0.0)
                    .test_id("dev-bot-curl-box")
                    .w_full()
                    .rounded(px(R::LG))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .overflow_hidden()
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .px(px(12.0))
                            .bg(P::sheet_bg())
                            .border_b_1()
                            .border_color(P::line())
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .child(
                                ui_row(2.0)
                                    .flex_wrap()
                                    .child(mk_ctab(0, "devBotCurlTabMessage"))
                                    .child(mk_ctab(1, "devBotCurlTabFile"))
                                    .child(mk_ctab(2, "devBotCurlTabEphemeral")),
                            )
                            .child(
                                ui_row(8.0)
                                    .py(px(5.0))
                                    .items_center()
                                    .child(
                                        view()
                                            .px(px(7.0))
                                            .py(px(2.0))
                                            .rounded(px(6.0))
                                            .bg(P::surface())
                                            .border_1()
                                            .border_color(P::line())
                                            .child(
                                                ui_txt(
                                                    ep_badge,
                                                    11.0,
                                                    FontWeight::MEDIUM,
                                                    P::ink3(),
                                                )
                                                .font_family(F::MONO),
                                            ),
                                    )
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
                            ),
                    )
                    .child(render_code_block(snippet));
                col = col.child(curl_card);
            } else {
                let cmds = store.custom_slash_commands.get();
                let loading = store.custom_slash_commands_loading.get();
                let err = store.custom_slash_commands_error.get();

                if let Some(err_msg) = err {
                    col = col.child(render_error_state(
                        store,
                        "dev-slash-retry-btn",
                        err_msg,
                        p,
                        move || integrations_api::load_custom_slash_commands(store),
                    ));
                } else if loading && cmds.is_empty() {
                    col = col.child(render_loading_state(store));
                } else if cmds.is_empty() {
                    let mut empty_card = ui_col(8.0)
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
                            store.tr("devSlashEmptyTitle"),
                            T::SUBHEAD,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        ))
                        .child(
                            text(store.tr("devSlashEmptySub"))
                                .text_size(px(T::CAPTION))
                                .line_height(px(18.0))
                                .text_color(P::ink3()),
                        );
                    if single_col {
                        empty_card = empty_card.child(oarchat_button(
                            "dev-create-slash-btn",
                            store.t("devCreateSlashBtn"),
                            bg_pri_var,
                            p,
                            move || open_create_slash_dialog(store),
                        ));
                    }
                    col = col.child(empty_card);
                } else {
                    for c in cmds {
                        col = col.child(render_slash_card(store, c, p, is_compact));
                    }
                }

                // HMAC-SHA256 verification reference card on Slash Commands tab
                let hmac_code = slash_hmac_quick_snippet();
                let hmac_cp = hmac_code.clone();
                let hmac_card = ui_col(0.0)
                    .test_id("dev-slash-hmac-box")
                    .w_full()
                    .rounded(px(R::LG))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .overflow_hidden()
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .px(px(14.0))
                            .py(px(10.0))
                            .bg(P::sheet_bg())
                            .border_b_1()
                            .border_color(P::line())
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .child(
                                ui_row(6.0)
                                    .items_center()
                                    .child(tide_icon(I::Shield, 14.0, P::accent()))
                                    .child(ui_txt(
                                        store.tr("devSlashSignRefHeading"),
                                        12.0,
                                        FontWeight::SEMIBOLD,
                                        P::ink(),
                                    )),
                            )
                            .child(oarchat_button(
                                "dev-hmac-copy-btn",
                                store.t("nshCodeCopy"),
                                V::Secondary,
                                p,
                                move || {
                                    copy_with_toast(
                                        store,
                                        hmac_cp.clone(),
                                        store.tr("nshToastCopiedCode"),
                                    );
                                },
                            )),
                    )
                    .child(render_code_block(hmac_code));
                col = col.child(hmac_card);
            }

            // Mobile bottom Docs & AI Spec entry card (Option B Mobile — single-column settings only)
            if single_col {
                let docs_entry_card = ui_col(10.0)
                    .test_id("dev-mobile-docs-entry-card")
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(R::LG))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                ui_row(7.0)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .items_center()
                                    .child(tide_icon(I::BookOpen, 15.0, P::accent()))
                                    .child(
                                        ui_txt(
                                            store.tr("devDocsTitle"),
                                            T::SUBHEAD,
                                            FontWeight::SEMIBOLD,
                                            P::ink(),
                                        )
                                        .truncate(),
                                    ),
                            )
                            .child(
                                view()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(5.0))
                                    .bg(P::accent_soft())
                                    .child(
                                        ui_txt("llms.txt", 11.0, FontWeight::SEMIBOLD, P::accent())
                                            .font_family(F::MONO),
                                    ),
                            ),
                    )
                    .child(
                        text(store.tr("devMobileDocsCardSub"))
                            .text_size(px(T::CAPTION))
                            .line_height(px(18.0))
                            .text_color(P::ink3()),
                    )
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .child(
                                ui_pressable("dev-mobile-card-copy-ai", move || {
                                    copy_ai_spec(store, false);
                                })
                                .flex_1()
                                .min_h(px(44.0))
                                .rounded(px(R::SM))
                                .bg(P::accent_soft())
                                .border_1()
                                .border_color(P::accent_border())
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .child(tide_icon(I::Sparkles, 13.5, P::accent()))
                                .child(ui_txt(
                                    store.tr("devCopyForAiBtn"),
                                    12.0,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                )),
                            )
                            .child(
                                ui_pressable("dev-mobile-card-open-docs", move || {
                                    store.trigger_haptic(Haptic::Selection);
                                    store.developer_docs_open.set(true);
                                })
                                .flex_1()
                                .min_h(px(44.0))
                                .rounded(px(R::SM))
                                .bg(P::surface())
                                .border_1()
                                .border_color(P::line_strong())
                                .flex_row()
                                .items_center()
                                .justify_center()
                                .gap(px(5.0))
                                .child(tide_icon(I::BookOpen, 13.5, P::ink2()))
                                .child(ui_txt(
                                    store.tr("devOpenDocsBtn"),
                                    12.0,
                                    FontWeight::MEDIUM,
                                    P::ink(),
                                )),
                            ),
                    );
                col = col.child(docs_entry_card);
            }

            col
        }))
}

fn form_error_banner(err_sig: Signal<Option<String>>) -> View {
    view().w_full().child(when(
        move || err_sig.with(Option::is_some),
        move || {
            let msg = move || err_sig.get().unwrap_or_default();
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(R::SM))
                .bg(P::red_soft())
                .border_1()
                .border_color(P::danger_border())
                .child(ui_txt(msg, T::CAPTION, FontWeight::MEDIUM, P::red_text()))
        },
    ))
}

fn render_bot_channel_picker(store: ClientStore, touch: bool, prefix: &'static str) -> View {
    view().w_full().child(dynamic(move || {
        let sel_cnt = store.bot_form_channel_ids.with(Vec::len);
        let lbl = store.tr_args("devBotChannelsLabel", &[("count", &sel_cnt.to_string())]);
        let chs = non_dm_workspace_channels(store);
        let mut chips = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        for (cid, cname) in chs {
            let selected = store.bot_form_channel_ids.with(|l| l.contains(&cid));
            chips = chips.child(
                ui_pressable(&format!("{prefix}-{cid}"), move || {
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
                .bg(if selected {
                    P::accent_soft()
                } else {
                    P::surface()
                })
                .border(px(1.5))
                .border_color(if selected {
                    P::selection_border()
                } else {
                    P::line()
                })
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(tide_icon(
                    I::Hash,
                    12.0,
                    if selected { P::accent() } else { P::ink3() },
                ))
                .child(ui_txt(cname, 12.0, FontWeight::MEDIUM, P::ink())),
            );
        }
        let mut col = ui_col(6.0)
            .w_full()
            .child(ui_txt(lbl, 12.0, FontWeight::SEMIBOLD, P::ink2()))
            .child(chips);
        if sel_cnt == 0 {
            col = col.child(
                text(store.tr("devBotChannelsEmptyWarning"))
                    .text_size(px(11.0))
                    .line_height(px(16.0))
                    .text_color(P::ink3()),
            );
        }
        col
    }))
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
            .child(ui_txt(sc, 11.0, FontWeight::MEDIUM, P::ink()).font_family(F::MONO));
            row = row.child(chip);
        }
        row
    };

    let body = scroll()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .w_full()
        .max_h(px([480.0, 520.0][touch as usize]))
        .child(
            ui_col(12.0)
                .w_full()
                .child(form_error_banner(store.bot_form_error))
                .child(render_bot_avatar_picker(store, p))
                .child(
                    ui_col(4.0)
                        .w_full()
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
                .child(render_bot_channel_picker(store, touch, "bot-channel-chip")),
        );

    let submit_btn = dynamic(move || {
        let busy = store.bot_form_busy.get() || store.bot_form_avatar_uploading.get();
        let lbl = if store.bot_form_avatar_uploading.get() {
            store.t("devBotAvatarUploading")
        } else if busy {
            store.t("devCreatingLabel")
        } else {
            store.t("create")
        };
        oarchat_button("create-bot-submit", lbl, V::Primary, p, move || {
            integrations_api::create_workspace_bot(store);
        })
    });

    let footer = ui_row(8.0)
        .w_full()
        .justify_end()
        .child(oarchat_button(
            "create-bot-cancel",
            store.t("cancel"),
            V::Secondary,
            p,
            move || {
                if !store.bot_form_busy.get_untracked()
                    && !store.bot_form_avatar_uploading.get_untracked()
                {
                    batch(|| {
                        store.bot_emoji_picker_open.set(false);
                        store.bot_form_error.set(None);
                        store.overlay.set(None);
                    });
                }
            },
        ))
        .child(submit_btn);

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
    name: String,
    token: String,
    signing_secret: Option<String>,
    p: ViewportProfile,
) -> View {
    let tok_copied = signal(false);
    let sec_copied = signal(false);
    let tok_cp = token.clone();
    let title = store.tr_args("devBotTokenOnceForName", &[("name", &name)]);

    let mut body_col = ui_col(12.0).w_full().child(
        ui_col(6.0)
            .w_full()
            .child(ui_txt(
                store.tr("devBotTokenFieldLabel"),
                12.0,
                FontWeight::SEMIBOLD,
                P::ink2(),
            ))
            .child(
                view()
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
                            .text_size(px(12.0))
                            .line_height(px(18.0))
                            .text_color(P::ink())
                            .selectable(true),
                    ),
            ),
    );

    if let Some(sec) = signing_secret {
        let sec_cp = sec.clone();
        let sec_copy_btn = dynamic(move || {
            let copied = sec_copied.get();
            let sec_c = sec_cp.clone();
            oarchat_button(
                "bot-signing-secret-once-copy",
                if copied {
                    store.t("devCopiedState")
                } else {
                    store.t("devSlashSecretCopy")
                },
                V::Secondary,
                p,
                move || {
                    sec_copied.set(true);
                    copy_with_toast(store, sec_c.clone(), store.tr("devSlashSecretCopiedToast"));
                },
            )
        });
        body_col = body_col.child(
            ui_col(6.0)
                .w_full()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(ui_txt(
                            store.tr("devBotSigningSecretFieldLabel"),
                            12.0,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(sec_copy_btn),
                )
                .child(
                    view()
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(R::MD))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            text(sec)
                                .test_id("bot-signing-secret-once-value")
                                .font_family(F::MONO)
                                .text_size(px(12.0))
                                .line_height(px(18.0))
                                .text_color(P::ink())
                                .selectable(true),
                        ),
                ),
        );
    }

    let copy_tok_btn = dynamic(move || {
        let copied = tok_copied.get();
        let tok_c = tok_cp.clone();
        oarchat_button(
            "bot-token-once-copy",
            if copied {
                store.t("devCopiedState")
            } else {
                store.t("devBotTokenCopy")
            },
            V::Primary,
            p,
            move || {
                tok_copied.set(true);
                copy_with_toast(store, tok_c.clone(), store.tr("devBotTokenCopiedToast"));
            },
        )
    });

    let footer = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .justify_end()
        .child(oarchat_button(
            "bot-token-once-done",
            store.t("devBotTokenDone"),
            V::Secondary,
            p,
            move || store.dismiss_one_time_secret_overlay(),
        ))
        .child(copy_tok_btn);

    oarchat_dialog(
        "dialog-bot-token-once",
        &title,
        Some(store.t("devBotTokenOnceSub")),
        p,
        body_col,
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
            .child(ui_txt(sc, 11.0, FontWeight::MEDIUM, P::ink()).font_family(F::MONO));
            row = row.child(chip);
        }
        row
    };

    let body = scroll()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .w_full()
        .max_h(px([480.0, 520.0][touch as usize]))
        .child(
            ui_col(12.0)
                .w_full()
                .child(form_error_banner(store.bot_form_error))
                .child(render_bot_avatar_picker(store, p))
                .child(
                    ui_col(4.0)
                        .w_full()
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
                .child(render_bot_channel_picker(
                    store,
                    touch,
                    "edit-bot-channel-chip",
                )),
        );

    let submit_btn = dynamic(move || {
        let busy = store.bot_form_busy.get() || store.bot_form_avatar_uploading.get();
        let lbl = if store.bot_form_avatar_uploading.get() {
            store.t("devBotAvatarUploading")
        } else if busy {
            store.t("devSavingLabel")
        } else {
            store.t("save")
        };
        oarchat_button("edit-bot-submit", lbl, V::Primary, p, move || {
            integrations_api::update_workspace_bot(store, bot_id);
        })
    });

    let footer = ui_row(8.0)
        .w_full()
        .justify_end()
        .child(oarchat_button(
            "edit-bot-cancel",
            store.t("cancel"),
            V::Secondary,
            p,
            move || {
                if !store.bot_form_busy.get_untracked()
                    && !store.bot_form_avatar_uploading.get_untracked()
                {
                    batch(|| {
                        store.bot_emoji_picker_open.set(false);
                        store.bot_form_error.set(None);
                        store.overlay.set(None);
                    });
                }
            },
        ))
        .child(submit_btn);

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

    let body = scroll()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .w_full()
        .max_h(px(420.0))
        .child(
            ui_col(10.0)
                .w_full()
                .child(form_error_banner(store.slash_form_error))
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
                .child(eph_row),
        );

    let submit_btn = dynamic(move || {
        let busy = store.slash_form_busy.get();
        let lbl = if busy {
            store.t("devCreatingLabel")
        } else {
            store.t("create")
        };
        oarchat_button("create-slash-submit", lbl, V::Primary, p, move || {
            integrations_api::create_custom_slash_command(store);
        })
    });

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
                    store.slash_form_error.set(None);
                    store.overlay.set(None);
                }
            },
        ))
        .child(submit_btn);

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
    let body = scroll()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .w_full()
        .max_h(px(420.0))
        .child(
            ui_col(10.0)
                .w_full()
                .child(form_error_banner(store.slash_form_error))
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
                .child(enabled_row),
        );

    let submit_btn = dynamic(move || {
        let busy = store.slash_form_busy.get();
        let lbl = if busy {
            store.t("devSavingLabel")
        } else {
            store.t("save")
        };
        oarchat_button("edit-slash-submit", lbl, V::Primary, p, move || {
            integrations_api::update_custom_slash_command(store, command_id);
        })
    });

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
                    store.slash_form_error.set(None);
                    store.overlay.set(None);
                }
            },
        ))
        .child(submit_btn);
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
    command: String,
    secret: String,
    p: ViewportProfile,
) -> View {
    let copied = signal(false);
    let sec_cp = secret.clone();
    let title = store.tr_args("devSlashSecretOnceForCmd", &[("command", &command)]);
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
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(P::ink())
                .selectable(true),
        );
    let copy_btn = dynamic(move || {
        let done = copied.get();
        let sec_c = sec_cp.clone();
        oarchat_button(
            "slash-secret-once-copy",
            if done {
                store.t("devCopiedState")
            } else {
                store.t("devSlashSecretCopy")
            },
            V::Primary,
            p,
            move || {
                copied.set(true);
                copy_with_toast(store, sec_c.clone(), store.tr("devSlashSecretCopiedToast"));
            },
        )
    });
    let footer = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .justify_end()
        .child(oarchat_button(
            "slash-secret-once-done",
            store.t("done"),
            V::Secondary,
            p,
            move || store.dismiss_one_time_secret_overlay(),
        ))
        .child(copy_btn);
    oarchat_dialog(
        "dialog-slash-secret-once",
        &title,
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

#[cfg(test)]
mod snippet_tests {
    use super::format_multi_lang_code_snippet;

    #[test]
    fn multi_lang_snippets_preserve_indentation() {
        let py = format_multi_lang_code_snippet("https://api.example.com", "ch-123", 1);
        assert!(
            py.contains("def verify_sig(secret: str, ts: str, raw_body: bytes, sig: str) -> bool:\n    mac = hmac.new("),
            "Python function body must retain 4-space indentation:\n{py}"
        );
        assert!(
            py.contains("\n    return hmac.compare_digest("),
            "Python return statement must retain 4-space indentation:\n{py}"
        );
        assert!(
            py.contains("requests.post(\n    \"https://api.example.com/v1/bot/messages\","),
            "Python call arguments must retain indentation:\n{py}"
        );

        let ts = format_multi_lang_code_snippet("https://api.example.com", "ch-123", 2);
        assert!(
            ts.contains("export function verifySig(secret: string, ts: string, rawBody: Buffer, sig: string) {\n  const hex = crypto.createHmac("),
            "TypeScript function body must retain 2-space indentation:\n{ts}"
        );

        let rs = format_multi_lang_code_snippet("https://api.example.com", "ch-123", 3);
        assert!(
            rs.contains("pub fn verify_oarchat_signature(secret: &str, ts: i64, raw_body: &[u8], sig: &str) -> bool {\n    let mut mac = "),
            "Rust function body must retain 4-space indentation:\n{rs}"
        );
    }

    #[test]
    fn typescript_snippet_checks_buffer_lengths_before_timing_safe_equal() {
        let ts = format_multi_lang_code_snippet("https://api.example.com", "ch-123", 2);
        let len_pos = ts
            .find("expectedBuf.length === actualBuf.length")
            .expect("TypeScript verifySig must compare expectedBuf.length === actualBuf.length");
        let eq_pos = ts
            .find("crypto.timingSafeEqual(expectedBuf, actualBuf)")
            .expect(
                "TypeScript verifySig must call crypto.timingSafeEqual(expectedBuf, actualBuf)",
            );
        assert!(
            len_pos < eq_pos,
            "length guard must precede crypto.timingSafeEqual to avoid RangeError:\n{ts}"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bot_avatar_tile_does_not_subscribe_outer_dynamic_to_avatar_cache_eviction() {
        use nsh_core::prelude::*;
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use uuid::Uuid;

        static OUTER_BUILDS: AtomicUsize = AtomicUsize::new(0);

        #[component]
        fn BotAvatarTileCacheIsolationFixture() -> impl IntoElement {
            let store = crate::state::ClientStore::init_with_fixture(Some("chat_light"));
            let fid = Uuid::from_u128(0xB07A_AA01);
            let step = signal(0u32);
            let outer_trigger = signal(0u32);
            let tile = dynamic(move || {
                let _ = outer_trigger.get();
                OUTER_BUILDS.fetch_add(1, Ordering::SeqCst);
                super::render_bot_avatar_tile(store, Some(fid), None, 36.0, 8.0, true, false, false)
            });
            let btn = view()
                .test_id("trigger-avatar-cache-churn")
                .w(px(40.0))
                .h(px(40.0))
                .on_press(move |_: &()| {
                    store.insert_resolved_avatar_url_with_bytes(
                        fid,
                        SharedString::from("https://example.test/bot-avatar-v1.png"),
                        128,
                    );
                    store.evict_resolved_avatar_url(fid);
                    store.insert_resolved_avatar_url_with_bytes(
                        fid,
                        SharedString::from("https://example.test/bot-avatar-v2.png"),
                        128,
                    );
                    step.set(1);
                });
            let status = text(move || {
                format!(
                    "bot-avatar-step={} outer={}",
                    step.get(),
                    OUTER_BUILDS.load(Ordering::SeqCst)
                )
            });
            view().flex_col().child(tile).child(btn).child(status)
        }

        let _guard = crate::tests::GLOBAL_SESSION_STORAGE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        OUTER_BUILDS.store(0, Ordering::SeqCst);
        let mut cfg = EngineConfig::new(windowed_root::<BotAvatarTileCacheIsolationFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start BotAvatarTileCacheIsolationFixture");
        app.wait_for("bot-avatar-step=0 outer=1")
            .expect("outer dynamic should build exactly once on mount");
        app.press("id:trigger-avatar-cache-churn")
            .expect("trigger avatar cache insert/evict/reinsert");
        app.wait_for("bot-avatar-step=1 outer=1")
            .expect("avatar cache eviction must NOT rebuild the outer dynamic around render_bot_avatar_tile");
        assert_eq!(OUTER_BUILDS.load(Ordering::SeqCst), 1);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn bot_avatar_picker_guards_controls_and_aborts_upload_on_clear_or_emoji_pick() {
        use nsh_core::prelude::*;
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn BotAvatarUploadGuardFixture() -> impl IntoElement {
            let store = crate::state::ClientStore::init_with_fixture(Some("chat_light"));
            let vp = oarchat_ui::ViewportProfile {
                width: 720.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            };
            store.viewport.set(vp);
            store.bot_form_emoji.set("🤖".to_string());
            store.bot_form_avatar_uploading.set(true);

            let set_uploading_btn = view()
                .test_id("test-set-uploading-true")
                .w(px(20.0))
                .h(px(20.0))
                .on_press(move |_: &()| {
                    store.bot_form_avatar_uploading.set(true);
                });
            let status = text(move || {
                format!(
                    "bot-guard uploading={} picker={} emoji={} seq={}",
                    store.bot_form_avatar_uploading.get(),
                    store.bot_emoji_picker_open.get(),
                    store.bot_form_emoji.get(),
                    store.current_bot_form_avatar_upload_seq(),
                )
            });

            view()
                .flex_col()
                .size_full()
                .child(super::render_bot_avatar_picker(store, vp))
                .child(set_uploading_btn)
                .child(status)
        }

        let _guard = crate::tests::GLOBAL_SESSION_STORAGE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = EngineConfig::new(windowed_root::<BotAvatarUploadGuardFixture>());
        cfg.viewport = Size::new(Points(720.0), Points(600.0));
        let mut app = Headless::start(cfg).expect("start BotAvatarUploadGuardFixture");
        app.wait_for("bot-guard uploading=true picker=false emoji=🤖 seq=0")
            .expect("initial uploading state mounted");

        // Clicking preview or emoji toggle while uploading must NOT open emoji picker.
        app.press("id:bot-avatar-preview")
            .expect("press bot-avatar-preview while uploading");
        app.press("id:bot-avatar-emoji-toggle")
            .expect("press bot-avatar-emoji-toggle while uploading");
        app.wait_for("bot-guard uploading=true picker=false emoji=🤖 seq=0")
            .expect("preview and emoji toggle must ignore clicks while uploading");

        // Clicking clear while uploading must bump upload seq, cancel uploading flag, and clear avatar.
        app.press("id:bot-avatar-clear-btn")
            .expect("press bot-avatar-clear-btn while uploading");
        app.wait_for("bot-guard uploading=false picker=false emoji= seq=1")
            .expect("clear button must bump upload seq and clear uploading state");

        // Now open picker, simulate upload restarting while picker is open, then pick an emoji:
        // picking an emoji must bump upload seq, cancel uploading flag, and apply the emoji.
        app.press("id:bot-avatar-emoji-toggle")
            .expect("open emoji picker when idle");
        app.wait_for("id:bot-emoji-opt-0")
            .expect("emoji picker opened");
        app.press("id:test-set-uploading-true")
            .expect("simulate upload starting");
        app.wait_for("bot-guard uploading=true picker=true emoji= seq=1")
            .expect("uploading=true while picker open");
        app.press("id:bot-emoji-opt-0")
            .expect("pick emoji while uploading");
        app.wait_for("bot-guard uploading=false picker=false emoji=🤖 seq=2")
            .expect("picking emoji must bump upload seq and clear uploading state");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn developer_section_narrow_desktop_keeps_create_cta_and_omits_mobile_docs_card() {
        use nsh_core::prelude::*;
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn DevNarrowDesktopFixture() -> impl IntoElement {
            let store = crate::state::ClientStore::init_with_fixture(Some("chat_light"));
            let vp = oarchat_ui::ViewportProfile {
                width: 600.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            };
            store.viewport.set(vp);
            store
                .workspace_bots
                .set(vec![oarchat_protocol::WorkspaceBotDto {
                    id: uuid::Uuid::new_v4(),
                    workspace_id: store.active_workspace_id.get_untracked(),
                    name: "Deploy Bot".to_string(),
                    icon_emoji: Some("🤖".to_string()),
                    avatar_file_id: None,
                    description: "CI helper".to_string(),
                    token_prefix: "ocb_1234".to_string(),
                    channel_ids: Vec::new(),
                    scopes: vec!["chat:write".to_string()],
                    enabled: true,
                    has_signing_secret: false,
                    last_used_at: None,
                    created_at: chrono::Utc::now(),
                }]);
            store.developer_tab.set(0);
            super::developer_section(store)
        }

        let _guard = crate::tests::GLOBAL_SESSION_STORAGE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = EngineConfig::new(windowed_root::<DevNarrowDesktopFixture>());
        cfg.viewport = Size::new(Points(600.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start DevNarrowDesktopFixture");
        app.wait_for("id:dev-create-bot-btn")
            .expect("narrow non-single-column desktop (600pt) must keep toolbar create CTA");
        assert!(
            app.screen()
                .layout("id:dev-mobile-docs-entry-card")
                .expect("query dev-mobile-docs-entry-card")
                .is_none(),
            "narrow non-single-column desktop (600pt) must NOT render mobile docs entry card"
        );
    }
}
