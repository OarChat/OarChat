use crate::db::{
    channel_display_name_sql, lock_channel_membership, lock_channel_membership_access,
};
use crate::error::{ApiError, ApiResult};
use crate::models::{DraftDto, DraftMentionDto, Utf16Offset};
use serde_json::Value;
use sqlx::{PgPool, Row};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

type TrackMap<'a> = HashMap<usize, &'a DraftMentionDto>;
type Win = (usize, usize, usize);
type LineHashSig = (u64, usize, usize);

const DRAFT_MAX_CHARS: usize = crate::models::DEFAULT_MAX_MESSAGE_CHARS;
const DRAFT_MAX_MENTIONS: usize = 50;
const BROADCAST_MENTION_USER_ID: &str = "__all__";
const MAX_DP_PAIR_BUDGET: usize = 120_000;
const MAX_LINE_PRUNE_U16_LEN: usize = 2048;
const MAX_PRUNE_OCCURRENCES: usize = 8192;
const SQL_DEL: &str = "DELETE FROM drafts WHERE user_id = $1 AND channel_id = $2 AND thread_id IS NOT DISTINCT FROM $3";

macro_rules! qx { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.execute($e).await }; }
macro_rules! qo { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.fetch_optional($e).await }; }
macro_rules! err_if { ($($c:expr => $e:expr);+ $(;)?) => { $(if $c { return Err($e); })+ }; }
macro_rules! fns {
    ($($v:vis fn $n:ident($($a:ident : $t:ty),* $(,)?) -> $r:ty => $b:expr;)+) => {
        $($v fn $n($($a: $t),*) -> $r { $b })+
    };
}
macro_rules! afns {
    ($($v:vis async fn $n:ident($($a:ident : $t:ty),* $(,)?) -> $r:ty => $b:expr;)+) => {
        $($v async fn $n($($a: $t),*) -> $r { $b })+
    };
}

fns! {
    fn is_word_after(u: u16) -> bool => matches!(u, 0x30..=0x39 | 0x41..=0x5A | 0x61..=0x7A | 0x5F);
    fn has_valid_boundaries(u: &[u16], s: usize, e: usize) -> bool => !(s > 0 && (is_word_after(u[s - 1]) || u[s - 1] == 0x2E)) && !(e < u.len() && is_word_after(u[e]));
    fn is_nl(u: u16) -> bool => matches!(u, 0x000A | 0x000D);
    fn is_ws(u: u16) -> bool => matches!(u, 0x0009..=0x000D | 0x0020 | 0x00A0 | 0x3000);
    fn is_word_u16(u: u16) -> bool => matches!(u, 0x30..=0x39 | 0x41..=0x5A | 0x61..=0x7A) || (u >= 0x00C0 && !matches!(u, 0x2000..=0x206F | 0x3000..=0x303F | 0xFF00..=0xFF0F | 0xFF1A..=0xFF20 | 0xFF3B..=0xFF40 | 0xFF5B..=0xFF65));
    fn is_utf16_char_boundary(u: &[u16], idx: usize) -> bool => idx == 0 || idx == u.len() || !(idx < u.len() && (0xD800..=0xDBFF).contains(&u[idx - 1]) && (0xDC00..=0xDFFF).contains(&u[idx]));
    fn row_mentions(r: &sqlx::postgres::PgRow) -> Vec<DraftMentionDto> => r.try_get::<Value, _>("mentions").ok().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    fn sanitize_draft_mentions(ms: &[DraftMentionDto]) -> Vec<DraftMentionDto> => ms.iter().filter(|m| m.end > m.start && (1..=64).contains(&m.user_id.len()) && !m.display_name.is_empty() && m.display_name.chars().count() <= 120).take(DRAFT_MAX_MENTIONS).cloned().collect();
    fn sanitize_draft_mentions_for_text(ms: &[DraftMentionDto], text: &str) -> Vec<DraftMentionDto> => {
        let u16s: Vec<u16> = text.encode_utf16().collect();
        ms.iter()
            .filter(|m| {
                let (s, e) = (m.start.as_usize(), m.end.as_usize());
                e > s
                    && e <= u16s.len()
                    && is_utf16_char_boundary(&u16s, s)
                    && is_utf16_char_boundary(&u16s, e)
                    && (1..=64).contains(&m.user_id.len())
                    && !m.display_name.is_empty()
                    && m.display_name.chars().count() <= 120
            })
            .take(DRAFT_MAX_MENTIONS)
            .cloned()
            .collect()
    };
}

struct LineIndex {
    starts: Vec<usize>,
    hashes: Vec<Option<(u64, usize)>>,
    // O(1) same-line non-whitespace lookup (M49): prevents O(N^2) scans across whitespace runs.
    prev_non_ws_same_line: Vec<usize>,
    next_non_ws_same_line: Vec<usize>,
}

