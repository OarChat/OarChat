use crate::db::{
    channel_display_name_sql, channel_member_cleared_before_seq, lock_channel_membership_access,
    lock_channel_membership_access_with_kind,
};
use crate::error::{ApiError, ApiResult};
use crate::models::{
    LaterItemDto, MarkAllThreadsReadResponse, MentionDto, MessageDto, MessagePageDto,
    PinnedMessageDto, ReactionDto, ReactionResponse, SavedItemDto, SearchResponse,
    ThreadReadCursorDto, ThreadReadReceiptDto, ThreadSummaryDto, refresh_message_search_text,
};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction, postgres::PgRow};
use std::collections::{BTreeMap, HashMap, HashSet};
use uuid::Uuid;

#[cfg(test)]
const MESSAGE_SELECT_COLS: &str = "m.id, m.channel_id, m.parent_id, m.sender_id, COALESCE(NULLIF(m.body ->> 'sender_name', ''), u.display_name) AS sender_name, m.seq, m.body, m.client_msg_id, m.created_at, m.edited_at, (SELECT count(*) FROM messages child WHERE child.parent_id = m.id AND child.deleted_at IS NULL) AS reply_count";
const MESSAGE_SELECT_COLS_WM_AWARE: &str = "m.id, m.channel_id, m.parent_id, m.sender_id, COALESCE(NULLIF(m.body ->> 'sender_name', ''), u.display_name) AS sender_name, m.seq, m.body, m.client_msg_id, m.created_at, m.edited_at, (SELECT count(*) FROM messages child WHERE child.parent_id = m.id AND child.deleted_at IS NULL AND (wm.role <> 'guest' OR COALESCE((child.body ->> 'internal_only')::boolean, false) = false) AND (child.body ->> 'only_visible_to_user_id' IS NULL OR child.body ->> 'only_visible_to_user_id' = wm.user_id::text)) AS reply_count";
const MESSAGE_SELECT_FROM: &str = "FROM messages m JOIN users u ON u.id = m.sender_id ";
const MESSAGE_SELECT: &str = "SELECT m.id, m.channel_id, m.parent_id, m.sender_id, COALESCE(NULLIF(m.body ->> 'sender_name', ''), u.display_name) AS sender_name, m.seq, m.body, m.client_msg_id, m.created_at, m.edited_at, (SELECT count(*) FROM messages child WHERE child.parent_id = m.id AND child.deleted_at IS NULL) AS reply_count FROM messages m JOIN users u ON u.id = m.sender_id ";

#[cfg(test)]
fn message_select_with_extra(extra_select: &str) -> String {
    let extra = extra_select.trim();
    if extra.is_empty() {
        MESSAGE_SELECT.to_string()
    } else {
        format!("SELECT {MESSAGE_SELECT_COLS}, {extra} {MESSAGE_SELECT_FROM}")
    }
}

fn message_select_wm_aware(extra_select: &str) -> String {
    let extra = extra_select.trim();
    if extra.is_empty() {
        format!("SELECT {MESSAGE_SELECT_COLS_WM_AWARE} {MESSAGE_SELECT_FROM}")
    } else {
        format!("SELECT {MESSAGE_SELECT_COLS_WM_AWARE}, {extra} {MESSAGE_SELECT_FROM}")
    }
}

fn message_select_for_channel_viewer(is_guest: bool, user_id_param: &str) -> String {
    let guest_child = if is_guest {
        " AND COALESCE((child.body ->> 'internal_only')::boolean, false) = false"
    } else {
        ""
    };
    format!(
        "SELECT m.id, m.channel_id, m.parent_id, m.sender_id, COALESCE(NULLIF(m.body ->> 'sender_name', ''), u.display_name) AS sender_name, m.seq, m.body, m.client_msg_id, m.created_at, m.edited_at, (SELECT count(*) FROM messages child WHERE child.parent_id = m.id AND child.deleted_at IS NULL{guest_child} AND (child.body ->> 'only_visible_to_user_id' IS NULL OR child.body ->> 'only_visible_to_user_id' = {user_id_param}::text)) AS reply_count {MESSAGE_SELECT_FROM}"
    )
}

const THREAD_ALIVE_CLAUSE: &str = "(m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages parent_msg WHERE parent_msg.id = m.parent_id AND parent_msg.deleted_at IS NULL))";
const GUEST_INTERNAL_NOTE_CLAUSE: &str = "(wm.role <> 'guest' OR COALESCE((m.body ->> 'internal_only')::boolean, false) = false) AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = wm.user_id::text)";
const PM_GUEST_INTERNAL_NOTE_CLAUSE: &str = "(wm.role <> 'guest' OR COALESCE((pm.body ->> 'internal_only')::boolean, false) = false) AND (pm.body ->> 'only_visible_to_user_id' IS NULL OR pm.body ->> 'only_visible_to_user_id' = wm.user_id::text)";

/// Strips server-only secrets/metadata (`callback_url`, `_pending_claim`, `_card_signing_source`)
/// from a message `body` JSONB before returning it over HTTP, WebSocket, or exports.
pub fn sanitize_message_body_for_client(body: &mut Value) {
    if let Some(root) = body.as_object_mut() {
        root.remove("_card_signing_source");
        if let Some(card) = root.get_mut("card").and_then(Value::as_object_mut) {
            card.remove("callback_url");
            card.remove("_pending_claim");
        }
    }
}

/// Returns a sanitized copy of a message `body` JSONB safe for client delivery.
pub fn sanitized_message_body_for_client(body: &Value) -> Value {
    let mut cleaned = body.clone();
    sanitize_message_body_for_client(&mut cleaned);
    cleaned
}

async fn append_restricted_visibility_suppressions_tx(
    tx: &mut Transaction<'_, Postgres>,
    channel_id: Uuid,
    workspace_id: Uuid,
    body: &Value,
    suppressed_user_ids: &mut Vec<Uuid>,
) -> ApiResult<()> {
    let is_internal_only = body
        .get("internal_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if is_internal_only {
        let guest_ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT cm.user_id
             FROM channel_members cm
             JOIN memberships wm ON wm.workspace_id = $2 AND wm.user_id = cm.user_id
             WHERE cm.channel_id = $1 AND wm.role = 'guest'",
        )
        .bind(channel_id)
        .bind(workspace_id)
        .fetch_all(&mut **tx)
        .await?;
        for gid in guest_ids {
            if !suppressed_user_ids.contains(&gid) {
                suppressed_user_ids.push(gid);
            }
        }
    }
    if let Some(only_uid) = body
        .get("only_visible_to_user_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok())
    {
        let others: Vec<Uuid> = sqlx::query_scalar(
            "SELECT user_id FROM channel_members WHERE channel_id = $1 AND user_id <> $2",
        )
        .bind(channel_id)
        .bind(only_uid)
        .fetch_all(&mut **tx)
        .await?;
        for oid in others {
            if !suppressed_user_ids.contains(&oid) {
                suppressed_user_ids.push(oid);
            }
        }
    }
    Ok(())
}

/// Canonical SQL predicate enforcing that a message `m` (and, if it is a thread
/// reply, its parent root message) is alive and strictly newer than the user's
/// per-channel `cleared_before_seq` watermark expression `watermark_expr`.
fn visible_thread_clause(alias: &str, watermark_expr: &str) -> String {
    format!(
        "{alias}.deleted_at IS NULL AND {alias}.seq > {watermark_expr} AND ({alias}.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm_vis WHERE pm_vis.id = {alias}.parent_id AND pm_vis.deleted_at IS NULL AND pm_vis.seq > {watermark_expr}))"
    )
}

fn visible_thread_clause_wm_aware(alias: &str, watermark_expr: &str) -> String {
    format!(
        "{alias}.deleted_at IS NULL AND {alias}.seq > {watermark_expr} AND ({alias}.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm_vis WHERE pm_vis.id = {alias}.parent_id AND pm_vis.deleted_at IS NULL AND pm_vis.seq > {watermark_expr} AND (wm.role <> 'guest' OR COALESCE((pm_vis.body ->> 'internal_only')::boolean, false) = false) AND (pm_vis.body ->> 'only_visible_to_user_id' IS NULL OR pm_vis.body ->> 'only_visible_to_user_id' = wm.user_id::text)))"
    )
}

async fn hydrate_broadcast_message_fields_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    message_id: Uuid,
) -> ApiResult<(Vec<ReactionDto>, Vec<Uuid>, bool)> {
    let reaction_rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT emoji, COUNT(*)::bigint FROM reactions WHERE message_id = $1 GROUP BY emoji ORDER BY emoji ASC",
    )
    .bind(message_id)
    .fetch_all(&mut **tx)
    .await?;
    let reactions = reaction_rows
        .into_iter()
        .map(|(emoji, count)| ReactionDto {
            emoji,
            count,
            mine: false,
        })
        .collect();
    let mentions: Vec<Uuid> =
        sqlx::query_scalar("SELECT user_id FROM mentions WHERE message_id = $1")
            .bind(message_id)
            .fetch_all(&mut **tx)
            .await?;
    let pinned: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pinned_messages WHERE message_id = $1)")
            .bind(message_id)
            .fetch_one(&mut **tx)
            .await?;
    Ok((reactions, mentions, pinned))
}

macro_rules! fns {
    ($($v:vis fn $n:ident($($a:ident : $t:ty),* $(,)?) -> $r:ty => $b:expr;)+) => {
        $($v fn $n($($a: $t),*) -> $r { $b })+
    };
}

fns! {
    fn take_explicit_mention_all(body: &mut Value) -> Option<bool> => body.as_object_mut()?.remove("mention_all")?.as_bool();
    fn vis_all(vis: &[bool], s: usize, len: usize) -> bool => vis.get(s..s + len).is_some_and(|sp| sp.iter().all(|&v| v));
    fn valid_at(t: &str, vis: &[bool], i: usize) -> bool => vis[i] && !t[..i].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.'));
    fn valid_name(rest: &str, n: &str, vis: &[bool], i: usize) -> bool => rest.strip_prefix(n).is_some_and(|a| vis_all(vis, i, 1 + n.len()) && !a.chars().next().is_some_and(is_mention_word_after));
    fn is_mention_word_after(ch: char) -> bool => ch.is_ascii_alphanumeric() || ch == '_' || ('\u{4E00}'..='\u{9FFF}').contains(&ch);
    fn text_has_visible_broadcast_token(text: &str) -> bool => text_has_visible_broadcast_outside_names(text, &[]);
    fn broadcast_mention_len(r: &str) -> Option<usize> => ["所有人", "all", "everyone"].into_iter().find_map(|t| (r.len() >= t.len() && r.is_char_boundary(t.len()) && r[..t.len()].eq_ignore_ascii_case(t) && !r[t.len()..].chars().next().is_some_and(is_mention_word_after)).then_some(t.len()));
    fn count_visible_mentions(t: &str, n: &str) -> usize => if n.is_empty() || !t.contains('@') { 0 } else {
        let vis = markdown_visible_bytes(t);
        t.char_indices().filter(|&(i, c)| c == '@' && valid_at(t, &vis, i) && valid_name(&t[i + 1..], n, &vis, i)).count()
    };
}

fn take_explicit_mention_ids(body: &mut Value) -> (bool, Vec<Uuid>) {
    let Some(raw) = body
        .as_object_mut()
        .and_then(|o| o.remove("mention_user_ids"))
    else {
        return (false, Vec::new());
    };
    let mut ids = Vec::new();
    if let Some(arr) = raw.as_array() {
        for s in arr.iter().take(50).filter_map(Value::as_str) {
            if let Ok(id) = Uuid::parse_str(s)
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
    }
    (true, ids)
}

fn mask_bare_urls(slice: &str, vis: &mut [bool]) {
    let (bs, mut i) = (slice.as_bytes(), 0usize);
    while i < slice.len() {
        let pfx = bs[i..].starts_with(b"https://")
            || bs[i..].starts_with(b"http://")
            || bs[i..].starts_with(b"www.");
        if !pfx || (i > 0 && bs[i - 1].is_ascii_alphanumeric()) {
            i += 1;
            continue;
        }
        let (mut end, mut par) = (i, 0usize);
        for ch in slice[i..].chars() {
            if ch.is_whitespace()
                || "<>\"']，。；：！？）】》".contains(ch)
                || (ch == ')' && par == 0)
            {
                break;
            }
            par = par + usize::from(ch == '(') - usize::from(ch == ')');
            end += ch.len_utf8();
        }
        vis[i..end].fill(false);
        i = end;
    }
}

pub(crate) fn markdown_visible_bytes(text: &str) -> Vec<bool> {
    use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
    let (bs, mut vis) = (text.as_bytes(), vec![false; text.len()]);
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let (mut cd, mut ld, mut id) = (0usize, 0usize, 0usize);
    for (ev, r) in Parser::new_ext(text, opts).into_offset_iter() {
        match ev {
            Event::Start(Tag::CodeBlock(_)) => cd += 1,
            Event::End(TagEnd::CodeBlock) => cd = cd.saturating_sub(1),
            Event::Start(Tag::Link {
                link_type: LinkType::Autolink | LinkType::Email,
                ..
            }) => ld += 1,
            Event::End(TagEnd::Link) => ld = ld.saturating_sub(1),
            Event::Start(Tag::Image { .. }) => id += 1,
            Event::End(TagEnd::Image) => id = id.saturating_sub(1),
            Event::Text(_) if (cd | ld | id) == 0 && r.start < r.end && r.end <= bs.len() => {
                vis[r.clone()].fill(true);
                if bs[r.start] == b'@'
                    && r.start > 0
                    && bs[r.start - 1] == b'\\'
                    && !vis[r.start - 1]
                {
                    vis[r.start] = false;
                }
            }
            _ => {}
        }
    }
    let mut s = 0usize;
    while s < vis.len() {
        if !vis[s] {
            s += 1;
        } else {
            let e = s + vis[s..].iter().take_while(|&&v| v).count();
            if let Some(sl) = text.get(s..e) {
                mask_bare_urls(sl, &mut vis[s..e]);
            }
            s = e;
        }
    }
    vis
}

fn text_has_visible_broadcast_outside_names(text: &str, longer: &[&str]) -> bool {
    if !text.contains('@') {
        return false;
    }
    let vis = markdown_visible_bytes(text);
    for (i, c) in text.char_indices() {
        if c == '@'
            && valid_at(text, &vis, i)
            && let Some(bl) = broadcast_mention_len(&text[i + 1..])
            && vis_all(&vis, i, 1 + bl)
            && !longer
                .iter()
                .any(|&n| n.len() > bl && valid_name(&text[i + 1..], n, &vis, i))
        {
            return true;
        }
    }
    false
}

fn retain_surviving_explicit_ids(
    explicit: &[Uuid],
    names: &HashMap<Uuid, String>,
    prev: &str,
    next: &str,
) -> Vec<Uuid> {
    if explicit.is_empty() || !next.contains('@') {
        return Vec::new();
    }
    let kb = text_has_visible_broadcast_token(prev) && text_has_visible_broadcast_token(next);
    let (mut totals, mut seen) = (HashMap::<&str, usize>::new(), HashSet::new());
    for &id in explicit {
        if seen.insert(id)
            && let Some(n) = names.get(&id)
        {
            *totals.entry(n.as_str()).or_default() += 1;
        }
    }
    let mut bgt: HashMap<&str, usize> = totals
        .into_iter()
        .map(|(n, tot)| {
            let surp = if kb {
                tot.saturating_sub(count_visible_mentions(prev, n))
            } else {
                0
            };
            (
                n,
                tot.min(count_visible_mentions(next, n).saturating_add(surp)),
            )
        })
        .collect();
    let (mut kept, mut out) = (HashSet::new(), Vec::new());
    for &id in explicit {
        if kept.insert(id) {
            match names.get(&id) {
                Some(n) => {
                    if let Some(b) = bgt.get_mut(n.as_str()).filter(|b| **b > 0) {
                        *b -= 1;
                        out.push(id);
                    }
                }
                None if kb => out.push(id),
                None => {}
            }
        }
    }
    out
}

#[derive(Debug, Default, PartialEq, Eq)]
struct MentionResolution {
    all: Vec<Uuid>,
    direct: Vec<Uuid>,
    had_broadcast: bool,
}

#[cfg(test)]
fn resolve_mentions_from_members(
    channel_kind: &str,
    total_member_count: usize,
    members: &[(Uuid, String)],
    text: &str,
    explicit_ids: &[Uuid],
    explicit_broadcast: bool,
    broadcast_exclude_sender: Option<Uuid>,
) -> MentionResolution {
    resolve_mentions_from_members_with_departed(
        channel_kind,
        total_member_count,
        members,
        &[],
        text,
        explicit_ids,
        explicit_broadcast,
        broadcast_exclude_sender,
    )
}

#[allow(clippy::too_many_arguments)]
fn resolve_mentions_from_members_with_departed(
    channel_kind: &str,
    total_member_count: usize,
    members: &[(Uuid, String)],
    departed_explicit: &[(Uuid, String)],
    text: &str,
    explicit_ids: &[Uuid],
    explicit_broadcast: bool,
    broadcast_exclude_sender: Option<Uuid>,
) -> MentionResolution {
    let mut members_by_name: HashMap<&str, Vec<Uuid>> = HashMap::new();
    let mut active_members: HashSet<Uuid> = HashSet::new();
    let mut active_member_ids: Vec<Uuid> = Vec::with_capacity(members.len());
    for (user_id, display_name) in members {
        if active_members.insert(*user_id) {
            active_member_ids.push(*user_id);
        }
        members_by_name
            .entry(display_name.as_str())
            .or_default()
            .push(*user_id);
    }
    let explicit_set: HashSet<Uuid> = explicit_ids.iter().copied().collect();
    let mut departed_by_name: HashMap<&str, Vec<Uuid>> = HashMap::new();
    for (user_id, display_name) in departed_explicit {
        if active_members.contains(user_id) || !explicit_set.contains(user_id) {
            continue;
        }
        let entry = departed_by_name.entry(display_name.as_str()).or_default();
        if !entry.contains(user_id) {
            entry.push(*user_id);
        }
    }
    let supports_broadcast = channel_kind != "direct" || total_member_count >= 3;
    let mut unique_names_set: HashSet<&str> = members_by_name.keys().copied().collect();
    unique_names_set.extend(departed_by_name.keys().copied());
    let mut unique_names: Vec<&str> = unique_names_set.into_iter().collect();
    unique_names.sort_by(|a, b| {
        b.chars()
            .count()
            .cmp(&a.chars().count())
            .then_with(|| a.cmp(b))
    });
    let valid_explicit: Vec<Uuid> = explicit_ids
        .iter()
        .copied()
        .filter(|id| active_members.contains(id))
        .collect();

    if !text.contains('@') {
        return MentionResolution::default();
    }
    let visible_bytes = markdown_visible_bytes(text);

    #[derive(Clone, Copy)]
    enum TokenAction {
        Unresolved,
        Direct(Uuid),
        Suppressed,
        Broadcast,
    }

    struct VisibleAtToken<'a> {
        matched_broadcast: Option<usize>,
        matching_names: Vec<&'a str>,
        action: TokenAction,
    }

    let mut tokens: Vec<VisibleAtToken<'_>> = Vec::new();
    for (index, character) in text.char_indices() {
        if character != '@' || !visible_bytes[index] {
            continue;
        }
        let preceded_by_word = text[..index]
            .chars()
            .next_back()
            .map(|value| value.is_ascii_alphanumeric() || value == '_' || value == '.')
            .unwrap_or(false);
        if preceded_by_word {
            continue;
        }
        let rest = &text[index + 1..];
        let matched_broadcast = if supports_broadcast {
            broadcast_mention_len(rest).filter(|&len| {
                visible_bytes
                    .get(index..index + 1 + len)
                    .is_some_and(|span| span.iter().all(|&v| v))
            })
        } else {
            None
        };
        let matching_names: Vec<&str> = unique_names
            .iter()
            .copied()
            .filter(|&name| {
                let Some(after_name) = rest.strip_prefix(name) else {
                    return false;
                };
                let all_visible = visible_bytes
                    .get(index..index + 1 + name.len())
                    .is_some_and(|span| span.iter().all(|&v| v));
                let followed_by_word = after_name
                    .chars()
                    .next()
                    .map(is_mention_word_after)
                    .unwrap_or(false);
                all_visible && !followed_by_word
            })
            .collect();
        tokens.push(VisibleAtToken {
            matched_broadcast,
            matching_names,
            action: TokenAction::Unresolved,
        });
    }

    if tokens.is_empty() {
        return MentionResolution::default();
    }

    let mut consumed_active: Vec<Uuid> = Vec::new();
    let mut consumed_departed: HashSet<Uuid> = HashSet::new();
    let mut had_broadcast = false;

    let pick_personal_action = |name: &str,
                                consumed_active: &mut Vec<Uuid>,
                                consumed_departed: &mut HashSet<Uuid>|
     -> TokenAction {
        let active_explicit_matches: Vec<Uuid> = members_by_name
            .get(name)
            .map(|candidates| {
                valid_explicit
                    .iter()
                    .copied()
                    .filter(|id| candidates.contains(id))
                    .collect()
            })
            .unwrap_or_default();
        let departed_explicit_matches =
            departed_by_name.get(name).map(Vec::as_slice).unwrap_or(&[]);

        if !active_explicit_matches.is_empty() || !departed_explicit_matches.is_empty() {
            if let Some(user_id) = active_explicit_matches
                .into_iter()
                .find(|id| !consumed_active.contains(id))
            {
                consumed_active.push(user_id);
                TokenAction::Direct(user_id)
            } else if let Some(&departed_id) = departed_explicit_matches
                .iter()
                .find(|id| !consumed_departed.contains(*id))
            {
                consumed_departed.insert(departed_id);
                TokenAction::Suppressed
            } else {
                TokenAction::Suppressed
            }
        } else if let Some(user_id) = members_by_name
            .get(name)
            .and_then(|candidates| candidates.first().copied())
        {
            if !consumed_active.contains(&user_id) {
                consumed_active.push(user_id);
            }
            TokenAction::Direct(user_id)
        } else {
            TokenAction::Suppressed
        }
    };

    let has_unconsumed_explicit_for_name =
        |name: &str, consumed_active: &[Uuid], consumed_departed: &HashSet<Uuid>| -> bool {
            let active_hit = members_by_name.get(name).is_some_and(|candidates| {
                valid_explicit
                    .iter()
                    .any(|id| candidates.contains(id) && !consumed_active.contains(id))
            });
            let departed_hit = departed_by_name
                .get(name)
                .is_some_and(|ids| ids.iter().any(|id| !consumed_departed.contains(id)));
            active_hit || departed_hit
        };
    let has_any_explicit_for_name = |name: &str| -> bool {
        let active_hit = members_by_name
            .get(name)
            .is_some_and(|candidates| valid_explicit.iter().any(|id| candidates.contains(id)));
        let departed_hit = departed_by_name
            .get(name)
            .is_some_and(|ids| !ids.is_empty());
        active_hit || departed_hit
    };

    // Pass 1: Bind visible `@name` tokens to unconsumed explicitly selected
    // members first (preferring selected shorter names like `all` over
    // unselected longer names like `all hands`, and preferring active over
    // departed targets when two selected users now share the same name).
    for token in &mut tokens {
        if let Some(explicit_name) = token.matching_names.iter().copied().find(|&name| {
            has_unconsumed_explicit_for_name(name, &consumed_active, &consumed_departed)
        }) {
            token.action =
                pick_personal_action(explicit_name, &mut consumed_active, &mut consumed_departed);
        }
    }

    // Any explicit target IDs STILL unconsumed after Pass 1 were renamed
    // (including renaming to another selected member's display name, e.g.
    // `all` -> `Avery` when `@Avery` was also mentioned) or disappeared.
    let mut unmatched_explicit: Vec<Uuid> = Vec::new();
    for &id in explicit_ids {
        if !consumed_active.contains(&id)
            && !consumed_departed.contains(&id)
            && !unmatched_explicit.contains(&id)
        {
            unmatched_explicit.push(id);
        }
    }
    let mut consumed_unmatched: HashSet<Uuid> = HashSet::new();

    // Pass 2: Bind unmatched explicit targets to unresolved NON-broadcast
    // `@<old_name>` tokens first (e.g. `@Bea` after `Bea` renamed to `Beatrice`)
    // so an unrelated renamed member never steals an explicit `@all` broadcast.
    for token in &mut tokens {
        if !matches!(token.action, TokenAction::Unresolved)
            || token.matched_broadcast.is_some()
            || !token.matching_names.is_empty()
        {
            continue;
        }
        if let Some(target_id) = unmatched_explicit
            .iter()
            .copied()
            .find(|id| !consumed_unmatched.contains(id))
        {
            consumed_unmatched.insert(target_id);
            token.action = if active_members.contains(&target_id) {
                if !consumed_active.contains(&target_id) {
                    consumed_active.push(target_id);
                }
                TokenAction::Direct(target_id)
            } else {
                TokenAction::Suppressed
            };
        }
    }
    let has_broadcast_absorbing_unmatched = unmatched_explicit
        .iter()
        .any(|id| !consumed_unmatched.contains(id));

    // Pass 3: Resolve repeated occurrences of already-consumed explicit member
    // names. Only broadcast here when `explicit_broadcast` (`mention_all: true`)
    // was explicitly requested AND either the explicit member's own name IS the
    // broadcast keyword (e.g. `@all @all`) or no other standalone broadcast
    // token exists in the message (e.g. `@all hands @all hands on deck`).
    let has_other_standalone_broadcast = tokens.iter().any(|token| {
        matches!(token.action, TokenAction::Unresolved)
            && token.matched_broadcast.is_some()
            && !token
                .matching_names
                .iter()
                .any(|&name| has_any_explicit_for_name(name))
    });
    for token in &mut tokens {
        if !matches!(token.action, TokenAction::Unresolved) {
            continue;
        }
        if let Some(explicit_name) = token
            .matching_names
            .iter()
            .copied()
            .find(|&name| has_any_explicit_for_name(name))
        {
            let can_broadcast_repeat = token.matched_broadcast.is_some_and(|broadcast_len| {
                explicit_name.len() == broadcast_len || !has_other_standalone_broadcast
            });
            if can_broadcast_repeat && explicit_broadcast {
                had_broadcast = true;
                token.action = TokenAction::Broadcast;
            } else {
                token.action = pick_personal_action(
                    explicit_name,
                    &mut consumed_active,
                    &mut consumed_departed,
                );
            }
        }
    }

    // Pass 4: Resolve remaining broadcast tokens and unselected regular mentions.
    let mut remaining_broadcasts = tokens
        .iter()
        .filter(|token| {
            matches!(token.action, TokenAction::Unresolved) && token.matched_broadcast.is_some()
        })
        .count();
    for token in &mut tokens {
        if !matches!(token.action, TokenAction::Unresolved) {
            continue;
        }
        if let Some(broadcast_len) = token.matched_broadcast {
            remaining_broadcasts = remaining_broadcasts.saturating_sub(1);
            // When the caller explicitly requested broadcast (`mention_all: true`),
            // reserve the last remaining broadcast token so a stray unmatched
            // explicit ID can never swallow an explicit broadcast.
            let must_broadcast_now =
                explicit_broadcast && !had_broadcast && remaining_broadcasts == 0;
            if !must_broadcast_now {
                let next_unmatched = unmatched_explicit
                    .iter()
                    .copied()
                    .find(|id| !consumed_unmatched.contains(id));
                if next_unmatched.is_some()
                    || (has_broadcast_absorbing_unmatched && !explicit_broadcast)
                {
                    if let Some(target_id) = next_unmatched {
                        consumed_unmatched.insert(target_id);
                        token.action = if active_members.contains(&target_id) {
                            if !consumed_active.contains(&target_id) {
                                consumed_active.push(target_id);
                            }
                            TokenAction::Direct(target_id)
                        } else {
                            TokenAction::Suppressed
                        };
                    } else {
                        token.action = TokenAction::Suppressed;
                    }
                    continue;
                }
            }

            // When broadcast was NOT explicitly requested, an unselected longer
            // display name (e.g. `@所有人测试`) takes precedence over broadcast.
            let longer_unselected = if !explicit_broadcast {
                token
                    .matching_names
                    .iter()
                    .copied()
                    .find(|&name| name.len() > broadcast_len)
            } else {
                None
            };
            if let Some(longer_name) = longer_unselected {
                token.action =
                    pick_personal_action(longer_name, &mut consumed_active, &mut consumed_departed);
                continue;
            }

            had_broadcast = true;
            token.action = TokenAction::Broadcast;
            continue;
        }

        if let Some(name) = token.matching_names.first().copied() {
            token.action = pick_personal_action(name, &mut consumed_active, &mut consumed_departed);
        }
    }

    // Emit `all` and `direct` in original left-to-right token order.
    let mut all = Vec::new();
    let mut direct = Vec::new();
    for token in tokens {
        match token.action {
            TokenAction::Direct(user_id) => {
                if !direct.contains(&user_id) {
                    direct.push(user_id);
                }
                if !all.contains(&user_id) {
                    all.push(user_id);
                }
            }
            TokenAction::Broadcast => {
                for &member_id in &active_member_ids {
                    if broadcast_exclude_sender == Some(member_id) {
                        continue;
                    }
                    if !all.contains(&member_id) {
                        all.push(member_id);
                    }
                }
            }
            TokenAction::Unresolved | TokenAction::Suppressed => {}
        }
    }

    MentionResolution {
        all,
        direct,
        had_broadcast,
    }
}

async fn mentioned_user_ids(
    tx: &mut Transaction<'_, Postgres>,
    channel_id: Uuid,
    text: &str,
    explicit_ids: &[Uuid],
    explicit_broadcast: bool,
    broadcast_exclude_sender: Option<Uuid>,
) -> ApiResult<MentionResolution> {
    let rows = sqlx::query(
        "SELECT c.kind AS channel_kind,
                (SELECT count(*) FROM channel_members cm_all WHERE cm_all.channel_id = c.id) AS total_member_count,
                u.id,
                u.display_name
         FROM channel_members cm
         JOIN channels c ON c.id = cm.channel_id
         JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id
         JOIN users u ON u.id = cm.user_id
         WHERE cm.channel_id = $1
           AND wm.deactivated_at IS NULL
           AND u.deactivated_at IS NULL
         ORDER BY u.created_at, u.id",
    )
    .bind(channel_id)
    .fetch_all(&mut **tx)
    .await?;

    let mut channel_kind = String::new();
    let mut total_member_count = 0usize;
    let mut members: Vec<(Uuid, String)> = Vec::with_capacity(rows.len());
    for row in rows {
        if channel_kind.is_empty() {
            channel_kind = row.get("channel_kind");
            total_member_count =
                usize::try_from(row.get::<i64, _>("total_member_count")).unwrap_or(0);
        }
        members.push((row.get("id"), row.get("display_name")));
    }

    let active_ids: HashSet<Uuid> = members.iter().map(|(id, _)| *id).collect();
    let missing_explicit: Vec<Uuid> = explicit_ids
        .iter()
        .copied()
        .filter(|id| !active_ids.contains(id))
        .collect();
    let departed_explicit: Vec<(Uuid, String)> = if missing_explicit.is_empty() {
        Vec::new()
    } else {
        sqlx::query(
            "SELECT u.id, u.display_name
             FROM users u
             WHERE u.id = ANY($1::uuid[])
               AND (
                   EXISTS (
                       SELECT 1 FROM memberships wm
                       JOIN channels c ON c.workspace_id = wm.workspace_id
                       WHERE c.id = $2 AND wm.user_id = u.id
                   )
                   OR EXISTS (
                       SELECT 1 FROM messages msg
                       WHERE msg.channel_id = $2 AND msg.sender_id = u.id
                   )
                   OR EXISTS (
                       SELECT 1 FROM mentions mn
                       JOIN messages msg ON msg.id = mn.message_id
                       WHERE msg.channel_id = $2 AND mn.user_id = u.id
                   )
               )",
        )
        .bind(&missing_explicit)
        .bind(channel_id)
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|row| (row.get("id"), row.get("display_name")))
        .collect()
    };

    Ok(resolve_mentions_from_members_with_departed(
        &channel_kind,
        total_member_count,
        &members,
        &departed_explicit,
        text,
        explicit_ids,
        explicit_broadcast,
        broadcast_exclude_sender,
    ))
}

fn message_search_text(body: &Value) -> &str {
    body.get("search_text")
        .or_else(|| body.get("text"))
        .and_then(Value::as_str)
        .unwrap_or_default()
}

async fn sync_mentions(
    tx: &mut Transaction<'_, Postgres>,
    channel_id: Uuid,
    message_id: Uuid,
    text: &str,
    explicit_ids: &[Uuid],
    explicit_broadcast: bool,
    broadcast_exclude_sender: Option<Uuid>,
) -> ApiResult<MentionResolution> {
    let mentions = mentioned_user_ids(
        tx,
        channel_id,
        text,
        explicit_ids,
        explicit_broadcast,
        broadcast_exclude_sender,
    )
    .await?;
    sqlx::query("DELETE FROM mentions WHERE message_id = $1")
        .bind(message_id)
        .execute(&mut **tx)
        .await?;
    if !mentions.all.is_empty() {
        let direct_flags: Vec<bool> = mentions
            .all
            .iter()
            .map(|uid| mentions.direct.contains(uid))
            .collect();
        sqlx::query(
            "INSERT INTO mentions (message_id, user_id, is_direct)
             SELECT $1, uid, is_direct
             FROM UNNEST($2::uuid[], $3::boolean[]) AS t(uid, is_direct)
             ON CONFLICT (message_id, user_id) DO UPDATE SET is_direct = EXCLUDED.is_direct",
        )
        .bind(message_id)
        .bind(&mentions.all)
        .bind(&direct_flags)
        .execute(&mut **tx)
        .await?;
    }
    Ok(mentions)
}

pub async fn list_messages(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
    before_seq: Option<i64>,
    after_seq: Option<i64>,
    limit: i64,
) -> ApiResult<MessagePageDto> {
    let cleared_before_seq = channel_member_cleared_before_seq(pool, channel_id, user_id)
        .await?
        .ok_or(ApiError::NotChannelMember)?;
    let is_guest: bool = sqlx::query_scalar(
        "SELECT COALESCE(wm.role = 'guest', false)
         FROM channels c
         JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = $2
         WHERE c.id = $1",
    )
    .bind(channel_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    .unwrap_or(false);
    let internal_clause = if is_guest {
        " AND COALESCE((m.body ->> 'internal_only')::boolean, false) = false"
    } else {
        ""
    };
    let limit = limit.clamp(1, 100);
    let fetch_limit = limit + 1;

    let (rows, has_more) = if let Some(after_seq) = after_seq {
        let floor = after_seq.max(cleared_before_seq);
        let select = message_select_for_channel_viewer(is_guest, "$4");
        let sql = format!(
            "{select} WHERE m.channel_id = $1 AND m.deleted_at IS NULL AND m.parent_id IS NULL AND m.seq > $2{internal_clause} AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = $4::text) ORDER BY m.seq ASC LIMIT $3"
        );
        let mut rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(channel_id)
            .bind(floor)
            .bind(fetch_limit)
            .bind(user_id)
            .fetch_all(pool)
            .await?;
        let has_more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        (rows, has_more)
    } else if let Some(before_seq) = before_seq {
        let select = message_select_for_channel_viewer(is_guest, "$5");
        let sql = format!(
            "{select} WHERE m.channel_id = $1 AND m.deleted_at IS NULL AND m.parent_id IS NULL AND m.seq > $2{internal_clause} AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = $5::text) AND m.seq < $3 ORDER BY m.seq DESC LIMIT $4"
        );
        let mut rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(channel_id)
            .bind(cleared_before_seq)
            .bind(before_seq)
            .bind(fetch_limit)
            .bind(user_id)
            .fetch_all(pool)
            .await?;
        let has_more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        rows.reverse();
        (rows, has_more)
    } else {
        let select = message_select_for_channel_viewer(is_guest, "$4");
        let sql = format!(
            "{select} WHERE m.channel_id = $1 AND m.deleted_at IS NULL AND m.parent_id IS NULL AND m.seq > $2{internal_clause} AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = $4::text) ORDER BY m.seq DESC LIMIT $3"
        );
        let mut rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(channel_id)
            .bind(cleared_before_seq)
            .bind(fetch_limit)
            .bind(user_id)
            .fetch_all(pool)
            .await?;
        let has_more = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        rows.reverse();
        (rows, has_more)
    };

    page_from_rows(pool, rows, user_id, has_more).await
}

async fn page_from_rows(
    pool: &PgPool,
    rows: Vec<PgRow>,
    user_id: Uuid,
    has_more: bool,
) -> ApiResult<MessagePageDto> {
    Ok(MessagePageDto {
        messages: hydrate_messages(pool, rows, user_id).await?,
        has_more,
    })
}

struct AccessibleMessageMeta {
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    sender_id: Uuid,
    seq: i64,
    cleared_before_seq: i64,
}

async fn load_accessible_message_meta_full(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
    require_thread_alive: bool,
) -> ApiResult<AccessibleMessageMeta> {
    let where_clause = if require_thread_alive {
        visible_thread_clause_wm_aware("m", "cm.cleared_before_seq")
    } else {
        "m.deleted_at IS NULL".to_string()
    };
    let sql = format!(
        "SELECT m.channel_id, m.parent_id, m.sender_id, m.seq,
                cm.cleared_before_seq
         FROM messages m
         JOIN channels c ON c.id = m.channel_id
         JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
         JOIN memberships wm ON wm.workspace_id = c.workspace_id
           AND wm.user_id = $2
           AND wm.deactivated_at IS NULL
         JOIN channel_members cm ON cm.channel_id = m.channel_id
           AND cm.user_id = $2
         WHERE m.id = $1 AND {where_clause} AND {GUEST_INTERNAL_NOTE_CLAUSE}"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(message_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(AccessibleMessageMeta {
        channel_id: row.get("channel_id"),
        parent_id: row.get("parent_id"),
        sender_id: row.get("sender_id"),
        seq: row.get("seq"),
        cleared_before_seq: row.get("cleared_before_seq"),
    })
}

pub(crate) async fn ensure_accessible_thread_root(
    pool: &PgPool,
    channel_id: Uuid,
    parent_id: Uuid,
    user_id: Uuid,
) -> ApiResult<()> {
    let meta = load_accessible_message_meta_full(pool, parent_id, user_id, true).await?;
    if meta.channel_id != channel_id {
        return Err(ApiError::NotFound);
    }
    if meta.parent_id.is_some() {
        return Err(ApiError::bad_request("thread_depth", "话题串只能有一层"));
    }
    Ok(())
}

async fn load_accessible_message_meta(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
    require_thread_alive: bool,
) -> ApiResult<(Uuid, Option<Uuid>, Uuid)> {
    let meta =
        load_accessible_message_meta_full(pool, message_id, user_id, require_thread_alive).await?;
    Ok((meta.channel_id, meta.parent_id, meta.sender_id))
}

pub(crate) async fn accessible_message_channel_id(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
) -> ApiResult<Uuid> {
    let (channel_id, _, _) = load_accessible_message_meta(pool, message_id, user_id, true).await?;
    Ok(channel_id)
}

pub async fn list_thread_replies(
    pool: &PgPool,
    parent_id: Uuid,
    user_id: Uuid,
) -> ApiResult<Vec<MessageDto>> {
    let meta = load_accessible_message_meta_full(pool, parent_id, user_id, true).await?;
    let cleared_before_seq = meta.cleared_before_seq;
    let is_guest: bool = sqlx::query_scalar(
        "SELECT COALESCE(wm.role = 'guest', false)
         FROM channels c
         JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = $2
         WHERE c.id = $1",
    )
    .bind(meta.channel_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    .unwrap_or(false);
    let internal_clause = if is_guest {
        " AND COALESCE((m.body ->> 'internal_only')::boolean, false) = false"
    } else {
        ""
    };

    let select = message_select_for_channel_viewer(is_guest, "$3");
    let sql = format!(
        "{select} WHERE m.parent_id = $1 AND m.deleted_at IS NULL AND m.seq > $2{internal_clause} AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = $3::text) ORDER BY m.seq ASC LIMIT 200"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(parent_id)
        .bind(cleared_before_seq)
        .bind(user_id)
        .fetch_all(pool)
        .await?;
    hydrate_messages(pool, rows, user_id).await
}

async fn resolve_attachments(
    tx: &mut Transaction<'_, Postgres>,
    channel_id: Uuid,
    user_id: Uuid,
    is_guest: bool,
    body: &mut Value,
) -> ApiResult<()> {
    let Some(attachments) = body.get("attachments").and_then(Value::as_array).cloned() else {
        return Ok(());
    };
    if attachments.len() > 10 {
        return Err(ApiError::bad_request(
            "attachment_limit",
            "一条消息最多 10 个附件",
        ));
    }
    let channel = sqlx::query("SELECT workspace_id FROM channels WHERE id = $1")
        .bind(channel_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(ApiError::NotFound)?;
    let workspace_id: Uuid = channel.get("workspace_id");

    let mut seen = HashSet::new();
    let mut canonical = Vec::with_capacity(attachments.len());
    for attachment in &attachments {
        let file_id = attachment
            .get("file_id")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok())
            .ok_or_else(|| ApiError::bad_request("attachment_missing", "附件 file_id 不合法"))?;
        if !seen.insert(file_id) {
            return Err(ApiError::bad_request("attachment_duplicate", "附件重复"));
        }
        let file = sqlx::query(
            "SELECT f.uploaded_at, f.name, f.mime, f.size,
                    f.image_width, f.image_height, f.thumbhash
             FROM files f
             WHERE f.id = $1
               AND f.workspace_id = $2
               AND (
                   (f.uploader_id = $3
                    AND NOT f.is_integration_upload
                    AND NOT EXISTS (
                        SELECT 1
                        FROM messages m_any
                        JOIN channels c_any ON c_any.id = m_any.channel_id
                        WHERE c_any.workspace_id = f.workspace_id
                          AND m_any.deleted_at IS NULL
                          AND (m_any.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm_any WHERE pm_any.id = m_any.parent_id AND pm_any.deleted_at IS NULL))
                          AND (m_any.body -> 'attachments')
                              @> jsonb_build_array(jsonb_build_object('file_id', f.id::text))
                    ))
                   OR EXISTS (
                       SELECT 1
                       FROM messages m
                       JOIN channels c ON c.id = m.channel_id
                       JOIN channel_members cm
                         ON cm.channel_id = m.channel_id AND cm.user_id = $3
                       WHERE c.workspace_id = f.workspace_id
                         AND m.deleted_at IS NULL
                         AND m.seq > cm.cleared_before_seq
                         AND (NOT $4::bool OR COALESCE((m.body ->> 'internal_only')::boolean, false) = false)
                         AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = $3::text)
                         AND (m.parent_id IS NULL OR EXISTS (
                             SELECT 1 FROM messages pm
                             WHERE pm.id = m.parent_id
                               AND pm.deleted_at IS NULL
                               AND pm.seq > cm.cleared_before_seq
                               AND (NOT $4::bool OR COALESCE((pm.body ->> 'internal_only')::boolean, false) = false)
                               AND (pm.body ->> 'only_visible_to_user_id' IS NULL OR pm.body ->> 'only_visible_to_user_id' = $3::text)
                         ))
                         AND (m.body -> 'attachments')
                             @> jsonb_build_array(jsonb_build_object('file_id', $1::text))
                   )
               )",
        )
        .bind(file_id)
        .bind(workspace_id)
        .bind(user_id)
        .bind(is_guest)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or_else(|| ApiError::bad_request("attachment_missing", "附件不存在"))?;
        let uploaded_at: Option<DateTime<Utc>> = file.get("uploaded_at");
        let name: String = file.get("name");
        let mime: String = file.get("mime");
        let size: i64 = file.get("size");
        let image_width: Option<i32> = file.get("image_width");
        let image_height: Option<i32> = file.get("image_height");
        let thumbhash: Option<String> = file.get("thumbhash");
        if uploaded_at.is_none() {
            return Err(ApiError::bad_request(
                "attachment_not_uploaded",
                "附件尚未上传",
            ));
        }
        let mut entry = serde_json::Map::with_capacity(7);
        entry.insert("file_id".to_string(), json!(file_id));
        entry.insert("name".to_string(), json!(name));
        entry.insert("mime".to_string(), json!(mime));
        entry.insert("size".to_string(), json!(size));
        if let (Some(width), Some(height)) = (image_width, image_height)
            && width > 0
            && height > 0
        {
            entry.insert("width".to_string(), json!(width));
            entry.insert("height".to_string(), json!(height));
        }
        if let Some(hash) = thumbhash
            && !hash.is_empty()
        {
            entry.insert("thumbhash".to_string(), json!(hash));
        }
        canonical.push(Value::Object(entry));
    }

    // Hold shared row locks on every referenced file until this transaction
    // commits. `delete_message_with_files` takes the matching exclusive locks
    // in UUID order before re-checking references, so a delete can never
    // observe this attachment as unreferenced while a new message is about to
    // reference it. Locking in UUID order keeps concurrent deletes from
    // deadlocking when messages share several attachments.
    let mut lock_ids: Vec<Uuid> = seen.into_iter().collect();
    lock_ids.sort_unstable();
    let locked: Vec<(Uuid,)> =
        sqlx::query_as("SELECT id FROM files WHERE id = ANY($1::uuid[]) ORDER BY id FOR SHARE")
            .bind(&lock_ids)
            .fetch_all(&mut **tx)
            .await?;
    if locked.len() != lock_ids.len() {
        return Err(ApiError::bad_request("attachment_missing", "附件不存在"));
    }

    if canonical.is_empty() {
        if let Some(map) = body.as_object_mut() {
            map.remove("attachments");
        }
    } else {
        body["attachments"] = Value::Array(canonical);
    }
    Ok(())
}

fn take_reply_to_message_id(body: &mut Value) -> Option<Uuid> {
    let map = body.as_object_mut()?;
    // Never accept client-forged quote payloads directly; always resolve
    // authoritatively from `reply_to_message_id`.
    map.remove("reply_to");
    let raw = map.remove("reply_to_message_id")?;
    raw.as_str().and_then(|s| Uuid::parse_str(s).ok())
}

fn quote_preview_text(body: &Value) -> String {
    let raw_text = body
        .get("text")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| body.get("search_text").and_then(Value::as_str))
        .unwrap_or_default();
    let raw = raw_text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = raw.chars();
    let preview: String = chars.by_ref().take(160).collect();
    if chars.next().is_some() {
        format!("{preview}…")
    } else {
        preview
    }
}