impl LineIndex {
    fn build(u: &[u16]) -> Self {
        let mut starts = Vec::new();
        let mut hashes = Vec::new();
        let mut ls = 0usize;
        while ls <= u.len() {
            let le = u[ls..]
                .iter()
                .position(|&c| c == 0x000A)
                .map_or(u.len(), |rel| ls + rel);
            let len = le - ls;
            starts.push(ls);
            if len <= MAX_LINE_PRUNE_U16_LEN {
                let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                for &cu in &u[ls..le] {
                    h ^= u64::from(cu);
                    h = h.wrapping_mul(0x0100_0000_01b3);
                }
                hashes.push(Some((h, len)));
            } else {
                hashes.push(None);
            }
            if le == u.len() {
                break;
            }
            ls = le + 1;
        }
        let mut prev_non_ws_same_line = vec![usize::MAX; u.len() + 1];
        let mut last = usize::MAX;
        for (i, &ch) in u.iter().enumerate() {
            if is_nl(ch) {
                last = usize::MAX;
            } else if !is_ws(ch) {
                last = i;
            }
            prev_non_ws_same_line[i + 1] = last;
        }
        let mut next_non_ws_same_line = vec![usize::MAX; u.len() + 1];
        let mut next = usize::MAX;
        for (i, &ch) in u.iter().enumerate().rev() {
            if is_nl(ch) {
                next = usize::MAX;
            } else if !is_ws(ch) {
                next = i;
            }
            next_non_ws_same_line[i] = next;
        }
        Self {
            starts,
            hashes,
            prev_non_ws_same_line,
            next_non_ws_same_line,
        }
    }

    fn sig_at(&self, pos: usize) -> Option<LineHashSig> {
        let idx = self.starts.partition_point(|&s| s <= pos).saturating_sub(1);
        let (h, len) = (*self.hashes.get(idx)?)?;
        Some((h, len, pos - self.starts[idx]))
    }

    fn has_non_ws_left(&self, start: usize, end: usize) -> bool {
        if end <= start {
            return false;
        }
        let prev = self.prev_non_ws_same_line[end];
        prev != usize::MAX && prev >= start
    }

    fn has_non_ws_right(&self, start: usize, end: usize) -> bool {
        if end <= start {
            return false;
        }
        let next = self.next_non_ws_same_line[start];
        next != usize::MAX && next < end
    }
}

afns! {
    pub async fn save_draft(p: &PgPool, ch: Uuid, u: Uuid, tid: Option<Uuid>, t: &str) -> ApiResult<bool> => save_draft_with_mentions(p, ch, u, tid, t, None, DRAFT_MAX_CHARS).await;
    pub async fn save_draft_with_limit(p: &PgPool, ch: Uuid, u: Uuid, tid: Option<Uuid>, t: &str, max_c: usize) -> ApiResult<bool> => save_draft_with_mentions(p, ch, u, tid, t, None, max_c).await;
    pub async fn delete_draft(p: &PgPool, ch: Uuid, u: Uuid, tid: Option<Uuid>) -> ApiResult<()> => {
        let mut tx = p.begin().await?;
        lock_channel_membership(&mut tx, ch, u).await?;
        qx!(&mut *tx, SQL_DEL, u, ch, tid)?;
        Ok(tx.commit().await?)
    };
}

fn markdown_visible_u16(text: &str) -> Vec<bool> {
    let (vb, mut out) = (
        crate::messages::markdown_visible_bytes(text),
        Vec::with_capacity(text.len()),
    );
    for (bi, ch) in text.char_indices() {
        out.extend(std::iter::repeat_n(
            vb.get(bi).copied().unwrap_or(false),
            ch.len_utf16(),
        ));
    }
    out
}

fn find_visible_token_occurrences_u16(hay: &[u16], vis: &[bool], tok: &[u16]) -> Vec<usize> {
    if tok.is_empty() || hay.len() < tok.len() || vis.len() < hay.len() {
        return Vec::new();
    }
    let (mut out, mut i, last) = (Vec::new(), 0usize, hay.len() - tok.len());
    while i <= last {
        let end = i + tok.len();
        if hay[i..end] == *tok
            && vis[i..end].iter().all(|&v| v)
            && has_valid_boundaries(hay, i, end)
        {
            out.push(i);
            i = end;
        } else {
            i += 1;
        }
    }
    out
}

fn context_match_info(
    old: (&[u16], &LineIndex, usize, usize, usize),
    new: (&[u16], &LineIndex, usize, usize, usize),
    tlen: usize,
    cap: usize,
) -> (usize, usize, bool) {
    let ((ou, oi, op, olf, orc), (nu, ni, np, nlf, nrc)) = (old, new);
    let (mut words, mut lm, l_lim) = (0usize, 0usize, (op - olf).min(np - nlf).min(cap));
    while lm < l_lim && ou[op - 1 - lm] == nu[np - 1 - lm] && !is_nl(ou[op - 1 - lm]) {
        words += usize::from(is_word_u16(ou[op - 1 - lm]));
        lm += 1;
    }
    let lb = (op == lm || is_nl(ou[op - 1 - lm])) && (np == lm || is_nl(nu[np - 1 - lm]));
    let lc = oi.has_non_ws_left(olf, op - lm) && ni.has_non_ws_left(nlf, np - lm);
    let ((oe, ne), mut rm) = ((op + tlen, np + tlen), 0usize);
    let r_lim = (orc - oe).min(nrc - ne).min(cap);
    while rm < r_lim && ou[oe + rm] == nu[ne + rm] && !is_nl(ou[oe + rm]) {
        words += usize::from(is_word_u16(ou[oe + rm]));
        rm += 1;
    }
    let rb =
        (oe + rm == ou.len() || is_nl(ou[oe + rm])) && (ne + rm == nu.len() || is_nl(nu[ne + rm]));
    let rc = oi.has_non_ws_right(oe + rm, orc) && ni.has_non_ws_right(ne + rm, nrc);
    (lm + rm + usize::from(lb) + usize::from(rb), words, lc || rc)
}

#[allow(clippy::too_many_arguments)]
fn align_windows_dp(
    ou: &[u16],
    nu: &[u16],
    oi: &LineIndex,
    ni: &LineIndex,
    ow: &[Win],
    no: &[usize],
    tr: &TrackMap<'_>,
    tlen: usize,
) -> Vec<(usize, usize)> {
    let (m, n) = (ow.len(), no.len());
    if m == 0 || n == 0 {
        return Vec::new();
    }
    let cap = if m.saturating_mul(n) > 10_000 {
        64
    } else if m.saturating_mul(n) > 2_500 {
        128
    } else {
        256
    };
    let (mut next_dp, mut curr_dp, mut ch) =
        (vec![0i64; n + 1], vec![0i64; n + 1], vec![0u8; m * n]);
    for i in (0..m).rev() {
        let (op, olf, orc) = ow[i];
        let pers = tr
            .get(&op)
            .is_some_and(|it| it.user_id != BROADCAST_MENTION_USER_ID);
        curr_dp[n] = 0;
        for j in (0..n).rev() {
            let (np, nlf, nrc) = (
                no[j],
                if j > 0 { no[j - 1] + tlen } else { 0 },
                no.get(j + 1).copied().unwrap_or(nu.len()),
            );
            let (sc, words, conf) =
                context_match_info((ou, oi, op, olf, orc), (nu, ni, np, nlf, nrc), tlen, cap);
            let etb = i64::from(op == np || (ou.len() - op) == (nu.len() - np))
                + if pers { 10 } else { 0 };
            let base = if !conf {
                Some(1_000_000_000i64)
            } else if words > 0 {
                Some(400_000_000)
            } else if pers && m == 1 && n == 1 {
                Some(100_000)
            } else {
                None
            };
            let (so, sn) = (next_dp[j], curr_dp[j + 1]);
            if let Some(ms) = base
                .map(|b| b + (sc as i64) * 1_000 + etb + next_dp[j + 1])
                .filter(|&ms| ms >= so && ms >= sn)
            {
                (curr_dp[j], ch[i * n + j]) = (ms, 0);
            } else {
                (curr_dp[j], ch[i * n + j]) = (so.max(sn), if so >= sn { 1 } else { 2 });
            }
        }
        std::mem::swap(&mut next_dp, &mut curr_dp);
    }
    let (mut pairs, mut i, mut j) = (Vec::with_capacity(m.min(n)), 0, 0);
    while i < m && j < n {
        match ch[i * n + j] {
            0 => {
                pairs.push((ow[i].0, no[j]));
                (i, j) = (i + 1, j + 1);
            }
            1 => i += 1,
            _ => j += 1,
        }
    }
    pairs
}

fn prune_identical_untracked_lines(
    oi: &LineIndex,
    ni: &LineIndex,
    oo: &[usize],
    no: &[usize],
    tr: &TrackMap<'_>,
) -> (Vec<usize>, Vec<usize>) {
    if oo.len() > MAX_PRUNE_OCCURRENCES || no.len() > MAX_PRUNE_OCCURRENCES {
        return (oo.to_vec(), no.to_vec());
    }
    let ts: HashSet<LineHashSig> = oo
        .iter()
        .copied()
        .filter(|p| tr.contains_key(p))
        .filter_map(|p| oi.sig_at(p))
        .collect();
    let (mut oc, mut nc) = (
        HashMap::<LineHashSig, usize>::new(),
        HashMap::<LineHashSig, usize>::new(),
    );
    for &p in oo {
        if let Some(s) = oi.sig_at(p)
            && !ts.contains(&s)
        {
            *oc.entry(s).or_default() += 1;
        }
    }
    for &p in no {
        if let Some(s) = ni.sig_at(p)
            && !ts.contains(&s)
            && oc.contains_key(&s)
        {
            *nc.entry(s).or_default() += 1;
        }
    }
    let mut sh1: HashMap<LineHashSig, usize> = oc
        .into_iter()
        .filter_map(|(s, c)| Some((s, c.min(*nc.get(&s)?))).filter(|(_, v)| *v > 0))
        .collect();
    let mut sh2 = sh1.clone();
    fn filt(idx: &LineIndex, occ: &[usize], map: &mut HashMap<LineHashSig, usize>) -> Vec<usize> {
        let mut out = Vec::with_capacity(occ.len());
        for &p in occ {
            if let Some(sig) = idx.sig_at(p)
                && let Some(n) = map.get_mut(&sig).filter(|n| **n > 0)
            {
                *n -= 1;
            } else {
                out.push(p);
            }
        }
        out
    }
    (filt(oi, oo, &mut sh1), filt(ni, no, &mut sh2))
}