#[allow(clippy::too_many_arguments)]
async fn resolve_reply_to(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    reply_to_message_id: Option<Uuid>,
    cleared_before_seq: i64,
    viewer_id: Uuid,
    is_guest: bool,
    new_msg_is_internal_only: bool,
    body: &mut Value,
) -> ApiResult<()> {
    let Some(target_id) = reply_to_message_id else {
        return Ok(());
    };
    let row = sqlx::query(
        "SELECT m.id, m.channel_id, m.parent_id, m.seq, m.sender_id,
                COALESCE(NULLIF(m.body ->> 'sender_name', ''), u.display_name) AS sender_name,
                m.body
         FROM messages m
         JOIN users u ON u.id = m.sender_id
         WHERE m.id = $1 AND m.deleted_at IS NULL",
    )
    .bind(target_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = row else {
        return Err(ApiError::bad_request(
            "reply_target_invalid",
            "引用的消息不存在或已删除",
        ));
    };
    let target_channel: Uuid = row.get("channel_id");
    let target_parent: Option<Uuid> = row.get("parent_id");
    let target_seq: i64 = row.get("seq");
    let same_conversation = target_channel == channel_id
        && target_seq > cleared_before_seq
        && (target_parent == parent_id || Some(target_id) == parent_id);
    if !same_conversation {
        return Err(ApiError::bad_request(
            "reply_target_invalid",
            "只能引用当前会话中的消息",
        ));
    }
    let target_body: Value = row.get("body");
    let target_sender_id: Uuid = if target_body.get("system_source").is_some() {
        Uuid::nil()
    } else {
        row.get("sender_id")
    };
    let target_sender_name: String = row.get("sender_name");
    let target_internal_only = target_body
        .get("internal_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if target_internal_only && (is_guest || !new_msg_is_internal_only) {
        return Err(ApiError::bad_request(
            "reply_target_invalid",
            "不能在访客会话或公开消息中引用仅内部可见备注",
        ));
    }
    if let Some(only_uid) = target_body
        .get("only_visible_to_user_id")
        .and_then(Value::as_str)
        && only_uid != viewer_id.to_string()
    {
        return Err(ApiError::bad_request(
            "reply_target_invalid",
            "引用的消息不存在或无权访问",
        ));
    }
    let target_has_restricted_card = target_body.get("monitor_card").is_some()
        || target_body.get("analytics_card").is_some()
        || target_body.get("issue_card").is_some_and(|v| {
            serde_json::from_value::<oarchat_protocol::IssueCardDto>(v.clone())
                .map(|card| card.is_restricted_for_guest())
                .unwrap_or(true)
        });
    if target_has_restricted_card && is_guest {
        return Err(ApiError::bad_request(
            "reply_target_invalid",
            "不能引用受限的内部卡片消息",
        ));
    }
    let preview = if target_has_restricted_card && !new_msg_is_internal_only {
        let mut safe_body = target_body.clone();
        crate::models::redact_analytics_card_in_body(&mut safe_body);
        crate::models::redact_monitor_card_in_body(&mut safe_body);
        crate::models::redact_issue_card_in_body(&mut safe_body);
        refresh_message_search_text(&mut safe_body);
        quote_preview_text(&safe_body)
    } else {
        quote_preview_text(&target_body)
    };
    let attachment_count = target_body
        .get("attachments")
        .and_then(Value::as_array)
        .map(|items| items.len())
        .unwrap_or(0);
    if let Some(map) = body.as_object_mut() {
        map.insert(
            "reply_to".to_string(),
            json!({
                "message_id": target_id,
                "sender_id": target_sender_id,
                "sender_name": target_sender_name,
                "text": preview,
                "attachment_count": attachment_count,
            }),
        );
    }
    Ok(())
}

pub struct CreatedMessage {
    pub message: MessageDto,
    pub created: bool,
    pub direct_mentions: Vec<Uuid>,
    /// Authoritative live reply count on `parent_id` computed inside the same
    /// transaction for thread replies (`None` for top-level messages).
    pub parent_reply_count: Option<i64>,
    pub workspace_id: Option<Uuid>,
    pub channel_kind: String,
    /// Members whose hidden DM membership was automatically unhidden by this
    /// message, paired with their persisted `notify_level`.
    pub unhidden_members: Vec<(Uuid, String)>,
    /// Channel members whose `cleared_before_seq` already covers this reply's
    /// parent root so realtime `message.created` must not leak an invisible
    /// thread reply to them.
    pub suppressed_user_ids: Vec<Uuid>,
}

pub async fn create_message(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
    client_msg_id: Uuid,
    body: Value,
    parent_id: Option<Uuid>,
) -> ApiResult<(MessageDto, bool)> {
    let outcome =
        create_message_detailed(pool, channel_id, user_id, client_msg_id, body, parent_id).await?;
    Ok((outcome.message, outcome.created))
}

pub async fn create_message_detailed(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
    client_msg_id: Uuid,
    body: Value,
    parent_id: Option<Uuid>,
) -> ApiResult<CreatedMessage> {
    let mut tx = pool.begin().await?;
    let outcome =
        create_message_detailed_in_tx(&mut tx, channel_id, user_id, client_msg_id, body, parent_id)
            .await?;
    tx.commit().await?;
    Ok(outcome)
}

pub(crate) async fn create_message_detailed_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    channel_id: Uuid,
    user_id: Uuid,
    client_msg_id: Uuid,
    mut body: Value,
    parent_id: Option<Uuid>,
) -> ApiResult<CreatedMessage> {
    let (_, explicit_mentions) = take_explicit_mention_ids(&mut body);
    let explicit_broadcast_opt = take_explicit_mention_all(&mut body);
    let explicit_broadcast = explicit_broadcast_opt.unwrap_or(false);
    let reply_to_message_id = take_reply_to_message_id(&mut body);
    let sender_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_one(&mut **tx)
        .await?;

    let (workspace_id, cleared_before_seq, initial_channel_kind) =
        lock_channel_membership_access_with_kind(tx, channel_id, user_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(tx, workspace_id).await?;

    let sender_role: Option<String> =
        sqlx::query_scalar("SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(workspace_id)
            .bind(user_id)
            .fetch_optional(&mut **tx)
            .await?;
    let is_guest = sender_role.as_deref() == Some("guest");
    let mut is_internal_only = body
        .get("internal_only")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if is_internal_only && is_guest {
        return Err(ApiError::forbidden(
            "guest_internal_note_forbidden",
            "外部访客不能发送仅内部成员可见的备注消息",
        ));
    }

    // Lock the thread root before touching attachment rows. Deleting a root
    // message locks the root first and then its attachment rows; keeping the
    // same order here prevents deadlocks. The shared lock also means a
    // concurrent root deletion either waits for this reply to commit (and then
    // includes it while collecting orphaned reply attachments) or makes this
    // send fail instead of inserting a reply behind a deleted root.
    let mut parent_seq_opt: Option<i64> = None;
    if let Some(parent_id) = parent_id {
        let parent = sqlx::query(
            "SELECT channel_id, parent_id, seq, body
             FROM messages WHERE id = $1 AND deleted_at IS NULL
             FOR SHARE",
        )
        .bind(parent_id)
        .fetch_optional(&mut **tx)
        .await?;
        let Some(parent) = parent else {
            return Err(ApiError::NotFound);
        };
        let parent_channel: Uuid = parent.get("channel_id");
        let parent_of_parent: Option<Uuid> = parent.get("parent_id");
        let parent_seq: i64 = parent.get("seq");
        let parent_body: Value = parent.get("body");
        if parent_channel != channel_id || parent_of_parent.is_some() {
            return Err(ApiError::bad_request("thread_depth", "话题串只能有一层"));
        }
        if parent_seq <= cleared_before_seq {
            return Err(ApiError::NotFound);
        }
        let parent_internal_only = parent_body
            .get("internal_only")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if parent_internal_only && is_guest {
            return Err(ApiError::NotFound);
        }
        let parent_only_uid = parent_body
            .get("only_visible_to_user_id")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        if parent_only_uid
            .as_deref()
            .is_some_and(|uid| uid != user_id.to_string())
        {
            return Err(ApiError::NotFound);
        }
        if parent_internal_only && !is_internal_only {
            if let Some(obj) = body.as_object_mut() {
                obj.insert("internal_only".into(), Value::Bool(true));
            }
            is_internal_only = true;
        }
        if let Some(only_uid) = parent_only_uid
            && let Some(obj) = body.as_object_mut()
        {
            obj.insert("only_visible_to_user_id".into(), Value::String(only_uid));
        }
        parent_seq_opt = Some(parent_seq);
    }

    resolve_attachments(tx, channel_id, user_id, is_guest, &mut body).await?;
    resolve_reply_to(
        tx,
        channel_id,
        parent_id,
        reply_to_message_id,
        cleared_before_seq,
        user_id,
        is_guest,
        is_internal_only,
        &mut body,
    )
    .await?;

    let existing: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, sender_id FROM messages WHERE channel_id = $1 AND client_msg_id = $2",
    )
    .bind(channel_id)
    .bind(client_msg_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((id, existing_sender)) = existing {
        if existing_sender != user_id {
            return Err(ApiError::conflict(
                "client_msg_id_conflict",
                "消息幂等标识已被使用",
            ));
        }
        let message = fetch_idempotent_message_in_tx(tx, id, user_id).await?;
        let parent_reply_count = if let Some(pid) = message.parent_id {
            let count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
            )
            .bind(pid)
            .fetch_one(&mut **tx)
            .await?;
            Some(count)
        } else {
            None
        };
        return Ok(CreatedMessage {
            message,
            created: false,
            direct_mentions: Vec::new(),
            parent_reply_count,
            workspace_id: Some(workspace_id),
            channel_kind: String::new(),
            unhidden_members: Vec::new(),
            suppressed_user_ids: Vec::new(),
        });
    }

    // For direct channels, lock all DM `channel_members` rows in deterministic `user_id`
    // order BEFORE locking `channels` so unhiding hidden participants obeys the canonical
    // `workspaces -> memberships -> channel_members -> channels` lock order and cannot AB-BA
    // deadlock with `leave_channel_detailed_with_default` or `hide_direct_channel`.
    if initial_channel_kind == "direct" {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT user_id FROM channel_members WHERE channel_id = $1 ORDER BY user_id ASC FOR NO KEY UPDATE",
        )
        .bind(channel_id)
        .fetch_all(&mut **tx)
        .await?;
    }

    // Lock the channel row BEFORE incrementing `channels.last_seq`, then re-check idempotency
    // in an independent statement so under PostgreSQL `READ COMMITTED` any concurrent sender
    // that won the `channels` lock and committed the same `client_msg_id` is observed before
    // consuming a sequence number (preserving gapless `channels.last_seq`).
    let channel_kind: String =
        sqlx::query_scalar("SELECT kind FROM channels WHERE id = $1 FOR NO KEY UPDATE")
            .bind(channel_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(ApiError::NotFound)?;

    let existing_after_lock: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, sender_id FROM messages WHERE channel_id = $1 AND client_msg_id = $2",
    )
    .bind(channel_id)
    .bind(client_msg_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((id, existing_sender)) = existing_after_lock {
        if existing_sender != user_id {
            return Err(ApiError::conflict(
                "client_msg_id_conflict",
                "消息幂等标识已被使用",
            ));
        }
        let message = fetch_idempotent_message_in_tx(tx, id, user_id).await?;
        let parent_reply_count = if let Some(pid) = message.parent_id {
            let count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
            )
            .bind(pid)
            .fetch_one(&mut **tx)
            .await?;
            Some(count)
        } else {
            None
        };
        return Ok(CreatedMessage {
            message,
            created: false,
            direct_mentions: Vec::new(),
            parent_reply_count,
            workspace_id: Some(workspace_id),
            channel_kind,
            unhidden_members: Vec::new(),
            suppressed_user_ids: Vec::new(),
        });
    }

    // The event log is the durable backfill sequence. A stale event left at the
    // next seq (for example by a deleted test message whose event row survived)
    // would make every send collide with `channel_events_channel_seq_idx`, so
    // skip past any seq the log already owns.
    let seq: i64 = sqlx::query_scalar(
        "UPDATE channels
         SET last_seq = GREATEST(
             last_seq,
             COALESCE((SELECT MAX(seq) FROM messages WHERE channel_id = $1), 0),
             COALESCE((SELECT MAX(seq) FROM channel_events WHERE channel_id = $1), 0)
         ) + 1
         WHERE id = $1
         RETURNING last_seq",
    )
    .bind(channel_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let message_id = Uuid::new_v4();

    let inserted = sqlx::query(
        "INSERT INTO messages (
             id, channel_id, sender_id, seq, body, client_msg_id, parent_id,
             explicit_mention_ids, explicit_mention_all
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         ON CONFLICT (channel_id, client_msg_id) DO NOTHING
         RETURNING id, created_at",
    )
    .bind(message_id)
    .bind(channel_id)
    .bind(user_id)
    .bind(seq)
    .bind(&body)
    .bind(client_msg_id)
    .bind(parent_id)
    .bind(&explicit_mentions)
    .bind(explicit_broadcast_opt)
    .fetch_optional(&mut **tx)
    .await?;

    let Some(inserted_row) = inserted else {
        let (id, existing_sender): (Uuid, Uuid) = sqlx::query_as(
            "SELECT id, sender_id FROM messages WHERE channel_id = $1 AND client_msg_id = $2",
        )
        .bind(channel_id)
        .bind(client_msg_id)
        .fetch_one(&mut **tx)
        .await?;
        if existing_sender != user_id {
            return Err(ApiError::conflict(
                "client_msg_id_conflict",
                "消息幂等标识已被使用",
            ));
        }
        // Fallback for stricter isolation levels (`REPEATABLE READ` / `SERIALIZABLE`):
        // revert the unused `last_seq` bump before returning the idempotent result.
        rollback_unused_channel_seq_in_tx(tx, channel_id, seq).await?;
        let message = fetch_idempotent_message_in_tx(tx, id, user_id).await?;
        let parent_reply_count = if let Some(pid) = message.parent_id {
            let count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
            )
            .bind(pid)
            .fetch_one(&mut **tx)
            .await?;
            Some(count)
        } else {
            None
        };
        return Ok(CreatedMessage {
            message,
            created: false,
            direct_mentions: Vec::new(),
            parent_reply_count,
            workspace_id: Some(workspace_id),
            channel_kind,
            unhidden_members: Vec::new(),
            suppressed_user_ids: Vec::new(),
        });
    };
    let created_at = inserted_row.get("created_at");

    let mut mentions = sync_mentions(
        tx,
        channel_id,
        message_id,
        message_search_text(&body),
        &explicit_mentions,
        explicit_broadcast,
        Some(user_id),
    )
    .await?;

    let visibility_seq = parent_seq_opt.unwrap_or(seq);
    let mut suppressed_user_ids: Vec<Uuid> = if let Some(pseq) = parent_seq_opt {
        sqlx::query_scalar(
            "SELECT user_id
             FROM channel_members
             WHERE channel_id = $1 AND cleared_before_seq >= $2",
        )
        .bind(channel_id)
        .bind(pseq)
        .fetch_all(&mut **tx)
        .await?
    } else {
        Vec::new()
    };
    let has_restricted_visibility =
        is_internal_only || body.get("only_visible_to_user_id").is_some();
    if has_restricted_visibility {
        append_restricted_visibility_suppressions_tx(
            tx,
            channel_id,
            workspace_id,
            &body,
            &mut suppressed_user_ids,
        )
        .await?;
        // Remove any guest/suppressed mentions BEFORE inserting `thread_follows` so suppressed
        // members never get auto-followed into internal-only notes or personal reminders.
        if !suppressed_user_ids.is_empty() {
            sqlx::query("DELETE FROM mentions WHERE message_id = $1 AND user_id = ANY($2::uuid[])")
                .bind(message_id)
                .bind(&suppressed_user_ids)
                .execute(&mut **tx)
                .await?;
            mentions
                .direct
                .retain(|uid| !suppressed_user_ids.contains(uid));
            mentions
                .all
                .retain(|uid| !suppressed_user_ids.contains(uid));
        }
    }

    // SET-12: auto-follow. Senders/repliers respect `thread_auto_follow`;
    // directly mentioned users always follow because a direct @ is explicit
    // intent, whereas broadcast mentions (@all/@所有人/@everyone) do not force
    // every channel member into the thread's future reply stream.
    let auto_follow: bool = sqlx::query_scalar(
        "SELECT COALESCE(
             (SELECT CASE
                  WHEN jsonb_typeof(data->'thread_auto_follow') = 'boolean'
                  THEN (data->>'thread_auto_follow')::boolean
                  ELSE true
              END
              FROM user_preferences WHERE user_id = $1),
             true)",
    )
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    let root_id = parent_id.unwrap_or(message_id);
    if auto_follow {
        sqlx::query(
            "INSERT INTO thread_follows (user_id, root_message_id)
             VALUES ($1, $2)
             ON CONFLICT DO NOTHING",
        )
        .bind(user_id)
        .bind(root_id)
        .execute(&mut **tx)
        .await?;
    }
    let follow_mentioned: Vec<Uuid> = mentions
        .direct
        .iter()
        .copied()
        .filter(|mentioned_id| {
            *mentioned_id != user_id && !suppressed_user_ids.contains(mentioned_id)
        })
        .collect();
    if !follow_mentioned.is_empty() {
        sqlx::query(
            "INSERT INTO thread_follows (user_id, root_message_id)
             SELECT uid, $1 FROM UNNEST($2::uuid[]) AS uid
             ON CONFLICT DO NOTHING",
        )
        .bind(root_id)
        .bind(&follow_mentioned)
        .execute(&mut **tx)
        .await?;
    }

    let client_body = sanitized_message_body_for_client(&body);
    let event_payload = json!({
        "message_id": message_id,
        "sender_id": user_id,
        "parent_id": parent_id,
        "body": &client_body,
    });
    sqlx::query(
        "INSERT INTO channel_events (channel_id, seq, event_type, payload)
         VALUES ($1, $2, 'message.created', $3)",
    )
    .bind(channel_id)
    .bind(seq)
    .bind(event_payload)
    .execute(&mut **tx)
    .await?;

    sqlx::query(
        "INSERT INTO push_message_intents (message_id, channel_id)
         VALUES ($1, $2)
         ON CONFLICT (message_id) DO NOTHING",
    )
    .bind(message_id)
    .bind(channel_id)
    .execute(&mut **tx)
    .await?;

    let parent_reply_count = if let Some(pid) = parent_id {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
        )
        .bind(pid)
        .fetch_one(&mut **tx)
        .await?;
        Some(count)
    } else {
        None
    };

    let unhidden_members: Vec<(Uuid, String)> = if channel_kind == "direct" {
        sqlx::query_as(
            "UPDATE channel_members
             SET hidden_at = NULL
             WHERE channel_id = $1
               AND hidden_at IS NOT NULL
               AND cleared_before_seq < $2
             RETURNING user_id, notify_level",
        )
        .bind(channel_id)
        .bind(visibility_seq)
        .fetch_all(&mut **tx)
        .await?
    } else {
        Vec::new()
    };

    // The message was just created, so reactions/pins/saves are empty and the
    // reply count is zero. Building the DTO directly avoids five post-commit
    // SELECTs on the ACK path.
    Ok(CreatedMessage {
        message: MessageDto {
            id: message_id,
            channel_id,
            parent_id,
            sender_id: user_id,
            sender_name,
            webhook: false,
            seq,
            body: client_body,
            client_msg_id,
            created_at,
            edited_at: None,
            reactions: Vec::new(),
            mentions: mentions.all,
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        },
        created: true,
        direct_mentions: mentions.direct,
        parent_reply_count,
        workspace_id: Some(workspace_id),
        channel_kind,
        unhidden_members,
        suppressed_user_ids,
    })
}

pub async fn create_webhook_message(
    pool: &PgPool,
    channel_id: Uuid,
    creator_id: Uuid,
    client_msg_id: Uuid,
    body: Value,
) -> ApiResult<(MessageDto, bool)> {
    let outcome =
        create_webhook_message_detailed(pool, channel_id, creator_id, client_msg_id, body).await?;
    Ok((outcome.message, outcome.created))
}

pub async fn create_webhook_message_detailed(
    pool: &PgPool,
    channel_id: Uuid,
    creator_id: Uuid,
    client_msg_id: Uuid,
    body: Value,
) -> ApiResult<CreatedMessage> {
    create_webhook_message_inner(
        pool,
        None,
        channel_id,
        creator_id,
        client_msg_id,
        body,
        None,
    )
    .await
}

pub async fn create_webhook_message_for_webhook_detailed(
    pool: &PgPool,
    webhook_id: Uuid,
    channel_id: Uuid,
    creator_id: Uuid,
    client_msg_id: Uuid,
    body: Value,
    plans: &crate::dynamic_config::PlansDomainConfig,
) -> ApiResult<CreatedMessage> {
    create_webhook_message_inner(
        pool,
        Some(webhook_id),
        channel_id,
        creator_id,
        client_msg_id,
        body,
        Some(plans),
    )
    .await
}

async fn create_webhook_message_inner(
    pool: &PgPool,
    webhook_id: Option<Uuid>,
    channel_id: Uuid,
    creator_id: Uuid,
    client_msg_id: Uuid,
    body: Value,
    plans: Option<&crate::dynamic_config::PlansDomainConfig>,
) -> ApiResult<CreatedMessage> {
    let fallback_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(creator_id)
        .fetch_one(pool)
        .await?;
    let sender_name = body
        .get("sender_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or(fallback_name);

    let mut tx = pool.begin().await?;
    if let Some(wid) = webhook_id {
        let default_plans = crate::dynamic_config::PlansDomainConfig::default();
        let eff_plans = plans.unwrap_or(&default_plans);
        crate::webhooks::lock_and_verify_webhook_for_delivery_in_tx(&mut tx, wid, eff_plans)
            .await?;
    } else if let Some(ws_id) =
        sqlx::query_scalar::<_, Uuid>("SELECT workspace_id FROM channels WHERE id = $1")
            .bind(channel_id)
            .fetch_optional(&mut *tx)
            .await?
    {
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws_id).await?;
    }
    let channel_kind: String =
        sqlx::query_scalar("SELECT kind FROM channels WHERE id = $1 FOR NO KEY UPDATE")
            .bind(channel_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;

    let existing_after_lock: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, sender_id FROM messages WHERE channel_id = $1 AND client_msg_id = $2",
    )
    .bind(channel_id)
    .bind(client_msg_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((id, existing_sender)) = existing_after_lock {
        if existing_sender != creator_id {
            return Err(ApiError::conflict(
                "client_msg_id_conflict",
                "消息幂等标识已被使用",
            ));
        }
        let message = fetch_message_raw_in_tx(&mut tx, id, creator_id).await?;
        tx.commit().await?;
        return Ok(CreatedMessage {
            message,
            created: false,
            direct_mentions: Vec::new(),
            parent_reply_count: None,
            workspace_id: None,
            channel_kind,
            unhidden_members: Vec::new(),
            suppressed_user_ids: Vec::new(),
        });
    }

    let seq: i64 = sqlx::query_scalar(
        "UPDATE channels
         SET last_seq = GREATEST(
             last_seq,
             COALESCE((SELECT MAX(seq) FROM messages WHERE channel_id = $1), 0),
             COALESCE((SELECT MAX(seq) FROM channel_events WHERE channel_id = $1), 0)
         ) + 1
         WHERE id = $1
         RETURNING last_seq",
    )
    .bind(channel_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let message_id = Uuid::new_v4();
    let inserted = sqlx::query(
        "INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id, parent_id)
         VALUES ($1, $2, $3, $4, $5, $6, NULL)
         ON CONFLICT (channel_id, client_msg_id) DO NOTHING
         RETURNING created_at",
    )
    .bind(message_id)
    .bind(channel_id)
    .bind(creator_id)
    .bind(seq)
    .bind(&body)
    .bind(client_msg_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(inserted_row) = inserted else {
        let (id, existing_sender): (Uuid, Uuid) = sqlx::query_as(
            "SELECT id, sender_id FROM messages WHERE channel_id = $1 AND client_msg_id = $2",
        )
        .bind(channel_id)
        .bind(client_msg_id)
        .fetch_one(&mut *tx)
        .await?;
        if existing_sender != creator_id {
            return Err(ApiError::conflict(
                "client_msg_id_conflict",
                "消息幂等标识已被使用",
            ));
        }
        rollback_unused_channel_seq_in_tx(&mut tx, channel_id, seq).await?;
        let message = fetch_message_raw_in_tx(&mut tx, id, creator_id).await?;
        tx.commit().await?;
        return Ok(CreatedMessage {
            message,
            created: false,
            direct_mentions: Vec::new(),
            parent_reply_count: None,
            workspace_id: None,
            channel_kind,
            unhidden_members: Vec::new(),
            suppressed_user_ids: Vec::new(),
        });
    };
    let created_at = inserted_row.get("created_at");

    let mentions = sync_mentions(
        &mut tx,
        channel_id,
        message_id,
        message_search_text(&body),
        &[],
        false,
        None,
    )
    .await?;
    if !mentions.direct.is_empty() {
        sqlx::query(
            "INSERT INTO thread_follows (user_id, root_message_id)
             SELECT uid, $1 FROM UNNEST($2::uuid[]) AS uid
             ON CONFLICT DO NOTHING",
        )
        .bind(message_id)
        .bind(&mentions.direct)
        .execute(&mut *tx)
        .await?;
    }

    let client_body = sanitized_message_body_for_client(&body);
    let event_payload = json!({
        "message_id": message_id,
        "sender_id": creator_id,
        "parent_id": Value::Null,
        "body": &client_body,
    });
    sqlx::query(
        "INSERT INTO channel_events (channel_id, seq, event_type, payload)
         VALUES ($1, $2, 'message.created', $3)",
    )
    .bind(channel_id)
    .bind(seq)
    .bind(event_payload)
    .execute(&mut *tx)
    .await?;

    sqlx::query(
        "INSERT INTO push_message_intents (message_id, channel_id)
         VALUES ($1, $2)
         ON CONFLICT (message_id) DO NOTHING",
    )
    .bind(message_id)
    .bind(channel_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(CreatedMessage {
        message: MessageDto {
            id: message_id,
            channel_id,
            parent_id: None,
            sender_id: creator_id,
            sender_name,
            webhook: true,
            seq,
            body: client_body,
            client_msg_id,
            created_at,
            edited_at: None,
            reactions: Vec::new(),
            mentions: mentions.all,
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        },
        created: true,
        direct_mentions: mentions.direct,
        parent_reply_count: None,
        workspace_id: None,
        channel_kind,
        unhidden_members: Vec::new(),
        suppressed_user_ids: Vec::new(),
    })
}

/// Canonicalizes and validates attachment entries for integration messages (Bot / Email)
/// scoped to `workspace_id`, enriching canonical metadata (`name`, `mime`, `size`, image dims).
async fn resolve_integration_attachments(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    body: &mut Value,
) -> ApiResult<()> {
    let Some(attachments) = body.get("attachments").and_then(Value::as_array).cloned() else {
        return Ok(());
    };
    if attachments.is_empty() {
        return Ok(());
    }
    if attachments.len() > 10 {
        return Err(ApiError::bad_request(
            "attachment_limit",
            "一条消息最多 10 个附件",
        ));
    }
    let mut seen = HashSet::new();
    let mut ordered_ids = Vec::with_capacity(attachments.len());
    for attachment in &attachments {
        let file_id = attachment
            .get("file_id")
            .and_then(Value::as_str)
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(|| ApiError::bad_request("attachment_missing", "附件 file_id 不合法"))?;
        if !seen.insert(file_id) {
            return Err(ApiError::bad_request("attachment_duplicate", "附件重复"));
        }
        ordered_ids.push(file_id);
    }
    let mut lock_ids = ordered_ids.clone();
    lock_ids.sort_unstable();
    let rows = sqlx::query(
        "SELECT id, uploaded_at, name, mime, size, image_width, image_height, thumbhash
         FROM files
         WHERE id = ANY($1::uuid[]) AND workspace_id = $2 AND purpose = 'attachment'
         ORDER BY id
         FOR SHARE",
    )
    .bind(&lock_ids)
    .bind(workspace_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut by_id: HashMap<Uuid, Value> = HashMap::with_capacity(rows.len());
    for file in rows {
        let fid: Uuid = file.get("id");
        let uploaded_at: Option<DateTime<Utc>> = file.get("uploaded_at");
        if uploaded_at.is_none() {
            return Err(ApiError::bad_request(
                "attachment_not_uploaded",
                "附件尚未上传完成",
            ));
        }
        let mut entry = json!({
            "file_id": fid,
            "name": file.get::<String, _>("name"),
            "mime": file.get::<String, _>("mime"),
            "size": file.get::<i64, _>("size"),
        });
        if let Some(obj) = entry.as_object_mut() {
            if let Some(w) = file.get::<Option<i32>, _>("image_width") {
                obj.insert("width".into(), json!(w));
            }
            if let Some(h) = file.get::<Option<i32>, _>("image_height") {
                obj.insert("height".into(), json!(h));
            }
            if let Some(th) = file.get::<Option<String>, _>("thumbhash") {
                obj.insert("thumbhash".into(), json!(th));
            }
        }
        by_id.insert(fid, entry);
    }
    let mut canonical = Vec::with_capacity(ordered_ids.len());
    for file_id in &ordered_ids {
        let Some(entry) = by_id.remove(file_id) else {
            return Err(ApiError::bad_request(
                "attachment_missing",
                "附件不存在或不属于当前工作区",
            ));
        };
        canonical.push(entry);
    }
    if let Some(obj) = body.as_object_mut() {
        obj.insert("attachments".into(), Value::Array(canonical));
    }
    Ok(())
}

/// Inserts a Bot REST API, Email-to-Channel, or Custom Slash Command message into `channel_id`
/// (with optional `parent_id` thread reply).
#[allow(clippy::too_many_arguments)]
pub async fn create_integration_message_detailed(
    pool: &PgPool,
    channel_id: Uuid,
    actor_user_id: Uuid,
    parent_id: Option<Uuid>,
    client_msg_id: Uuid,
    body: Value,
    mark_as_webhook: bool,
) -> ApiResult<CreatedMessage> {
    let mut tx = pool.begin().await?;
    let outcome = create_integration_message_detailed_in_tx(
        &mut tx,
        channel_id,
        actor_user_id,
        parent_id,
        client_msg_id,
        body,
        mark_as_webhook,
    )
    .await?;
    tx.commit().await?;
    Ok(outcome)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn create_integration_message_detailed_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    channel_id: Uuid,
    actor_user_id: Uuid,
    parent_id: Option<Uuid>,
    client_msg_id: Uuid,
    mut body: Value,
    mark_as_webhook: bool,
) -> ApiResult<CreatedMessage> {
    let fallback_name: String = sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
        .bind(actor_user_id)
        .fetch_optional(&mut **tx)
        .await?
        .unwrap_or_else(|| "Bot".to_string());
    let sender_name = body
        .get("sender_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or(fallback_name);

    let workspace_id: Uuid = sqlx::query_scalar(
        "SELECT c.workspace_id
         FROM channels c
         JOIN workspaces w ON w.id = c.workspace_id
         WHERE c.id = $1 AND w.suspended_at IS NULL
         FOR SHARE OF w",
    )
    .bind(channel_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    crate::billing::ensure_workspace_writable_in_tx(tx, workspace_id).await?;

    // Lock parent root BEFORE locking attachment files to match global `parent -> files` lock order.
    let mut parent_seq_opt: Option<i64> = None;
    if let Some(pid) = parent_id {
        let parent = sqlx::query(
            "SELECT channel_id, parent_id, seq, body FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        )
        .bind(pid)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(ApiError::NotFound)?;
        let p_ch: Uuid = parent.get("channel_id");
        let p_of_p: Option<Uuid> = parent.get("parent_id");
        let parent_body: Value = parent.get("body");
        if p_ch != channel_id {
            return Err(ApiError::NotFound);
        }
        if p_of_p.is_some() {
            return Err(ApiError::bad_request("thread_depth", "话题串只能有一层"));
        }
        if parent_body
            .get("internal_only")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            && let Some(obj) = body.as_object_mut()
        {
            obj.insert("internal_only".into(), Value::Bool(true));
        }
        if let Some(parent_only_uid) = parent_body
            .get("only_visible_to_user_id")
            .and_then(Value::as_str)
        {
            let body_only_uid = body.get("only_visible_to_user_id").and_then(Value::as_str);
            if body_only_uid != Some(parent_only_uid)
                && actor_user_id.to_string() != parent_only_uid
            {
                return Err(ApiError::NotFound);
            }
            if let Some(obj) = body.as_object_mut() {
                obj.insert(
                    "only_visible_to_user_id".into(),
                    Value::String(parent_only_uid.to_string()),
                );
            }
        }
        parent_seq_opt = Some(parent.get("seq"));
    }

    resolve_integration_attachments(tx, workspace_id, &mut body).await?;

    let existing: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, sender_id FROM messages WHERE channel_id = $1 AND client_msg_id = $2",
    )
    .bind(channel_id)
    .bind(client_msg_id)
    .fetch_optional(&mut **tx)
    .await?;
    if let Some((id, _)) = existing {
        let message = fetch_message_raw_in_tx(tx, id, actor_user_id).await?;
        let parent_reply_count = if let Some(pid) = message.parent_id {
            let count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
            )
            .bind(pid)
            .fetch_one(&mut **tx)
            .await?;
            Some(count)
        } else {
            None
        };
        return Ok(CreatedMessage {
            message,
            created: false,
            direct_mentions: Vec::new(),
            parent_reply_count,
            workspace_id: Some(workspace_id),
            channel_kind: String::new(),
            unhidden_members: Vec::new(),
            suppressed_user_ids: Vec::new(),
        });
    }

    let channel_kind: String =
        sqlx::query_scalar("SELECT kind FROM channels WHERE id = $1 FOR NO KEY UPDATE")
            .bind(channel_id)
            .fetch_optional(&mut **tx)
            .await?
            .ok_or(ApiError::NotFound)?;

    let existing_after_lock: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM messages WHERE channel_id = $1 AND client_msg_id = $2")
            .bind(channel_id)
            .bind(client_msg_id)
            .fetch_optional(&mut **tx)
            .await?;
    if let Some(id) = existing_after_lock {
        let message = fetch_message_raw_in_tx(tx, id, actor_user_id).await?;
        let parent_reply_count = if let Some(pid) = message.parent_id {
            let count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
            )
            .bind(pid)
            .fetch_one(&mut **tx)
            .await?;
            Some(count)
        } else {
            None
        };
        return Ok(CreatedMessage {
            message,
            created: false,
            direct_mentions: Vec::new(),
            parent_reply_count,
            workspace_id: Some(workspace_id),
            channel_kind,
            unhidden_members: Vec::new(),
            suppressed_user_ids: Vec::new(),
        });
    }

    let seq: i64 = sqlx::query_scalar(
        "UPDATE channels
         SET last_seq = GREATEST(
             last_seq,
             COALESCE((SELECT MAX(seq) FROM messages WHERE channel_id = $1), 0),
             COALESCE((SELECT MAX(seq) FROM channel_events WHERE channel_id = $1), 0)
         ) + 1
         WHERE id = $1
         RETURNING last_seq",
    )
    .bind(channel_id)
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let message_id = Uuid::new_v4();
    let inserted = sqlx::query(
        "INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id, parent_id)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (channel_id, client_msg_id) DO NOTHING
         RETURNING created_at",
    )
    .bind(message_id)
    .bind(channel_id)
    .bind(actor_user_id)
    .bind(seq)
    .bind(&body)
    .bind(client_msg_id)
    .bind(parent_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(inserted_row) = inserted else {
        let id: Uuid = sqlx::query_scalar(
            "SELECT id FROM messages WHERE channel_id = $1 AND client_msg_id = $2",
        )
        .bind(channel_id)
        .bind(client_msg_id)
        .fetch_one(&mut **tx)
        .await?;
        rollback_unused_channel_seq_in_tx(tx, channel_id, seq).await?;
        let message = fetch_message_raw_in_tx(tx, id, actor_user_id).await?;
        let parent_reply_count = if let Some(pid) = message.parent_id {
            let count: i64 = sqlx::query_scalar(
                "SELECT COUNT(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
            )
            .bind(pid)
            .fetch_one(&mut **tx)
            .await?;
            Some(count)
        } else {
            None
        };
        return Ok(CreatedMessage {
            message,
            created: false,
            direct_mentions: Vec::new(),
            parent_reply_count,
            workspace_id: Some(workspace_id),
            channel_kind,
            unhidden_members: Vec::new(),
            suppressed_user_ids: Vec::new(),
        });
    };
    let created_at = inserted_row.get("created_at");

    let mut mentions = sync_mentions(
        tx,
        channel_id,
        message_id,
        message_search_text(&body),
        &[],
        false,
        None,
    )
    .await?;

    let mut suppressed_user_ids: Vec<Uuid> = if let Some(pseq) = parent_seq_opt {
        sqlx::query_scalar(
            "SELECT user_id
             FROM channel_members
             WHERE channel_id = $1 AND cleared_before_seq >= $2",
        )
        .bind(channel_id)
        .bind(pseq)
        .fetch_all(&mut **tx)
        .await?
    } else {
        Vec::new()
    };
    append_restricted_visibility_suppressions_tx(
        tx,
        channel_id,
        workspace_id,
        &body,
        &mut suppressed_user_ids,
    )
    .await?;
    if !suppressed_user_ids.is_empty() {
        sqlx::query("DELETE FROM mentions WHERE message_id = $1 AND user_id = ANY($2::uuid[])")
            .bind(message_id)
            .bind(&suppressed_user_ids)
            .execute(&mut **tx)
            .await?;
        mentions
            .direct
            .retain(|uid| !suppressed_user_ids.contains(uid));
        mentions
            .all
            .retain(|uid| !suppressed_user_ids.contains(uid));
    }

    let parent_reply_count = if let Some(pid) = parent_id {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
        )
        .bind(pid)
        .fetch_one(&mut **tx)
        .await?;
        Some(count)
    } else {
        None
    };

    let client_body = sanitized_message_body_for_client(&body);
    let public_sender_id = if body.get("system_source").is_some() {
        Uuid::nil()
    } else {
        actor_user_id
    };
    let event_payload = json!({
        "message_id": message_id,
        "sender_id": public_sender_id,
        "parent_id": parent_id,
        "body": client_body,
    });
    sqlx::query(
        "INSERT INTO channel_events (channel_id, seq, event_type, payload)
         VALUES ($1, $2, 'message.created', $3)",
    )
    .bind(channel_id)
    .bind(seq)
    .bind(event_payload)
    .execute(&mut **tx)
    .await?;

    sqlx::query(
        "INSERT INTO push_message_intents (message_id, channel_id)
         VALUES ($1, $2)
         ON CONFLICT (message_id) DO NOTHING",
    )
    .bind(message_id)
    .bind(channel_id)
    .execute(&mut **tx)
    .await?;

    Ok(CreatedMessage {
        message: MessageDto {
            id: message_id,
            channel_id,
            parent_id,
            sender_id: public_sender_id,
            sender_name,
            webhook: mark_as_webhook,
            seq,
            body: client_body,
            client_msg_id,
            created_at,
            edited_at: None,
            reactions: Vec::new(),
            mentions: mentions.all,
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        },
        created: true,
        direct_mentions: mentions.direct,
        parent_reply_count,
        workspace_id: Some(workspace_id),
        channel_kind,
        unhidden_members: Vec::new(),
        suppressed_user_ids,
    })
}

/// Edits a message previously posted by `bot_id` (enforcing ownership via `body->>'bot_id'`).
/// Returns the sanitized updated `MessageDto` plus any `suppressed_user_ids` (e.g. guests for `internal_only`).
#[allow(clippy::too_many_arguments)]
pub async fn edit_bot_message(
    pool: &PgPool,
    message_id: Uuid,
    bot_id: Uuid,
    allowed_channel_ids: &[Uuid],
    text: Option<&str>,
    card: Option<&oarchat_protocol::StructuredCardDto>,
    max_message_chars: usize,
    allow_http_local: bool,
) -> ApiResult<(MessageDto, Vec<Uuid>)> {
    let hint_parent_id: Option<Uuid> =
        sqlx::query_scalar("SELECT parent_id FROM messages WHERE id = $1 AND deleted_at IS NULL")
            .bind(message_id)
            .fetch_optional(pool)
            .await?
            .flatten();

    let mut tx = pool.begin().await?;
    // Acquire parent `FOR SHARE` BEFORE child `FOR UPDATE OF m` to match global parent -> child lock order.
    let mut parent_seq_opt: Option<i64> = None;
    if let Some(pid) = hint_parent_id {
        parent_seq_opt = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        )
        .bind(pid)
        .fetch_optional(&mut *tx)
        .await?;
    }
    let row = sqlx::query(
        "SELECT m.channel_id, m.parent_id, m.sender_id, m.seq, m.body, m.client_msg_id, m.created_at,
                c.workspace_id
         FROM messages m
         JOIN channels c ON c.id = m.channel_id
         JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
         WHERE m.id = $1 AND m.deleted_at IS NULL
         FOR UPDATE OF m",
    )
    .bind(message_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let channel_id: Uuid = row.get("channel_id");
    let workspace_id: Uuid = row.get("workspace_id");
    let parent_id: Option<Uuid> = row.get("parent_id");
    let msg_seq: i64 = row.get("seq");
    let mut body: Value = row.get("body");
    let owner_bot = body
        .get("bot_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());
    if owner_bot != Some(bot_id) || !allowed_channel_ids.contains(&channel_id) {
        return Err(ApiError::Forbidden);
    }
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if let Some(pid) = parent_id {
        if hint_parent_id != Some(pid) {
            parent_seq_opt = sqlx::query_scalar(
                "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
            )
            .bind(pid)
            .fetch_optional(&mut *tx)
            .await?;
        }
        if parent_seq_opt.is_none() {
            return Err(ApiError::NotFound);
        }
    }

    if let Some(new_text) = text {
        let trimmed = new_text.trim();
        if trimmed.chars().count() > max_message_chars.clamp(1, 100_000) {
            return Err(ApiError::bad_request(
                "message_too_long",
                "消息长度超过上限",
            ));
        }
        if let Some(obj) = body.as_object_mut() {
            obj.insert("text".into(), Value::String(trimmed.to_string()));
        }
    }
    if let Some(new_card) = card {
        crate::models::attach_structured_card_with_opts(&mut body, new_card, allow_http_local)?;
        if new_card.requires_cards_action_scope() {
            body["_card_signing_source"] = json!({
                "kind": "bot",
                "bot_id": bot_id,
            });
        }
    } else {
        refresh_message_search_text(&mut body);
    }
    let has_text = !body
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .is_empty();
    let has_card = body.get("card").is_some();
    let has_att = body
        .get("attachments")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    if !has_text && !has_card && !has_att {
        return Err(ApiError::bad_request("message_empty", "消息不能为空"));
    }

    let edited_at: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE messages SET body = $2, edited_at = now() WHERE id = $1 RETURNING edited_at",
    )
    .bind(message_id)
    .bind(&body)
    .fetch_one(&mut *tx)
    .await?;

    let _ = sync_mentions(
        &mut tx,
        channel_id,
        message_id,
        message_search_text(&body),
        &[],
        false,
        None,
    )
    .await?;

    let visibility_seq = parent_seq_opt.unwrap_or(msg_seq);
    let mut suppressed_user_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id
         FROM channel_members
         WHERE channel_id = $1 AND cleared_before_seq >= $2",
    )
    .bind(channel_id)
    .bind(visibility_seq)
    .fetch_all(&mut *tx)
    .await?;
    append_restricted_visibility_suppressions_tx(
        &mut tx,
        channel_id,
        workspace_id,
        &body,
        &mut suppressed_user_ids,
    )
    .await?;
    if !suppressed_user_ids.is_empty() {
        sqlx::query("DELETE FROM mentions WHERE message_id = $1 AND user_id = ANY($2::uuid[])")
            .bind(message_id)
            .bind(&suppressed_user_ids)
            .execute(&mut *tx)
            .await?;
    }

    let client_body = sanitized_message_body_for_client(&body);
    let event_seq: i64 = sqlx::query_scalar(
        "UPDATE channels
         SET last_seq = GREATEST(
             last_seq,
             COALESCE((SELECT MAX(seq) FROM messages WHERE channel_id = $1), 0),
             COALESCE((SELECT MAX(seq) FROM channel_events WHERE channel_id = $1), 0)
         ) + 1
         WHERE id = $1
         RETURNING last_seq",
    )
    .bind(channel_id)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO channel_events (channel_id, seq, event_type, payload)
         VALUES ($1, $2, 'message.updated', $3)",
    )
    .bind(channel_id)
    .bind(event_seq)
    .bind(json!({ "message_id": message_id, "body": client_body, "edited_at": edited_at }))
    .execute(&mut *tx)
    .await?;

    let sender_id: Uuid = row.get("sender_id");
    let sender_name = body
        .get("sender_name")
        .and_then(Value::as_str)
        .map(ToString::to_string)
        .unwrap_or_else(|| "Bot".to_string());
    let parent_id: Option<Uuid> = row.get("parent_id");
    let seq: i64 = row.get("seq");
    let client_msg_id: Uuid = row.get("client_msg_id");
    let created_at: DateTime<Utc> = row.get("created_at");
    let reply_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
    )
    .bind(message_id)
    .fetch_one(&mut *tx)
    .await?;
    let (reactions, mentions, pinned) =
        hydrate_broadcast_message_fields_in_tx(&mut tx, message_id).await?;

    tx.commit().await?;
    Ok((
        MessageDto {
            id: message_id,
            channel_id,
            parent_id,
            sender_id,
            sender_name,
            webhook: true,
            seq,
            body: client_body,
            client_msg_id,
            created_at,
            edited_at: Some(edited_at),
            reactions,
            mentions,
            reply_count,
            rank: None,
            pinned,
            saved: false,
        },
        suppressed_user_ids,
    ))
}

/// Soft-deletes a message previously posted by `bot_id`, preserving global lock order,
/// cleaning up pins/saves/later items and unreferenced attachments, and returning
/// restricted-visibility suppressions.
pub async fn delete_bot_message(
    pool: &PgPool,
    message_id: Uuid,
    bot_id: Uuid,
    allowed_channel_ids: &[Uuid],
) -> ApiResult<DeletedMessageOutcome> {
    let hint_parent_id: Option<Uuid> =
        sqlx::query_scalar("SELECT parent_id FROM messages WHERE id = $1 AND deleted_at IS NULL")
            .bind(message_id)
            .fetch_optional(pool)
            .await?
            .flatten();

    let mut tx = pool.begin().await?;
    let mut parent_seq_opt: Option<i64> = None;
    if let Some(pid) = hint_parent_id {
        parent_seq_opt = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(pid)
        .fetch_optional(&mut *tx)
        .await?;
    }
    let row = sqlx::query(
        "SELECT m.channel_id, m.parent_id, m.seq, m.body, c.workspace_id
         FROM messages m
         JOIN channels c ON c.id = m.channel_id
         JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
         WHERE m.id = $1 AND m.deleted_at IS NULL
         FOR UPDATE OF m",
    )
    .bind(message_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let channel_id: Uuid = row.get("channel_id");
    let workspace_id: Uuid = row.get("workspace_id");
    let parent_id: Option<Uuid> = row.get("parent_id");
    let msg_seq: i64 = row.get("seq");
    let body: Value = row.get("body");
    let owner_bot = body
        .get("bot_id")
        .and_then(Value::as_str)
        .and_then(|s| Uuid::parse_str(s).ok());
    if owner_bot != Some(bot_id) || !allowed_channel_ids.contains(&channel_id) {
        return Err(ApiError::Forbidden);
    }
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if let Some(pid) = parent_id {
        if hint_parent_id != Some(pid) {
            parent_seq_opt = sqlx::query_scalar(
                "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
            )
            .bind(pid)
            .fetch_optional(&mut *tx)
            .await?;
        }
        if parent_seq_opt.is_none() {
            return Err(ApiError::NotFound);
        }
    }

    let mut candidate_file_ids = Vec::new();
    extract_attachment_file_ids(&body, &mut candidate_file_ids);
    if parent_id.is_none() {
        let reply_bodies: Vec<Value> = sqlx::query_scalar(
            "SELECT body FROM messages
             WHERE parent_id = $1 AND deleted_at IS NULL AND body ->> 'bot_id' = $2",
        )
        .bind(message_id)
        .bind(bot_id.to_string())
        .fetch_all(&mut *tx)
        .await?;
        for reply_body in &reply_bodies {
            extract_attachment_file_ids(reply_body, &mut candidate_file_ids);
        }
    }

    sqlx::query("UPDATE messages SET deleted_at = now() WHERE id = $1")
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
    if parent_id.is_none() {
        sqlx::query(
            "DELETE FROM pinned_messages
             WHERE message_id = $1
                OR message_id IN (SELECT id FROM messages WHERE parent_id = $1)",
        )
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM saved_messages
             WHERE message_id = $1
                OR message_id IN (SELECT id FROM messages WHERE parent_id = $1)",
        )
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM later_items
             WHERE message_id = $1
                OR message_id IN (SELECT id FROM messages WHERE parent_id = $1)",
        )
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query("DELETE FROM pinned_messages WHERE message_id = $1")
            .bind(message_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM saved_messages WHERE message_id = $1")
            .bind(message_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM later_items WHERE message_id = $1")
            .bind(message_id)
            .execute(&mut *tx)
            .await?;
    }

    let deleted_files = if candidate_file_ids.is_empty() {
        Vec::new()
    } else {
        let mut lock_ids = candidate_file_ids;
        lock_ids.sort_unstable();
        lock_ids.dedup();
        let locked_candidates = sqlx::query(
            "SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket FROM files WHERE id = ANY($1::uuid[]) ORDER BY id FOR UPDATE",
        )
        .bind(&lock_ids)
        .fetch_all(&mut *tx)
        .await?;
        let mut obj_locks: Vec<(String, String, crate::files::FileStorageLocation)> =
            locked_candidates
                .iter()
                .map(|r| {
                    let key: String = r.get("object_key");
                    let loc = crate::files::FileStorageLocation {
                        backend: r.get("storage_backend"),
                        endpoint: r.get("storage_endpoint"),
                        bucket: r.get("storage_bucket"),
                    };
                    let sort_key = crate::files::storage_object_ref_lock_key(&key, &loc);
                    (sort_key, key, loc)
                })
                .collect();
        obj_locks.sort_by(|a, b| a.0.cmp(&b.0));
        obj_locks.dedup_by(|a, b| a.0 == b.0);
        for (_, key, loc) in &obj_locks {
            crate::files::lock_storage_object_ref_tx(&mut tx, key, loc).await?;
        }

        let deleted_rows = sqlx::query(
            "DELETE FROM files f
             WHERE f.id = ANY($1::uuid[])
               AND f.workspace_id = $2
               AND f.purpose = 'attachment'
               AND NOT EXISTS (
                   SELECT 1 FROM users u WHERE u.avatar_file_id = f.id
               )
               AND NOT EXISTS (
                   SELECT 1
                   FROM messages m
                   JOIN channels c ON c.id = m.channel_id
                   WHERE c.workspace_id = f.workspace_id
                     AND m.deleted_at IS NULL
                     AND (
                         m.parent_id IS NULL
                         OR EXISTS (
                             SELECT 1 FROM messages pm
                             WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL
                         )
                         OR m.body ->> 'bot_id' IS DISTINCT FROM $3::text
                         OR f.uploaded_by_bot_id IS DISTINCT FROM $3
                     )
                     AND (m.body -> 'attachments')
                         @> jsonb_build_array(jsonb_build_object('file_id', f.id::text))
               )
             RETURNING f.id, f.workspace_id, f.uploader_id, f.object_key, f.name,
                       f.mime, f.size, f.checksum, f.uploaded_at, f.presign_expires_at,
                       f.upload_started_at, f.upload_lease,
                       f.storage_backend, f.storage_endpoint, f.storage_bucket",
        )
        .bind(&lock_ids)
        .bind(workspace_id)
        .bind(bot_id)
        .fetch_all(&mut *tx)
        .await?;
        deleted_rows
            .iter()
            .map(crate::files::file_from_row)
            .collect()
    };

    let mut enqueued_obj_keys = std::collections::HashSet::new();
    for file in &deleted_files {
        let dedup_key =
            crate::files::storage_object_ref_lock_key(&file.object_key, &file.storage_location);
        if enqueued_obj_keys.insert(dedup_key) {
            let _ =
                crate::files::enqueue_deleted_storage_object_if_unreferenced(&mut tx, file).await?;
        }
    }

    let parent_reply_count = if let Some(pid) = parent_id {
        let count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
        )
        .bind(pid)
        .fetch_one(&mut *tx)
        .await?;
        Some(count)
    } else {
        None
    };
    let event_seq: i64 = sqlx::query_scalar(
        "UPDATE channels
         SET last_seq = GREATEST(
             last_seq,
             COALESCE((SELECT MAX(seq) FROM messages WHERE channel_id = $1), 0),
             COALESCE((SELECT MAX(seq) FROM channel_events WHERE channel_id = $1), 0)
         ) + 1
         WHERE id = $1
         RETURNING last_seq",
    )
    .bind(channel_id)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO channel_events (channel_id, seq, event_type, payload)
         VALUES ($1, $2, 'message.deleted', $3)",
    )
    .bind(channel_id)
    .bind(event_seq)
    .bind(json!({ "message_id": message_id, "parent_id": parent_id, "parent_reply_count": parent_reply_count }))
    .execute(&mut *tx)
    .await?;

    let visibility_seq = parent_seq_opt.unwrap_or(msg_seq);
    let mut suppressed_user_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id
         FROM channel_members
         WHERE channel_id = $1 AND cleared_before_seq >= $2",
    )
    .bind(channel_id)
    .bind(visibility_seq)
    .fetch_all(&mut *tx)
    .await?;
    append_restricted_visibility_suppressions_tx(
        &mut tx,
        channel_id,
        workspace_id,
        &body,
        &mut suppressed_user_ids,
    )
    .await?;

    tx.commit().await?;
    Ok(DeletedMessageOutcome {
        channel_id,
        parent_id,
        parent_reply_count,
        deleted_files,
        suppressed_user_ids,
    })
}

/// Atomic claim metadata held while an Action Card's external callback is in flight.
#[derive(Debug, Clone)]
pub struct ClaimedCardAction {
    pub claim_id: Uuid,
    pub workspace_id: Uuid,
    pub channel_id: Uuid,
    pub action_id: String,
    pub action_label: String,
    pub callback_url: Option<String>,
    pub signing_source: Option<Value>,
}

const CARD_ACTION_CLAIM_TTL_SECS: i64 = 20;