#[allow(clippy::too_many_arguments)]
fn align_token_occurrences(
    ou: &[u16],
    nu: &[u16],
    oi: &LineIndex,
    ni: &LineIndex,
    oo: &[usize],
    no: &[usize],
    tr: &TrackMap<'_>,
    tlen: usize,
    dp_budget: &mut usize,
) -> Vec<(usize, usize)> {
    if oo.is_empty() || no.is_empty() {
        return Vec::new();
    }
    let wins = |occ: &[usize]| -> Vec<Win> {
        (0..occ.len())
            .map(|i| {
                (
                    occ[i],
                    if i > 0 { occ[i - 1] + tlen } else { 0 },
                    occ.get(i + 1).copied().unwrap_or(ou.len()),
                )
            })
            .collect()
    };
    const MAX_DP_SIDE_OCCURRENCES: usize = 512;
    let raw_pairs = oo.len().saturating_mul(no.len());
    if oo.len() <= MAX_DP_SIDE_OCCURRENCES
        && no.len() <= MAX_DP_SIDE_OCCURRENCES
        && raw_pairs <= *dp_budget
    {
        *dp_budget -= raw_pairs;
        return align_windows_dp(ou, nu, oi, ni, &wins(oo), no, tr, tlen);
    }
    let (ro, rn) = prune_identical_untracked_lines(oi, ni, oo, no, tr);
    if ro.is_empty() || rn.is_empty() {
        return Vec::new();
    }
    let pruned_pairs = ro.len().saturating_mul(rn.len());
    if ro.len() <= MAX_DP_SIDE_OCCURRENCES
        && rn.len() <= MAX_DP_SIDE_OCCURRENCES
        && pruned_pairs <= *dp_budget
    {
        *dp_budget -= pruned_pairs;
        return align_windows_dp(ou, nu, oi, ni, &wins(&ro), &rn, tr, tlen);
    }
    let pfx = ou.iter().zip(nu).take_while(|(a, b)| a == b).count();
    let ms = (ou.len() - pfx).min(nu.len() - pfx);
    let sfx = ou[ou.len() - ms..]
        .iter()
        .rev()
        .zip(nu[nu.len() - ms..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (os_start, delta, mut pairs) = (
        ou.len() - sfx,
        nu.len() as isize - ou.len() as isize,
        Vec::new(),
    );
    let rn_set: HashSet<usize> = rn.iter().copied().collect();
    for &op in ro.iter().filter(|p| tr.contains_key(p)) {
        if op + tlen <= pfx && rn_set.contains(&op) {
            pairs.push((op, op));
        } else if op >= os_start
            && let Some(np) = usize::try_from(op as isize + delta).ok()
            && rn_set.contains(&np)
        {
            pairs.push((op, np));
        }
    }
    pairs
}

fn reconcile_legacy_draft_mentions(
    old_t: &str,
    old_m: &[DraftMentionDto],
    new_t: &str,
) -> Vec<DraftMentionDto> {
    let san = sanitize_draft_mentions(old_m);
    if san.is_empty() || old_t == new_t {
        return san;
    }
    let (ou, nu): (Vec<u16>, Vec<u16>) = (
        old_t.encode_utf16().collect(),
        new_t.encode_utf16().collect(),
    );
    let (ov, nv) = (markdown_visible_u16(old_t), markdown_visible_u16(new_t));
    let (mut out, mut anchored, mut order) = (
        Vec::new(),
        HashMap::<String, Vec<&DraftMentionDto>>::new(),
        Vec::new(),
    );
    for it in &san {
        let (s, e) = (it.start.as_usize(), it.end.as_usize());
        let ts = format!("@{}", it.display_name);
        let tok: Vec<u16> = ts.encode_utf16().collect();
        let ok = e <= ou.len()
            && e - s == tok.len()
            && ou[s..e] == tok[..]
            && ov[s..e].iter().all(|&v| v);
        if ok && has_valid_boundaries(&ou, s, e) {
            if !anchored.contains_key(&it.display_name) {
                order.push(it.display_name.clone());
            }
            anchored
                .entry(it.display_name.clone())
                .or_default()
                .push(it);
        } else if nu.starts_with(&ou) && new_t.contains(&ts) {
            out.push(it.clone());
        }
    }
    let (oi, ni) = (LineIndex::build(&ou), LineIndex::build(&nu));
    let mut dp_budget = MAX_DP_PAIR_BUDGET;
    for name in order {
        let Some(grp) = anchored.get(&name) else {
            continue;
        };
        let tok: Vec<u16> = format!("@{name}").encode_utf16().collect();
        let (oo, no) = (
            find_visible_token_occurrences_u16(&ou, &ov, &tok),
            find_visible_token_occurrences_u16(&nu, &nv, &tok),
        );
        let tr: TrackMap<'_> = grp.iter().map(|&it| (it.start.as_usize(), it)).collect();
        for (op, np) in
            align_token_occurrences(&ou, &nu, &oi, &ni, &oo, &no, &tr, tok.len(), &mut dp_budget)
        {
            if let Some(it) = tr.get(&op) {
                out.push(DraftMentionDto {
                    start: Utf16Offset(np.min(u32::MAX as usize) as u32),
                    end: Utf16Offset((np.saturating_add(tok.len())).min(u32::MAX as usize) as u32),
                    user_id: it.user_id.clone(),
                    display_name: it.display_name.clone(),
                });
            }
        }
    }
    out.sort_by_key(|it| (it.start, it.end));
    out.truncate(DRAFT_MAX_MENTIONS);
    out
}

pub async fn save_draft_with_mentions(
    p: &PgPool,
    ch: Uuid,
    u: Uuid,
    tid: Option<Uuid>,
    text: &str,
    mentions: Option<&[DraftMentionDto]>,
    max_chars: usize,
) -> ApiResult<bool> {
    let mut tx = p.begin().await?;
    let (_, cleared_before_seq) = lock_channel_membership_access(&mut tx, ch, u).await?;
    let max_c = max_chars.clamp(1, 100_000);
    err_if! { text.chars().count() > max_c => ApiError::bad_request("draft_too_long", format!("草稿不能超过 {max_c} 个字符")); }
    if let Some(t) = tid {
        let q_th = "SELECT id FROM messages WHERE id = $1 AND channel_id = $2 AND parent_id IS NULL AND deleted_at IS NULL AND seq > $3";
        err_if! { qo!(&mut *tx, q_th, t, ch, cleared_before_seq)?.is_none() => ApiError::NotFound; }
    }
    if text.trim().is_empty() {
        qx!(&mut *tx, SQL_DEL, u, ch, tid)?;
        tx.commit().await?;
        return Ok(false);
    }
    let resolved = match mentions {
        Some(ex) => sanitize_draft_mentions_for_text(ex, text),
        None => {
            let q_ex = "SELECT body_text, mentions FROM drafts WHERE user_id = $1 AND channel_id = $2 AND thread_id IS NOT DISTINCT FROM $3 FOR UPDATE";
            qo!(&mut *tx, q_ex, u, ch, tid)?
                .map(|r| {
                    reconcile_legacy_draft_mentions(&r.get::<String, _>(0), &row_mentions(&r), text)
                })
                .unwrap_or_default()
        }
    };
    let mj = serde_json::to_value(&resolved).unwrap_or_else(|_| Value::Array(Vec::new()));
    let q_up = "INSERT INTO drafts (id, user_id, channel_id, thread_id, body_text, mentions, updated_at) VALUES ($1, $2, $3, $4, $5, $6, now()) ON CONFLICT (user_id, channel_id, thread_id) DO UPDATE SET body_text = EXCLUDED.body_text, mentions = EXCLUDED.mentions, updated_at = now()";
    qx!(&mut *tx, q_up, Uuid::new_v4(), u, ch, tid, text, mj)?;
    tx.commit().await?;
    Ok(true)
}

pub async fn list_drafts(p: &PgPool, uid: Uuid) -> ApiResult<Vec<DraftDto>> {
    let dn = channel_display_name_sql("c", "$1");
    let sql = format!(
        "SELECT d.channel_id, d.thread_id, d.body_text, d.mentions, d.updated_at, {dn} AS channel_name
         FROM drafts d
         JOIN channels c ON c.id = d.channel_id
         JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
         JOIN channel_members cm ON cm.channel_id = d.channel_id AND cm.user_id = $1
         JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id AND wm.deactivated_at IS NULL
         WHERE d.user_id = $1
           AND d.body_text <> ''
           AND cm.hidden_at IS NULL
           AND (
               d.thread_id IS NULL
               OR EXISTS (
                   SELECT 1 FROM messages pm
                   WHERE pm.id = d.thread_id
                     AND pm.channel_id = d.channel_id
                     AND pm.parent_id IS NULL
                     AND pm.deleted_at IS NULL
                     AND pm.seq > cm.cleared_before_seq
               )
           )
         ORDER BY d.updated_at DESC
         LIMIT 200"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(uid)
        .fetch_all(p)
        .await?;
    Ok(rows
        .into_iter()
        .map(|r| DraftDto {
            channel_id: r.get(0),
            thread_id: r.get(1),
            text: r.get(2),
            updated_at: r.get(4),
            channel_name: r.get(5),
            mentions: row_mentions(&r),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::DraftRequest;

    fn mention(start: usize, end: usize, user_id: &str, display_name: &str) -> DraftMentionDto {
        DraftMentionDto {
            start: Utf16Offset(start as u32),
            end: Utf16Offset(end as u32),
            user_id: user_id.to_string(),
            display_name: display_name.to_string(),
        }
    }

    #[test]
    fn sanitize_draft_mentions_rejects_out_of_bounds_and_surrogate_splits() {
        let text = "🚀 @all"; // '🚀' is UTF-16 units 0..2, space is 2, "@all" is 3..7
        let valid = mention(3, 7, "u1", "all");
        let split_surrogate_start = mention(1, 7, "u2", "all");
        let split_surrogate_end = mention(0, 1, "u3", "x");
        let past_end = mention(3, 9, "u4", "all");
        let res = sanitize_draft_mentions_for_text(
            &[
                valid.clone(),
                split_surrogate_start,
                split_surrogate_end,
                past_end,
            ],
            text,
        );
        assert_eq!(res, vec![valid]);
    }

    #[test]
    fn draft_request_distinguishes_omitted_and_explicit_empty_mentions() {
        let legacy: DraftRequest = serde_json::from_str(r#"{"text":"@all hi"}"#).unwrap();
        assert!(legacy.mentions.is_none());

        let explicit_empty: DraftRequest =
            serde_json::from_str(r#"{"text":"@all hi","mentions":[]}"#).unwrap();
        assert_eq!(explicit_empty.mentions, Some(Vec::new()));

        let explicit_non_empty: DraftRequest = serde_json::from_str(
            r#"{"text":"@all hi","mentions":[{"start":0,"end":4,"user_id":"u-all","display_name":"all"}]}"#,
        )
        .unwrap();
        assert_eq!(
            explicit_non_empty.mentions,
            Some(vec![mention(0, 4, "u-all", "all")])
        );
    }

    #[test]
    fn legacy_reconcile_preserves_and_shifts_mentions_across_edits() {
        let m = vec![mention(12, 16, "u-all", "all")];
        // Pure append after Markdown + mention.
        assert_eq!(
            reconcile_legacy_draft_mentions("**Release** @all", &m, "**Release** @all please"),
            m
        );
        // Edit before mention (prefix shrinks).
        assert_eq!(
            reconcile_legacy_draft_mentions("**Release** @all", &m, "**v2** @all"),
            vec![mention(7, 11, "u-all", "all")]
        );
        // Debounced edits on BOTH sides of mention.
        assert_eq!(
            reconcile_legacy_draft_mentions("**Release** @all", &m, "Hi **v2** @all please"),
            vec![mention(10, 14, "u-all", "all")]
        );
        // Distinct targets for duplicate `@all` survive debounced edits on both sides.
        let both = vec![
            mention(6, 10, "u-all", "all"),
            mention(15, 19, "__all__", "all"),
        ];
        assert_eq!(
            reconcile_legacy_draft_mentions("Hello @all and @all", &both, "Hi @all and @all!"),
            vec![
                mention(3, 7, "u-all", "all"),
                mention(12, 16, "__all__", "all"),
            ]
        );
        // Deleting the second `@all` keeps the first personal mention.
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all and @all",
                &[
                    mention(0, 4, "u-all", "all"),
                    mention(9, 13, "__all__", "all")
                ],
                "@all"
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        // Deleting the leading broadcast sentence keeps the remaining personal `@all`
        // (even though both sentences share the identical `@all ` prefix).
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all please check\n@all review this",
                &[
                    mention(0, 4, "__all__", "all"),
                    mention(18, 22, "u-all", "all"),
                ],
                "@all review this",
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        // Same P1 scenario when legacy client ALSO appends text at the end.
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all first.\n@all second",
                &[
                    mention(0, 4, "__all__", "all"),
                    mention(12, 16, "u-all", "all"),
                ],
                "@all second now",
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        // Single-line Chinese sentences with shared `@all ` prefix.
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all 通知大家。@all 单独确认",
                &[
                    mention(0, 4, "__all__", "all"),
                    mention(10, 14, "u-all", "all"),
                ],
                "@all 单独确认",
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all 通知大家。@all 单独确认",
                &[
                    mention(0, 4, "__all__", "all"),
                    mention(10, 14, "u-all", "all"),
                ],
                "@all 通知大家",
            ),
            vec![mention(0, 4, "__all__", "all")]
        );
        // Same-prefix multiline where trailing line ends right at `@all`.
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "Hi @all, please check\nHi @all",
                &[
                    mention(3, 7, "__all__", "all"),
                    mention(25, 29, "u-all", "all"),
                ],
                "Hi @all",
            ),
            vec![mention(3, 7, "u-all", "all")]
        );
        // Prepending a new broadcast `@all` sentence shifts the existing personal `@all`.
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all review this",
                &[mention(0, 4, "u-all", "all")],
                "@all notice\n@all review this",
            ),
            vec![mention(12, 16, "u-all", "all")]
        );
        // Deleting the tracked personal `@all` must not transfer it onto an untracked `@all`.
        assert!(
            reconcile_legacy_draft_mentions(
                "@all notice\n@all personal",
                &[mention(12, 16, "u-all", "all")],
                "@all notice",
            )
            .is_empty()
        );
        // Deleting a leading broadcast sentence that has an addressing colon right after `@all`
        // still compares the sentence body past `:` and preserves the remaining personal target.
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all: Broadcast update. @all: Review privately",
                &[
                    mention(0, 4, "__all__", "all"),
                    mention(24, 28, "u-all", "all"),
                ],
                "@all: Review privately",
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all：群发通知。@all：私下确认",
                &[
                    mention(0, 4, "__all__", "all"),
                    mention(10, 14, "u-all", "all"),
                ],
                "@all：私下确认",
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        // Code blocks, inline code, and links containing `@all` must NEVER hijack
        // a personal `@all` target in visible body text.
        let code_example_new = "```\n@all review this\n```\n@all review this asap";
        let expected_body_start = code_example_new.rfind("@all").unwrap();
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all review this",
                &[mention(0, 4, "u-all", "all")],
                code_example_new,
            ),
            vec![mention(
                expected_body_start,
                expected_body_start + 4,
                "u-all",
                "all"
            )]
        );
        let inline_code_new = "`@all review this` and @all review this asap";
        let expected_inline_start = inline_code_new.rfind("@all").unwrap();
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all review this",
                &[mention(0, 4, "u-all", "all")],
                inline_code_new,
            ),
            vec![mention(
                expected_inline_start,
                expected_inline_start + 4,
                "u-all",
                "all"
            )]
        );
        // Many repeated visible examples exceeding the full DP budget must still
        // preserve the tracked body mention via the tracked-subset fallback.
        let repeated_prefix = "@all example\n".repeat(200);
        let large_old = format!("{repeated_prefix}@all review privately");
        let old_body_start = large_old.rfind("@all").unwrap();
        let large_new = format!("{repeated_prefix}@all review privately now");
        let new_body_start = large_new.rfind("@all").unwrap();
        assert_eq!(
            reconcile_legacy_draft_mentions(
                &large_old,
                &[mention(old_body_start, old_body_start + 4, "u-all", "all")],
                &large_new,
            ),
            vec![mention(new_body_start, new_body_start + 4, "u-all", "all")]
        );
        // P1 regression: multi-sentence paragraphs sharing an identical opening
        // sentence (`@all: Quick note.`) must compare past the first period.
        let shared_sentence_old =
            "@all: Quick note. Broadcast update.\n\n@all: Quick note. Review privately.";
        let shared_second_start = shared_sentence_old.rfind("@all").unwrap();
        assert_eq!(
            reconcile_legacy_draft_mentions(
                shared_sentence_old,
                &[
                    mention(0, 4, "__all__", "all"),
                    mention(shared_second_start, shared_second_start + 4, "u-all", "all"),
                ],
                "@all: Quick note. Review privately.",
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        // Same-line multi-sentence shared opening (`@all: Quick note. ...`).
        let shared_inline_old =
            "@all: Quick note. Broadcast update. @all: Quick note. Review privately.";
        let shared_inline_second = shared_inline_old.rfind("@all").unwrap();
        assert_eq!(
            reconcile_legacy_draft_mentions(
                shared_inline_old,
                &[
                    mention(0, 4, "__all__", "all"),
                    mention(
                        shared_inline_second,
                        shared_inline_second + 4,
                        "u-all",
                        "all"
                    ),
                ],
                "@all: Quick note. Review privately.",
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        // Symmetric shared text BEFORE `@all` separated by a period, and long
        // unrelated footer line must not hijack a deleted broadcast onto a personal line.
        let left_shared_old =
            "Broadcast update. Quick note: @all\n\nReview privately. Quick note: @all";
        let left_first = left_shared_old.find("@all").unwrap();
        let left_second = left_shared_old.rfind("@all").unwrap();
        let left_new = "Review privately. Quick note: @all";
        let left_new_pos = left_new.find("@all").unwrap();
        assert_eq!(
            reconcile_legacy_draft_mentions(
                left_shared_old,
                &[
                    mention(left_first, left_first + 4, "__all__", "all"),
                    mention(left_second, left_second + 4, "u-all", "all"),
                ],
                left_new,
            ),
            vec![mention(left_new_pos, left_new_pos + 4, "u-all", "all")]
        );
        let footer_old = "Private note: @all\nBroadcast note: @all\nFooter that is very long and unrelated to either mention line.";
        let footer_first = footer_old.find("@all").unwrap();
        let footer_second = footer_old.rfind("@all").unwrap();
        let footer_new =
            "Private note: @all\nFooter that is very long and unrelated to either mention line.";
        assert_eq!(
            reconcile_legacy_draft_mentions(
                footer_old,
                &[
                    mention(footer_first, footer_first + 4, "u-all", "all"),
                    mention(footer_second, footer_second + 4, "__all__", "all"),
                ],
                footer_new,
            ),
            vec![mention(footer_first, footer_first + 4, "u-all", "all")]
        );

        // P1 regression: 160 lines of `@all hands` + deleted broadcast `@all` +
        // surviving personal `@all` must NOT transfer the deleted broadcast onto
        // any surviving `@all hands` line.
        let hands_160 = "@all hands\n".repeat(160);
        let hands_160_old = format!("{hands_160}@all broadcast\n@all review privately");
        let bcast_160_start = hands_160.len();
        let pers_160_start = hands_160_old.rfind("@all").unwrap();
        let hands_160_new = format!("{hands_160}@all review privately");
        let pers_160_new_start = hands_160_new.rfind("@all").unwrap();
        assert_eq!(
            reconcile_legacy_draft_mentions(
                &hands_160_old,
                &[
                    mention(bcast_160_start, bcast_160_start + 4, "__all__", "all"),
                    mention(pers_160_start, pers_160_start + 4, "u-all", "all"),
                ],
                &hands_160_new,
            ),
            vec![mention(
                pers_160_new_start,
                pers_160_new_start + 4,
                "u-all",
                "all"
            )]
        );
        // Deleting the ONLY tracked broadcast line alongside 160 untracked `@all hands`
        // lines must drop the broadcast completely (empty mentions).
        let hands_160_bcast_only_old = format!("{hands_160}@all broadcast");
        assert!(
            reconcile_legacy_draft_mentions(
                &hands_160_bcast_only_old,
                &[mention(
                    bcast_160_start,
                    bcast_160_start + 4,
                    "__all__",
                    "all"
                )],
                hands_160.trim_end(),
            )
            .is_empty()
        );
        // Oversized draft (> 700,000 occurrence pairs: 1,000 x 1,000) exercises
        // `prune_identical_untracked_lines` and still drops deleted broadcast cleanly.
        let hands_1000 = "@all hands\n".repeat(1000);
        let hands_1000_old = format!("{hands_1000}@all broadcast\n@all review privately");
        let bcast_1000_start = hands_1000.len();
        let pers_1000_start = hands_1000_old.rfind("@all").unwrap();
        let hands_1000_new = format!("{hands_1000}@all review privately");
        let pers_1000_new_start = hands_1000_new.rfind("@all").unwrap();
        assert_eq!(
            reconcile_legacy_draft_mentions(
                &hands_1000_old,
                &[
                    mention(bcast_1000_start, bcast_1000_start + 4, "__all__", "all"),
                    mention(pers_1000_start, pers_1000_start + 4, "u-all", "all"),
                ],
                &hands_1000_new,
            ),
            vec![mention(
                pers_1000_new_start,
                pers_1000_new_start + 4,
                "u-all",
                "all"
            )]
        );
        // P1 regression: legacy client deletes broadcast `@all announce launch` and
        // appends an unrelated `@all hands are needed` line. Zero-word contradicting
        // pairs must NOT force the deleted `__all__` onto `@all hands are needed`.
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all announce launch\n@all review privately",
                &[
                    mention(0, 4, "__all__", "all"),
                    mention(21, 25, "u-all", "all"),
                ],
                "@all review privately\n@all hands are needed",
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        // Same scenario when broadcast was second (`@all review privately\n@all announce launch`).
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all review privately\n@all announce launch",
                &[
                    mention(0, 4, "u-all", "all"),
                    mention(22, 26, "__all__", "all"),
                ],
                "@all review privately\n@all hands are needed",
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        // Same scenario with addressing colons (`@all: ...`).
        assert_eq!(
            reconcile_legacy_draft_mentions(
                "@all: announce launch\n@all: review privately",
                &[
                    mention(0, 4, "__all__", "all"),
                    mention(22, 26, "u-all", "all"),
                ],
                "@all: review privately\n@all: hands are needed",
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        // Shared opening sentence (`@all: Quick note.`) with deleted broadcast + new line:
        // exact surviving match must outweigh two conflicting partial matches.
        let shared_added_old =
            "@all: Quick note. Broadcast update.\n@all: Quick note. Review privately.";
        let shared_added_second = shared_added_old.rfind("@all").unwrap();
        assert_eq!(
            reconcile_legacy_draft_mentions(
                shared_added_old,
                &[
                    mention(0, 4, "__all__", "all"),
                    mention(shared_added_second, shared_added_second + 4, "u-all", "all"),
                ],
                "@all: Quick note. Review privately.\n@all: Quick note. Hands are needed.",
            ),
            vec![mention(0, 4, "u-all", "all")]
        );
        // Single deleted broadcast replaced by an unrelated `@all hands` sentence drops `__all__`.
        assert!(
            reconcile_legacy_draft_mentions(
                "@all announce launch",
                &[mention(0, 4, "__all__", "all")],
                "@all hands are needed",
            )
            .is_empty()
        );
        // Breaking mention boundaries invalidates the mention.
        assert!(
            reconcile_legacy_draft_mentions("@all", &[mention(0, 4, "u-all", "all")], "@all_team")
                .is_empty()
        );
        assert!(
            reconcile_legacy_draft_mentions("@all", &[mention(0, 4, "u-all", "all")], "foo@all")
                .is_empty()
        );
    }

    #[test]
    fn reconcile_legacy_draft_mentions_is_linear_on_pathological_whitespace_gaps() {
        // M49 regression: 100k whitespace gap against 33,333 candidate mentions must stay bounded.
        let old_t = format!("@a{}", " ".repeat(99_998));
        let new_t = "@a ".repeat(33_333);
        let started = std::time::Instant::now();
        let _ = reconcile_legacy_draft_mentions(&old_t, &[mention(0, 2, "u-1", "a")], &new_t);
        assert!(
            started.elapsed() < std::time::Duration::from_millis(500),
            "M49 regression: reconciliation took {:?}",
            started.elapsed()
        );
    }
}