/// Atomically claims an unresolved `action_card` under `SELECT ... FOR UPDATE` BEFORE any
/// outbound HTTP callback runs, preventing TOCTOU double-approvals under concurrent clicks.
pub async fn claim_message_card_action(
    pool: &PgPool,
    message_id: Uuid,
    actor_user_id: Uuid,
    action_id: &str,
) -> ApiResult<ClaimedCardAction> {
    let mut tx = pool.begin().await?;
    let row = sqlx::query(
        "SELECT m.channel_id, m.body, c.workspace_id
         FROM messages m
         JOIN channels c ON c.id = m.channel_id
         WHERE m.id = $1 AND m.deleted_at IS NULL
         FOR UPDATE",
    )
    .bind(message_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let channel_id: Uuid = row.get("channel_id");
    let workspace_id: Uuid = row.get("workspace_id");
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    let mut body: Value = row.get("body");
    let signing_source = body.get("_card_signing_source").cloned();
    let card_val = body
        .get("card")
        .ok_or_else(|| ApiError::bad_request("card_not_found", "该消息不包含可交互卡片"))?;
    let card: oarchat_protocol::StructuredCardDto = serde_json::from_value(card_val.clone())
        .map_err(|_| ApiError::bad_request("invalid_structured_card", "卡片数据结构异常"))?;
    if card.template != oarchat_protocol::CARD_TEMPLATE_ACTION_CARD {
        return Err(ApiError::bad_request(
            "card_not_actionable",
            "只有动作卡片支持按钮回调",
        ));
    }
    if card.resolved.is_some() {
        return Err(ApiError::conflict(
            "card_already_resolved",
            "该动作卡片已完成处理",
        ));
    }
    if let Some(pending) = card_val.get("_pending_claim").and_then(Value::as_object)
        && let Some(claimed_at_str) = pending.get("claimed_at").and_then(Value::as_str)
        && let Ok(claimed_at) = DateTime::parse_from_rfc3339(claimed_at_str)
        && (Utc::now() - claimed_at.with_timezone(&Utc)).num_seconds() < CARD_ACTION_CLAIM_TTL_SECS
    {
        return Err(ApiError::conflict(
            "card_action_in_progress",
            "该动作卡片正在处理中，请勿重复提交",
        ));
    }
    let btn = card
        .actions
        .iter()
        .find(|a| a.id == action_id)
        .ok_or_else(|| {
            ApiError::bad_request("card_action_not_found", "未找到对应的卡片动作按钮")
        })?;
    let action_id_owned = btn.id.clone();
    let action_label = btn.label.clone();
    let callback_url = card
        .callback_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let claim_id = Uuid::new_v4();
    if let Some(card_obj) = body.get_mut("card").and_then(Value::as_object_mut) {
        card_obj.insert(
            "_pending_claim".into(),
            json!({
                "claim_id": claim_id,
                "action_id": action_id_owned,
                "actor_id": actor_user_id,
                "claimed_at": Utc::now().to_rfc3339(),
            }),
        );
    }
    sqlx::query("UPDATE messages SET body = $2 WHERE id = $1")
        .bind(message_id)
        .bind(&body)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(ClaimedCardAction {
        claim_id,
        workspace_id,
        channel_id,
        action_id: action_id_owned,
        action_label,
        callback_url,
        signing_source,
    })
}

/// Releases an in-flight Action Card claim when the outbound webhook fails, allowing clean retry.
pub async fn release_message_card_action_claim(
    pool: &PgPool,
    message_id: Uuid,
    claim_id: Uuid,
) -> ApiResult<()> {
    let mut tx = pool.begin().await?;
    let Some(mut body): Option<Value> = sqlx::query_scalar(
        "SELECT body FROM messages WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(message_id)
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(());
    };
    let matches = body
        .get("card")
        .and_then(|c| c.get("_pending_claim"))
        .and_then(|p| p.get("claim_id"))
        .and_then(Value::as_str)
        == Some(claim_id.to_string().as_str());
    if matches && let Some(card_obj) = body.get_mut("card").and_then(Value::as_object_mut) {
        card_obj.remove("_pending_claim");
        sqlx::query("UPDATE messages SET body = $2 WHERE id = $1")
            .bind(message_id)
            .bind(&body)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Atomically updates `body.card.resolved` (or replaces `body.card`) after an Action Card button callback succeeds.
/// Enforces `resolved.is_none()` and verifies `expected_claim_id` under `FOR UPDATE`.
#[allow(clippy::too_many_arguments)]
pub async fn update_message_card_resolved(
    pool: &PgPool,
    message_id: Uuid,
    actor_user_id: Uuid,
    expected_claim_id: Uuid,
    resolved: oarchat_protocol::CardResolvedStateDto,
    replacement_card: Option<oarchat_protocol::StructuredCardDto>,
    allow_http_local: bool,
) -> ApiResult<(MessageDto, Vec<Uuid>)> {
    let hint_parent_id: Option<Uuid> =
        sqlx::query_scalar("SELECT parent_id FROM messages WHERE id = $1 AND deleted_at IS NULL")
            .bind(message_id)
            .fetch_optional(pool)
            .await?
            .flatten();

    let mut tx = pool.begin().await?;
    // Acquire parent `FOR SHARE` BEFORE child `FOR UPDATE OF m` to match global parent -> child lock order.
    let mut parent_seq_opt: Option<i64> = None;
    if let Some(pid) = hint_parent_id {
        parent_seq_opt = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        )
        .bind(pid)
        .fetch_optional(&mut *tx)
        .await?;
    }
    let row = sqlx::query(
        "SELECT m.channel_id, m.parent_id, m.sender_id, m.seq, m.body, m.client_msg_id, m.created_at,
                COALESCE(NULLIF(m.body ->> 'sender_name', ''), u.display_name) AS sender_name,
                (m.body ? 'sender_name') AS is_webhook,
                c.workspace_id
         FROM messages m
         JOIN users u ON u.id = m.sender_id
         JOIN channels c ON c.id = m.channel_id
         WHERE m.id = $1 AND m.deleted_at IS NULL
         FOR UPDATE OF m",
    )
    .bind(message_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let channel_id: Uuid = row.get("channel_id");
    let workspace_id: Uuid = row.get("workspace_id");
    let parent_id: Option<Uuid> = row.get("parent_id");
    let msg_seq: i64 = row.get("seq");
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if let Some(pid) = parent_id {
        if hint_parent_id != Some(pid) {
            parent_seq_opt = sqlx::query_scalar(
                "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
            )
            .bind(pid)
            .fetch_optional(&mut *tx)
            .await?;
        }
        if parent_seq_opt.is_none() {
            return Err(ApiError::NotFound);
        }
    }
    let mut body: Value = row.get("body");
    let already_resolved = body
        .get("card")
        .and_then(|c| c.get("resolved"))
        .is_some_and(|v| !v.is_null());
    if already_resolved {
        return Err(ApiError::conflict(
            "card_already_resolved",
            "该动作卡片已完成处理",
        ));
    }
    let claim_matches = body
        .get("card")
        .and_then(|c| c.get("_pending_claim"))
        .and_then(|p| p.get("claim_id"))
        .and_then(Value::as_str)
        == Some(expected_claim_id.to_string().as_str());
    if !claim_matches {
        return Err(ApiError::conflict(
            "card_action_in_progress",
            "该动作卡片已被其他请求接管处理",
        ));
    }
    let mut applied_replacement = false;
    if let Some(mut new_card) = replacement_card {
        new_card.callback_url = None;
        if new_card.resolved.is_none() {
            new_card.resolved = Some(resolved.clone());
        }
        match crate::models::attach_structured_card_with_opts(
            &mut body,
            &new_card,
            allow_http_local,
        ) {
            Ok(()) => applied_replacement = true,
            Err(err) => {
                tracing::warn!(
                    message_id = %message_id,
                    error = %err,
                    "action card callback returned invalid replacement_card; falling back to resolving original card"
                );
            }
        }
    }
    if !applied_replacement {
        if let Some(card_obj) = body.get_mut("card").and_then(Value::as_object_mut) {
            card_obj.remove("_pending_claim");
            card_obj.insert(
                "resolved".into(),
                serde_json::to_value(&resolved).unwrap_or(Value::Null),
            );
            refresh_message_search_text(&mut body);
        } else {
            return Err(ApiError::bad_request(
                "card_not_found",
                "该消息不包含可交互卡片",
            ));
        }
    }
    let edited_at: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE messages SET body = $2, edited_at = now() WHERE id = $1 RETURNING edited_at",
    )
    .bind(message_id)
    .bind(&body)
    .fetch_one(&mut *tx)
    .await?;

    let visibility_seq = parent_seq_opt.unwrap_or(msg_seq);
    let mut suppressed_user_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id
         FROM channel_members
         WHERE channel_id = $1 AND cleared_before_seq >= $2",
    )
    .bind(channel_id)
    .bind(visibility_seq)
    .fetch_all(&mut *tx)
    .await?;
    append_restricted_visibility_suppressions_tx(
        &mut tx,
        channel_id,
        workspace_id,
        &body,
        &mut suppressed_user_ids,
    )
    .await?;

    let client_body = sanitized_message_body_for_client(&body);
    let event_seq: i64 = sqlx::query_scalar(
        "UPDATE channels
         SET last_seq = GREATEST(
             last_seq,
             COALESCE((SELECT MAX(seq) FROM messages WHERE channel_id = $1), 0),
             COALESCE((SELECT MAX(seq) FROM channel_events WHERE channel_id = $1), 0)
         ) + 1
         WHERE id = $1
         RETURNING last_seq",
    )
    .bind(channel_id)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO channel_events (channel_id, seq, event_type, payload)
         VALUES ($1, $2, 'message.updated', $3)",
    )
    .bind(channel_id)
    .bind(event_seq)
    .bind(json!({ "message_id": message_id, "body": client_body, "edited_at": edited_at, "actor_id": actor_user_id }))
    .execute(&mut *tx)
    .await?;

    let reply_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
    )
    .bind(message_id)
    .fetch_one(&mut *tx)
    .await?;
    let (reactions, mentions, pinned) =
        hydrate_broadcast_message_fields_in_tx(&mut tx, message_id).await?;
    tx.commit().await?;
    Ok((
        MessageDto {
            id: message_id,
            channel_id,
            parent_id: row.get("parent_id"),
            sender_id: row.get("sender_id"),
            sender_name: row.get("sender_name"),
            webhook: row.get("is_webhook"),
            seq: row.get("seq"),
            body: client_body,
            client_msg_id: row.get("client_msg_id"),
            created_at: row.get("created_at"),
            edited_at: Some(edited_at),
            reactions,
            mentions,
            reply_count,
            rank: None,
            pinned,
            saved: false,
        },
        suppressed_user_ids,
    ))
}

pub async fn edit_message(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
    body: Value,
) -> ApiResult<MessageDto> {
    edit_message_with_limit(
        pool,
        message_id,
        user_id,
        body,
        crate::models::DEFAULT_MAX_MESSAGE_CHARS,
    )
    .await
}

#[derive(Debug, Clone)]
pub struct EditedMessage {
    pub message: MessageDto,
    pub suppressed_user_ids: Vec<Uuid>,
}

pub async fn edit_message_with_limit(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
    body: Value,
    max_message_chars: usize,
) -> ApiResult<MessageDto> {
    edit_message_detailed_with_limit(pool, message_id, user_id, body, max_message_chars)
        .await
        .map(|out| out.message)
}

pub async fn edit_message_detailed_with_limit(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
    mut body: Value,
    max_message_chars: usize,
) -> ApiResult<EditedMessage> {
    let (has_explicit_mention_ids, edit_explicit_mentions) = take_explicit_mention_ids(&mut body);
    let edit_explicit_broadcast = take_explicit_mention_all(&mut body);
    let raw_text = body
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    let max_chars = max_message_chars.clamp(1, 100_000);
    if raw_text.chars().count() > max_chars {
        return Err(ApiError::bad_request(
            "message_too_long",
            format!("消息不能超过 {max_chars} 个字符"),
        ));
    }

    let (channel_id, meta_parent_id, sender_id) =
        load_accessible_message_meta(pool, message_id, user_id, true).await?;
    if sender_id != user_id {
        return Err(ApiError::Forbidden);
    }

    let mut tx = pool.begin().await?;
    let (workspace_id, cleared_before_seq) =
        lock_channel_membership_access(&mut tx, channel_id, user_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let mut parent_seq_opt: Option<i64> = None;
    if let Some(parent_id) = meta_parent_id {
        let parent_seq: Option<i64> = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        )
        .bind(parent_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(pseq) = parent_seq else {
            return Err(ApiError::NotFound);
        };
        if pseq <= cleared_before_seq {
            return Err(ApiError::NotFound);
        }
        parent_seq_opt = Some(pseq);
    }
    let row = sqlx::query(
        "SELECT sender_id, parent_id, seq, body, explicit_mention_ids, explicit_mention_all
         FROM messages WHERE id = $1 AND deleted_at IS NULL
         FOR UPDATE",
    )
    .bind(message_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    if row.get::<Uuid, _>("sender_id") != user_id {
        return Err(ApiError::Forbidden);
    }
    let msg_seq: i64 = row.get("seq");
    if msg_seq <= cleared_before_seq {
        return Err(ApiError::NotFound);
    }
    if let Some(parent_id) = row.get::<Option<Uuid>, _>("parent_id")
        && meta_parent_id != Some(parent_id)
    {
        let parent_seq: Option<i64> = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        )
        .bind(parent_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(pseq) = parent_seq else {
            return Err(ApiError::NotFound);
        };
        if pseq <= cleared_before_seq {
            return Err(ApiError::NotFound);
        }
        parent_seq_opt = Some(pseq);
    }
    let visibility_seq = parent_seq_opt.unwrap_or(msg_seq);
    let stored_explicit_ids: Vec<Uuid> = row.get("explicit_mention_ids");
    let stored_explicit_all: Option<bool> = row.get("explicit_mention_all");
    let mut original_body: Value = row.get("body");
    if original_body.get("system_source").is_some() {
        return Err(ApiError::Forbidden);
    }
    let previous_text = message_search_text(&original_body).to_string();
    let has_attachments = original_body
        .get("attachments")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty());
    let has_blocks = original_body
        .get("blocks")
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty());
    let has_notebook_card = original_body
        .get("notebook_card")
        .is_some_and(|v| !v.is_null());
    let has_analytics_card = original_body
        .get("analytics_card")
        .is_some_and(|v| !v.is_null());
    let has_monitor_card = original_body
        .get("monitor_card")
        .is_some_and(|v| !v.is_null());
    let has_card = original_body.get("card").is_some_and(|v| !v.is_null());
    let has_meeting = original_body.get("meeting").is_some_and(|v| !v.is_null());
    if raw_text.is_empty()
        && !has_attachments
        && !has_blocks
        && !has_notebook_card
        && !has_analytics_card
        && !has_monitor_card
        && !has_card
        && !has_meeting
    {
        return Err(ApiError::bad_request("message_empty", "消息不能为空"));
    }
    if original_body.is_object() {
        original_body["text"] = Value::String(raw_text.to_string());
    } else {
        original_body = json!({ "text": raw_text });
    }
    refresh_message_search_text(&mut original_body);
    let next_text = message_search_text(&original_body);

    let existing_mention_rows = sqlx::query(
        "SELECT user_id, is_direct
         FROM mentions
         WHERE message_id = $1
         ORDER BY created_at, user_id",
    )
    .bind(message_id)
    .fetch_all(&mut *tx)
    .await?;
    let mut existing_direct_ids = Vec::new();
    let mut existing_had_broadcast = false;
    for mention_row in existing_mention_rows {
        let uid: Uuid = mention_row.get("user_id");
        let is_direct: bool = mention_row.get("is_direct");
        if is_direct {
            existing_direct_ids.push(uid);
        } else {
            existing_had_broadcast = true;
        }
    }
    let (effective_explicit_ids, explicit_user_names) = if has_explicit_mention_ids {
        let user_names: HashMap<Uuid, String> = if edit_explicit_mentions.is_empty() {
            HashMap::new()
        } else {
            sqlx::query(
                "SELECT u.id, u.display_name
                 FROM users u
                 WHERE u.id = ANY($1)
                   AND (
                       EXISTS (
                           SELECT 1 FROM memberships wm
                           JOIN channels c ON c.workspace_id = wm.workspace_id
                           WHERE c.id = $2 AND wm.user_id = u.id
                       )
                       OR EXISTS (
                           SELECT 1 FROM messages msg
                           WHERE msg.channel_id = $2 AND msg.sender_id = u.id
                       )
                       OR EXISTS (
                           SELECT 1 FROM mentions mn
                           JOIN messages msg ON msg.id = mn.message_id
                           WHERE msg.channel_id = $2 AND mn.user_id = u.id
                       )
                   )",
            )
            .bind(&edit_explicit_mentions)
            .bind(channel_id)
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .map(|r| (r.get("id"), r.get("display_name")))
            .collect()
        };
        let scoped_ids: Vec<Uuid> = edit_explicit_mentions
            .into_iter()
            .filter(|id| user_names.contains_key(id))
            .collect();
        (scoped_ids, user_names)
    } else {
        let mut combined = stored_explicit_ids;
        for uid in existing_direct_ids {
            if !combined.contains(&uid) {
                combined.push(uid);
            }
        }
        if combined.is_empty() {
            (combined, HashMap::new())
        } else {
            let user_name_rows = sqlx::query(
                "SELECT u.id, u.display_name
                 FROM users u
                 WHERE u.id = ANY($1)
                   AND (
                       EXISTS (
                           SELECT 1 FROM memberships wm
                           JOIN channels c ON c.workspace_id = wm.workspace_id
                           WHERE c.id = $2 AND wm.user_id = u.id
                       )
                       OR EXISTS (
                           SELECT 1 FROM messages msg
                           WHERE msg.channel_id = $2 AND msg.sender_id = u.id
                       )
                       OR EXISTS (
                           SELECT 1 FROM mentions mn
                           JOIN messages msg ON msg.id = mn.message_id
                           WHERE msg.channel_id = $2 AND mn.user_id = u.id
                       )
                   )",
            )
            .bind(&combined)
            .bind(channel_id)
            .fetch_all(&mut *tx)
            .await?;
            let user_names: HashMap<Uuid, String> = user_name_rows
                .into_iter()
                .map(|r| (r.get("id"), r.get("display_name")))
                .collect();
            let retained =
                retain_surviving_explicit_ids(&combined, &user_names, &previous_text, next_text);
            (retained, user_names)
        }
    };
    let longer_explicit_names: Vec<&str> = effective_explicit_ids
        .iter()
        .filter_map(|id| explicit_user_names.get(id).map(String::as_str))
        .filter(|name| broadcast_mention_len(name).is_some_and(|b_len| name.len() > b_len))
        .collect();
    let effective_explicit_broadcast = if let Some(explicit_all) = edit_explicit_broadcast {
        explicit_all
    } else if stored_explicit_all.unwrap_or(existing_had_broadcast) {
        let prev_standalone_broadcast =
            text_has_visible_broadcast_outside_names(&previous_text, &longer_explicit_names);
        let next_standalone_broadcast =
            text_has_visible_broadcast_outside_names(next_text, &longer_explicit_names);
        !(prev_standalone_broadcast && !next_standalone_broadcast)
    } else {
        false
    };
    let resolution = sync_mentions(
        &mut tx,
        channel_id,
        message_id,
        next_text,
        &effective_explicit_ids,
        effective_explicit_broadcast,
        Some(user_id),
    )
    .await?;
    let has_visible_broadcast = text_has_visible_broadcast_token(next_text);
    let next_stored_explicit_ids: Vec<Uuid> = if next_text.contains('@') {
        effective_explicit_ids.clone()
    } else {
        Vec::new()
    };
    let next_stored_explicit_all: Option<bool> = if let Some(explicit_all) = edit_explicit_broadcast
    {
        if has_visible_broadcast {
            Some(explicit_all)
        } else {
            None
        }
    } else if resolution.had_broadcast && has_visible_broadcast {
        Some(true)
    } else {
        None
    };

    let updated = sqlx::query(
        "UPDATE messages
         SET body = $2,
             edited_at = now(),
             explicit_mention_ids = $3,
             explicit_mention_all = $4
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(message_id)
    .bind(&original_body)
    .bind(&next_stored_explicit_ids)
    .bind(next_stored_explicit_all)
    .execute(&mut *tx)
    .await?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    let mut suppressed_user_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id
         FROM channel_members
         WHERE channel_id = $1 AND cleared_before_seq >= $2",
    )
    .bind(channel_id)
    .bind(visibility_seq)
    .fetch_all(&mut *tx)
    .await?;
    append_restricted_visibility_suppressions_tx(
        &mut tx,
        channel_id,
        workspace_id,
        &original_body,
        &mut suppressed_user_ids,
    )
    .await?;
    if !suppressed_user_ids.is_empty() {
        sqlx::query("DELETE FROM mentions WHERE message_id = $1 AND user_id = ANY($2::uuid[])")
            .bind(message_id)
            .bind(&suppressed_user_ids)
            .execute(&mut *tx)
            .await?;
    }
    let edited = fetch_message_in_tx(&mut tx, message_id, user_id).await?;
    tx.commit().await?;
    Ok(EditedMessage {
        message: edited,
        suppressed_user_ids,
    })
}

#[derive(Debug, Clone)]
pub struct DeletedMessageOutcome {
    pub channel_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub parent_reply_count: Option<i64>,
    pub deleted_files: Vec<crate::files::StoredFile>,
    pub suppressed_user_ids: Vec<Uuid>,
}

fn extract_attachment_file_ids(body: &Value, out: &mut Vec<Uuid>) {
    let Some(items) = body.get("attachments").and_then(Value::as_array) else {
        return;
    };
    for item in items {
        if let Some(id_str) = item.get("file_id").and_then(Value::as_str)
            && let Ok(file_id) = Uuid::parse_str(id_str)
            && !out.contains(&file_id)
        {
            out.push(file_id);
        }
    }
}

pub async fn delete_message(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
) -> ApiResult<(Uuid, Option<Uuid>)> {
    let outcome = delete_message_with_files(pool, message_id, user_id).await?;
    Ok((outcome.channel_id, outcome.parent_id))
}

/// Soft-deletes a message and atomically deletes any attached `files` rows
/// (including attachments on orphaned thread replies when deleting a root
/// message) that are no longer referenced by any remaining live message or user
/// avatar. Callers must remove the returned `StoredFile` objects and thumbnails
/// from object storage after commit.
pub async fn delete_message_with_files(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
) -> ApiResult<DeletedMessageOutcome> {
    let meta = load_accessible_message_meta_full(pool, message_id, user_id, true).await?;
    let (channel_id, meta_parent_id) = (meta.channel_id, meta.parent_id);
    let mut tx = pool.begin().await?;
    let (workspace_id, cleared_before_seq) =
        lock_channel_membership_access(&mut tx, channel_id, user_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    // Serialize sibling reply deletions and concurrent reply creations on the
    // thread root before locking the child message or candidate file rows.
    // `create_message_detailed` locks `channel_members (SHARE)` -> `parent (SHARE)`
    // -> `files (UPDATE)`, and deleting a root locks `channel_members (SHARE)`
    // -> `root (UPDATE)` -> `files (UPDATE)`, so acquiring `parent (UPDATE)`
    // here preserves a strict global lock order and keeps `parent_reply_count`
    // exact under concurrent deletes/creates.
    let mut parent_seq_opt: Option<i64> = None;
    if let Some(pid) = meta_parent_id {
        let pseq: Option<i64> = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        )
        .bind(pid)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(pseq) = pseq else {
            return Err(ApiError::NotFound);
        };
        if pseq <= cleared_before_seq {
            return Err(ApiError::NotFound);
        }
        parent_seq_opt = Some(pseq);
    }
    let row = sqlx::query(
        "SELECT parent_id, sender_id, seq, body
         FROM messages WHERE id = $1 AND deleted_at IS NULL
         FOR UPDATE",
    )
    .bind(message_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let sender_id: Uuid = row.get("sender_id");
    if sender_id != user_id {
        return Err(ApiError::Forbidden);
    }
    let msg_seq: i64 = row.get("seq");
    if msg_seq <= cleared_before_seq {
        return Err(ApiError::NotFound);
    }
    let parent_id: Option<Uuid> = row.get("parent_id");
    if let Some(pid) = parent_id
        && meta_parent_id != Some(pid)
    {
        let pseq: Option<i64> = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        )
        .bind(pid)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(pseq) = pseq else {
            return Err(ApiError::NotFound);
        };
        if pseq <= cleared_before_seq {
            return Err(ApiError::NotFound);
        }
        parent_seq_opt = Some(pseq);
    }
    let visibility_seq = parent_seq_opt.unwrap_or(msg_seq);
    let body: Value = row.get("body");
    if body.get("system_source").is_some() {
        return Err(ApiError::Forbidden);
    }
    let mut candidate_file_ids = Vec::new();
    extract_attachment_file_ids(&body, &mut candidate_file_ids);

    // Deleting a root message permanently hides its thread replies via
    // THREAD_ALIVE_CLAUSE; collect only attachments sent/uploaded by the caller
    // so deleting a root can never destroy other users' uploaded files.
    if parent_id.is_none() {
        let reply_bodies: Vec<Value> = sqlx::query_scalar(
            "SELECT body FROM messages
             WHERE parent_id = $1 AND sender_id = $2 AND deleted_at IS NULL AND NOT (body ? 'bot_id')",
        )
        .bind(message_id)
        .bind(user_id)
        .fetch_all(&mut *tx)
        .await?;
        for reply_body in &reply_bodies {
            extract_attachment_file_ids(reply_body, &mut candidate_file_ids);
        }
    }

    sqlx::query("UPDATE messages SET deleted_at = now() WHERE id = $1")
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
    if parent_id.is_none() {
        sqlx::query(
            "DELETE FROM pinned_messages
             WHERE message_id = $1
                OR message_id IN (SELECT id FROM messages WHERE parent_id = $1)",
        )
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM saved_messages
             WHERE message_id = $1
                OR message_id IN (SELECT id FROM messages WHERE parent_id = $1)",
        )
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM later_items
             WHERE message_id = $1
                OR message_id IN (SELECT id FROM messages WHERE parent_id = $1)",
        )
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query("DELETE FROM pinned_messages WHERE message_id = $1")
            .bind(message_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM saved_messages WHERE message_id = $1")
            .bind(message_id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM later_items WHERE message_id = $1")
            .bind(message_id)
            .execute(&mut *tx)
            .await?;
    }

    let deleted_files = if candidate_file_ids.is_empty() {
        Vec::new()
    } else {
        let mut lock_ids = candidate_file_ids.clone();
        lock_ids.sort_unstable();
        lock_ids.dedup();
        let locked_candidates = sqlx::query(
            "SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket FROM files WHERE id = ANY($1::uuid[]) ORDER BY id FOR UPDATE",
        )
        .bind(&lock_ids)
        .fetch_all(&mut *tx)
        .await?;
        let mut obj_locks: Vec<(String, String, crate::files::FileStorageLocation)> =
            locked_candidates
                .iter()
                .map(|r| {
                    let key: String = r.get("object_key");
                    let loc = crate::files::FileStorageLocation {
                        backend: r.get("storage_backend"),
                        endpoint: r.get("storage_endpoint"),
                        bucket: r.get("storage_bucket"),
                    };
                    let sort_key = crate::files::storage_object_ref_lock_key(&key, &loc);
                    (sort_key, key, loc)
                })
                .collect();
        obj_locks.sort_by(|a, b| a.0.cmp(&b.0));
        obj_locks.dedup_by(|a, b| a.0 == b.0);
        for (_, key, loc) in &obj_locks {
            crate::files::lock_storage_object_ref_tx(&mut tx, key, loc).await?;
        }

        // Reclaim any candidate `purpose = 'attachment'` file in this workspace
        // once zero live messages and zero user avatars reference it, even when
        // the last surviving reference was a cross-user forward (`f.uploader_id != user_id`).
        // Never delete a file that is still referenced by another user's non-deleted reply
        // (even under a deleted root) or a non-deleted reply when the file was uploaded by
        // another user (`f.uploader_id <> $3`), enforcing M30 / F-9325e2d135.
        let deleted_rows = sqlx::query(
            "DELETE FROM files f
             WHERE f.id = ANY($1::uuid[])
               AND f.workspace_id = $2
               AND f.purpose = 'attachment'
               AND NOT EXISTS (
                   SELECT 1 FROM users u WHERE u.avatar_file_id = f.id
               )
               AND NOT EXISTS (
                   SELECT 1
                   FROM messages m
                   JOIN channels c ON c.id = m.channel_id
                   WHERE c.workspace_id = f.workspace_id
                     AND m.deleted_at IS NULL
                     AND (
                         m.parent_id IS NULL
                         OR EXISTS (
                             SELECT 1 FROM messages pm
                             WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL
                         )
                         OR m.sender_id <> $3
                         OR (m.body ? 'bot_id')
                         OR f.uploader_id <> $3
                         OR f.is_integration_upload
                     )
                     AND (m.body -> 'attachments')
                         @> jsonb_build_array(jsonb_build_object('file_id', f.id::text))
               )
             RETURNING f.id, f.workspace_id, f.uploader_id, f.object_key, f.name,
                       f.mime, f.size, f.checksum, f.uploaded_at, f.presign_expires_at,
                       f.upload_started_at, f.upload_lease,
                       f.storage_backend, f.storage_endpoint, f.storage_bucket",
        )
        .bind(&lock_ids)
        .bind(workspace_id)
        .bind(user_id)
        .fetch_all(&mut *tx)
        .await?;
        deleted_rows
            .iter()
            .map(crate::files::file_from_row)
            .collect()
    };

    // Object stores are not transactional. Record every unreferenced object (and
    // its thumbnail) in the storage-deletion outbox in the same transaction so
    // a transient S3/R2 failure is retried without ever deleting a deduplicated
    // object still referenced by another `files` row.
    let mut enqueued_obj_keys = std::collections::HashSet::new();
    for file in &deleted_files {
        let dedup_key =
            crate::files::storage_object_ref_lock_key(&file.object_key, &file.storage_location);
        if enqueued_obj_keys.insert(dedup_key) {
            let _ =
                crate::files::enqueue_deleted_storage_object_if_unreferenced(&mut tx, file).await?;
        }
    }

    let parent_reply_count = if let Some(pid) = parent_id {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM messages WHERE parent_id = $1 AND deleted_at IS NULL",
        )
        .bind(pid)
        .fetch_one(&mut *tx)
        .await?;
        Some(count)
    } else {
        None
    };

    let mut suppressed_user_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id
         FROM channel_members
         WHERE channel_id = $1 AND cleared_before_seq >= $2",
    )
    .bind(channel_id)
    .bind(visibility_seq)
    .fetch_all(&mut *tx)
    .await?;
    append_restricted_visibility_suppressions_tx(
        &mut tx,
        channel_id,
        workspace_id,
        &body,
        &mut suppressed_user_ids,
    )
    .await?;

    tx.commit().await?;
    Ok(DeletedMessageOutcome {
        channel_id,
        parent_id,
        parent_reply_count,
        deleted_files,
        suppressed_user_ids,
    })
}

pub async fn toggle_reaction(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
    emoji: &str,
) -> ApiResult<ReactionResponse> {
    let (resp, _) = toggle_reaction_detailed(pool, message_id, user_id, emoji).await?;
    Ok(resp)
}

pub async fn toggle_reaction_detailed(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
    emoji: &str,
) -> ApiResult<(ReactionResponse, Vec<Uuid>)> {
    let meta = load_accessible_message_meta_full(pool, message_id, user_id, true).await?;
    let (channel_id, parent_id) = (meta.channel_id, meta.parent_id);
    let mut tx = pool.begin().await?;
    let (workspace_id, cleared_before_seq) =
        lock_channel_membership_access(&mut tx, channel_id, user_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let mut parent_seq_opt: Option<i64> = None;
    if let Some(pid) = parent_id {
        let pseq: Option<i64> = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        )
        .bind(pid)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(pseq) = pseq else {
            return Err(ApiError::NotFound);
        };
        if pseq <= cleared_before_seq {
            return Err(ApiError::NotFound);
        }
        parent_seq_opt = Some(pseq);
    }
    let msg_row = sqlx::query(
        "SELECT seq, body FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
    )
    .bind(message_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(msg_row) = msg_row else {
        return Err(ApiError::NotFound);
    };
    let msg_seq: i64 = msg_row.get("seq");
    let msg_body: Value = msg_row.get("body");
    if msg_seq <= cleared_before_seq {
        return Err(ApiError::NotFound);
    }
    let visibility_seq = parent_seq_opt.unwrap_or(msg_seq);

    let removed =
        sqlx::query("DELETE FROM reactions WHERE message_id = $1 AND user_id = $2 AND emoji = $3")
            .bind(message_id)
            .bind(user_id)
            .bind(emoji)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    if removed == 0 {
        sqlx::query(
            "INSERT INTO reactions (message_id, user_id, emoji)
             VALUES ($1, $2, $3)
             ON CONFLICT DO NOTHING",
        )
        .bind(message_id)
        .bind(user_id)
        .bind(emoji)
        .execute(&mut *tx)
        .await?;
    }

    let mut suppressed_user_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT user_id
         FROM channel_members
         WHERE channel_id = $1 AND cleared_before_seq >= $2",
    )
    .bind(channel_id)
    .bind(visibility_seq)
    .fetch_all(&mut *tx)
    .await?;
    append_restricted_visibility_suppressions_tx(
        &mut tx,
        channel_id,
        workspace_id,
        &msg_body,
        &mut suppressed_user_ids,
    )
    .await?;

    tx.commit().await?;
    Ok((
        ReactionResponse {
            message_id,
            channel_id,
            reactions: reactions_for_message(pool, message_id, user_id).await?,
        },
        suppressed_user_ids,
    ))
}

pub async fn reactions_for_message(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
) -> ApiResult<Vec<ReactionDto>> {
    let rows = sqlx::query("SELECT emoji, user_id FROM reactions WHERE message_id = $1")
        .bind(message_id)
        .fetch_all(pool)
        .await?;
    let mut grouped: BTreeMap<String, (i64, bool)> = BTreeMap::new();
    for row in rows {
        let emoji: String = row.get("emoji");
        let reactor: Uuid = row.get("user_id");
        let entry = grouped.entry(emoji).or_insert((0, false));
        entry.0 += 1;
        entry.1 |= reactor == user_id;
    }
    Ok(grouped
        .into_iter()
        .map(|(emoji, (count, mine))| ReactionDto { emoji, count, mine })
        .collect())
}

pub const MAX_SEARCH_QUERY_CHARS: usize = 200;

fn escape_ilike(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            _ => escaped.push(ch),
        }
    }
    escaped
}

#[allow(dead_code)]
pub async fn search_messages(
    pool: &PgPool,
    user_id: Uuid,
    workspace_id: Option<Uuid>,
    channel_id: Option<Uuid>,
    needle: &str,
    limit: i64,
    offset: i64,
) -> ApiResult<SearchResponse> {
    search_messages_filtered(
        pool,
        user_id,
        workspace_id,
        channel_id,
        None,
        needle,
        limit,
        offset,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn search_messages_filtered(
    pool: &PgPool,
    user_id: Uuid,
    workspace_id: Option<Uuid>,
    channel_id: Option<Uuid>,
    sender_id: Option<Uuid>,
    needle: &str,
    limit: i64,
    offset: i64,
) -> ApiResult<SearchResponse> {
    search_messages_filtered_with_limits(
        pool,
        user_id,
        workspace_id,
        channel_id,
        sender_id,
        needle,
        limit,
        offset,
        MAX_SEARCH_QUERY_CHARS,
        12,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn search_messages_filtered_with_limits(
    pool: &PgPool,
    user_id: Uuid,
    workspace_id: Option<Uuid>,
    channel_id: Option<Uuid>,
    sender_id: Option<Uuid>,
    needle: &str,
    limit: i64,
    offset: i64,
    max_query_chars: usize,
    max_terms: usize,
) -> ApiResult<SearchResponse> {
    let needle = needle.trim();
    let limit = limit.clamp(1, 50);
    let offset = offset.clamp(0, 10_000);
    let thread_alive_clause = THREAD_ALIVE_CLAUSE;

    if needle.is_empty() {
        if sender_id.is_none() && channel_id.is_none() {
            return Ok(SearchResponse {
                messages: Vec::new(),
                total: 0,
            });
        }
        let select = message_select_wm_aware("");
        let sql = format!(
            "{select}
             JOIN channels c ON c.id = m.channel_id
             JOIN workspaces w ON w.id = c.workspace_id
             JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $1
             JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id
             WHERE wm.deactivated_at IS NULL
             AND w.suspended_at IS NULL
             AND ($2::uuid IS NULL OR c.workspace_id = $2)
             AND ($3::uuid IS NULL OR m.channel_id = $3)
             AND ($4::uuid IS NULL OR (m.sender_id = $4 AND NOT (m.body ? 'system_source')))
             AND m.deleted_at IS NULL
             AND {GUEST_INTERNAL_NOTE_CLAUSE}
             AND m.seq > cm.cleared_before_seq
             AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq AND {PM_GUEST_INTERNAL_NOTE_CLAUSE}))
             AND {thread_alive_clause}
             ORDER BY m.created_at DESC, m.id DESC
             LIMIT $5 OFFSET $6"
        );
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(user_id)
            .bind(workspace_id)
            .bind(channel_id)
            .bind(sender_id)
            .bind(limit)
            .bind(offset)
            .fetch_all(pool)
            .await?;
        let count_sql = format!(
            "SELECT count(*)
             FROM messages m
             JOIN channels c ON c.id = m.channel_id
             JOIN workspaces w ON w.id = c.workspace_id
             JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $1
             JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id
             WHERE wm.deactivated_at IS NULL
             AND w.suspended_at IS NULL
             AND ($2::uuid IS NULL OR c.workspace_id = $2)
             AND ($3::uuid IS NULL OR m.channel_id = $3)
             AND ($4::uuid IS NULL OR (m.sender_id = $4 AND NOT (m.body ? 'system_source')))
             AND m.deleted_at IS NULL
             AND {GUEST_INTERNAL_NOTE_CLAUSE}
             AND m.seq > cm.cleared_before_seq
             AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq AND {PM_GUEST_INTERNAL_NOTE_CLAUSE}))
             AND {thread_alive_clause}"
        );
        let total: (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(count_sql))
            .bind(user_id)
            .bind(workspace_id)
            .bind(channel_id)
            .bind(sender_id)
            .fetch_one(pool)
            .await?;
        let messages = hydrate_messages(pool, rows, user_id).await?;
        return Ok(SearchResponse {
            messages,
            total: total.0,
        });
    }
    let effective_max_chars = max_query_chars.clamp(20, 1000);
    if needle.chars().count() > effective_max_chars {
        return Err(ApiError::bad_request(
            "search_query_too_long",
            format!("搜索关键词不能超过 {effective_max_chars} 个字符"),
        ));
    }
    let effective_max_terms = max_terms.clamp(2, 32);
    let mut seen_terms = HashSet::new();
    let mut terms = Vec::new();
    for term in needle.split_whitespace() {
        if seen_terms.insert(term.to_lowercase()) {
            terms.push(term);
            if terms.len() > effective_max_terms {
                return Err(ApiError::bad_request(
                    "search_too_many_terms",
                    format!("搜索关键词不能超过 {effective_max_terms} 个独立词项"),
                ));
            }
        }
    }
    let primary_term = terms.first().copied().unwrap_or(needle);
    let primary_pattern = format!("%{}%", escape_ilike(primary_term));
    let extra_patterns: Vec<String> = terms
        .iter()
        .skip(1)
        .map(|term| format!("%{}%", escape_ilike(term)))
        .collect();
    let full_phrase_pattern = format!("%{}%", escape_ilike(needle));

    let searchable_expr = "CASE WHEN wm.role = 'guest' AND (
            m.body ? 'monitor_card'
            OR m.body ? 'analytics_card'
            OR (
                m.body ? 'issue_card'
                AND (
                    COALESCE((m.body -> 'issue_card' ->> 'redacted')::boolean, false)
                    OR m.body -> 'issue_card' ->> 'channel_id' IS NULL
                    OR m.body -> 'issue_card' ->> 'status' = 'triage'
                    OR m.body -> 'issue_card' ->> 'source_type' = 'beacon'
                )
            )
        ) THEN COALESCE(m.body ->> 'text', '')
        ELSE COALESCE(m.body ->> 'search_text', m.body ->> 'text', '') END";
    let extra_terms_clause = format!(
        "NOT EXISTS (
        SELECT 1 FROM unnest($8::text[]) AS pat
        WHERE ({searchable_expr}) NOT ILIKE pat ESCAPE '\\'
    )"
    );

    let rank_expr = format!(
        "(
            GREATEST(
                similarity(({searchable_expr}), $1),
                word_similarity($1, ({searchable_expr}))
            )
            + CASE WHEN ({searchable_expr}) ILIKE $9 ESCAPE '\\' THEN 0.25 ELSE 0.0 END
        )::float8 AS rank"
    );
    let select = message_select_wm_aware(&rank_expr);
    let sql = format!(
        "{select}
         JOIN channels c ON c.id = m.channel_id
         JOIN workspaces w ON w.id = c.workspace_id
         JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $3
         JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id
         WHERE wm.deactivated_at IS NULL
         AND w.suspended_at IS NULL
         AND ($4::uuid IS NULL OR c.workspace_id = $4)
         AND ($5::uuid IS NULL OR m.channel_id = $5)
         AND ($10::uuid IS NULL OR (m.sender_id = $10 AND NOT (m.body ? 'system_source')))
         AND m.deleted_at IS NULL
         AND {GUEST_INTERNAL_NOTE_CLAUSE}
         AND m.seq > cm.cleared_before_seq
         AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq AND {PM_GUEST_INTERNAL_NOTE_CLAUSE}))
         AND {thread_alive_clause}
         AND ({searchable_expr}) ILIKE $2 ESCAPE '\\'
         AND {extra_terms_clause}
         ORDER BY rank DESC, m.created_at DESC, m.id DESC
         LIMIT $6 OFFSET $7"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(needle)
        .bind(&primary_pattern)
        .bind(user_id)
        .bind(workspace_id)
        .bind(channel_id)
        .bind(limit)
        .bind(offset)
        .bind(&extra_patterns)
        .bind(&full_phrase_pattern)
        .bind(sender_id)
        .fetch_all(pool)
        .await?;
    let ranks: Vec<f64> = rows.iter().map(|row| row.get("rank")).collect();
    let count_sql = format!(
        "SELECT count(*)
         FROM messages m
         JOIN channels c ON c.id = m.channel_id
         JOIN workspaces w ON w.id = c.workspace_id
         JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $1
         JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id
         WHERE wm.deactivated_at IS NULL
         AND w.suspended_at IS NULL
         AND ($2::uuid IS NULL OR c.workspace_id = $2)
         AND ($3::uuid IS NULL OR m.channel_id = $3)
         AND ($6::uuid IS NULL OR (m.sender_id = $6 AND NOT (m.body ? 'system_source')))
         AND m.deleted_at IS NULL
         AND {GUEST_INTERNAL_NOTE_CLAUSE}
         AND m.seq > cm.cleared_before_seq
         AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq AND {PM_GUEST_INTERNAL_NOTE_CLAUSE}))
         AND {thread_alive_clause}
         AND ({searchable_expr}) ILIKE $4 ESCAPE '\\'
         AND NOT EXISTS (
             SELECT 1 FROM unnest($5::text[]) AS pat
             WHERE ({searchable_expr}) NOT ILIKE pat ESCAPE '\\'
         )"
    );
    let total: (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(count_sql))
        .bind(user_id)
        .bind(workspace_id)
        .bind(channel_id)
        .bind(&primary_pattern)
        .bind(&extra_patterns)
        .bind(sender_id)
        .fetch_one(pool)
        .await?;

    let mut messages = hydrate_messages(pool, rows, user_id).await?;
    for (message, rank) in messages.iter_mut().zip(ranks) {
        message.rank = Some(rank);
    }
    Ok(SearchResponse {
        messages,
        total: total.0,
    })
}

pub async fn list_mentions(
    pool: &PgPool,
    user_id: Uuid,
    unread_only: bool,
) -> ApiResult<Vec<MentionDto>> {
    list_mentions_in_workspace(pool, user_id, unread_only, None).await
}

pub async fn list_mentions_in_workspace(
    pool: &PgPool,
    user_id: Uuid,
    unread_only: bool,
    workspace_id: Option<Uuid>,
) -> ApiResult<Vec<MentionDto>> {
    let unread_expr = "m.seq > GREATEST(cm.last_read_seq, cm.cleared_before_seq, CASE WHEN m.parent_id IS NOT NULL THEN COALESCE(tr.last_read_seq, 0) ELSE 0 END)";
    let unread_filter = if unread_only {
        format!("AND {unread_expr}")
    } else {
        String::new()
    };
    let display_name = channel_display_name_sql("c", "$1");
    let extra_select = format!("{display_name} AS channel_name, ({unread_expr}) AS unread");
    let select = message_select_wm_aware(&extra_select);
    let sql = format!(
        "{select}
         JOIN channels c ON c.id = m.channel_id
         JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
         JOIN mentions mn ON mn.message_id = m.id
         JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $1
         JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id
          AND wm.deactivated_at IS NULL
         LEFT JOIN thread_reads tr ON tr.user_id = $1 AND tr.root_message_id = m.parent_id
         WHERE mn.user_id = $1
           AND ($2::uuid IS NULL OR c.workspace_id = $2)
           AND m.deleted_at IS NULL
           AND {GUEST_INTERNAL_NOTE_CLAUSE}
           AND m.seq > cm.cleared_before_seq
           AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq AND {PM_GUEST_INTERNAL_NOTE_CLAUSE}))
           AND {THREAD_ALIVE_CLAUSE}
           {unread_filter}
         ORDER BY m.created_at DESC
         LIMIT 100"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .bind(workspace_id)
        .fetch_all(pool)
        .await?;
    let metadata: Vec<(String, bool)> = rows
        .iter()
        .map(|row| (row.get("channel_name"), row.get("unread")))
        .collect();
    let messages = hydrate_messages(pool, rows, user_id).await?;
    Ok(messages
        .into_iter()
        .zip(metadata)
        .map(|(message, (channel_name, unread))| MentionDto {
            message,
            channel_name,
            unread,
        })
        .collect())
}

pub async fn save_later(pool: &PgPool, message_id: Uuid, user_id: Uuid) -> ApiResult<()> {
    let meta = load_accessible_message_meta_full(pool, message_id, user_id, true).await?;
    let mut tx = pool.begin().await?;
    let (_, cleared_before_seq) =
        lock_channel_membership_access(&mut tx, meta.channel_id, user_id).await?;
    if meta.seq <= cleared_before_seq {
        return Err(ApiError::NotFound);
    }
    if let Some(pid) = meta.parent_id {
        let pseq: Option<i64> = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        )
        .bind(pid)
        .fetch_optional(&mut *tx)
        .await?;
        if pseq.is_none_or(|s| s <= cleared_before_seq) {
            return Err(ApiError::NotFound);
        }
    }
    sqlx::query(
        "INSERT INTO later_items (user_id, message_id)
         VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(message_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn remove_later(pool: &PgPool, message_id: Uuid, user_id: Uuid) -> ApiResult<()> {
    sqlx::query("DELETE FROM later_items WHERE user_id = $1 AND message_id = $2")
        .bind(user_id)
        .bind(message_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn list_later(pool: &PgPool, user_id: Uuid) -> ApiResult<Vec<LaterItemDto>> {
    list_later_in_workspace(pool, user_id, None).await
}

pub async fn list_later_in_workspace(
    pool: &PgPool,
    user_id: Uuid,
    workspace_id: Option<Uuid>,
) -> ApiResult<Vec<LaterItemDto>> {
    let display_name = channel_display_name_sql("c", "$1");
    let extra_select = format!("{display_name} AS channel_name, li.created_at AS saved_at");
    let select = message_select_wm_aware(&extra_select);
    let sql = format!(
        "{select}
         JOIN later_items li ON li.message_id = m.id AND li.user_id = $1
         JOIN channels c ON c.id = m.channel_id
         JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
         JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $1
         JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id
          AND wm.deactivated_at IS NULL
         WHERE li.user_id = $1
           AND ($2::uuid IS NULL OR c.workspace_id = $2)
           AND m.deleted_at IS NULL
           AND {GUEST_INTERNAL_NOTE_CLAUSE}
           AND m.seq > cm.cleared_before_seq
           AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq AND {PM_GUEST_INTERNAL_NOTE_CLAUSE}))
           AND {THREAD_ALIVE_CLAUSE}
         ORDER BY li.created_at DESC
         LIMIT 100"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .bind(workspace_id)
        .fetch_all(pool)
        .await?;
    let metadata: Vec<(String, chrono::DateTime<chrono::Utc>)> = rows
        .iter()
        .map(|row| (row.get("channel_name"), row.get("saved_at")))
        .collect();
    let messages = hydrate_messages(pool, rows, user_id).await?;
    Ok(messages
        .into_iter()
        .zip(metadata)
        .map(|(message, (channel_name, saved_at))| LaterItemDto {
            message,
            channel_name,
            saved_at,
        })
        .collect())
}

pub async fn pin_message(pool: &PgPool, message_id: Uuid, user_id: Uuid) -> ApiResult<()> {
    let meta = load_accessible_message_meta_full(pool, message_id, user_id, true).await?;
    let channel_id = meta.channel_id;
    let mut tx = pool.begin().await?;
    let (workspace_id, cleared_before_seq) =
        lock_channel_membership_access(&mut tx, channel_id, user_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if meta.seq <= cleared_before_seq {
        return Err(ApiError::NotFound);
    }
    if let Some(pid) = meta.parent_id {
        let pseq: Option<i64> = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        )
        .bind(pid)
        .fetch_optional(&mut *tx)
        .await?;
        if pseq.is_none_or(|s| s <= cleared_before_seq) {
            return Err(ApiError::NotFound);
        }
    }
    sqlx::query(
        "INSERT INTO pinned_messages (channel_id, message_id, pinned_by)
         VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(channel_id)
    .bind(message_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn unpin_message(pool: &PgPool, message_id: Uuid, user_id: Uuid) -> ApiResult<()> {
    let meta = load_accessible_message_meta_full(pool, message_id, user_id, true).await?;
    let channel_id = meta.channel_id;
    let mut tx = pool.begin().await?;
    let (workspace_id, cleared_before_seq) =
        lock_channel_membership_access(&mut tx, channel_id, user_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if meta.seq <= cleared_before_seq {
        return Err(ApiError::NotFound);
    }
    if let Some(pid) = meta.parent_id {
        let pseq: Option<i64> = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        )
        .bind(pid)
        .fetch_optional(&mut *tx)
        .await?;
        if pseq.is_none_or(|s| s <= cleared_before_seq) {
            return Err(ApiError::NotFound);
        }
    }
    sqlx::query("DELETE FROM pinned_messages WHERE channel_id = $1 AND message_id = $2")
        .bind(channel_id)
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn list_pinned(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
) -> ApiResult<Vec<PinnedMessageDto>> {
    let cleared_before_seq = channel_member_cleared_before_seq(pool, channel_id, user_id)
        .await?
        .ok_or(ApiError::NotChannelMember)?;
    let display_name = channel_display_name_sql("c", "$2");
    let extra_select = format!("{display_name} AS channel_name, pm.pinned_at");
    let select = message_select_wm_aware(&extra_select);
    let visible = visible_thread_clause_wm_aware("m", "$3");
    let sql = format!(
        "{select}
         JOIN pinned_messages pm ON pm.message_id = m.id AND pm.channel_id = $1
         JOIN channels c ON c.id = m.channel_id
         JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = $2
          AND wm.deactivated_at IS NULL
         WHERE {visible}
           AND {GUEST_INTERNAL_NOTE_CLAUSE}
         ORDER BY pm.pinned_at DESC
         LIMIT 100"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(channel_id)
        .bind(user_id)
        .bind(cleared_before_seq)
        .fetch_all(pool)
        .await?;
    let metadata: Vec<(String, chrono::DateTime<chrono::Utc>)> = rows
        .iter()
        .map(|row| (row.get("channel_name"), row.get("pinned_at")))
        .collect();
    let messages = hydrate_messages(pool, rows, user_id).await?;
    Ok(messages
        .into_iter()
        .zip(metadata)
        .map(|(message, (channel_name, pinned_at))| PinnedMessageDto {
            message,
            channel_name,
            pinned_at,
        })
        .collect())
}

pub async fn save_message(pool: &PgPool, message_id: Uuid, user_id: Uuid) -> ApiResult<()> {
    let meta = load_accessible_message_meta_full(pool, message_id, user_id, true).await?;
    let mut tx = pool.begin().await?;
    let (_, cleared_before_seq) =
        lock_channel_membership_access(&mut tx, meta.channel_id, user_id).await?;
    if meta.seq <= cleared_before_seq {
        return Err(ApiError::NotFound);
    }
    if let Some(pid) = meta.parent_id {
        let pseq: Option<i64> = sqlx::query_scalar(
            "SELECT seq FROM messages WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        )
        .bind(pid)
        .fetch_optional(&mut *tx)
        .await?;
        if pseq.is_none_or(|s| s <= cleared_before_seq) {
            return Err(ApiError::NotFound);
        }
    }
    sqlx::query(
        "INSERT INTO saved_messages (user_id, message_id)
         VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(message_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub async fn unsave_message(pool: &PgPool, message_id: Uuid, user_id: Uuid) -> ApiResult<()> {
    sqlx::query("DELETE FROM saved_messages WHERE user_id = $1 AND message_id = $2")
        .bind(user_id)
        .bind(message_id)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn list_saved(pool: &PgPool, user_id: Uuid) -> ApiResult<Vec<SavedItemDto>> {
    list_saved_in_workspace(pool, user_id, None).await
}

pub async fn list_saved_in_workspace(
    pool: &PgPool,
    user_id: Uuid,
    workspace_id: Option<Uuid>,
) -> ApiResult<Vec<SavedItemDto>> {
    let display_name = channel_display_name_sql("c", "$1");
    let extra_select = format!("{display_name} AS channel_name, sm.created_at AS saved_at");
    let select = message_select_wm_aware(&extra_select);
    let sql = format!(
        "{select}
         JOIN saved_messages sm ON sm.message_id = m.id AND sm.user_id = $1
         JOIN channels c ON c.id = m.channel_id
         JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
         JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $1
         JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id
          AND wm.deactivated_at IS NULL
         WHERE m.deleted_at IS NULL
           AND ($2::uuid IS NULL OR c.workspace_id = $2)
           AND {GUEST_INTERNAL_NOTE_CLAUSE}
           AND m.seq > cm.cleared_before_seq
           AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq AND {PM_GUEST_INTERNAL_NOTE_CLAUSE}))
           AND {THREAD_ALIVE_CLAUSE}
         ORDER BY sm.created_at DESC
         LIMIT 100"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .bind(workspace_id)
        .fetch_all(pool)
        .await?;
    let metadata: Vec<(String, chrono::DateTime<chrono::Utc>)> = rows
        .iter()
        .map(|row| (row.get("channel_name"), row.get("saved_at")))
        .collect();
    let messages = hydrate_messages(pool, rows, user_id).await?;
    Ok(messages
        .into_iter()
        .zip(metadata)
        .map(|(message, (channel_name, saved_at))| SavedItemDto {
            message,
            channel_name,
            saved_at,
        })
        .collect())
}

pub async fn list_threads(pool: &PgPool, user_id: Uuid) -> ApiResult<Vec<ThreadSummaryDto>> {
    list_threads_in_workspace(pool, user_id, None).await
}

fn preview_attachment_kind(raw: Option<&Value>) -> Option<String> {
    let first = raw?.as_array()?.first()?;
    let mime = first
        .get("mime")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if mime.starts_with("image/") {
        Some("image".to_string())
    } else if mime.starts_with("video/") {
        Some("video".to_string())
    } else {
        Some("file".to_string())
    }
}

pub async fn list_threads_in_workspace(
    pool: &PgPool,
    user_id: Uuid,
    workspace_id: Option<Uuid>,
) -> ApiResult<Vec<ThreadSummaryDto>> {
    let display_name = channel_display_name_sql("c", "$1");
    let extra_select = format!(
        "{display_name} AS channel_name,
               lr.preview_text AS last_reply_text,
               lr.sender_name AS last_reply_sender_name,
               lr.sender_id AS last_reply_sender_id,
               lr.attachments AS last_reply_attachments,
               lr.last_reply_seq AS last_reply_seq,
               lr.last_reply_id AS last_reply_id,
               lr.created_at AS last_reply_at,
               EXISTS (
                   SELECT 1 FROM thread_follows tf
                   WHERE tf.user_id = $1 AND tf.root_message_id = m.id
               ) AS following,
               (SELECT count(*) FROM messages child
                WHERE child.parent_id = m.id
                  AND child.deleted_at IS NULL
                  AND (wm.role <> 'guest' OR COALESCE((child.body ->> 'internal_only')::boolean, false) = false)
                  AND (child.body ->> 'only_visible_to_user_id' IS NULL OR child.body ->> 'only_visible_to_user_id' = wm.user_id::text)
                  AND child.seq > GREATEST(cm.last_read_seq, cm.cleared_before_seq, COALESCE(tr.last_read_seq, 0))
                  AND (child.sender_id <> $1 OR (child.body ? 'sender_name'))) AS unread_reply_count"
    );
    let select = message_select_wm_aware(&extra_select);
    let sql = format!(
        "{select}
         JOIN channels c ON c.id = m.channel_id
         JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
         JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $1
         JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id
          AND wm.deactivated_at IS NULL
         LEFT JOIN thread_reads tr ON tr.user_id = $1 AND tr.root_message_id = m.id
         JOIN LATERAL (
             SELECT r.id AS last_reply_id,
                    r.seq AS last_reply_seq,
                    COALESCE(NULLIF(r.body ->> 'text', ''), r.body ->> 'search_text', '') AS preview_text,
                    r.created_at,
                    COALESCE(NULLIF(r.body ->> 'sender_name', ''), ru.display_name) AS sender_name,
                    CASE WHEN r.body ? 'sender_name' THEN NULL ELSE r.sender_id END AS sender_id,
                    r.body -> 'attachments' AS attachments
             FROM messages r
             JOIN users ru ON ru.id = r.sender_id
             WHERE r.parent_id = m.id
               AND r.deleted_at IS NULL
               AND r.seq > cm.cleared_before_seq
               AND (wm.role <> 'guest' OR COALESCE((r.body ->> 'internal_only')::boolean, false) = false)
               AND (r.body ->> 'only_visible_to_user_id' IS NULL OR r.body ->> 'only_visible_to_user_id' = wm.user_id::text)
             ORDER BY r.seq DESC
             LIMIT 1
         ) lr ON true
         WHERE m.parent_id IS NULL
           AND m.deleted_at IS NULL
           AND {GUEST_INTERNAL_NOTE_CLAUSE}
           AND m.seq > cm.cleared_before_seq
           AND ($2::uuid IS NULL OR c.workspace_id = $2)
         ORDER BY lr.created_at DESC
         LIMIT 100"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .bind(workspace_id)
        .fetch_all(pool)
        .await?;
    struct ThreadRowMeta {
        channel_name: String,
        last_reply_text: String,
        last_reply_sender_name: String,
        last_reply_sender_id: Option<Uuid>,
        last_reply_attachment_kind: Option<String>,
        last_reply_seq: i64,
        last_reply_id: Option<Uuid>,
        last_reply_at: chrono::DateTime<chrono::Utc>,
        following: bool,
        unread_reply_count: i64,
    }
    let metadata: Vec<ThreadRowMeta> = rows
        .iter()
        .map(|row| {
            let raw_attachments: Option<Value> = row.get("last_reply_attachments");
            ThreadRowMeta {
                channel_name: row.get("channel_name"),
                last_reply_text: row.get("last_reply_text"),
                last_reply_sender_name: row.get("last_reply_sender_name"),
                last_reply_sender_id: row.get("last_reply_sender_id"),
                last_reply_attachment_kind: preview_attachment_kind(raw_attachments.as_ref()),
                last_reply_seq: row.get("last_reply_seq"),
                last_reply_id: row.get("last_reply_id"),
                last_reply_at: row.get("last_reply_at"),
                following: row.get("following"),
                unread_reply_count: row.get("unread_reply_count"),
            }
        })
        .collect();
    let messages = hydrate_messages(pool, rows, user_id).await?;
    let mut participants_by_parent: HashMap<Uuid, (Vec<Uuid>, Vec<String>)> = HashMap::new();
    if !messages.is_empty() {
        let parent_ids: Vec<Uuid> = messages.iter().map(|m| m.id).collect();
        let participant_rows: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
            "SELECT parent_id, sender_id, display_name
             FROM (
                 SELECT
                     r.parent_id,
                     r.sender_id,
                     u.display_name,
                     ROW_NUMBER() OVER (PARTITION BY r.parent_id ORDER BY MAX(r.seq) DESC) AS rn
                 FROM messages r
                 JOIN users u ON u.id = r.sender_id
                 JOIN channels c ON c.id = r.channel_id
                 JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = $2
                 WHERE r.parent_id = ANY($1)
                   AND r.deleted_at IS NULL
                   AND NOT (r.body ? 'sender_name')
                   AND (wm.role <> 'guest' OR COALESCE((r.body ->> 'internal_only')::boolean, false) = false)
                   AND (r.body ->> 'only_visible_to_user_id' IS NULL OR r.body ->> 'only_visible_to_user_id' = $2::text)
                 GROUP BY r.parent_id, r.sender_id, u.display_name
             ) ranked
             WHERE rn <= 3
             ORDER BY parent_id, rn DESC",
        )
        .bind(&parent_ids)
        .bind(user_id)
        .fetch_all(pool)
        .await?;
        for (parent_id, sender_id, display_name) in participant_rows {
            let entry = participants_by_parent.entry(parent_id).or_default();
            entry.0.push(sender_id);
            entry.1.push(display_name);
        }
    }
    Ok(messages
        .into_iter()
        .zip(metadata)
        .map(|(message, meta)| {
            let (participant_ids, participant_names) = participants_by_parent
                .remove(&message.id)
                .unwrap_or_default();
            ThreadSummaryDto {
                parent: message,
                channel_name: meta.channel_name,
                last_reply_text: meta.last_reply_text,
                last_reply_sender_name: meta.last_reply_sender_name,
                last_reply_sender_id: meta.last_reply_sender_id,
                last_reply_attachment_kind: meta.last_reply_attachment_kind,
                last_reply_seq: meta.last_reply_seq,
                last_reply_id: meta.last_reply_id,
                last_reply_at: meta.last_reply_at,
                unread_reply_count: meta.unread_reply_count,
                following: meta.following,
                participant_ids,
                participant_names,
            }
        })
        .collect())
}

/// Persists a single thread's per-user read cursor in `thread_reads` without
/// advancing `channel_members.last_read_seq`, preserving unread top-level
/// channel messages, mentions, and notifications.
pub async fn mark_thread_read(
    pool: &PgPool,
    root_message_id: Uuid,
    user_id: Uuid,
    seq: i64,
) -> ApiResult<ThreadReadReceiptDto> {
    let clamped_req = seq.max(0);
    let sql = format!(
        "SELECT GREATEST(
                    m.seq,
                    COALESCE(
                        (SELECT MAX(r.seq) FROM messages r
                         WHERE r.parent_id = m.id
                           AND r.deleted_at IS NULL
                           AND r.seq > cm.cleared_before_seq
                           AND (wm.role <> 'guest' OR COALESCE((r.body ->> 'internal_only')::boolean, false) = false)
                           AND (r.body ->> 'only_visible_to_user_id' IS NULL OR r.body ->> 'only_visible_to_user_id' = wm.user_id::text)),
                        m.seq
                    )
                ) AS max_seq
         FROM messages m
         JOIN channels c ON c.id = m.channel_id
         JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
         JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $2
         JOIN memberships wm
           ON wm.workspace_id = c.workspace_id
          AND wm.user_id = cm.user_id
          AND wm.deactivated_at IS NULL
         WHERE m.id = $1
           AND m.parent_id IS NULL
           AND m.deleted_at IS NULL
           AND m.seq > cm.cleared_before_seq
           AND {GUEST_INTERNAL_NOTE_CLAUSE}"
    );
    let access_row: Option<(i64,)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(root_message_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await?;
    let Some((max_seq,)) = access_row else {
        return Err(ApiError::NotFound);
    };
    let effective_seq = clamped_req.min(max_seq);
    let (persisted_seq,): (i64,) = sqlx::query_as(
        "INSERT INTO thread_reads (user_id, root_message_id, last_read_seq, updated_at)
         VALUES ($1, $2, $3, now())
         ON CONFLICT (user_id, root_message_id)
         DO UPDATE SET
             last_read_seq = GREATEST(thread_reads.last_read_seq, EXCLUDED.last_read_seq),
             updated_at = now()
         RETURNING last_read_seq",
    )
    .bind(user_id)
    .bind(root_message_id)
    .bind(effective_seq)
    .fetch_one(pool)
    .await?;
    Ok(ThreadReadReceiptDto {
        root_message_id,
        user_id,
        last_read_seq: persisted_seq,
    })
}

/// Persists per-thread read cursors in `thread_reads` for accessible threads
/// with unread replies without advancing `channel_members.last_read_seq`,
/// preserving unread top-level channel messages, mentions, and notifications.
///
/// When `cursors` is supplied, each listed thread is marked read strictly up to
/// its confirmed `last_read_seq` so replies arriving while the request is in
/// flight remain unread. When `include_unlisted` is also true, older unread
/// threads beyond the 100-item listing cap are marked up to replies created at
/// or before `unlisted_before`.
pub async fn mark_all_threads_read_detailed(
    pool: &PgPool,
    user_id: Uuid,
    workspace_id: Option<Uuid>,
    root_message_ids: Option<&[Uuid]>,
    cursors: Option<&[ThreadReadCursorDto]>,
    include_unlisted: bool,
    unlisted_before: Option<DateTime<Utc>>,
) -> ApiResult<(MarkAllThreadsReadResponse, Vec<ThreadReadCursorDto>)> {
    if let Some(ids) = root_message_ids
        && ids.is_empty()
    {
        return Ok((
            MarkAllThreadsReadResponse {
                marked_count: 0,
                cursors: Vec::new(),
            },
            Vec::new(),
        ));
    }
    let mut cursor_map: HashMap<Uuid, i64> = HashMap::new();
    if let Some(list) = cursors {
        for item in list {
            if item.last_read_seq <= 0 {
                continue;
            }
            cursor_map
                .entry(item.root_message_id)
                .and_modify(|v| *v = (*v).max(item.last_read_seq))
                .or_insert(item.last_read_seq);
        }
    }
    let effective_include_unlisted = match cursors {
        Some(_) => include_unlisted,
        None => true,
    };
    if cursor_map.is_empty() && !effective_include_unlisted {
        return Ok((
            MarkAllThreadsReadResponse {
                marked_count: 0,
                cursors: Vec::new(),
            },
            Vec::new(),
        ));
    }
    let (cursor_ids, cursor_seqs): (Vec<Uuid>, Vec<i64>) = cursor_map.into_iter().unzip();
    let sql = format!(
        "WITH req_cursors AS (
             SELECT root_message_id, MAX(max_seq) AS max_seq
             FROM UNNEST($4::uuid[], $5::bigint[]) AS t(root_message_id, max_seq)
             WHERE max_seq > 0
             GROUP BY root_message_id
         ),
         eligible_threads AS (
             SELECT
                 m.id AS root_message_id,
                 GREATEST(cm.last_read_seq, cm.cleared_before_seq, COALESCE(tr.last_read_seq, 0)) AS current_read_seq,
                 rc.max_seq AS requested_cap_seq,
                 MAX(r.seq) FILTER (
                     WHERE (rc.root_message_id IS NOT NULL AND r.seq <= rc.max_seq)
                        OR (rc.root_message_id IS NULL
                            AND $6::bool
                            AND ($7::timestamptz IS NULL OR r.created_at <= $7))
                 ) AS target_read_seq,
                 BOOL_OR(
                     (
                         (rc.root_message_id IS NOT NULL AND r.seq <= rc.max_seq)
                         OR (rc.root_message_id IS NULL
                             AND $6::bool
                             AND ($7::timestamptz IS NULL OR r.created_at <= $7))
                     )
                     AND r.seq > GREATEST(cm.last_read_seq, cm.cleared_before_seq, COALESCE(tr.last_read_seq, 0))
                     AND (r.sender_id <> $1 OR (r.body ? 'sender_name'))
                 ) AS has_unread_in_scope
             FROM messages m
             JOIN channels c ON c.id = m.channel_id
             JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
             JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $1
             JOIN memberships wm
               ON wm.workspace_id = c.workspace_id
              AND wm.user_id = cm.user_id
              AND wm.deactivated_at IS NULL
             JOIN messages r
               ON r.parent_id = m.id
              AND r.deleted_at IS NULL
              AND r.seq > cm.cleared_before_seq
              AND (wm.role <> 'guest' OR COALESCE((r.body ->> 'internal_only')::boolean, false) = false)
              AND (r.body ->> 'only_visible_to_user_id' IS NULL OR r.body ->> 'only_visible_to_user_id' = wm.user_id::text)
             LEFT JOIN thread_reads tr
               ON tr.user_id = $1 AND tr.root_message_id = m.id
             LEFT JOIN req_cursors rc
               ON rc.root_message_id = m.id
             WHERE m.parent_id IS NULL
               AND m.deleted_at IS NULL
               AND m.seq > cm.cleared_before_seq
               AND {GUEST_INTERNAL_NOTE_CLAUSE}
               AND ($2::uuid IS NULL OR c.workspace_id = $2)
               AND ($3::uuid[] IS NULL OR m.id = ANY($3))
               AND (
                   rc.root_message_id IS NOT NULL
                   OR ($6::bool AND ($7::timestamptz IS NULL OR r.created_at <= $7))
               )
             GROUP BY m.id, cm.last_read_seq, cm.cleared_before_seq, tr.last_read_seq, rc.root_message_id, rc.max_seq
         ),
         upserted AS (
             INSERT INTO thread_reads (user_id, root_message_id, last_read_seq, updated_at)
             SELECT $1, root_message_id, target_read_seq, now()
             FROM eligible_threads
             WHERE COALESCE(has_unread_in_scope, false) AND target_read_seq IS NOT NULL
             ON CONFLICT (user_id, root_message_id)
             DO UPDATE SET
                 last_read_seq = GREATEST(thread_reads.last_read_seq, EXCLUDED.last_read_seq),
                 updated_at = now()
             RETURNING root_message_id, last_read_seq
         )
         SELECT root_message_id, last_read_seq, true AS newly_marked
         FROM upserted
         UNION ALL
         SELECT
             e.root_message_id,
             GREATEST(e.current_read_seq, COALESCE(e.target_read_seq, 0)) AS last_read_seq,
             false AS newly_marked
         FROM eligible_threads e
         WHERE e.requested_cap_seq IS NOT NULL
           AND NOT COALESCE(e.has_unread_in_scope, false)
           AND e.root_message_id NOT IN (SELECT root_message_id FROM upserted)"
    );
    let rows: Vec<(Uuid, i64, bool)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .bind(workspace_id)
        .bind(root_message_ids)
        .bind(&cursor_ids)
        .bind(&cursor_seqs)
        .bind(effective_include_unlisted)
        .bind(unlisted_before)
        .fetch_all(pool)
        .await?;
    let mut marked_count = 0_i64;
    let mut persisted_cursors = Vec::with_capacity(rows.len());
    let mut newly_marked_cursors = Vec::new();
    for (root_message_id, last_read_seq, newly_marked) in rows {
        let cursor = ThreadReadCursorDto {
            root_message_id,
            last_read_seq,
        };
        if newly_marked {
            marked_count += 1;
            newly_marked_cursors.push(cursor.clone());
        }
        persisted_cursors.push(cursor);
    }
    Ok((
        MarkAllThreadsReadResponse {
            marked_count,
            cursors: persisted_cursors,
        },
        newly_marked_cursors,
    ))
}

pub async fn mark_all_threads_read(
    pool: &PgPool,
    user_id: Uuid,
    workspace_id: Option<Uuid>,
    root_message_ids: Option<&[Uuid]>,
    cursors: Option<&[ThreadReadCursorDto]>,
    include_unlisted: bool,
    unlisted_before: Option<DateTime<Utc>>,
) -> ApiResult<MarkAllThreadsReadResponse> {
    mark_all_threads_read_detailed(
        pool,
        user_id,
        workspace_id,
        root_message_ids,
        cursors,
        include_unlisted,
        unlisted_before,
    )
    .await
    .map(|(resp, _)| resp)
}

/// Fetches a canonical, user-neutral `MessageDto` suitable for workspace/channel WebSocket
/// broadcasts (`saved = false`, `reactions[*].mine = false`, unredacted body so per-socket
/// projection applies Guest redaction cleanly without leaking any single user's viewer state).
pub async fn fetch_message_for_broadcast(pool: &PgPool, message_id: Uuid) -> ApiResult<MessageDto> {
    let sql = format!("{MESSAGE_SELECT} WHERE m.id = $1 AND m.deleted_at IS NULL");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(message_id)
        .fetch_optional(pool)
        .await?
        .ok_or(ApiError::NotFound)?;
    let mut message = message_from_row(&row);
    let reaction_rows =
        sqlx::query("SELECT emoji, COUNT(*)::bigint AS cnt FROM reactions WHERE message_id = $1 GROUP BY emoji ORDER BY emoji ASC")
            .bind(message_id)
            .fetch_all(pool)
            .await?;
    message.reactions = reaction_rows
        .into_iter()
        .map(|r| ReactionDto {
            emoji: r.get("emoji"),
            count: r.get("cnt"),
            mine: false,
        })
        .collect();
    message.mentions = sqlx::query_scalar("SELECT user_id FROM mentions WHERE message_id = $1")
        .bind(message_id)
        .fetch_all(pool)
        .await?;
    message.pinned = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(SELECT 1 FROM pinned_messages WHERE message_id = $1)",
    )
    .bind(message_id)
    .fetch_one(pool)
    .await?;
    message.saved = false;
    Ok(message)
}

pub async fn fetch_message(
    pool: &PgPool,
    message_id: Uuid,
    user_id: Uuid,
) -> ApiResult<MessageDto> {
    let visible = visible_thread_clause_wm_aware("m", "cm.cleared_before_seq");
    let select = message_select_wm_aware("");
    let sql = format!(
        "{select}
         JOIN channels c ON c.id = m.channel_id
         JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
         JOIN memberships wm ON wm.workspace_id = c.workspace_id
           AND wm.user_id = $2
           AND wm.deactivated_at IS NULL
         JOIN channel_members cm ON cm.channel_id = m.channel_id
           AND cm.user_id = $2
         WHERE m.id = $1 AND {visible} AND {GUEST_INTERNAL_NOTE_CLAUSE}"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(message_id)
        .bind(user_id)
        .fetch_optional(pool)
        .await?
        .ok_or(ApiError::NotFound)?;
    hydrate_messages(pool, vec![row], user_id)
        .await?
        .pop()
        .ok_or(ApiError::NotFound)
}

async fn rollback_unused_channel_seq_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    channel_id: Uuid,
    allocated_seq: i64,
) -> ApiResult<()> {
    sqlx::query(
        "UPDATE channels
         SET last_seq = GREATEST(
             COALESCE((SELECT MAX(seq) FROM messages WHERE channel_id = $1), 0),
             COALESCE((SELECT MAX(seq) FROM channel_events WHERE channel_id = $1), 0)
         )
         WHERE id = $1 AND last_seq = $2",
    )
    .bind(channel_id)
    .bind(allocated_seq)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

async fn fetch_idempotent_message_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    message_id: Uuid,
    user_id: Uuid,
) -> ApiResult<MessageDto> {
    let sql = format!("{MESSAGE_SELECT} WHERE m.id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(message_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(ApiError::NotFound)?;
    let channel_id: Uuid = row.get("channel_id");
    let is_member: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2)",
    )
    .bind(channel_id)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    if !is_member {
        return Err(ApiError::NotChannelMember);
    }
    hydrate_messages_with_conn(tx, vec![row], user_id)
        .await?
        .pop()
        .ok_or(ApiError::NotFound)
}

async fn fetch_message_raw_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    message_id: Uuid,
    user_id: Uuid,
) -> ApiResult<MessageDto> {
    let sql = format!("{MESSAGE_SELECT} WHERE m.id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(message_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(ApiError::NotFound)?;
    hydrate_messages_with_conn(tx, vec![row], user_id)
        .await?
        .pop()
        .ok_or(ApiError::NotFound)
}

async fn fetch_message_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    message_id: Uuid,
    user_id: Uuid,
) -> ApiResult<MessageDto> {
    let visible = visible_thread_clause("m", "cm_vis.cleared_before_seq");
    let sql = format!(
        "{MESSAGE_SELECT}
         JOIN channel_members cm_vis ON cm_vis.channel_id = m.channel_id AND cm_vis.user_id = $2
         WHERE m.id = $1 AND {visible}"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(message_id)
        .bind(user_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(ApiError::NotFound)?;
    hydrate_messages_with_conn(tx, vec![row], user_id)
        .await?
        .pop()
        .ok_or(ApiError::NotFound)
}

pub async fn hydrate_messages(
    pool: &PgPool,
    rows: Vec<PgRow>,
    user_id: Uuid,
) -> ApiResult<Vec<MessageDto>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut conn = pool.acquire().await?;
    hydrate_messages_with_conn(&mut conn, rows, user_id).await
}

async fn hydrate_messages_with_conn(
    conn: &mut PgConnection,
    rows: Vec<PgRow>,
    user_id: Uuid,
) -> ApiResult<Vec<MessageDto>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<Uuid> = rows.iter().map(|row| row.get("id")).collect();
    let reaction_rows =
        sqlx::query("SELECT message_id, emoji, user_id FROM reactions WHERE message_id = ANY($1)")
            .bind(&ids)
            .fetch_all(&mut *conn)
            .await?;

    let mention_rows =
        sqlx::query("SELECT message_id, user_id FROM mentions WHERE message_id = ANY($1)")
            .bind(&ids)
            .fetch_all(&mut *conn)
            .await?;
    let mut mentioned: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for row in mention_rows {
        mentioned
            .entry(row.get("message_id"))
            .or_default()
            .push(row.get("user_id"));
    }

    let pinned_rows =
        sqlx::query("SELECT message_id FROM pinned_messages WHERE message_id = ANY($1)")
            .bind(&ids)
            .fetch_all(&mut *conn)
            .await?;
    let pinned_ids: HashSet<Uuid> = pinned_rows
        .iter()
        .map(|row| row.get("message_id"))
        .collect();

    let saved_rows = sqlx::query(
        "SELECT message_id FROM saved_messages WHERE user_id = $1 AND message_id = ANY($2)",
    )
    .bind(user_id)
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?;
    let saved_ids: HashSet<Uuid> = saved_rows.iter().map(|row| row.get("message_id")).collect();

    let mut grouped: HashMap<Uuid, BTreeMap<String, (i64, bool)>> = HashMap::new();
    for row in reaction_rows {
        let message_id: Uuid = row.get("message_id");
        let emoji: String = row.get("emoji");
        let reactor: Uuid = row.get("user_id");
        let entry = grouped
            .entry(message_id)
            .or_default()
            .entry(emoji)
            .or_insert((0, false));
        entry.0 += 1;
        entry.1 |= reactor == user_id;
    }

    let mut messages = Vec::with_capacity(rows.len());
    let mut analytics_channel_ids: HashSet<Uuid> = HashSet::new();
    for row in rows {
        let mut message = message_from_row(&row);
        if message.body.get("analytics_card").is_some()
            || message.body.get("monitor_card").is_some()
            || message.body.get("issue_card").is_some()
        {
            analytics_channel_ids.insert(message.channel_id);
        }
        message.reactions = grouped
            .remove(&message.id)
            .unwrap_or_default()
            .into_iter()
            .map(|(emoji, (count, mine))| ReactionDto { emoji, count, mine })
            .collect();
        message.mentions = mentioned.remove(&message.id).unwrap_or_default();
        message.pinned = pinned_ids.contains(&message.id);
        message.saved = saved_ids.contains(&message.id);
        messages.push(message);
    }

    // Strict Guest Redaction (P0-1): redact any `analytics_card` payload before returning
    // over REST history, replies, search, mentions, later, pinned, saved, or threads.
    if !analytics_channel_ids.is_empty() {
        let ch_vec: Vec<Uuid> = analytics_channel_ids.into_iter().collect();
        let guest_channels: Vec<Uuid> = sqlx::query_scalar(
            "SELECT c.id
             FROM channels c
             JOIN memberships m ON m.workspace_id = c.workspace_id
             WHERE c.id = ANY($1) AND m.user_id = $2 AND m.role = 'guest'",
        )
        .bind(&ch_vec)
        .bind(user_id)
        .fetch_all(&mut *conn)
        .await?;
        if !guest_channels.is_empty() {
            let guest_set: HashSet<Uuid> = guest_channels.into_iter().collect();
            for msg in &mut messages {
                if guest_set.contains(&msg.channel_id) {
                    crate::models::redact_analytics_card_in_body(&mut msg.body);
                    crate::models::redact_monitor_card_in_body(&mut msg.body);
                    crate::models::redact_issue_card_in_body(&mut msg.body);
                }
            }
        }
    }
    Ok(messages)
}

fn message_from_row(row: &PgRow) -> MessageDto {
    let mut body: Value = row.get("body");
    sanitize_message_body_for_client(&mut body);
    // Webhook payloads keep the webhook label in `body.sender_name`; the
    // channel unread query uses the same marker to exclude the creator's own
    // webhook posts from being treated as read.
    let webhook = body.get("sender_name").is_some();
    let is_system = body.get("system_source").is_some();
    MessageDto {
        id: row.get("id"),
        channel_id: row.get("channel_id"),
        parent_id: row.get("parent_id"),
        sender_id: if is_system {
            Uuid::nil()
        } else {
            row.get("sender_id")
        },
        sender_name: row.get("sender_name"),
        webhook,
        seq: row.get("seq"),
        body,
        client_msg_id: row.get("client_msg_id"),
        created_at: row.get("created_at"),
        edited_at: row.get("edited_at"),
        reactions: Vec::new(),
        mentions: Vec::new(),
        reply_count: row.get("reply_count"),
        rank: None,
        pinned: false,
        saved: false,
    }
}

/// Follows a thread root. Idempotent; requires channel membership and a root
/// message (`parent_id IS NULL`).
pub async fn follow_thread(pool: &PgPool, user_id: Uuid, root_message_id: Uuid) -> ApiResult<()> {
    let meta = load_accessible_message_meta_full(pool, root_message_id, user_id, true).await?;
    let channel_id = meta.channel_id;
    if meta.parent_id.is_some() {
        return Err(ApiError::bad_request(
            "not_thread_root",
            "只能关注话题串的根消息",
        ));
    }
    let mut tx = pool.begin().await?;
    let (_, cleared_before_seq) =
        lock_channel_membership_access(&mut tx, channel_id, user_id).await?;
    if meta.seq <= cleared_before_seq {
        return Err(ApiError::NotFound);
    }
    sqlx::query(
        "INSERT INTO thread_follows (user_id, root_message_id)
         VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
    )
    .bind(user_id)
    .bind(root_message_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Idempotent unfollow; returns Ok even when no row exists.
pub async fn unfollow_thread(pool: &PgPool, user_id: Uuid, root_message_id: Uuid) -> ApiResult<()> {
    sqlx::query("DELETE FROM thread_follows WHERE user_id = $1 AND root_message_id = $2")
        .bind(user_id)
        .bind(root_message_id)
        .execute(pool)
        .await?;
    Ok(())
}

// Used by integration tests; kept public for future follow-state endpoints.
#[allow(dead_code)]
pub async fn is_thread_followed(
    pool: &PgPool,
    user_id: Uuid,
    root_message_id: Uuid,
) -> ApiResult<bool> {
    let row: Option<(i32,)> =
        sqlx::query_as("SELECT 1 FROM thread_follows WHERE user_id = $1 AND root_message_id = $2")
            .bind(user_id)
            .bind(root_message_id)
            .fetch_optional(pool)
            .await?;
    Ok(row.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broadcast_mention_expands_all_without_direct_mentions() {
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let carol = Uuid::new_v4();
        let members = vec![
            (alice, "Alice".to_string()),
            (bob, "Bob".to_string()),
            (carol, "Carol".to_string()),
        ];

        for text in [
            "@所有人 下午同步",
            "Heads up @all!",
            "@EVERYONE please check",
        ] {
            let resolved =
                resolve_mentions_from_members("public", 3, &members, text, &[], false, Some(alice));
            assert_eq!(resolved.all, vec![bob, carol], "text={text}");
            assert!(resolved.direct.is_empty(), "text={text}");
        }
    }

    #[test]
    fn broadcast_combined_with_direct_mention_marks_only_direct_target() {
        let alice = Uuid::new_v4();
        let bob1 = Uuid::new_v4();
        let bob2 = Uuid::new_v4();
        let carol = Uuid::new_v4();
        let members = vec![
            (alice, "Alice".to_string()),
            (bob1, "Bob".to_string()),
            (bob2, "Bob".to_string()),
            (carol, "Carol".to_string()),
        ];

        // Broadcast before direct mention + explicit duplicate-name disambiguation.
        let resolved = resolve_mentions_from_members(
            "public",
            4,
            &members,
            "@all @Bob 请确认",
            &[bob2],
            false,
            Some(alice),
        );
        assert_eq!(resolved.all, vec![bob1, bob2, carol]);
        assert_eq!(resolved.direct, vec![bob2]);

        // Direct mention before broadcast.
        let reverse = resolve_mentions_from_members(
            "public",
            4,
            &members,
            "@Carol @所有人 一起看下",
            &[],
            false,
            Some(alice),
        );
        assert_eq!(reverse.all, vec![carol, bob1, bob2]);
        assert_eq!(reverse.direct, vec![carol]);
    }

    #[test]
    fn webhook_broadcast_includes_creator_in_all_but_not_direct() {
        let creator = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let members = vec![(creator, "Alice".to_string()), (bob, "Bob".to_string())];

        let broadcast_only = resolve_mentions_from_members(
            "public",
            2,
            &members,
            "@所有人 构建完成",
            &[],
            false,
            None,
        );
        assert_eq!(broadcast_only.all, vec![creator, bob]);
        assert!(broadcast_only.direct.is_empty());

        let with_direct = resolve_mentions_from_members(
            "public",
            2,
            &members,
            "@所有人 @Bob 请查看日志",
            &[],
            false,
            None,
        );
        assert_eq!(with_direct.all, vec![creator, bob]);
        assert_eq!(with_direct.direct, vec![bob]);
    }

    #[test]
    fn group_dm_with_deactivated_member_keeps_broadcast_for_active_members() {
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        // 3 total channel_members (Alice, Bob, deactivated Carol), 2 active.
        let active_members = vec![(alice, "Alice".to_string()), (bob, "Bob".to_string())];

        let group_dm = resolve_mentions_from_members(
            "direct",
            3,
            &active_members,
            "@所有人 群聊同步",
            &[],
            false,
            Some(alice),
        );
        assert_eq!(group_dm.all, vec![bob]);
        assert!(group_dm.direct.is_empty());

        // True 1v1 DM (total_member_count = 2) never broadcasts.
        let dm_1v1 = resolve_mentions_from_members(
            "direct",
            2,
            &active_members,
            "@所有人 你好",
            &[],
            false,
            Some(alice),
        );
        assert!(dm_1v1.all.is_empty());
        assert!(dm_1v1.direct.is_empty());
    }

    #[test]
    fn longer_display_name_matching_broadcast_prefix_is_direct_mention() {
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let longer = Uuid::new_v4();
        let members = vec![
            (alice, "Alice".to_string()),
            (bob, "Bob".to_string()),
            (longer, "所有人测试".to_string()),
        ];

        let resolved = resolve_mentions_from_members(
            "public",
            3,
            &members,
            "@所有人测试 请单独确认",
            &[],
            false,
            Some(alice),
        );
        assert_eq!(resolved.all, vec![longer]);
        assert_eq!(resolved.direct, vec![longer]);

        // Trailing CJK boundary consistency with composer & Markdown renderer:
        // `@所有人测试` (when no member has that name) must NOT broadcast, and
        // `@张三丰` must NOT trigger a partial mention for `张三`; space or
        // punctuation boundaries (`@张三，`, `@所有人 `) continue to resolve.
        let zhangsan = Uuid::new_v4();
        let cjk_members = vec![
            (alice, "Alice".to_string()),
            (bob, "Bob".to_string()),
            (zhangsan, "张三".to_string()),
        ];
        let no_false_cjk = resolve_mentions_from_members(
            "public",
            3,
            &cjk_members,
            "@张三丰 和 @所有人测试 不应误触发",
            &[],
            false,
            Some(alice),
        );
        assert!(no_false_cjk.all.is_empty());
        assert!(no_false_cjk.direct.is_empty());
        assert!(!no_false_cjk.had_broadcast);

        let punct_cjk = resolve_mentions_from_members(
            "public",
            3,
            &cjk_members,
            "@张三，请和 @所有人 同步",
            &[],
            false,
            Some(alice),
        );
        assert!(punct_cjk.had_broadcast);
        assert_eq!(punct_cjk.direct, vec![zhangsan]);
        assert_eq!(punct_cjk.all, vec![zhangsan, bob]);

        // When the sender explicitly selected broadcast (`mention_all: true`) and did
        // not explicitly select a longer member name like `all hands`, the longer
        // name must NOT hijack `@all hands on deck`.
        let all_hands = Uuid::new_v4();
        let members_with_all_hands = vec![
            (alice, "Alice".to_string()),
            (bob, "Bob".to_string()),
            (all_hands, "all hands".to_string()),
        ];
        let explicit_broadcast = resolve_mentions_from_members(
            "public",
            3,
            &members_with_all_hands,
            "@all hands on deck",
            &[],
            true,
            Some(alice),
        );
        assert_eq!(explicit_broadcast.all, vec![bob, all_hands]);
        assert!(explicit_broadcast.direct.is_empty());

        // When BOTH member `all hands` and broadcast `@all` are selected, the first
        // occurrence resolves to `all hands` directly and the second broadcasts.
        let combined_longer = resolve_mentions_from_members(
            "public",
            3,
            &members_with_all_hands,
            "@all hands @all hands on deck",
            &[all_hands],
            true,
            Some(alice),
        );
        assert_eq!(combined_longer.all, vec![all_hands, bob]);
        assert_eq!(combined_longer.direct, vec![all_hands]);
    }

    #[test]
    fn explicit_member_named_all_notifies_only_that_member() {
        let alice = Uuid::new_v4();
        let member_all = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let members = vec![
            (alice, "Alice".to_string()),
            (member_all, "all".to_string()),
            (bob, "Bob".to_string()),
        ];

        // Explicitly selected member named `all` is a direct mention, not a broadcast.
        let direct_only = resolve_mentions_from_members(
            "public",
            3,
            &members,
            "@all 请确认",
            &[member_all],
            false,
            Some(alice),
        );
        assert_eq!(direct_only.all, vec![member_all]);
        assert_eq!(direct_only.direct, vec![member_all]);

        // Unselected `@all` still broadcasts to everyone else.
        let broadcast = resolve_mentions_from_members(
            "public",
            3,
            &members,
            "@all 请确认",
            &[],
            false,
            Some(alice),
        );
        assert_eq!(broadcast.all, vec![member_all, bob]);
        assert!(broadcast.direct.is_empty());

        // Selecting member `all` twice in one message still targets only that member.
        let repeated = resolve_mentions_from_members(
            "public",
            3,
            &members,
            "@all 请先看，@all 再确认一下",
            &[member_all],
            false,
            Some(alice),
        );
        assert_eq!(repeated.all, vec![member_all]);
        assert_eq!(repeated.direct, vec![member_all]);

        // Selecting BOTH member `all` and broadcast `@all` (`explicit_broadcast = true`)
        // notifies everyone AND keeps `member_all` as direct mention.
        let both_same_token = resolve_mentions_from_members(
            "public",
            3,
            &members,
            "@all @all please review",
            &[member_all],
            true,
            Some(alice),
        );
        assert_eq!(both_same_token.all, vec![member_all, bob]);
        assert_eq!(both_same_token.direct, vec![member_all]);

        // Combining explicit member `all` + `@所有人` keeps direct target and broadcasts.
        let combined = resolve_mentions_from_members(
            "public",
            3,
            &members,
            "@all 请先看，顺便 @所有人 知悉",
            &[member_all],
            false,
            Some(alice),
        );
        assert_eq!(combined.all, vec![member_all, bob]);
        assert_eq!(combined.direct, vec![member_all]);

        // If the explicitly targeted member `all` left the channel before send,
        // `@all` must NOT expand into a broadcast (or mention another active
        // member who happens to share the name `all`).
        let remaining_members = vec![(alice, "Alice".to_string()), (bob, "Bob".to_string())];
        let departed = vec![(member_all, "all".to_string())];
        let departed_direct = resolve_mentions_from_members_with_departed(
            "public",
            2,
            &remaining_members,
            &departed,
            "@all please check",
            &[member_all],
            false,
            Some(alice),
        );
        assert_eq!(departed_direct, MentionResolution::default());

        let departed_repeated = resolve_mentions_from_members_with_departed(
            "public",
            2,
            &remaining_members,
            &departed,
            "@all hi @all",
            &[member_all],
            false,
            Some(alice),
        );
        assert_eq!(departed_repeated, MentionResolution::default());

        // Departed member `all` + explicit broadcast still broadcasts to remaining members.
        let departed_plus_broadcast = resolve_mentions_from_members_with_departed(
            "public",
            2,
            &remaining_members,
            &departed,
            "@all hi @all",
            &[member_all],
            true,
            Some(alice),
        );
        assert_eq!(departed_plus_broadcast.all, vec![bob]);
        assert!(departed_plus_broadcast.direct.is_empty());

        // Departed member `all` must not fall back to another active member named `all`.
        let other_all = Uuid::new_v4();
        let members_with_other_all = vec![
            (alice, "Alice".to_string()),
            (bob, "Bob".to_string()),
            (other_all, "all".to_string()),
        ];
        let departed_no_hijack = resolve_mentions_from_members_with_departed(
            "public",
            3,
            &members_with_other_all,
            &departed,
            "@all please check",
            &[member_all],
            false,
            Some(alice),
        );
        assert_eq!(departed_no_hijack, MentionResolution::default());

        // P1 regression: member named `all` renamed to `Avery` between autocomplete
        // selection and send. The request still carries `member_all`'s valid UUID,
        // so `@all` must resolve ONLY to `member_all` and NEVER broadcast to `bob`.
        let renamed_members = vec![
            (alice, "Alice".to_string()),
            (bob, "Bob".to_string()),
            (member_all, "Avery".to_string()),
        ];
        let renamed_single = resolve_mentions_from_members(
            "public",
            3,
            &renamed_members,
            "@all please check",
            &[member_all],
            false,
            Some(alice),
        );
        assert_eq!(renamed_single.all, vec![member_all]);
        assert_eq!(renamed_single.direct, vec![member_all]);

        let renamed_repeated = resolve_mentions_from_members(
            "public",
            3,
            &renamed_members,
            "@all hi @all",
            &[member_all],
            false,
            Some(alice),
        );
        assert_eq!(renamed_repeated.all, vec![member_all]);
        assert_eq!(renamed_repeated.direct, vec![member_all]);

        let renamed_plus_broadcast = resolve_mentions_from_members(
            "public",
            3,
            &renamed_members,
            "@all hi @all",
            &[member_all],
            true,
            Some(alice),
        );
        assert_eq!(renamed_plus_broadcast.all, vec![member_all, bob]);
        assert_eq!(renamed_plus_broadcast.direct, vec![member_all]);

        // P2 regression: a longer unselected member name (`all hands` / `Sam Chen`)
        // must NOT hijack an explicitly selected shorter member (`all` / `Sam`).
        let all_hands = Uuid::new_v4();
        let sam = Uuid::new_v4();
        let sam_chen = Uuid::new_v4();
        let prefix_members = vec![
            (alice, "Alice".to_string()),
            (bob, "Bob".to_string()),
            (member_all, "all".to_string()),
            (all_hands, "all hands".to_string()),
            (sam, "Sam".to_string()),
            (sam_chen, "Sam Chen".to_string()),
        ];
        let explicit_short_all = resolve_mentions_from_members(
            "public",
            6,
            &prefix_members,
            "@all hands are needed",
            &[member_all],
            false,
            Some(alice),
        );
        assert_eq!(explicit_short_all.all, vec![member_all]);
        assert_eq!(explicit_short_all.direct, vec![member_all]);

        let explicit_short_sam = resolve_mentions_from_members(
            "public",
            6,
            &prefix_members,
            "@Sam Chen is here",
            &[sam],
            false,
            Some(alice),
        );
        assert_eq!(explicit_short_sam.all, vec![sam]);
        assert_eq!(explicit_short_sam.direct, vec![sam]);

        // Renamed `member_all` (`Avery`) also beats unselected longer `all hands`.
        let renamed_with_longer = vec![
            (alice, "Alice".to_string()),
            (bob, "Bob".to_string()),
            (member_all, "Avery".to_string()),
            (all_hands, "all hands".to_string()),
        ];
        let renamed_beats_longer = resolve_mentions_from_members(
            "public",
            4,
            &renamed_with_longer,
            "@all hands are needed",
            &[member_all],
            false,
            Some(alice),
        );
        assert_eq!(renamed_beats_longer.all, vec![member_all]);
        assert_eq!(renamed_beats_longer.direct, vec![member_all]);

        // Verify `retain_surviving_explicit_ids` keeps departed/renamed personal
        // targets across edits while dropping targets explicitly removed in edits.
        let mut names_map = HashMap::new();
        names_map.insert(member_all, "all".to_string());
        names_map.insert(bob, "Bob".to_string());
        assert_eq!(
            retain_surviving_explicit_ids(
                &[member_all],
                &names_map,
                "@all check",
                "@all check twice"
            ),
            vec![member_all]
        );
        assert!(
            retain_surviving_explicit_ids(&[bob], &names_map, "@Bob check", "@all everyone check")
                .is_empty()
        );
        names_map.insert(member_all, "Avery".to_string());
        assert_eq!(
            retain_surviving_explicit_ids(
                &[member_all],
                &names_map,
                "@all check",
                "@all check twice"
            ),
            vec![member_all]
        );
        assert!(
            retain_surviving_explicit_ids(&[member_all], &names_map, "@all check", "plain text")
                .is_empty()
        );

        // P1 regression: member `all` renames to `Avery` — the SAME display name
        // as another explicitly selected member `avery` in `@all please coordinate with @Avery`.
        // Neither selection order may broadcast to `bob`.
        let avery = Uuid::new_v4();
        let renamed_collision_members = vec![
            (alice, "Alice".to_string()),
            (bob, "Bob".to_string()),
            (member_all, "Avery".to_string()),
            (avery, "Avery".to_string()),
        ];
        for explicit_order in [&[member_all, avery][..], &[avery, member_all][..]] {
            let resolved = resolve_mentions_from_members(
                "public",
                4,
                &renamed_collision_members,
                "@all please coordinate with @Avery",
                explicit_order,
                false,
                Some(alice),
            );
            let expected: HashSet<Uuid> = [member_all, avery].into_iter().collect();
            assert_eq!(
                resolved.all.iter().copied().collect::<HashSet<_>>(),
                expected
            );
            assert_eq!(
                resolved.direct.iter().copied().collect::<HashSet<_>>(),
                expected
            );
            assert!(!resolved.had_broadcast);
        }

        // Same collision when `member_all` also departed the channel after renaming to `Avery`:
        // active `avery` still gets mentioned, departed `member_all` suppresses `@all` broadcast.
        let collision_departed = resolve_mentions_from_members_with_departed(
            "public",
            3,
            &[
                (alice, "Alice".to_string()),
                (bob, "Bob".to_string()),
                (avery, "Avery".to_string()),
            ],
            &[(member_all, "Avery".to_string())],
            "@all please coordinate with @Avery",
            &[member_all, avery],
            false,
            Some(alice),
        );
        assert_eq!(collision_departed.all, vec![avery]);
        assert_eq!(collision_departed.direct, vec![avery]);
        assert!(!collision_departed.had_broadcast);

        // `retain_surviving_explicit_ids` keeps both `Avery` IDs across edits and
        // retains the surplus broadcast-suppressing slot even if `@Avery` is removed.
        let mut collision_names = HashMap::new();
        collision_names.insert(member_all, "Avery".to_string());
        collision_names.insert(avery, "Avery".to_string());
        assert_eq!(
            retain_surviving_explicit_ids(
                &[member_all, avery],
                &collision_names,
                "@all please coordinate with @Avery",
                "@all please coordinate with @Avery today",
            )
            .len(),
            2
        );
        assert_eq!(
            retain_surviving_explicit_ids(
                &[member_all, avery],
                &collision_names,
                "@all please coordinate with @Avery",
                "@all please coordinate",
            )
            .len(),
            1
        );

        // P1 regression: deleting standalone `@all` while keeping repeated `@all hands`
        // is detected by `text_has_visible_broadcast_outside_names` so edit clears
        // `effective_explicit_broadcast` and repeated `@all hands` stays personal.
        assert!(text_has_visible_broadcast_outside_names(
            "@all update\n@all hands first\n@all hands second",
            &["all hands"],
        ));
        assert!(!text_has_visible_broadcast_outside_names(
            "@all hands first\n@all hands second",
            &["all hands"],
        ));
        let repeated_longer_explicit = resolve_mentions_from_members(
            "public",
            4,
            &[
                (alice, "Alice".to_string()),
                (bob, "Bob".to_string()),
                (all_hands, "all hands".to_string()),
            ],
            "@all hands first\n@all hands second",
            &[all_hands],
            false,
            Some(alice),
        );
        assert_eq!(repeated_longer_explicit.all, vec![all_hands]);
        assert_eq!(repeated_longer_explicit.direct, vec![all_hands]);
        assert!(!repeated_longer_explicit.had_broadcast);

        // P2 regression: unrelated member `Bea` renaming to `Beatrice` before send
        // must NOT swallow a genuine explicit `@all` broadcast in the same message.
        let bea = Uuid::new_v4();
        let bea_renamed_members = vec![
            (alice, "Alice".to_string()),
            (bob, "Bob".to_string()),
            (bea, "Beatrice".to_string()),
        ];
        let bea_plus_broadcast = resolve_mentions_from_members(
            "public",
            3,
            &bea_renamed_members,
            "@Bea please review.\n@all schedule updated",
            &[bea],
            true,
            Some(alice),
        );
        assert_eq!(bea_plus_broadcast.direct, vec![bea]);
        assert_eq!(
            bea_plus_broadcast
                .all
                .iter()
                .copied()
                .collect::<HashSet<_>>(),
            [bob, bea].into_iter().collect::<HashSet<_>>()
        );
        assert!(bea_plus_broadcast.had_broadcast);

        // Even if another unselected member is still named `Bea`, explicit `mention_all: true`
        // must never be swallowed by the renamed `bea`.
        let other_bea = Uuid::new_v4();
        let bea_with_homonym = vec![
            (alice, "Alice".to_string()),
            (bob, "Bob".to_string()),
            (bea, "Beatrice".to_string()),
            (other_bea, "Bea".to_string()),
        ];
        let bea_homonym_broadcast = resolve_mentions_from_members(
            "public",
            4,
            &bea_with_homonym,
            "@Bea please review.\n@all schedule updated",
            &[bea],
            true,
            Some(alice),
        );
        assert!(bea_homonym_broadcast.had_broadcast);
        assert_eq!(
            bea_homonym_broadcast
                .all
                .iter()
                .copied()
                .collect::<HashSet<_>>(),
            [bob, bea, other_bea].into_iter().collect::<HashSet<_>>()
        );
    }

    #[test]
    fn markdown_code_links_and_escaped_mentions_do_not_trigger_notifications() {
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        let members = vec![(alice, "Alice".to_string()), (bob, "Bob".to_string())];

        for text in [
            "文档示例 `@all`",
            "多反引号 ``@everyone`` 写法",
            "```\n@所有人\n@Bob\n```",
            "~~~\n@all\n~~~",
            "    @all 缩进代码块",
            "普通段落\n\n    @all 段落后的缩进代码块",
            "> ~~~\n> @all\n> ~~~",
            "> ```\n> @所有人\n> ```",
            ">     @all 引用内缩进代码块",
            "- ~~~\n  @all\n  ~~~",
            "1. ```\n   @all\n   ```",
            "- 列表项\n\n      @all 列表内缩进代码",
            "[文档](https://example.com/@all)",
            "[文档](https://example.com \"@all\")",
            "[文档][ref]\n\n[ref]: https://example.com/@all",
            "![@all](https://example.com/@all.png)",
            "<https://example.com/@all>",
            "参考 https://example.com/@all 和 https://example.com/foo_bar/@all",
            "查看 www.example.com/@all",
            r"转义写法 \@all 和 \@Bob",
            r"三重反斜杠 \\\@all",
            "@`all`",
        ] {
            let resolved =
                resolve_mentions_from_members("public", 2, &members, text, &[], false, Some(alice));
            assert_eq!(resolved, MentionResolution::default(), "text={text}");
        }

        // Real visible mentions across Markdown blocks (headings, paragraphs, links,
        // tables, lists, blockquotes, and after bare URLs) must still resolve.
        for text in [
            r"\\@all 正常广播",
            "未闭合的 ` @all 正常广播",
            "第一段 `未闭合\n\n@all 真正要广播\n\n第三段 `另一个",
            "第一段 `\n# @all\n第三段 `",
            "普通段落\n    @all 段落续行不是代码块",
            "[@all 查看文档](https://example.com)",
            "参考 https://example.com/@all 后 @all 确认",
            "| 列 |\n| --- |\n| @all |",
            "- [x] @all 完成",
        ] {
            let resolved =
                resolve_mentions_from_members("public", 2, &members, text, &[], false, Some(alice));
            assert_eq!(resolved.all, vec![bob], "text={text}");
            assert!(resolved.direct.is_empty(), "text={text}");
        }
    }

    #[test]
    fn message_select_with_extra_inserts_columns_before_from_without_whitespace_coupling() {
        assert_eq!(message_select_with_extra(""), MESSAGE_SELECT);
        assert_eq!(message_select_with_extra("   "), MESSAGE_SELECT);
        let with_rank = message_select_with_extra("1.0::float8 AS rank");
        assert!(with_rank.starts_with("SELECT m.id,"));
        assert!(
            with_rank.contains("AS reply_count, 1.0::float8 AS rank FROM messages m JOIN users u"),
            "unexpected SQL: {with_rank}"
        );
    }
}
