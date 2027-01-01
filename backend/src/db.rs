use crate::auth::{IssuedSession, SessionMetadata, hash_password};
use crate::dynamic_config::{PlansDomainConfig, normalize_default_channel_name};
use crate::error::{ApiError, ApiResult};
use crate::models::{
    ChannelDirectoryItemDto, ChannelDto, ChannelLastMessagePreviewDto,
    ChannelNotificationPreferenceDto, ChannelParticipantDto, ReadReceiptDto, UserDto, WorkspaceDto,
};
use chrono::{DateTime, Duration, Utc};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{Executor, PgPool, Postgres, Row, Transaction};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

pub const NOTIFY_LEVELS: [&str; 4] = ["inherit", "all", "mentions", "none"];
pub fn valid_notify_level(level: &str) -> bool {
    NOTIFY_LEVELS.contains(&level)
}

macro_rules! db_structs {
    ($($(#[$m:meta])* $vis:vis struct $name:ident { $($fvis:vis $f:ident : $ty:ty),* $(,)? })*) => {
        $($(#[$m])* $vis struct $name { $($fvis $f: $ty,)* })*
    };
}

db_structs! {
    pub struct UserWithPassword { pub user: UserDto, pub password_hash: String, pub token_version: i32, pub deactivated: bool }
    pub struct ChannelBrief { pub id: Uuid, pub workspace_id: Uuid, pub created_by: Uuid, pub name: String, pub kind: String }
    #[derive(Debug, Clone)]
    pub struct RemovedWorkspaceMemberOutcome { pub removed_channels: Vec<Uuid>, pub updated_user: Option<UserDto> }
    pub struct UserChangePasswordState { pub token_version: i32, pub password_hash: String, pub email_verified: bool, pub email_lower: String, pub email_version: i32 }
    pub(crate) struct ActiveUserAuthState {
        pub email: String, pub email_lower: String, pub display_name: String, pub avatar_file_id: Option<Uuid>,
        pub title: Option<String>, pub profile_version: i64, pub email_version: i32, pub token_version: i32,
        pub password_hash: String, pub email_verified: bool, pub email_reset_blocked: bool,
        pub recovery_email_lower: Option<String>, pub default_workspace_pending: bool,
        pub auth_revoked_at: Option<DateTime<Utc>>,
    }
    pub struct UserEmailStatus {
        pub email: String, pub email_lower: String, pub email_verified: bool,
        pub email_reset_blocked: bool, pub recovery_email_lower: Option<String>,
    }
    struct LockedWorkspaceRole { name: String, deactivated: bool }
}

impl ActiveUserAuthState {
    pub(crate) fn is_approved_recovery_email(&self) -> bool {
        self.recovery_email_lower.as_deref() == Some(self.email_lower.as_str())
    }
}

impl UserEmailStatus {
    pub fn is_verification_blocked(&self) -> bool {
        self.email_reset_blocked
            && self.recovery_email_lower.as_deref() != Some(self.email_lower.as_str())
    }
}

macro_rules! q_exec { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query($sql)$(.bind($a))*.execute($ex).await }; }
macro_rules! q_one  { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query($sql)$(.bind($a))*.fetch_one($ex).await }; }
macro_rules! q_opt  { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query($sql)$(.bind($a))*.fetch_optional($ex).await }; }
macro_rules! q_all  { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query($sql)$(.bind($a))*.fetch_all($ex).await }; }
macro_rules! sc_one { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query_scalar($sql)$(.bind($a))*.fetch_one($ex).await }; }
macro_rules! sc_opt { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query_scalar($sql)$(.bind($a))*.fetch_optional($ex).await }; }
macro_rules! sc_all { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query_scalar($sql)$(.bind($a))*.fetch_all($ex).await }; }

macro_rules! mk {
    (=> $($ty:ident)::+ { $($f:ident $(: $v:expr)?),* $(,)? }) => { $($ty)::+ { $($f $(: $v)?,)* } };
}
macro_rules! row_tuple {
    ($r:expr => $($col:literal $(: $ty:ty)?),+ $(,)?) => { ( $($r.get$(::<$ty, _>)?($col)),+ ) };
}
macro_rules! from_row {
    ($r:expr => $ty:ident { $($f:ident $(: $col:literal)?),* $(,)? $(; $($extra_f:ident = $extra_v:expr),* $(,)?)? }) => {
        $ty {
            $($f: from_row!(@get $r, $f $(, $col)?),)*
            $($($extra_f: $extra_v,)*)?
        }
    };
    (@get $r:expr, $f:ident) => { $r.get(stringify!($f)) };
    (@get $r:expr, $f:ident, $col:literal) => { $r.get($col) };
}
macro_rules! bad_if {
    ($($cond:expr => ($code:expr, $msg:expr));+ $(;)?) => {
        $(if $cond { return Err(ApiError::bad_request($code, $msg)); })+
    };
}
macro_rules! async_fns {
    ($($(#[$m:meta])* $vis:vis fn $name:ident $(<$lt:lifetime>)? ($($arg:ident : $ty:ty),* $(,)?) -> $ret:ty => $body:expr;)*) => {
        $($(#[$m])* $vis async fn $name $(<$lt>)? ($($arg: $ty),*) -> $ret { $body.await })*
    };
}

fn map_constraint_conflict(
    err: sqlx::Error,
    constraint: &str,
    code: &'static str,
    msg: &'static str,
) -> ApiError {
    if let sqlx::Error::Database(ref db_err) = err
        && db_err.constraint() == Some(constraint)
    {
        return ApiError::conflict(code, msg);
    }
    ApiError::Internal(err.into())
}

fn user_dto(r: &PgRow) -> UserDto {
    from_row! { r => UserDto { id, email, display_name, email_verified, avatar_file_id, title, profile_version } }
}

fn workspace_dto(r: &PgRow) -> WorkspaceDto {
    from_row! { r => WorkspaceDto { id, name, slug, version } }
}

const USER_COLS: &str =
    "id, email, display_name, email_verified, avatar_file_id, title, profile_version";
const ACTIVE_CHAN_MEMBER_FROM: &str = "FROM channel_members cm JOIN channels c ON c.id = cm.channel_id JOIN workspaces w ON w.id = c.workspace_id JOIN memberships m ON m.workspace_id = c.workspace_id AND m.user_id = cm.user_id";
const LEGACY_GITHUB_ONLY_COND: &str = "u.password_hash = '!oauth' AND EXISTS (SELECT 1 FROM oauth_identities oi WHERE oi.user_id = u.id AND oi.provider = 'github') AND NOT EXISTS (SELECT 1 FROM oauth_identities oi WHERE oi.user_id = u.id AND oi.provider = 'google')";

pub async fn find_user_by_email(pool: &PgPool, email: &str) -> ApiResult<Option<UserWithPassword>> {
    let row = q_opt! { pool, "SELECT id, email, display_name, password_hash, email_verified, token_version, avatar_file_id, title, profile_version, deactivated_at FROM users WHERE lower(email) = lower($1)", email }?;
    Ok(row.map(|r| mk! { => UserWithPassword {
        user: user_dto(&r), password_hash: r.get("password_hash"), token_version: r.get("token_version"),
        deactivated: r.get::<Option<DateTime<Utc>>, _>("deactivated_at").is_some(),
    } }))
}

fn normalize_text(
    raw: &str,
    collapse_ws: bool,
    max_len: usize,
    invalid: Option<(&'static str, &'static str)>,
    empty: Option<(&'static str, &'static str)>,
    len_err: (&'static str, &'static str),
) -> ApiResult<Option<String>> {
    if let Some((c, m)) = invalid
        && raw
            .chars()
            .any(|ch| ch.is_control() && (!collapse_ws || !ch.is_whitespace()))
    {
        return Err(ApiError::bad_request(c, m));
    }
    let out = if collapse_ws {
        raw.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        raw.trim().to_string()
    };
    if out.is_empty() {
        return empty.map_or(Ok(None), |(c, m)| Err(ApiError::bad_request(c, m)));
    }
    bad_if! { out.chars().count() > max_len => (len_err.0, len_err.1); }
    Ok(Some(out))
}

macro_rules! norm_fns {
    ($(pub fn $fn:ident($raw:ident) -> $ret:ty => $body:expr;)*) => {
        $(pub fn $fn($raw: &str) -> $ret { $body })*
    };
}
norm_fns! {
    pub fn normalize_display_name(raw) -> ApiResult<String> => Ok(normalize_text(raw, false, 40, Some(("display_name_invalid", "显示名不能包含控制字符或换行")), Some(("display_name_empty", "显示名不能为空")), ("display_name_length", "显示名不能超过 40 个字符"))?.unwrap());
    pub fn normalize_title(raw) -> ApiResult<Option<String>> => normalize_text(raw, true, 32, Some(("title_invalid", "职位头衔包含无效字符")), None, ("title_length", "职位头衔不能超过 32 个字符"));
    pub fn normalize_workspace_name(raw) -> ApiResult<String> => Ok(normalize_text(raw, true, 60, Some(("workspace_name_invalid", "工作区名称包含无效字符")), Some(("workspace_name_empty", "工作区名称不能为空")), ("workspace_name_length", "工作区名称不能超过 60 个字符"))?.unwrap());
}

pub async fn rename_workspace(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    raw_name: Option<&str>,
    ip: Option<String>,
) -> ApiResult<(WorkspaceDto, Option<String>)> {
    let mut tx = pool.begin().await?;
    let ws = q_opt! { &mut *tx, "SELECT id, name, slug, version, suspended_at IS NOT NULL AS suspended FROM workspaces WHERE id = $1 FOR NO KEY UPDATE", workspace_id }?.ok_or(ApiError::Forbidden)?;
    if ws.get::<bool, _>("suspended") {
        return Err(ApiError::Forbidden);
    }
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let m = q_opt! { &mut *tx, "SELECT role, deactivated_at IS NOT NULL AS deactivated FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR NO KEY UPDATE", workspace_id, actor_id }?.ok_or(ApiError::Forbidden)?;
    let role: String = m.get("role");
    if m.get::<bool, _>("deactivated") || (role != "owner" && role != "admin") {
        return Err(ApiError::Forbidden);
    }
    let normalized = normalize_workspace_name(raw_name.ok_or_else(|| {
        ApiError::bad_request("workspace_update_empty", "没有可更新的工作区字段")
    })?)?;
    let (cur_name, slug, cur_ver) =
        row_tuple! { ws => "name": String, "slug": String, "version": i64 };
    if normalized == cur_name {
        tx.commit().await?;
        return Ok((
            mk! { => WorkspaceDto { id: workspace_id, name: cur_name, slug, version: cur_ver } },
            None,
        ));
    }
    let next_ver: i64 = sc_one! { &mut *tx, "UPDATE workspaces SET name = $2, version = version + 1 WHERE id = $1 RETURNING version", workspace_id, &normalized }?;
    let entry = mk! { => crate::audit::AuditEntry {
        workspace_id: Some(workspace_id), actor_id: Some(actor_id), action: "workspace.renamed",
        target_type: "workspace", target_id: workspace_id.to_string(),
        meta: json!({ "from": cur_name, "to": normalized }), ip,
    } };
    crate::audit::record_with_executor(&mut *tx, entry).await?;
    tx.commit().await?;
    Ok((
        mk! { => WorkspaceDto { id: workspace_id, name: normalized, slug, version: next_ver } },
        Some(cur_name),
    ))
}

pub async fn update_user_profile_with_max_avatar(
    pool: &PgPool,
    user_id: Uuid,
    display_name: Option<&str>,
    avatar_patch: Option<Option<Uuid>>,
    title_patch: Option<Option<&str>>,
    max_avatar_bytes: i64,
) -> ApiResult<UserDto> {
    let normalized_name = display_name.map(normalize_display_name).transpose()?;
    let mut tx = pool.begin().await?;
    let (upd_av, av_val) = (avatar_patch.is_some(), avatar_patch.flatten());
    if let Some(fid) = av_val {
        crate::files::validate_avatar_file_with_max_in_tx(&mut tx, fid, user_id, max_avatar_bytes)
            .await?;
    }
    let prev_av: Option<Uuid> = if upd_av {
        sc_opt! { &mut *tx, "SELECT avatar_file_id FROM users WHERE id = $1 FOR UPDATE", user_id }?
            .ok_or(ApiError::Unauthorized)?
    } else {
        None
    };
    let sql = format!(
        "UPDATE users SET display_name = COALESCE($2, display_name), avatar_file_id = CASE WHEN $3 THEN $4 ELSE avatar_file_id END, title = CASE WHEN $5 THEN $6 ELSE title END, profile_version = profile_version + 1 WHERE id = $1 RETURNING {USER_COLS}"
    );
    let row = q_opt! { &mut *tx, sqlx::AssertSqlSafe(sql), user_id, normalized_name.as_deref(), upd_av, av_val, title_patch.is_some(), title_patch.flatten() }?.ok_or(ApiError::Unauthorized)?;
    let dto = user_dto(&row);
    if upd_av
        && let Some(old_id) = prev_av
        && Some(old_id) != dto.avatar_file_id
    {
        crate::files::reclaim_superseded_avatar_in_tx(&mut tx, old_id, user_id).await?;
    }
    tx.commit().await?;
    Ok(dto)
}

pub async fn workspaces_for_user<'e>(
    executor: impl Executor<'e, Database = Postgres>,
    user_id: Uuid,
) -> ApiResult<Vec<WorkspaceDto>> {
    let rows = q_all! { executor, "SELECT w.id, w.name, w.slug, w.version FROM workspaces w JOIN memberships m ON m.workspace_id = w.id WHERE m.user_id = $1 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL ORDER BY m.joined_at ASC", user_id }?;
    Ok(rows.iter().map(workspace_dto).collect())
}

fn compact_preview_text(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(120)
        .collect::<String>()
        .trim()
        .to_string()
}

fn channel_last_message_preview_from_row(row: &PgRow) -> Option<ChannelLastMessagePreviewDto> {
    let seq = row.get::<Option<i64>, _>("last_msg_seq")?;
    let count: i64 = row.get("last_msg_attachment_count");
    let mime = row
        .get::<String, _>("last_msg_first_mime")
        .to_ascii_lowercase();
    let attachment_kind = (count > 0).then(|| {
        if mime.starts_with("image/") {
            "image"
        } else if mime.starts_with("video/") {
            "video"
        } else {
            "file"
        }
        .to_string()
    });
    Some(mk! { => ChannelLastMessagePreviewDto {
        seq, sender_id: row.get("last_msg_sender_id"), sender_name: row.get("last_msg_sender_name"),
        text: compact_preview_text(&row.get::<String, _>("last_msg_text")), attachment_kind, attachment_count: count,
    } })
}

const CHANNEL_METRICS_COLS: &str = "c.id, c.workspace_id, c.name, c.topic, c.kind, c.created_by, wm.role AS viewer_role, c.last_seq, cm.last_read_seq, cm.cleared_before_seq,
    (c.kind = 'direct' AND (c.dm_key LIKE 'group:%' OR c.dm_key LIKE '%:%:%' OR (c.dm_key IS NULL AND (SELECT count(*) FROM channel_members dm_c WHERE dm_c.channel_id = c.id) >= 3))) AS is_group_dm,
    (SELECT count(*) FROM messages m WHERE m.channel_id = c.id AND m.seq > GREATEST(cm.last_read_seq, cm.cleared_before_seq) AND m.deleted_at IS NULL AND m.parent_id IS NULL AND NOT (m.body @> '{\"imported_silent\":true}'::jsonb) AND (m.sender_id <> $2 OR (m.body ? 'sender_name')) AND (wm.role <> 'guest' OR COALESCE((m.body ->> 'internal_only')::boolean, false) = false) AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = $2::text)) AS unread_count,
    (SELECT count(*) FROM mentions mn JOIN messages m_mn ON m_mn.id = mn.message_id LEFT JOIN thread_reads tr_mn ON tr_mn.user_id = $2 AND tr_mn.root_message_id = m_mn.parent_id WHERE m_mn.channel_id = c.id AND mn.user_id = $2 AND m_mn.seq > GREATEST(cm.last_read_seq, cm.cleared_before_seq, CASE WHEN m_mn.parent_id IS NOT NULL THEN COALESCE(tr_mn.last_read_seq, 0) ELSE 0 END) AND m_mn.deleted_at IS NULL AND NOT (m_mn.body @> '{\"imported_silent\":true}'::jsonb) AND (wm.role <> 'guest' OR COALESCE((m_mn.body ->> 'internal_only')::boolean, false) = false) AND (m_mn.body ->> 'only_visible_to_user_id' IS NULL OR m_mn.body ->> 'only_visible_to_user_id' = $2::text) AND (m_mn.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m_mn.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq AND (wm.role <> 'guest' OR COALESCE((pm.body ->> 'internal_only')::boolean, false) = false) AND (pm.body ->> 'only_visible_to_user_id' IS NULL OR pm.body ->> 'only_visible_to_user_id' = $2::text)))) AS unread_mention_count,
    (SELECT count(*) FROM pinned_messages pm JOIN messages m_pin ON m_pin.id = pm.message_id WHERE pm.channel_id = c.id AND m_pin.deleted_at IS NULL AND m_pin.seq > cm.cleared_before_seq AND (wm.role <> 'guest' OR COALESCE((m_pin.body ->> 'internal_only')::boolean, false) = false) AND (m_pin.body ->> 'only_visible_to_user_id' IS NULL OR m_pin.body ->> 'only_visible_to_user_id' = $2::text) AND (m_pin.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm_pin WHERE pm_pin.id = m_pin.parent_id AND pm_pin.deleted_at IS NULL AND pm_pin.seq > cm.cleared_before_seq AND (wm.role <> 'guest' OR COALESCE((pm_pin.body ->> 'internal_only')::boolean, false) = false) AND (pm_pin.body ->> 'only_visible_to_user_id' IS NULL OR pm_pin.body ->> 'only_visible_to_user_id' = $2::text)))) AS pinned_count,
    (SELECT max(m2.created_at) FROM messages m2 WHERE m2.channel_id = c.id AND m2.deleted_at IS NULL AND m2.seq > cm.cleared_before_seq AND (wm.role <> 'guest' OR COALESCE((m2.body ->> 'internal_only')::boolean, false) = false) AND (m2.body ->> 'only_visible_to_user_id' IS NULL OR m2.body ->> 'only_visible_to_user_id' = $2::text) AND (m2.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm2 WHERE pm2.id = m2.parent_id AND pm2.deleted_at IS NULL AND pm2.seq > cm.cleared_before_seq AND (wm.role <> 'guest' OR COALESCE((pm2.body ->> 'internal_only')::boolean, false) = false) AND (pm2.body ->> 'only_visible_to_user_id' IS NULL OR pm2.body ->> 'only_visible_to_user_id' = $2::text)))) AS last_message_at,
    lm.last_msg_seq, lm.last_msg_sender_id, COALESCE(lm.last_msg_sender_name, '') AS last_msg_sender_name,
    COALESCE(lm.last_msg_text, '') AS last_msg_text, COALESCE(lm.last_msg_attachment_count, 0) AS last_msg_attachment_count,
    COALESCE(lm.last_msg_first_mime, '') AS last_msg_first_mime";

const CHANNEL_LATERAL_JOIN: &str = "LEFT JOIN LATERAL (
    SELECT m_last.seq AS last_msg_seq,
           CASE WHEN m_last.body ? 'sender_name' THEN NULL ELSE m_last.sender_id END AS last_msg_sender_id,
           COALESCE(NULLIF(m_last.body->>'sender_name', ''), u_last.display_name, '') AS last_msg_sender_name,
           COALESCE(m_last.body->>'text', '') AS last_msg_text,
           CASE WHEN jsonb_typeof(m_last.body->'attachments') = 'array' THEN jsonb_array_length(m_last.body->'attachments')::bigint ELSE 0::bigint END AS last_msg_attachment_count,
           CASE WHEN jsonb_typeof(m_last.body->'attachments') = 'array' AND jsonb_array_length(m_last.body->'attachments') > 0 THEN COALESCE(m_last.body->'attachments'->0->>'mime', '') ELSE '' END AS last_msg_first_mime
    FROM messages m_last LEFT JOIN users u_last ON u_last.id = m_last.sender_id
    WHERE m_last.channel_id = c.id AND m_last.deleted_at IS NULL AND m_last.parent_id IS NULL AND m_last.seq > cm.cleared_before_seq AND (wm.role <> 'guest' OR COALESCE((m_last.body ->> 'internal_only')::boolean, false) = false) AND (m_last.body ->> 'only_visible_to_user_id' IS NULL OR m_last.body ->> 'only_visible_to_user_id' = $2::text) ORDER BY m_last.seq DESC LIMIT 1
) lm ON TRUE";

fn channel_dto_from_metrics_row(
    row: &PgRow,
    user_id: Uuid,
    default_channel_name: &str,
) -> ChannelDto {
    let (kind, name, created_by, role) = row_tuple! { row => "kind": String, "name": String, "created_by": Uuid, "viewer_role": String };
    let is_direct = kind == "direct";
    let (can_manage, is_default) = (
        !is_direct
            && role != "guest"
            && (role == "owner" || role == "admin" || created_by == user_id),
        !is_direct && is_default_channel_name(&name, default_channel_name),
    );
    from_row! { row => ChannelDto {
        id, workspace_id, topic, last_seq, last_read_seq, unread_count, unread_mention_count, pinned_count, last_message_at, cleared_before_seq, is_group_dm;
        name = name, kind = kind, created_by = (!is_direct).then_some(created_by),
        can_manage = can_manage, is_default = is_default,
        last_message_preview = channel_last_message_preview_from_row(row), participants = Vec::new(),
    } }
}

pub async fn channels_for_user_with_default(
    pool: &PgPool,
    workspace_id: Uuid,
    user_id: Uuid,
    default_channel_name: &str,
) -> ApiResult<Vec<ChannelDto>> {
    if workspace_role(pool, workspace_id, user_id).await?.is_none() {
        return Err(ApiError::Forbidden);
    }
    let sql = format!(
        "SELECT {CHANNEL_METRICS_COLS} FROM channels c JOIN channel_members cm ON cm.channel_id = c.id JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id {CHANNEL_LATERAL_JOIN} WHERE c.workspace_id = $1 AND cm.user_id = $2 AND cm.hidden_at IS NULL AND wm.deactivated_at IS NULL ORDER BY c.created_at ASC"
    );
    let mut channels: Vec<ChannelDto> =
        q_all! { pool, sqlx::AssertSqlSafe(sql), workspace_id, user_id }?
            .iter()
            .map(|r| channel_dto_from_metrics_row(r, user_id, default_channel_name))
            .collect();
    let participant_channel_ids: Vec<Uuid> = channels
        .iter()
        .filter(|ch| ch.kind == "direct" || ch.kind == "private")
        .map(|ch| ch.id)
        .collect();
    if !participant_channel_ids.is_empty() {
        let mut by_channel = channels_participants_batch(pool, &participant_channel_ids).await?;
        for ch in &mut channels {
            if let Some(parts) = by_channel.remove(&ch.id) {
                ch.participants = parts;
            }
        }
    }
    Ok(channels)
}

async fn channels_participants_batch(
    pool: &PgPool,
    channel_ids: &[Uuid],
) -> ApiResult<HashMap<Uuid, Vec<ChannelParticipantDto>>> {
    let rows = q_all! {
        pool,
        "SELECT cm.channel_id, u.id, u.display_name, u.avatar_file_id, u.title, u.profile_version,
                (SELECT up.data->'status' FROM user_preferences up WHERE up.user_id = u.id) AS status
         FROM channel_members cm
         JOIN users u ON u.id = cm.user_id
         WHERE cm.channel_id = ANY($1)
         ORDER BY cm.channel_id ASC, u.display_name ASC, u.id ASC",
        channel_ids
    }?;
    let mut map: HashMap<Uuid, Vec<ChannelParticipantDto>> =
        HashMap::with_capacity(channel_ids.len());
    for r in rows {
        let cid: Uuid = r.get("channel_id");
        let dto = from_row! { r => ChannelParticipantDto { id, display_name, avatar_file_id, title, status, profile_version; online = false } };
        map.entry(cid).or_default().push(dto);
    }
    Ok(map)
}

pub(crate) fn channel_display_name_sql(channel_alias: &str, viewer_param: &str) -> String {
    format!(
        "CASE WHEN {channel_alias}.kind <> 'direct' THEN {channel_alias}.name
              WHEN ({channel_alias}.dm_key LIKE 'group:%' OR {channel_alias}.dm_key LIKE '%:%:%' OR ({channel_alias}.dm_key IS NULL AND (SELECT count(*) FROM channel_members dm_cnt WHERE dm_cnt.channel_id = {channel_alias}.id) >= 3))
                   AND NULLIF(btrim({channel_alias}.topic), '') IS NOT NULL THEN btrim({channel_alias}.topic)
              ELSE COALESCE(NULLIF((SELECT string_agg(dm_u.display_name, '、' ORDER BY dm_u.display_name ASC, dm_u.id ASC)
                   FROM channel_members dm_cm JOIN users dm_u ON dm_u.id = dm_cm.user_id
                   WHERE dm_cm.channel_id = {channel_alias}.id AND dm_cm.user_id <> {viewer_param} AND dm_u.display_name <> ''), ''), '私信') END"
    )
}

pub async fn channel_participants(
    pool: &PgPool,
    channel_id: Uuid,
) -> ApiResult<Vec<ChannelParticipantDto>> {
    let rows = q_all! { pool, "SELECT u.id, u.display_name, u.avatar_file_id, u.title, u.profile_version, (SELECT up.data->'status' FROM user_preferences up WHERE up.user_id = u.id) AS status FROM channel_members cm JOIN users u ON u.id = cm.user_id WHERE cm.channel_id = $1 ORDER BY u.display_name ASC, u.id ASC", channel_id }?;
    Ok(rows.into_iter().map(|r| from_row! { r => ChannelParticipantDto { id, display_name, avatar_file_id, title, status, profile_version; online = false } }).collect())
}

fn is_default_channel_name(channel_name: &str, default_channel_name: &str) -> bool {
    let eff = normalize_default_channel_name(default_channel_name);
    channel_name.eq_ignore_ascii_case("general") || channel_name.eq_ignore_ascii_case(&eff)
}

pub async fn update_channel_row_with_default(
    pool: &PgPool,
    channel_id: Uuid,
    actor_id: Uuid,
    name: Option<&str>,
    topic: Option<&str>,
    kind: Option<&str>,
    default_channel_name: &str,
) -> ApiResult<Vec<Uuid>> {
    let brief = channel_brief(pool, channel_id).await?;
    bad_if! { brief.kind == "direct" => ("direct_channel_immutable", "私信频道不可修改"); }
    let mut tx = pool.begin().await?;
    lock_channel_manager(&mut tx, &brief, actor_id, None).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, brief.workspace_id).await?;
    let (cur_name, cur_kind) = lock_channel_name_and_kind(&mut tx, channel_id).await?;
    bad_if! { cur_kind == "direct" => ("direct_channel_immutable", "私信频道不可修改"); }
    if is_default_channel_name(&cur_name, default_channel_name) {
        bad_if! {
            name.is_some_and(|n| !n.eq_ignore_ascii_case(&cur_name)) => ("cannot_rename_general", "默认频道不可重命名");
            kind.is_some_and(|k| k != "public") => ("cannot_make_general_private", "默认频道必须保持公开");
        }
    }
    let updated = q_exec! { &mut *tx, "UPDATE channels SET name = COALESCE($2, name), topic = COALESCE($3, topic), kind = COALESCE($4, kind) WHERE id = $1 AND kind <> 'direct'", channel_id, name, topic, kind }
        .map_err(|e| map_constraint_conflict(e, "channels_workspace_id_name_key", "channel_name_taken", "这个频道名已经存在"))?;
    if updated.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    let members = sc_all! { &mut *tx, "SELECT user_id FROM channel_members WHERE channel_id = $1", channel_id }?;
    tx.commit().await?;
    Ok(members)
}

pub async fn delete_channel_row_with_default(
    pool: &PgPool,
    channel_id: Uuid,
    actor_id: Uuid,
    default_channel_name: &str,
) -> ApiResult<Vec<Uuid>> {
    let brief = channel_brief(pool, channel_id).await?;
    bad_if! { brief.kind == "direct" => ("direct_channel_immutable", "私信频道不可删除"); }
    let mut tx = pool.begin().await?;
    // Acquire `workspaces FOR UPDATE` first (matching `remove_channel_member`) so concurrent
    // joins/adds cannot insert new `channel_members` rows mid-delete, then lock all existing
    // `channel_members` rows in deterministic `user_id` order BEFORE `channels` so lock order
    // (`workspaces -> memberships -> channel_members -> channels`) cannot AB-BA deadlock with
    // `create_message_detailed` or `leave_channel_detailed_with_default`.
    if sc_opt! { &mut *tx, "SELECT suspended_at IS NOT NULL FROM workspaces WHERE id = $1 FOR UPDATE", brief.workspace_id }?.unwrap_or(true) {
        return Err(ApiError::Forbidden);
    }
    lock_channel_manager(&mut tx, &brief, actor_id, None).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, brief.workspace_id).await?;
    let former: Vec<Uuid> = sc_all! { &mut *tx, "SELECT user_id FROM channel_members WHERE channel_id = $1 ORDER BY user_id ASC FOR UPDATE", channel_id }?;
    let (cur_name, cur_kind) = lock_channel_name_and_kind(&mut tx, channel_id).await?;
    bad_if! {
        cur_kind == "direct" => ("direct_channel_immutable", "私信频道不可删除");
        is_default_channel_name(&cur_name, default_channel_name) => ("cannot_delete_general", "默认频道不可删除");
    }
    let candidate_file_ids: Vec<Uuid> = sc_all! {
        &mut *tx,
        "SELECT DISTINCT (att->>'file_id')::uuid
         FROM messages m,
              LATERAL jsonb_array_elements(COALESCE(m.body->'attachments', '[]'::jsonb)) AS att
         WHERE m.channel_id = $1
           AND jsonb_typeof(m.body->'attachments') = 'array'
           AND (att->>'file_id') ~* '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'",
        channel_id
    }?;
    q_exec! { &mut *tx, "DELETE FROM channels WHERE id = $1", channel_id }?;
    crate::files::reclaim_unreferenced_attachment_files_in_tx(
        &mut tx,
        Some(brief.workspace_id),
        &candidate_file_ids,
    )
    .await?;
    tx.commit().await?;
    Ok(former)
}

async fn lock_workspace_roles_with_mode(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    actor_id: Uuid,
    target_user_id: Uuid,
    for_update: bool,
) -> ApiResult<HashMap<Uuid, LockedWorkspaceRole>> {
    let ws_sql = if for_update {
        "SELECT suspended_at IS NOT NULL FROM workspaces WHERE id = $1 FOR UPDATE"
    } else {
        "SELECT suspended_at IS NOT NULL FROM workspaces WHERE id = $1 FOR KEY SHARE"
    };
    if sc_opt! { &mut **tx, ws_sql, workspace_id }?.unwrap_or(true) {
        return Err(ApiError::Forbidden);
    }
    let rows = q_all! { &mut **tx, "SELECT user_id, role, deactivated_at IS NOT NULL AS deactivated FROM memberships WHERE workspace_id = $1 AND user_id = ANY($2) ORDER BY user_id FOR NO KEY UPDATE", workspace_id, [actor_id, target_user_id].as_slice() }?;
    Ok(rows
        .into_iter()
        .map(|r| {
            (
                r.get("user_id"),
                from_row! { r => LockedWorkspaceRole { name: "role", deactivated } },
            )
        })
        .collect())
}

fn workspace_manager_role(
    roles: &HashMap<Uuid, LockedWorkspaceRole>,
    actor_id: Uuid,
) -> ApiResult<&str> {
    let r = roles.get(&actor_id).ok_or(ApiError::Forbidden)?;
    if r.deactivated || (r.name != "owner" && r.name != "admin") {
        Err(ApiError::Forbidden)
    } else {
        Ok(&r.name)
    }
}

fn check_member_target_moderation(
    roles: &HashMap<Uuid, LockedWorkspaceRole>,
    actor_id: Uuid,
    target_user_id: Uuid,
    owner_msg: &'static str,
) -> ApiResult<()> {
    let actor_role = workspace_manager_role(roles, actor_id)?;
    let target_role = &roles.get(&target_user_id).ok_or(ApiError::NotFound)?.name;
    bad_if! { target_role == "owner" => ("owner_immutable", owner_msg); }
    if actor_id == target_user_id || (actor_role == "admin" && target_role != "member") {
        Err(ApiError::Forbidden)
    } else {
        Ok(())
    }
}

pub(crate) async fn enforce_workspace_seat_quota_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    plans: &PlansDomainConfig,
) -> ApiResult<()> {
    let q_row = q_opt! { &mut **tx, "SELECT plan_tier, lifecycle_status, seat_limit FROM workspace_quotas WHERE workspace_id = $1", workspace_id }?;
    let (raw_tier, ls, seat_ov) = match q_row {
        Some(r) => (
            r.get::<String, _>("plan_tier"),
            r.get::<String, _>("lifecycle_status"),
            r.get::<Option<i32>, _>("seat_limit"),
        ),
        None => ("free".into(), "active".into(), None),
    };
    let max_seats = crate::billing::effective_workspace_quota_limits(
        &raw_tier,
        &ls,
        plans,
        seat_ov,
        None,
        None,
        None,
        0,
        100,
        i64::MAX,
    )
    .seat_limit;
    if let Some(max_seats) = max_seats.filter(|&s| s > 0) {
        let active: i64 = sc_one! { &mut **tx, "SELECT count(*)::bigint FROM memberships WHERE workspace_id = $1 AND deactivated_at IS NULL", workspace_id }?;
        bad_if! { active >= i64::from(max_seats) => ("seat_limit_exceeded", format!("当前工作区活跃成员席位已达套餐上限（{max_seats} 人）")); }
    }
    Ok(())
}

pub async fn add_workspace_member_with_plans(
    pool: &PgPool,
    workspace_id: Uuid,
    target_user_id: Uuid,
    actor_id: Uuid,
    plans: &PlansDomainConfig,
) -> ApiResult<bool> {
    let mut tx = pool.begin().await?;
    let roles =
        lock_workspace_roles_for_seat_change(&mut tx, workspace_id, actor_id, target_user_id)
            .await?;
    workspace_manager_role(&roles, actor_id)?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if roles.contains_key(&target_user_id) {
        return Ok(false);
    }
    enforce_workspace_seat_quota_in_tx(&mut tx, workspace_id, plans).await?;
    let target_row: Option<(bool, String)> = sqlx::query_as(
        "SELECT deactivated_at IS NOT NULL, lower(email) FROM users WHERE id = $1 FOR NO KEY UPDATE",
    )
    .bind(target_user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let target_email_lower = match target_row {
        Some((false, email_l)) => email_l,
        Some((true, _)) => return Err(ApiError::Forbidden),
        None => return Err(ApiError::bad_request("user_not_found", "用户不存在")),
    };
    // Security (F-43df24a987): Never allow an external workspace manager to forcibly pull a
    // user bound by another workspace's `enforce_sso` policy into a second workspace (which
    // would break their enterprise SSO login via cross-workspace takeover protection).
    crate::sso::ensure_user_not_sso_enforced_outside_workspace_in_tx(
        &mut tx,
        target_user_id,
        &target_email_lower,
        workspace_id,
    )
    .await?;
    let ins = q_opt! { &mut *tx, "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member') ON CONFLICT DO NOTHING RETURNING 1", workspace_id, target_user_id }?;
    if ins.is_some() {
        q_exec! { &mut *tx, "DELETE FROM workspace_member_removals WHERE workspace_id = $1 AND user_id = $2", workspace_id, target_user_id }?;
    }
    tx.commit().await?;
    Ok(ins.is_some())
}

pub async fn remove_workspace_member_with_outcome(
    pool: &PgPool,
    workspace_id: Uuid,
    target_user_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<RemovedWorkspaceMemberOutcome> {
    let mut tx = pool.begin().await?;
    let roles =
        lock_workspace_roles_for_seat_change(&mut tx, workspace_id, actor_id, target_user_id)
            .await?;
    check_member_target_moderation(&roles, actor_id, target_user_id, "不能移除工作区所有者")?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    q_exec! { &mut *tx, "UPDATE workspace_invites SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL", workspace_id, target_user_id }?;
    q_exec! { &mut *tx, "UPDATE siem_audit_tokens SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL", workspace_id, target_user_id }?;
    q_exec! { &mut *tx, "UPDATE analytics_api_tokens SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL", workspace_id, target_user_id }?;
    let target_email_lower: Option<String> =
        sc_opt! { &mut *tx, "SELECT lower(email) FROM users WHERE id = $1", target_user_id }?;
    q_exec! {
        &mut *tx,
        "UPDATE guest_magic_links SET revoked_at = now()
         WHERE workspace_id = $1
           AND consumed_at IS NULL
           AND revoked_at IS NULL
           AND (created_by = $2 OR user_id = $2 OR ($3::text IS NOT NULL AND lower(email) = $3))",
        workspace_id,
        target_user_id,
        target_email_lower.as_deref()
    }?;
    q_exec! {
        &mut *tx,
        "UPDATE data_export_jobs
         SET status = 'canceled',
             error_message = COALESCE(error_message, 'membership_revoked'),
             completed_at = COALESCE(completed_at, now())
         WHERE scope = 'personal'
           AND requested_by = $1
           AND status IN ('queued', 'running', 'ready')
           AND $2 = ANY(source_workspace_ids)",
        target_user_id,
        workspace_id
    }?;
    q_exec! {
        &mut *tx,
        "UPDATE data_import_jobs
         SET status = 'canceled',
             error_message = COALESCE(error_message, 'membership_revoked'),
             completed_at = COALESCE(completed_at, now())
         WHERE workspace_id = $1
           AND requested_by = $2
           AND status IN ('queued', 'running')",
        workspace_id,
        target_user_id
    }?;
    let removed_channels: Vec<Uuid> = sc_all! {
        &mut *tx,
        "SELECT cm.channel_id FROM channel_members cm JOIN channels c ON c.id = cm.channel_id WHERE c.workspace_id = $1 AND cm.user_id = $2 ORDER BY cm.channel_id ASC FOR UPDATE OF cm",
        workspace_id,
        target_user_id
    }?;
    if !removed_channels.is_empty() {
        q_exec! { &mut *tx, "DELETE FROM channel_members WHERE user_id = $1 AND channel_id = ANY($2)", target_user_id, &removed_channels }?;
    }
    let prev_av: Option<Uuid> = sc_opt! { &mut *tx, "SELECT avatar_file_id FROM users WHERE id = $1 FOR UPDATE", target_user_id }?.flatten();
    let mut updated_user = None;
    if let Some(old_av) = prev_av
        && sc_opt! { &mut *tx, "SELECT 1 FROM files WHERE id = $1 AND workspace_id = $2", old_av, workspace_id }?.map(|_: i32| ()).is_some()
    {
        let r = q_one! { &mut *tx, sqlx::AssertSqlSafe(format!("UPDATE users SET avatar_file_id = NULL, profile_version = profile_version + 1 WHERE id = $1 RETURNING {USER_COLS}")), target_user_id }?;
        crate::files::reclaim_superseded_avatar_in_tx(&mut tx, old_av, target_user_id).await?;
        updated_user = Some(user_dto(&r));
    }
    crate::schedules::cancel_user_scheduled_messages_in_workspace_in_tx(
        &mut tx,
        workspace_id,
        target_user_id,
        "membership_revoked",
    )
    .await?;
    q_exec! { &mut *tx, "DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2", workspace_id, target_user_id }?;
    q_exec! { &mut *tx, "INSERT INTO workspace_member_removals (workspace_id, user_id, removed_at, removed_by) VALUES ($1, $2, now(), $3) ON CONFLICT (workspace_id, user_id) DO UPDATE SET removed_at = now(), removed_by = EXCLUDED.removed_by", workspace_id, target_user_id, actor_id }?;
    tx.commit().await?;
    Ok(mk! { => RemovedWorkspaceMemberOutcome { removed_channels, updated_user } })
}

pub async fn set_workspace_role(
    pool: &PgPool,
    workspace_id: Uuid,
    target_user_id: Uuid,
    actor_id: Uuid,
    role: &str,
) -> ApiResult<()> {
    bad_if! { role != "admin" && role != "member" => ("invalid_role", "角色不合法"); }
    let mut tx = pool.begin().await?;
    if q_opt! { &mut *tx, "SELECT 1 FROM workspaces WHERE id = $1 FOR UPDATE", workspace_id }?
        .is_none()
    {
        return Err(ApiError::Forbidden);
    }
    let roles = lock_workspace_roles(&mut tx, workspace_id, actor_id, target_user_id).await?;
    let actor_role = workspace_manager_role(&roles, actor_id)?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let target_role = &roles.get(&target_user_id).ok_or(ApiError::NotFound)?.name;
    bad_if! { target_user_id == actor_id => ("cannot_change_own_role", "不能修改自己的角色"); }
    if target_role == "guest" {
        return Err(ApiError::bad_request(
            "cannot_change_guest_role",
            "外部访客不能通过成员角色接口变更角色，请使用访客管理操作",
        ));
    }
    if actor_role == "admin" && target_role != "member" {
        return Err(ApiError::Forbidden);
    }
    if target_role == "owner" {
        if actor_role != "owner" {
            return Err(ApiError::Forbidden);
        }
        let owners: i64 = sc_one! { &mut *tx, "SELECT COUNT(*) FROM memberships WHERE workspace_id = $1 AND role = 'owner'", workspace_id }?;
        bad_if! { owners <= 1 => ("last_owner", "工作区必须保留至少一位所有者"); }
    }
    if target_role != role {
        q_exec! { &mut *tx, "UPDATE memberships SET role = $3, updated_at = now() WHERE workspace_id = $1 AND user_id = $2", workspace_id, target_user_id, role }?;
        if role == "member" {
            q_exec! { &mut *tx, "UPDATE workspace_invites SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL", workspace_id, target_user_id }?;
            q_exec! { &mut *tx, "UPDATE siem_audit_tokens SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL", workspace_id, target_user_id }?;
            q_exec! { &mut *tx, "UPDATE analytics_api_tokens SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL", workspace_id, target_user_id }?;
            q_exec! { &mut *tx, "UPDATE guest_magic_links SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 AND consumed_at IS NULL AND revoked_at IS NULL", workspace_id, target_user_id }?;
            q_exec! {
                &mut *tx,
                "UPDATE data_import_jobs
                 SET status = 'canceled',
                     error_message = COALESCE(error_message, 'role_demoted'),
                     completed_at = COALESCE(completed_at, now())
                 WHERE workspace_id = $1
                   AND requested_by = $2
                   AND status IN ('queued', 'running')",
                workspace_id,
                target_user_id
            }?;
        } else if target_role == "owner" && role == "admin" {
            q_exec! { &mut *tx, "UPDATE workspace_invites SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 AND role = 'admin' AND revoked_at IS NULL", workspace_id, target_user_id }?;
            q_exec! {
                &mut *tx,
                "UPDATE data_import_jobs
                 SET status = 'canceled',
                     error_message = COALESCE(error_message, 'role_demoted'),
                     completed_at = COALESCE(completed_at, now())
                 WHERE workspace_id = $1
                   AND requested_by = $2
                   AND status IN ('queued', 'running')
                   AND (source = 'oarchat' OR COALESCE((options_json->>'include_direct_messages')::boolean, false))",
                workspace_id,
                target_user_id
            }?;
        }
    }
    tx.commit().await?;
    Ok(())
}

pub async fn mark_read(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
    requested_seq: i64,
) -> ApiResult<ReadReceiptDto> {
    let mut tx = pool.begin().await?;
    let last_seq: i64 =
        sc_opt! { &mut *tx, "SELECT last_seq FROM channels WHERE id = $1", channel_id }?
            .ok_or(ApiError::NotFound)?;
    lock_channel_membership(&mut tx, channel_id, user_id).await?;
    let last_read_seq = sc_opt! { &mut *tx, "UPDATE channel_members SET last_read_seq = GREATEST(last_read_seq, $3), updated_at = now() WHERE channel_id = $1 AND user_id = $2 RETURNING last_read_seq", channel_id, user_id, requested_seq.clamp(0, last_seq) }?.ok_or(ApiError::NotChannelMember)?;
    tx.commit().await?;
    Ok(mk! { => ReadReceiptDto { channel_id, user_id, last_read_seq } })
}

pub(crate) async fn lock_channel_manager(
    tx: &mut Transaction<'_, Postgres>,
    brief: &ChannelBrief,
    actor_id: Uuid,
    active_target_id: Option<Uuid>,
) -> ApiResult<String> {
    let roles = lock_workspace_roles(
        tx,
        brief.workspace_id,
        actor_id,
        active_target_id.unwrap_or(actor_id),
    )
    .await?;
    let role = roles.get(&actor_id).ok_or(ApiError::Forbidden)?;
    if role.deactivated || role.name == "guest" {
        return Err(ApiError::Forbidden);
    }
    if role.name == "owner" {
        // Owner break-glass retains workspace-wide channel management rights.
    } else if role.name == "admin" {
        if brief.kind == "private" {
            let is_member: bool = sc_one! { &mut **tx, "SELECT EXISTS (SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2)", brief.id, actor_id }?;
            if !is_member {
                return Err(ApiError::Forbidden);
            }
        }
    } else {
        let ok: bool = actor_id == brief.created_by
            && sc_one! { &mut **tx, "SELECT EXISTS (SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2)", brief.id, actor_id }?;
        if !ok {
            return Err(ApiError::Forbidden);
        }
    }
    bad_if! { active_target_id.is_some_and(|tid| !roles.get(&tid).is_some_and(|r| !r.deactivated)) => ("not_workspace_member", "该用户不在工作区"); }
    Ok(role.name.clone())
}

pub(crate) async fn lock_workspace_memberships(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    user_ids: &[Uuid],
) -> ApiResult<()> {
    // Take `FOR KEY SHARE` on `workspaces` BEFORE `memberships` so every caller
    // obeys the global `workspaces -> memberships -> channels -> ... -> sync_seq`
    // lock order and cannot AB-BA deadlock with `workspaces FOR UPDATE` seat ops.
    if sc_opt! { &mut **tx, "SELECT suspended_at IS NOT NULL FROM workspaces WHERE id = $1 FOR KEY SHARE", workspace_id }?.unwrap_or(true) {
        return Err(ApiError::Forbidden);
    }
    let mut unique = user_ids.to_vec();
    unique.sort();
    unique.dedup();
    for uid in unique {
        if q_opt! { &mut **tx, "SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL FOR SHARE", workspace_id, uid }?.is_none() {
            return Err(ApiError::Forbidden);
        }
    }
    Ok(())
}

async fn lock_workspace_memberships_for_no_key_update(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    user_ids: &[Uuid],
) -> ApiResult<()> {
    // Same canonical `workspaces -> memberships` lock order, taking `FOR NO KEY UPDATE`
    // directly in deterministic `user_id ASC` order so concurrent DM creation targeting the
    // same `single_channel` guest serializes before counting `channel_members` without any
    // lock-upgrade deadlock.
    if sc_opt! { &mut **tx, "SELECT suspended_at IS NOT NULL FROM workspaces WHERE id = $1 FOR KEY SHARE", workspace_id }?.unwrap_or(true) {
        return Err(ApiError::Forbidden);
    }
    let mut unique = user_ids.to_vec();
    unique.sort();
    unique.dedup();
    for uid in unique {
        if q_opt! { &mut **tx, "SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL FOR NO KEY UPDATE", workspace_id, uid }?.is_none() {
            return Err(ApiError::Forbidden);
        }
    }
    Ok(())
}

pub async fn add_channel_member(
    pool: &PgPool,
    channel_id: Uuid,
    target_user_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<bool> {
    let (added, _) =
        add_channel_member_with_analytics_unlinks(pool, channel_id, target_user_id, actor_id)
            .await?;
    Ok(added)
}

pub async fn add_channel_member_with_analytics_unlinks(
    pool: &PgPool,
    channel_id: Uuid,
    target_user_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<(bool, Vec<String>)> {
    add_channel_member_with_analytics_unlinks_for_snap(
        pool,
        channel_id,
        target_user_id,
        actor_id,
        None,
    )
    .await
}

pub async fn add_channel_member_with_analytics_unlinks_for_snap(
    pool: &PgPool,
    channel_id: Uuid,
    target_user_id: Uuid,
    actor_id: Uuid,
    snap: Option<&crate::dynamic_config::RuntimeSnapshot>,
) -> ApiResult<(bool, Vec<String>)> {
    let brief = channel_brief(pool, channel_id).await?;
    bad_if! { brief.kind == "direct" => ("direct_channel_membership_immutable", "私信参与者不能通过频道成员接口修改"); }
    // Pre-fetch live workspace capabilities outside the write transaction when adding a guest
    // so downgraded Guest entitlements cannot be bypassed via channel membership APIs.
    let target_is_guest_hint: bool = sc_one! {
        pool,
        "SELECT EXISTS (SELECT 1 FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND role = 'guest')",
        brief.workspace_id,
        target_user_id
    }?;
    let guest_caps = if target_is_guest_hint {
        let caps = match snap {
            Some(s) => {
                crate::ee::effective_workspace_capabilities_for_snap(
                    pool,
                    brief.workspace_id,
                    s,
                    None,
                )
                .await?
            }
            None => {
                let billing_val: Option<Value> = sc_opt! { pool, "SELECT config_public FROM platform_settings WHERE domain = 'billing'" }?;
                let billing_enabled = billing_val
                    .as_ref()
                    .and_then(|v| v.get("enabled").and_then(Value::as_bool))
                    .unwrap_or(false);
                let plans_val: Option<Value> = sc_opt! { pool, "SELECT config_public FROM platform_settings WHERE domain = 'plans'" }?;
                let plans = plans_val
                    .as_ref()
                    .and_then(|v| {
                        crate::dynamic_config::PlansDomainConfig::from_json_with_env_overrides(v)
                            .ok()
                    })
                    .unwrap_or_else(
                        crate::dynamic_config::PlansDomainConfig::default_with_env_overrides,
                    );
                if plans.is_self_hosted_unrestricted(billing_enabled) {
                    crate::ee::EffectiveWorkspaceCapabilities::unrestricted_self_hosted()
                } else if billing_enabled {
                    let ent =
                        crate::billing::workspace_entitlements(pool, brief.workspace_id).await?;
                    crate::ee::EffectiveWorkspaceCapabilities {
                        single_channel_guests: ent.single_channel_guests,
                        multi_channel_guests: ent.multi_channel_guests,
                        guest_hide_branding: ent.multi_channel_guests,
                        official_integrations: ent.managed_integrations,
                        sso_scim: ent.sso_oidc_saml,
                        white_label_login: false,
                    }
                } else {
                    let inst_id: Option<String> = sc_opt! {
                        pool,
                        "SELECT config_public->>'relay_instance_id' FROM platform_settings WHERE domain = 'push'"
                    }?
                    .flatten()
                    .map(|s: String| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                    crate::ee::effective_workspace_capabilities(
                        pool,
                        brief.workspace_id,
                        inst_id.as_deref(),
                        None,
                    )
                    .await?
                }
            }
        };
        Some(caps)
    } else {
        None
    };

    let mut tx = pool.begin().await?;
    let actor_role = lock_channel_manager(&mut tx, &brief, actor_id, Some(target_user_id)).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, brief.workspace_id).await?;
    let target_role: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT role, guest_kind FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL",
    )
    .bind(brief.workspace_id)
    .bind(target_user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let is_guest = target_role
        .as_ref()
        .is_some_and(|(role, _)| role == "guest");
    if let Some((role, guest_kind)) = target_role
        && role == "guest"
    {
        if !matches!(actor_role.as_str(), "owner" | "admin") {
            return Err(ApiError::Forbidden);
        }
        let Some(caps) = guest_caps else {
            return Err(ApiError::conflict(
                "guest_role_changed",
                "成员角色发生并发变更，请重试",
            ));
        };
        if !caps.single_channel_guests {
            return Err(ApiError::forbidden(
                "guest_plan_required",
                "外部访客功能需要 Cloud Team / Self-Hosted Pro 或更高方案",
            ));
        }
        let existing_cnt: i64 = sc_one! {
            &mut *tx,
            "SELECT count(*) FROM channel_members cm JOIN channels c ON c.id = cm.channel_id WHERE c.workspace_id = $1 AND cm.user_id = $2 AND cm.channel_id <> $3 AND c.kind IN ('public', 'private')",
            brief.workspace_id,
            target_user_id,
            channel_id
        }?;
        if existing_cnt >= 1
            && (!caps.multi_channel_guests || guest_kind.as_deref() != Some("multi_channel"))
        {
            return Err(ApiError::forbidden(
                "multi_channel_guest_requires_business",
                "单频道外部访客不能加入多个频道，请升级至 Business 方案并通过访客管理调整频道权限",
            ));
        }
        // Obey global lock order (`workspaces -> memberships -> channels -> analytics_sites`)
        // to serialize cleanly with Pulse `update_site` (Round-2 High #6).
        sqlx::query("SELECT id FROM channels WHERE id = $1 FOR UPDATE")
            .bind(channel_id)
            .fetch_optional(&mut *tx)
            .await?;
    }
    let ins = q_opt! { &mut *tx, "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING RETURNING 1", channel_id, target_user_id }?;
    let unlinked_analytics_sites: Vec<String> = if is_guest {
        crate::monitor::unbind_alert_channels_in_tx(&mut tx, brief.workspace_id, &[channel_id])
            .await?;
        sqlx::query_scalar(
            "UPDATE analytics_sites
             SET linked_channel_id = NULL, push_alerts_enabled = false, updated_at = now()
             WHERE workspace_id = $1 AND linked_channel_id = $2 AND deleted_at IS NULL
             RETURNING id",
        )
        .bind(brief.workspace_id)
        .bind(channel_id)
        .fetch_all(&mut *tx)
        .await?
    } else {
        Vec::new()
    };
    tx.commit().await?;
    Ok((ins.is_some(), unlinked_analytics_sites))
}

pub async fn remove_channel_member(
    pool: &PgPool,
    channel_id: Uuid,
    target_user_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<()> {
    let brief = channel_brief(pool, channel_id).await?;
    bad_if! { brief.kind == "direct" => ("direct_channel_membership_immutable", "私信参与者不能通过频道成员接口修改"); }
    let mut tx = pool.begin().await?;
    // Acquire `workspaces FOR UPDATE` first so guest magic link revocation serializes cleanly
    // with `guests.rs` (`workspaces -> guest_magic_links -> memberships -> users`).
    if sc_opt! { &mut *tx, "SELECT suspended_at IS NOT NULL FROM workspaces WHERE id = $1 FOR UPDATE", brief.workspace_id }?.unwrap_or(true) {
        return Err(ApiError::Forbidden);
    }
    let actor_role = lock_channel_manager(&mut tx, &brief, actor_id, None).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, brief.workspace_id).await?;
    let target_role: Option<String> = sc_opt! {
        &mut *tx,
        "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR SHARE",
        brief.workspace_id,
        target_user_id
    }?;
    if target_role.as_deref() == Some("guest") && !matches!(actor_role.as_str(), "owner" | "admin")
    {
        return Err(ApiError::Forbidden);
    }
    // Lock the `channel_members` row `FOR UPDATE` before deletion so concurrent message writes
    // holding `FOR KEY SHARE OF cm` serialize cleanly (X-091fc55854).
    let locked_cm = sc_opt! { &mut *tx, "SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2 FOR UPDATE", channel_id, target_user_id }?
        .map(|_: i32| ());
    if locked_cm.is_none() {
        return Err(ApiError::NotFound);
    }
    let del = q_exec! { &mut *tx, "DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2", channel_id, target_user_id }?.rows_affected();
    if del == 0 {
        return Err(ApiError::NotFound);
    }
    crate::schedules::cancel_user_scheduled_messages_in_channels_in_tx(
        &mut tx,
        target_user_id,
        &[channel_id],
        "channel_membership_revoked",
    )
    .await?;
    // Security (X-14e35be84e): Revoke unconsumed guest magic links for this user in this workspace
    // so a stale link cannot restore membership to the revoked channel.
    let target_email_lower: Option<String> =
        sc_opt! { &mut *tx, "SELECT lower(email) FROM users WHERE id = $1", target_user_id }?;
    q_exec! {
        &mut *tx,
        "UPDATE guest_magic_links SET revoked_at = now()
         WHERE workspace_id = $1
           AND consumed_at IS NULL
           AND revoked_at IS NULL
           AND (user_id = $2 OR ($3::text IS NOT NULL AND lower(email) = $3))",
        brief.workspace_id,
        target_user_id,
        target_email_lower.as_deref()
    }?;
    tx.commit().await?;
    Ok(())
}

type ChanMemberRow = (
    Uuid,
    String,
    String,
    Option<Uuid>,
    Option<Value>,
    Option<String>,
    i64,
);
type WsMemberRow = (
    Uuid,
    String,
    String,
    Option<Uuid>,
    Option<Value>,
    DateTime<Utc>,
    bool,
    Option<String>,
    i64,
);

pub async fn channel_members_info(
    pool: &PgPool,
    channel_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<Vec<ChanMemberRow>> {
    if !is_channel_member(pool, channel_id, actor_id).await? {
        return Err(ApiError::NotChannelMember);
    }
    let rows = q_all! { pool, "SELECT u.id, u.display_name, m.role, u.avatar_file_id, u.title, u.profile_version, (SELECT up.data->'status' FROM user_preferences up WHERE up.user_id = u.id) AS status FROM channel_members cm JOIN channels c ON c.id = cm.channel_id JOIN users u ON u.id = cm.user_id JOIN memberships m ON m.workspace_id = c.workspace_id AND m.user_id = cm.user_id WHERE cm.channel_id = $1 AND m.deactivated_at IS NULL ORDER BY CASE m.role WHEN 'owner' THEN 0 WHEN 'admin' THEN 1 ELSE 2 END, u.display_name ASC", channel_id }?;
    Ok(rows.into_iter().map(|r| row_tuple! { r => "id", "display_name", "role", "avatar_file_id", "status", "title", "profile_version" }).collect())
}

pub async fn workspace_members_info(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<Vec<WsMemberRow>> {
    let Some(actor_role) = workspace_role(pool, workspace_id, actor_id).await? else {
        return Err(ApiError::Forbidden);
    };
    let rows = if actor_role == "guest" {
        q_all! { pool, "SELECT u.id, u.display_name, m.role, u.avatar_file_id, u.title, u.profile_version, (SELECT up.data->'status' FROM user_preferences up WHERE up.user_id = u.id) AS status, m.joined_at, (m.deactivated_at IS NOT NULL OR u.deactivated_at IS NOT NULL) AS deactivated FROM memberships m JOIN users u ON u.id = m.user_id WHERE m.workspace_id = $1 AND (u.id = $2 OR EXISTS (SELECT 1 FROM channel_members cm_g JOIN channel_members cm_o ON cm_o.channel_id = cm_g.channel_id JOIN channels c_g ON c_g.id = cm_g.channel_id WHERE c_g.workspace_id = $1 AND cm_g.user_id = $2 AND cm_o.user_id = u.id)) ORDER BY (m.deactivated_at IS NOT NULL OR u.deactivated_at IS NOT NULL) ASC, CASE m.role WHEN 'owner' THEN 0 WHEN 'admin' THEN 1 WHEN 'member' THEN 2 ELSE 3 END, u.display_name ASC", workspace_id, actor_id }?
    } else {
        q_all! { pool, "SELECT u.id, u.display_name, m.role, u.avatar_file_id, u.title, u.profile_version, (SELECT up.data->'status' FROM user_preferences up WHERE up.user_id = u.id) AS status, m.joined_at, (m.deactivated_at IS NOT NULL OR u.deactivated_at IS NOT NULL) AS deactivated FROM memberships m JOIN users u ON u.id = m.user_id WHERE m.workspace_id = $1 ORDER BY (m.deactivated_at IS NOT NULL OR u.deactivated_at IS NOT NULL) ASC, CASE m.role WHEN 'owner' THEN 0 WHEN 'admin' THEN 1 WHEN 'member' THEN 2 ELSE 3 END, u.display_name ASC", workspace_id }?
    };
    Ok(rows.into_iter().map(|r| row_tuple! { r => "id", "display_name", "role", "avatar_file_id", "status", "joined_at", "deactivated", "title", "profile_version" }).collect())
}

async fn insert_channel_with_creator_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    channel_id: Uuid,
    workspace_id: Uuid,
    name: &str,
    topic: &str,
    kind: &str,
    creator_id: Uuid,
) -> Result<PgRow, sqlx::Error> {
    let r = q_one! { &mut **tx, "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by) VALUES ($1, $2, $3, $4, $5, $6) RETURNING id, workspace_id, name, topic, kind, last_seq", channel_id, workspace_id, name, topic, kind, creator_id }?;
    q_exec! { &mut **tx, "INSERT INTO channel_members (channel_id, user_id, notify_level) VALUES ($1, $2, 'all')", channel_id, creator_id }?;
    Ok(r)
}

#[allow(clippy::too_many_arguments)]
fn empty_channel_dto(
    id: Uuid,
    workspace_id: Uuid,
    name: String,
    topic: String,
    kind: String,
    created_by: Option<Uuid>,
    can_manage: bool,
    is_default: bool,
    last_seq: i64,
) -> ChannelDto {
    mk! { => ChannelDto {
        id, workspace_id, name, topic, kind, created_by, can_manage, is_default, last_seq,
        last_read_seq: 0, unread_count: 0, unread_mention_count: 0, pinned_count: 0,
        last_message_at: None, last_message_preview: None, participants: Vec::new(),
        cleared_before_seq: 0, is_group_dm: false,
    } }
}

pub async fn create_channel_with_default(
    pool: &PgPool,
    workspace_id: Uuid,
    user_id: Uuid,
    name: &str,
    topic: &str,
    kind: &str,
    default_channel_name: &str,
) -> ApiResult<ChannelDto> {
    create_channel_with_default_and_members(
        pool,
        workspace_id,
        user_id,
        name,
        topic,
        kind,
        default_channel_name,
        &[],
    )
    .await
    .map(|(ch, _)| ch)
}

#[allow(clippy::too_many_arguments)]
pub async fn create_channel_with_default_and_members(
    pool: &PgPool,
    workspace_id: Uuid,
    user_id: Uuid,
    name: &str,
    topic: &str,
    kind: &str,
    default_channel_name: &str,
    initial_member_ids: &[Uuid],
) -> ApiResult<(ChannelDto, Vec<Uuid>)> {
    let mut seen_members: std::collections::HashSet<Uuid> =
        std::collections::HashSet::with_capacity(initial_member_ids.len().min(501));
    let mut extra_members: Vec<Uuid> = Vec::with_capacity(initial_member_ids.len().min(501));
    for &uid in initial_member_ids {
        if uid != user_id && !uid.is_nil() && seen_members.insert(uid) {
            if extra_members.len() >= 500 {
                return Err(ApiError::bad_request(
                    "too_many_channel_members",
                    "单次最多添加 500 位初始成员",
                ));
            }
            extra_members.push(uid);
        }
    }
    let mut all_lock_uids = Vec::with_capacity(1 + extra_members.len());
    all_lock_uids.push(user_id);
    all_lock_uids.extend_from_slice(&extra_members);

    let mut tx = pool.begin().await?;
    lock_workspace_memberships_for_no_key_update(&mut tx, workspace_id, &all_lock_uids).await?;
    let actor_role: Option<String> = sc_opt! { &mut *tx, "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL", workspace_id, user_id }?;
    if actor_role.as_deref() == Some("guest") {
        return Err(ApiError::forbidden(
            "guest_cannot_create_channel",
            "外部访客无权创建新频道",
        ));
    }
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let name = name.trim();
    let kind = if kind.is_empty() { "public" } else { kind };
    bad_if! {
        name.is_empty() || name.chars().count() > 80 => ("name_length", "频道名需在 1–80 个字符之间");
        topic.chars().count() > 200 => ("channel_topic_too_long", "频道主题不能超过 200 个字符");
        kind != "public" && kind != "private" => ("invalid_channel_kind", "频道类型不合法");
    }
    if !extra_members.is_empty() {
        enforce_single_channel_guest_limit_for_participants_in_tx(
            &mut tx,
            workspace_id,
            &extra_members,
            None,
        )
        .await?;
    }
    let row = insert_channel_with_creator_in_tx(
        &mut tx,
        Uuid::new_v4(),
        workspace_id,
        name,
        topic,
        kind,
        user_id,
    )
    .await
    .map_err(|e| {
        map_constraint_conflict(
            e,
            "channels_workspace_id_name_key",
            "channel_name_taken",
            "这个频道名已经存在",
        )
    })?;
    let channel_id: Uuid = row.get("id");
    if !extra_members.is_empty() {
        q_exec! {
            &mut *tx,
            "INSERT INTO channel_members (channel_id, user_id)
             SELECT $1, uid FROM UNNEST($2::uuid[]) AS uid
             ON CONFLICT (channel_id, user_id) DO NOTHING",
            channel_id,
            &extra_members
        }?;
    }
    tx.commit().await?;
    let (cname, ckind) = row_tuple! { row => "name": String, "kind": String };
    let is_def = ckind != "direct" && is_default_channel_name(&cname, default_channel_name);
    Ok((
        empty_channel_dto(
            channel_id,
            row.get("workspace_id"),
            cname,
            row.get("topic"),
            ckind,
            Some(user_id),
            true,
            is_def,
            row.get("last_seq"),
        ),
        extra_members,
    ))
}

async fn direct_channel_for_user(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
) -> ApiResult<ChannelDto> {
    let sql = format!(
        "SELECT {CHANNEL_METRICS_COLS} FROM channels c JOIN workspaces w ON w.id = c.workspace_id JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $2 JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id {CHANNEL_LATERAL_JOIN} WHERE c.id = $1 AND wm.deactivated_at IS NULL AND w.suspended_at IS NULL"
    );
    let row = q_opt! { pool, sqlx::AssertSqlSafe(sql), channel_id, user_id }?
        .ok_or(ApiError::NotFound)?;
    let mut ch = channel_dto_from_metrics_row(&row, user_id, "general");
    ch.participants = channel_participants(pool, ch.id).await?;
    Ok(ch)
}

async fn enforce_single_channel_guest_limit_for_participants_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    participants: &[Uuid],
    target_channel_id: Option<Uuid>,
) -> ApiResult<()> {
    let guest_rows: Vec<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT user_id, guest_kind
         FROM memberships
         WHERE workspace_id = $1 AND user_id = ANY($2) AND role = 'guest' AND deactivated_at IS NULL",
    )
    .bind(workspace_id)
    .bind(participants)
    .fetch_all(&mut **tx)
    .await?;
    for (guest_uid, guest_kind) in guest_rows {
        if guest_kind.as_deref() == Some("multi_channel") {
            continue;
        }
        let existing_cnt: i64 = sc_one! {
            &mut **tx,
            "SELECT count(*)
             FROM channel_members cm
             JOIN channels c ON c.id = cm.channel_id
             WHERE c.workspace_id = $1
               AND cm.user_id = $2
               AND ($3::uuid IS NULL OR cm.channel_id <> $3)",
            workspace_id,
            guest_uid,
            target_channel_id
        }?;
        if existing_cnt >= 1 {
            return Err(ApiError::forbidden(
                "multi_channel_guest_requires_business",
                "单频道外部访客不能加入多个频道，请升级至 Business 方案并通过访客管理调整频道权限",
            ));
        }
    }
    Ok(())
}

pub async fn create_direct_channel_with_limit(
    pool: &PgPool,
    workspace_id: Uuid,
    creator_id: Uuid,
    user_ids: &[Uuid],
    max_dm_participants: usize,
) -> ApiResult<ChannelDto> {
    let max_other = max_dm_participants.clamp(2, 32);
    bad_if! { user_ids.is_empty() || user_ids.len() > max_other => ("direct_participants", format!("私信需要 1–{max_other} 位参与者")); }
    let mut participants = vec![creator_id];
    for &uid in user_ids {
        if !participants.contains(&uid) {
            participants.push(uid);
        }
    }
    bad_if! {
        participants.len() < 2 => ("direct_participants", "私信至少需要两位参与者");
        participants.len() > max_other + 1 => ("direct_participants", format!("群聊最多 {} 人", max_other + 1));
    }
    let mut sorted: Vec<String> = participants.iter().map(Uuid::to_string).collect();
    sorted.sort();
    let dm_key = sorted.join(":");

    let mut tx = pool.begin().await?;
    lock_workspace_memberships_for_no_key_update(&mut tx, workspace_id, &participants).await?;
    let creator_role: Option<String> = sc_opt! { &mut *tx, "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL", workspace_id, creator_id }?;
    if creator_role.as_deref() == Some("guest") {
        return Err(ApiError::forbidden(
            "guest_cannot_create_dm",
            "外部访客无权发起工作区私信会话",
        ));
    }
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if let Some(cid) = sc_opt! { &mut *tx, "SELECT id FROM channels WHERE workspace_id = $1 AND dm_key = $2 AND kind = 'direct'", workspace_id, &dm_key }?
    {
        enforce_single_channel_guest_limit_for_participants_in_tx(
            &mut tx,
            workspace_id,
            &participants,
            Some(cid),
        )
        .await?;
        for &p in &participants {
            q_exec! { &mut *tx, "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING", cid, p }?;
        }
        q_exec! { &mut *tx, "UPDATE channel_members SET hidden_at = NULL WHERE channel_id = $1 AND user_id = $2 AND hidden_at IS NOT NULL", cid, creator_id }?;
        tx.commit().await?;
        return direct_channel_for_user(pool, cid, creator_id).await;
    }
    enforce_single_channel_guest_limit_for_participants_in_tx(
        &mut tx,
        workspace_id,
        &participants,
        None,
    )
    .await?;
    let channel_id = Uuid::new_v4();
    let name = format!("dm-{channel_id}");
    if q_opt! { &mut *tx, "INSERT INTO channels (id, workspace_id, name, topic, kind, dm_key, created_by) VALUES ($1, $2, $3, '', 'direct', $4, $5) ON CONFLICT DO NOTHING RETURNING id", channel_id, workspace_id, &name, &dm_key, creator_id }?.is_none() {
        tx.rollback().await?;
        let existing: Uuid = sc_one! { pool, "SELECT id FROM channels WHERE workspace_id = $1 AND dm_key = $2 AND kind = 'direct'", workspace_id, &dm_key }?;
        q_exec! { pool, "UPDATE channel_members SET hidden_at = NULL WHERE channel_id = $1 AND user_id = $2 AND hidden_at IS NOT NULL", existing, creator_id }?;
        return direct_channel_for_user(pool, existing, creator_id).await;
    }
    for &p in &participants {
        q_exec! { &mut *tx, "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING", channel_id, p }?;
    }
    tx.commit().await?;
    let mut ch = empty_channel_dto(
        channel_id,
        workspace_id,
        name,
        String::new(),
        "direct".into(),
        None,
        false,
        false,
        0,
    );
    ch.is_group_dm = participants.len() >= 3;
    ch.participants = channel_participants(pool, channel_id).await?;
    Ok(ch)
}

pub async fn create_user_with_workspace(
    pool: &PgPool,
    email: &str,
    password: &str,
    display_name: &str,
) -> ApiResult<(UserDto, WorkspaceDto)> {
    let hash = crate::auth::hash_password_limited(password).await?;
    let mut tx = pool.begin().await?;
    let user = insert_user_in_tx(&mut tx, email, &hash, display_name, false).await?;
    let ws = create_default_workspace_in_tx(&mut tx, &user).await?;
    tx.commit().await?;
    Ok((user, ws))
}

pub async fn register_user_with_hashed_password_and_policy(
    pool: &PgPool,
    email: &str,
    password_hash: &str,
    display_name: &str,
    require_verify_for_create_ws: bool,
    default_channel_name: &str,
) -> ApiResult<(UserDto, Vec<WorkspaceDto>)> {
    let mut tx = pool.begin().await?;
    let user = insert_user_in_tx(&mut tx, email, password_hash, display_name, false).await?;
    let workspaces = if require_verify_for_create_ws && !user.email_verified {
        q_exec! { &mut *tx, "UPDATE users SET default_workspace_pending = TRUE WHERE id = $1", user.id }?;
        Vec::new()
    } else {
        vec![
            create_default_workspace_with_channel_in_tx(&mut tx, &user, default_channel_name)
                .await?,
        ]
    };
    tx.commit().await?;
    Ok((user, workspaces))
}

async fn ensure_default_workspace_for_verified_user_inner(
    pool: &PgPool,
    user_id: Uuid,
    default_channel_name: &str,
    only_if_pending: bool,
) -> ApiResult<Option<WorkspaceDto>> {
    let mut tx = pool.begin().await?;
    q_exec! { &mut *tx, "SET LOCAL lock_timeout = '1000ms'" }?;
    q_exec! { &mut *tx, "SET LOCAL statement_timeout = '2000ms'" }?;
    let st = lock_active_user_auth_state(&mut tx, user_id).await?;
    if !st.email_verified || (only_if_pending && !st.default_workspace_pending) {
        return Ok(None);
    }
    if !workspaces_for_user(&mut *tx, user_id).await?.is_empty() {
        if st.default_workspace_pending {
            q_exec! { &mut *tx, "UPDATE users SET default_workspace_pending = FALSE WHERE id = $1", user_id }?;
            tx.commit().await?;
        }
        return Ok(None);
    }
    let user = mk! { => UserDto {
        id: user_id, email: st.email, display_name: st.display_name, email_verified: true,
        avatar_file_id: st.avatar_file_id, title: st.title, profile_version: st.profile_version,
    } };
    let ws =
        create_default_workspace_with_channel_in_tx(&mut tx, &user, default_channel_name).await?;
    tx.commit().await?;
    Ok(Some(ws))
}

pub async fn seed_demo(pool: &PgPool) -> anyhow::Result<bool> {
    let count: i64 = sc_one! { pool, "SELECT count(*)::bigint FROM users" }?;
    if count > 0 {
        return Ok(false);
    }
    let password_hash = hash_password("oarchat-demo")?;
    let mut tx = pool.begin().await?;
    let ([demo, lin, chen, zhao, shen], ws_id) =
        (std::array::from_fn(|_| Uuid::new_v4()), Uuid::new_v4());
    macro_rules! seed_users {
        ($(($id:ident, $em:literal, $nm:literal, $ti:expr, $role:literal));+ $(;)?) => {
            $(q_exec! { &mut *tx, "INSERT INTO users (id, email, display_name, title, password_hash) VALUES ($1, $2, $3, $4, $5)", $id, $em, $nm, $ti, &password_hash }?;)+
            q_exec! { &mut *tx, "INSERT INTO workspaces (id, name, slug, created_by) VALUES ($1, 'Acme Studio', 'acme-studio', $2)", ws_id, demo }?;
            $(q_exec! { &mut *tx, "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3)", ws_id, $id, $role }?;)+
        };
    }
    seed_users! {
        (demo, "demo@oarchat.com", "苏眠", Some("Principal"), "owner");
        (lin, "lin@oarchat.com", "林一", Some("Design System"), "member");
        (chen, "chen@oarchat.com", "陈可", Some("Staff Client"), "member");
        (zhao, "zhao@oarchat.com", "赵沐", Some("Product"), "member");
        (shen, "shen@oarchat.com", "沈舟", None::<&str>, "member");
    }
    let [design, dev, growth] = std::array::from_fn(|_| Uuid::new_v4());
    macro_rules! seed_chans {
        ($($cid:ident => ($name:literal, $topic:literal) [ $(($u:ident, $mins:literal, $txt:literal));+ $(;)? ]);+ $(;)?) => {
            [ $( ($cid, $name, $topic, &[ $( ($u, $txt, $mins as i64) ),+ ][..]) ),+ ]
        };
    }
    let chans = seed_chans! {
        design => ("产品设计", "设计系统 · 组件库 · 体验走查") [
            (lin, 34, "早上好 ☀️ 设计规范 v1.2 整理完了，核心 token 全部收敛到 4pt 栅格。先从消息流开始对齐。");
            (chen, 30, "看完了，有两个细节想确认：移动端底部导航是 56 还是 64？触屏上 hover 态怎么退化？我倾向 56 + safe-area。");
            (demo, 27, "56 没问题。触屏不做 hover，长按呼出消息菜单，反馈用 scale(.98) + 轻微触感。护眼模式的中性色我又压暗了一档，正文对比度仍然 ≥ 4.5:1。");
            (zhao, 18, "补一个 Figma 预览，右侧是移动端三个关键页面。");
            (zhao, 17, "今天 15:00 走查，聚焦消息流、输入框和话题串。");
            (lin, 12, "收到。我把 tokens.json 也导出了，字段和 oarchat-theme 的 TidePalette 一一对应。");
        ];
        dev => ("前端开发", "Pure Rust NSH · Rust Axum · 端到端质量") [
            (shen, 42, "WebSocket 网关首轮压测：单节点 10 万空闲连接，CPU 38%，频道内扇出 P95 11ms。消息落库后 ack 的 P95 是 86ms。");
            (lin, 37, "先别过早优化，把 ack 的 p99 和重连风暴测出来。指数退避 1s → 2s → 4s → 8s，上限 30s，加 20% jitter。");
            (demo, 33, "@沈舟 ack 会带 channel_seq 对吧？离线恢复按 seq 补洞。");
            (shen, 32, "对：{ channel_id, seq, client_msg_id }。客户端按 client_msg_id 去重，服务端唯一索引兜底。");
        ];
        growth => ("增长与运营", "实验 · 渠道 · 用户反馈") [
            (chen, 50, "本周实验：把邀请落地页从表单改成「可预览的工作区」，访客能直接看到两个频道和一段真实对话。");
            (zhao, 45, "同意，空表单没有说服力。预览页里放一条产品设计的讨论，比任何 slogan 都直观。");
            (lin, 40, "已排期，周三上 50/50。");
        ];
    };
    for (cid, name, topic, msgs) in chans {
        q_exec! { &mut *tx, "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by) VALUES ($1, $2, $3, $4, 'public', $5)", cid, ws_id, name, topic, demo }?;
        for uid in [demo, lin, chen, zhao, shen] {
            q_exec! { &mut *tx, "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)", cid, uid }?;
        }
        let mut seq = 0i64;
        for &(sender_id, text, mins_ago) in msgs {
            seq += 1;
            let (mid, created_at, body) = (
                Uuid::new_v4(),
                Utc::now() - Duration::minutes(mins_ago),
                json!({ "text": text }),
            );
            q_exec! { &mut *tx, "INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7)", mid, cid, sender_id, seq, &body, Uuid::new_v4(), created_at }?;
            q_exec! { &mut *tx, "INSERT INTO channel_events (channel_id, seq, event_type, payload, created_at) VALUES ($1, $2, 'message.created', $3, $4)", cid, seq, json!({ "message_id": mid, "sender_id": sender_id, "body": body }), created_at }?;
        }
        q_exec! { &mut *tx, "UPDATE channels SET last_seq = $2 WHERE id = $1", cid, seq }?;
    }
    tx.commit().await?;
    Ok(true)
}

const DEMO_SANDBOX_RESET_LOCK_KEY: i64 = 7_990_011;

async fn upsert_demo_user_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    email: &str,
    display_name: &str,
    title: Option<&str>,
    password_hash: &str,
) -> anyhow::Result<Uuid> {
    let existing: Option<Uuid> =
        sc_opt! { &mut **tx, "SELECT id FROM users WHERE lower(email) = lower($1)", email }?;
    if let Some(existing) = existing {
        q_exec! {
            &mut **tx,
            "UPDATE users SET display_name = $2, title = $3, email_verified = true, deactivated_at = NULL, platform_deactivated_at = NULL WHERE id = $1",
            existing, display_name, title
        }?;
        return Ok(existing);
    }
    let id = Uuid::new_v4();
    q_exec! {
        &mut **tx,
        "INSERT INTO users (id, email, display_name, title, password_hash, email_verified) VALUES ($1, $2, $3, $4, $5, true)",
        id, email, display_name, title, password_hash
    }?;
    Ok(id)
}

async fn populate_demo_sandbox_workspace_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
) -> anyhow::Result<Uuid> {
    let password_hash = hash_password("oarchat-demo")?;
    let demo = upsert_demo_user_in_tx(
        tx,
        "demo@oarchat.com",
        "苏眠",
        Some("Principal"),
        &password_hash,
    )
    .await?;
    let lin = upsert_demo_user_in_tx(
        tx,
        "lin@oarchat.com",
        "林一",
        Some("Design System"),
        &password_hash,
    )
    .await?;
    let chen = upsert_demo_user_in_tx(
        tx,
        "chen@oarchat.com",
        "陈可",
        Some("Staff Client"),
        &password_hash,
    )
    .await?;
    let zhao = upsert_demo_user_in_tx(
        tx,
        "zhao@oarchat.com",
        "赵沐",
        Some("Product"),
        &password_hash,
    )
    .await?;
    let shen = upsert_demo_user_in_tx(
        tx,
        "shen@oarchat.com",
        "沈舟",
        Some("Infrastructure"),
        &password_hash,
    )
    .await?;

    let ws_id = Uuid::new_v4();
    q_exec! { &mut **tx, "INSERT INTO workspaces (id, name, slug, created_by) VALUES ($1, 'Acme Studio', 'acme-studio', $2)", ws_id, demo }?;
    q_exec! {
        &mut **tx,
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, plan_source, lifecycle_status)
         VALUES ($1, 'team', 'system', 'active')
         ON CONFLICT (workspace_id) DO UPDATE SET plan_tier = 'team', lifecycle_status = 'active', updated_at = now()",
        ws_id
    }?;
    for (uid, role) in [
        (demo, "owner"),
        (lin, "member"),
        (chen, "member"),
        (zhao, "member"),
        (shen, "member"),
    ] {
        q_exec! { &mut **tx, "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, $3)", ws_id, uid, role }?;
    }

    type DemoChannelSeed<'a> = (Uuid, &'a str, &'a str, &'a [(Uuid, &'a str, i64)]);
    let [design, dev, growth] = std::array::from_fn(|_| Uuid::new_v4());
    let chans: [DemoChannelSeed<'_>; 3] = [
        (
            design,
            "产品设计",
            "Quiet Precision v5.0 · 设计系统 · 体验走查",
            &[
                (
                    lin,
                    "早上好 ☀️ 设计规范 v5.0 整理完了，核心 token 全部收敛到 4pt 栅格。先从消息流开始对齐。",
                    34,
                ),
                (
                    chen,
                    "看完了，有两个细节想确认：移动端底部导航是 56 还是 64？触屏上 hover 态怎么退化？我倾向 56 + safe-area。",
                    30,
                ),
                (
                    demo,
                    "56 没问题。触屏不做 hover，长按呼出消息菜单。护眼模式 Obsidian 对比度保持 14.1:1。",
                    27,
                ),
                (
                    zhao,
                    "今天 15:00 走查，聚焦消息流、富文本输入框和话题串。",
                    17,
                ),
            ],
        ),
        (
            dev,
            "前端开发",
            "Pure Rust NSH · Rust Axum · 端到端质量",
            &[
                (
                    shen,
                    "WebSocket 网关首轮压测：单节点 10 万空闲连接，CPU 38%，频道内扇出 P95 11ms。",
                    42,
                ),
                (
                    lin,
                    "下面这段是离线 Ed25519 验签核心路径，零外网依赖：\n```rust\nlet verified = oarchat_license::verify_offline(&blob, &pub_key, Some(\"inst-01\"), Utc::now())?;\nassert!(verified.capabilities.push_relay_monthly_limit >= 1_500);\n```",
                    35,
                ),
                (
                    demo,
                    "@沈舟 ack 会带 channel_seq 对吧？离线恢复按 seq 补洞。",
                    31,
                ),
            ],
        ),
        (
            growth,
            "增长与运营",
            "三层免费漏斗 · 实验 · 用户反馈",
            &[
                (
                    chen,
                    "在线沙盒上线了！访客免注册直接进入 Acme Studio 体验完整频道、话题串与表情回应。",
                    50,
                ),
                (
                    zhao,
                    "同意，比空表单直观得多，每 4 小时自动重置回干净数据。",
                    45,
                ),
            ],
        ),
    ];

    for (cid, name, topic, msgs) in chans {
        q_exec! { &mut **tx, "INSERT INTO channels (id, workspace_id, name, topic, kind, created_by) VALUES ($1, $2, $3, $4, 'public', $5)", cid, ws_id, name, topic, demo }?;
        for uid in [demo, lin, chen, zhao, shen] {
            q_exec! { &mut **tx, "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2)", cid, uid }?;
        }
        let mut seq = 0i64;
        let mut first_msg_id = None;
        for &(sender_id, text, mins_ago) in msgs {
            seq += 1;
            let mid = Uuid::new_v4();
            if first_msg_id.is_none() {
                first_msg_id = Some(mid);
            }
            let created_at = Utc::now() - Duration::minutes(mins_ago);
            let body = json!({ "text": text });
            q_exec! { &mut **tx, "INSERT INTO messages (id, channel_id, sender_id, seq, body, client_msg_id, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7)", mid, cid, sender_id, seq, &body, Uuid::new_v4(), created_at }?;
            q_exec! { &mut **tx, "INSERT INTO channel_events (channel_id, seq, event_type, payload, created_at) VALUES ($1, $2, 'message.created', $3, $4)", cid, seq, json!({ "message_id": mid, "sender_id": sender_id, "body": body }), created_at }?;
        }
        // Seed a 1-level thread & emoji reactions on the first message of the dev channel.
        if cid == dev
            && let Some(root_id) = first_msg_id
        {
            for (uid, emoji) in [(demo, "🚀"), (lin, "🚀"), (chen, "👍"), (zhao, "✨")] {
                q_exec! { &mut **tx, "INSERT INTO reactions (message_id, user_id, emoji) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING", root_id, uid, emoji }?;
            }
            for (reply_sender, reply_text, mins_ago) in [
                (
                    demo,
                    "P95 11ms 非常稳！话题串内回复的未读数也一起压测了吗？",
                    40i64,
                ),
                (
                    shen,
                    "测过了，1 级话题串与主频道共享顺序游标，零额外锁竞争。",
                    38i64,
                ),
            ] {
                seq += 1;
                let rid = Uuid::new_v4();
                let created_at = Utc::now() - Duration::minutes(mins_ago);
                let body = json!({ "text": reply_text });
                q_exec! { &mut **tx, "INSERT INTO messages (id, channel_id, parent_id, sender_id, seq, body, client_msg_id, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)", rid, cid, root_id, reply_sender, seq, &body, Uuid::new_v4(), created_at }?;
                q_exec! { &mut **tx, "INSERT INTO channel_events (channel_id, seq, event_type, payload, created_at) VALUES ($1, $2, 'message.created', $3, $4)", cid, seq, json!({ "message_id": rid, "parent_id": root_id, "sender_id": reply_sender, "body": body }), created_at }?;
            }
        }
        q_exec! { &mut **tx, "UPDATE channels SET last_seq = $2 WHERE id = $1", cid, seq }?;
    }
    Ok(ws_id)
}

/// Ensures the live Demo Sandbox (`acme-studio` + `demo@oarchat.com`) exists and returns its workspace ID.
pub async fn ensure_demo_sandbox_seeded(pool: &PgPool) -> anyhow::Result<Uuid> {
    let mut tx = pool.begin().await?;
    q_exec! { &mut *tx, "SELECT pg_advisory_xact_lock($1)", DEMO_SANDBOX_RESET_LOCK_KEY }?;
    let existing_ws: Option<Uuid> = sc_opt! {
        &mut *tx,
        "SELECT w.id FROM workspaces w
         JOIN memberships m ON m.workspace_id = w.id
         JOIN users u ON u.id = m.user_id
         WHERE w.slug = 'acme-studio' AND lower(u.email) = 'demo@oarchat.com'
           AND w.suspended_at IS NULL AND m.deactivated_at IS NULL AND u.deactivated_at IS NULL
         LIMIT 1"
    }?;
    if let Some(ws_id) = existing_ws {
        tx.commit().await?;
        return Ok(ws_id);
    }
    // Remove any partially broken acme-studio slug before recreating cleanly,
    // enqueuing any associated notebook blobs for async storage reclamation.
    let stale_ws_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM workspaces WHERE slug = 'acme-studio'")
            .fetch_all(&mut *tx)
            .await?;
    let _ = crate::notebook::enqueue_workspace_notebook_blobs_deletion_tx(&mut tx, &stale_ws_ids)
        .await?;
    let _ =
        crate::support::enqueue_workspace_support_attachments_deletion_tx(&mut tx, &stale_ws_ids)
            .await?;
    q_exec! { &mut *tx, "DELETE FROM workspaces WHERE slug = 'acme-studio'" }?;
    let ws_id = populate_demo_sandbox_workspace_in_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(ws_id)
}

/// Atomically resets the Demo Sandbox back to a clean pre-seeded Acme Studio workspace
/// (channels, 1-level thread, Rust code block, emoji reactions), purging all temporary messages,
/// channels, and extra workspaces created by sandbox visitors.
pub async fn reset_demo_sandbox_now(pool: &PgPool) -> anyhow::Result<Uuid> {
    const DEMO_EMAILS: &[&str] = &[
        "demo@oarchat.com",
        "lin@oarchat.com",
        "chen@oarchat.com",
        "zhao@oarchat.com",
        "shen@oarchat.com",
    ];
    let mut tx = pool.begin().await?;
    q_exec! { &mut *tx, "SELECT pg_advisory_xact_lock($1)", DEMO_SANDBOX_RESET_LOCK_KEY }?;
    let demo_uids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = ANY($1)")
            .bind(DEMO_EMAILS)
            .fetch_all(&mut *tx)
            .await?;
    if !demo_uids.is_empty() {
        let ws_ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM workspaces WHERE slug = 'acme-studio' OR created_by = ANY($1)",
        )
        .bind(&demo_uids)
        .fetch_all(&mut *tx)
        .await?;
        let _ =
            crate::notebook::enqueue_workspace_notebook_blobs_deletion_tx(&mut tx, &ws_ids).await?;
        let _ = crate::support::enqueue_workspace_support_attachments_deletion_tx(&mut tx, &ws_ids)
            .await?;
        sqlx::query("DELETE FROM push_devices WHERE user_id = ANY($1)")
            .bind(&demo_uids)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM user_sessions WHERE user_id = ANY($1)")
            .bind(&demo_uids)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM workspaces WHERE slug = 'acme-studio' OR created_by = ANY($1)")
            .bind(&demo_uids)
            .execute(&mut *tx)
            .await?;
    } else {
        let ws_ids: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM workspaces WHERE slug = 'acme-studio'")
                .fetch_all(&mut *tx)
                .await?;
        let _ =
            crate::notebook::enqueue_workspace_notebook_blobs_deletion_tx(&mut tx, &ws_ids).await?;
        let _ = crate::support::enqueue_workspace_support_attachments_deletion_tx(&mut tx, &ws_ids)
            .await?;
        q_exec! { &mut *tx, "DELETE FROM workspaces WHERE slug = 'acme-studio'" }?;
    }
    let ws_id = populate_demo_sandbox_workspace_in_tx(&mut tx).await?;
    tx.commit().await?;
    Ok(ws_id)
}

pub fn spawn_demo_sandbox_reset_worker(
    pool: PgPool,
    interval_hours: u64,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    let secs = interval_hours.clamp(1, 168) * 3600;
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(secs));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        tick.tick().await;
        loop {
            tokio::select! {
                () = crate::state::wait_for_shutdown(&mut shutdown) => break,
                _ = tick.tick() => {
                    match reset_demo_sandbox_now(&pool).await {
                        Ok(ws_id) => tracing::info!(%ws_id, interval_hours, "demo sandbox automatically reset"),
                        Err(err) => tracing::warn!(%err, "demo sandbox scheduled reset failed"),
                    }
                }
            }
        }
    })
}

pub async fn channel_notification_preferences(
    pool: &PgPool,
    workspace_id: Uuid,
    user_id: Uuid,
) -> ApiResult<Vec<ChannelNotificationPreferenceDto>> {
    let rows = q_all! { pool, "SELECT cm.channel_id, c.name, c.topic, c.kind, cm.notify_level FROM channel_members cm JOIN channels c ON c.id = cm.channel_id JOIN workspaces w ON w.id = c.workspace_id JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id WHERE cm.user_id = $1 AND c.workspace_id = $2 AND wm.deactivated_at IS NULL AND w.suspended_at IS NULL AND cm.notify_level <> 'inherit' ORDER BY CASE WHEN c.kind = 'direct' THEN 1 ELSE 0 END ASC, c.name ASC", user_id, workspace_id }?;
    let mut prefs: Vec<ChannelNotificationPreferenceDto> = rows.into_iter().map(|r| from_row! { r => ChannelNotificationPreferenceDto { channel_id, channel_name: "name", topic, kind, notify_level; participants = Vec::new() } }).collect();
    let direct_ids: Vec<Uuid> = prefs
        .iter()
        .filter(|p| p.kind == "direct")
        .map(|p| p.channel_id)
        .collect();
    if !direct_ids.is_empty() {
        let mut by_ch: HashMap<Uuid, Vec<ChannelParticipantDto>> = HashMap::new();
        for r in q_all! { pool, "SELECT cm.channel_id, u.id, u.display_name, u.avatar_file_id, u.title, u.profile_version FROM channel_members cm JOIN users u ON u.id = cm.user_id WHERE cm.channel_id = ANY($1) ORDER BY u.display_name ASC", &direct_ids }?
        {
            by_ch.entry(r.get("channel_id")).or_default().push(from_row! { r => ChannelParticipantDto { id, display_name, avatar_file_id, title, profile_version; online = false, status = None } });
        }
        for p in &mut prefs {
            if let Some(list) = by_ch.remove(&p.channel_id) {
                p.participants = list;
            }
        }
    }
    Ok(prefs)
}

pub async fn set_channel_notification_level(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
    level: &str,
) -> ApiResult<bool> {
    let mut tx = pool.begin().await?;
    match lock_channel_membership(&mut tx, channel_id, user_id).await {
        Err(ApiError::NotChannelMember) => return Ok(false),
        res => res?,
    }
    let n = q_exec! { &mut *tx, "UPDATE channel_members SET notify_level = $3 WHERE channel_id = $1 AND user_id = $2", channel_id, user_id, level }?.rows_affected();
    tx.commit().await?;
    Ok(n > 0)
}

#[allow(clippy::too_many_arguments)]
async fn change_password_inner(
    pool: &PgPool,
    user_id: Uuid,
    expected_tv: i32,
    expected_hash: &str,
    new_hash: &str,
    otp: Option<(Uuid, &str)>,
    caller_session_id: Option<Uuid>,
    jwt_secret: &str,
    access_ttl_seconds: i64,
    refresh_ttl_days: i64,
    refresh_sliding: bool,
    meta: &SessionMetadata,
) -> ApiResult<(i32, IssuedSession)> {
    let mut tx = pool.begin().await?;
    let lock_mode = if otp.is_some() {
        "FOR UPDATE"
    } else {
        "FOR NO KEY UPDATE"
    };
    let u = q_opt! { &mut *tx, sqlx::AssertSqlSafe(format!("SELECT token_version, password_hash, email_verified, lower(email) AS email_lower, email_version, deactivated_at FROM users WHERE id = $1 {lock_mode}")), user_id }?.ok_or(ApiError::Unauthorized)?;
    if u.get::<Option<DateTime<Utc>>, _>("deactivated_at")
        .is_some()
    {
        return Err(ApiError::Unauthorized);
    }
    let (locked_tv, locked_hash) =
        row_tuple! { u => "token_version": i32, "password_hash": String };
    if locked_tv != expected_tv || locked_hash != expected_hash {
        return Err(ApiError::Unauthorized);
    }
    bad_if! { otp.is_some() && !u.get::<bool, _>("email_verified") => ("email_not_verified", "请先验证你的邮箱后再修改密码"); }
    if let Some(sid) = caller_session_id
        && sc_opt! { &mut *tx, "SELECT 1 FROM user_sessions WHERE id = $1 AND user_id = $2 AND token_version = $3 AND revoked_at IS NULL AND expires_at > now() AND (absolute_expires_at IS NULL OR absolute_expires_at > now()) FOR UPDATE", sid, user_id, locked_tv }?.map(|_: i32| ()).is_none()
    {
        return Err(ApiError::Unauthorized);
    }
    if let Some((otp_id, code)) = otp {
        crate::email_tokens::consume_password_change_otp_in_tx(
            &mut tx,
            user_id,
            otp_id,
            code,
            &u.get::<String, _>("email_lower"),
            u.get("email_version"),
        )
        .await?;
    }
    let email_lower: String = u.get("email_lower");
    let next_tv: i32 = sc_one! { &mut *tx, "UPDATE users SET password_hash = $2, token_version = token_version + 1, auth_revoked_at = clock_timestamp() WHERE id = $1 RETURNING token_version", user_id, new_hash }?;
    q_exec! { &mut *tx, "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind IN ('reset', 'reset_otp', 'recovery', 'password_change') AND used_at IS NULL", user_id }?;
    q_exec! { &mut *tx, "DELETE FROM oauth_identities WHERE user_id = $1", user_id }?;
    q_exec! { &mut *tx, "DELETE FROM oauth_login_attempts WHERE lower(identity->'email'->>'address') = $1", &email_lower }?;
    q_exec! { &mut *tx, "DELETE FROM sso_auth_attempts WHERE lower(verified_email) = $1", &email_lower }?;
    crate::auth::revoke_all_user_sessions_in_tx(&mut tx, user_id).await?;
    let issued = crate::auth::create_session_in_tx(
        &mut tx,
        jwt_secret,
        user_id,
        next_tv,
        access_ttl_seconds,
        refresh_ttl_days,
        refresh_sliding,
        meta,
    )
    .await?;
    tx.commit().await?;
    Ok((next_tv, issued))
}

pub(crate) async fn insert_user_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    email: &str,
    password_hash: &str,
    display_name: &str,
    email_verified: bool,
) -> ApiResult<UserDto> {
    let user_id = Uuid::new_v4();
    let stored_email: String = sc_one! { &mut **tx, "INSERT INTO users (id, email, display_name, password_hash, email_verified, email_reset_blocked) VALUES ($1, lower($2), $3, $4, $5, false) RETURNING email", user_id, email.trim(), display_name, password_hash, email_verified }
        .map_err(|e| map_constraint_conflict(e, "users_email_lower_idx", "email_taken", "这个邮箱已经注册"))?;
    Ok(mk! { => UserDto {
        id: user_id, email: stored_email, display_name: display_name.to_string(),
        email_verified, avatar_file_id: None, title: None, profile_version: 0,
    } })
}

pub(crate) async fn lock_active_user_auth_state(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
) -> ApiResult<ActiveUserAuthState> {
    let sql = format!(
        "SELECT u.email, lower(u.email) AS email_lower, u.display_name, u.avatar_file_id, u.title, u.profile_version, u.email_version, u.token_version, u.password_hash, u.email_verified, (u.email_reset_blocked OR (u.email_version = 1 AND {LEGACY_GITHUB_ONLY_COND})) AS effective_email_reset_blocked, lower(u.recovery_email) AS recovery_email_lower, COALESCE(u.deactivated_at, u.platform_deactivated_at) AS deactivated_at, u.default_workspace_pending, u.auth_revoked_at FROM users u WHERE u.id = $1 FOR NO KEY UPDATE"
    );
    let r =
        q_opt! { &mut **tx, sqlx::AssertSqlSafe(sql), user_id }?.ok_or(ApiError::Unauthorized)?;
    bad_if! { r.get::<Option<DateTime<Utc>>, _>("deactivated_at").is_some() => ("account_deactivated", "该账号已被管理员停用"); }
    Ok(from_row! { r => ActiveUserAuthState {
        email, email_lower, display_name, avatar_file_id, title, profile_version, email_version, token_version,
        password_hash, email_verified, email_reset_blocked: "effective_email_reset_blocked", recovery_email_lower, default_workspace_pending, auth_revoked_at
    } })
}

pub(crate) async fn set_recovery_email_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    new_email: &str,
) -> ApiResult<(UserDto, String, i32, UserEmailStatus)> {
    let normalized = crate::auth::normalize_email(new_email)
        .ok_or_else(|| ApiError::bad_request("invalid_email", "请输入有效邮箱"))?;
    let cur = lock_active_user_auth_state(tx, user_id).await?;
    let cand_lower: String = sc_one! { &mut **tx, "SELECT lower($1)", &normalized }?;
    bad_if! { cur.email_lower == cand_lower && cur.recovery_email_lower.as_deref() != Some(cand_lower.as_str()) => ("recovery_email_unchanged", "请指定与当前邮箱不同的新恢复邮箱"); }
    // Security (X-a83208a995, X-9d6fa0b90b & X-2fef711017): Rebinding a recovery email must
    // immediately invalidate any pre-existing password, bump `token_version`, stamp
    // `auth_revoked_at`, purge pending OAuth attempts, revoke all active sessions, and delete
    // registered push devices in the same transaction.
    let r = q_one! { &mut **tx, sqlx::AssertSqlSafe(format!("UPDATE users SET email = $2, email_verified = false, email_reset_blocked = true, recovery_email = $2, email_version = email_version + 1, token_version = token_version + 1, password_hash = '!recovery', auth_revoked_at = clock_timestamp() WHERE id = $1 RETURNING {USER_COLS}, lower(email) AS email_lower, email_version, email_reset_blocked, lower(recovery_email) AS recovery_email_lower")), user_id, &cand_lower }
        .map_err(|e| map_constraint_conflict(e, "users_email_lower_idx", "email_taken", "这个邮箱已经注册"))?;
    q_exec! { &mut **tx, "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind IN ('verify', 'verify_otp', 'reset', 'reset_otp', 'recovery', 'password_change') AND used_at IS NULL", user_id }?;
    q_exec! { &mut **tx, "DELETE FROM oauth_identities WHERE user_id = $1", user_id }?;
    q_exec! { &mut **tx, "DELETE FROM oauth_login_attempts WHERE lower(identity->'email'->>'address') IN ($1, $2)", &cur.email_lower, &cand_lower }?;
    q_exec! { &mut **tx, "DELETE FROM sso_auth_attempts WHERE lower(verified_email) IN ($1, $2)", &cur.email_lower, &cand_lower }?;
    crate::auth::revoke_all_user_sessions_in_tx(tx, user_id).await?;
    q_exec! { &mut **tx, "DELETE FROM push_devices WHERE user_id = $1", user_id }?;
    let (email_lower, email_version) =
        row_tuple! { r => "email_lower": String, "email_version": i32 };
    let status = from_row! { r => UserEmailStatus { email, email_lower, email_verified, email_reset_blocked, recovery_email_lower } };
    Ok((user_dto(&r), email_lower, email_version, status))
}

pub async fn connect_recovery_cli_pool(
    db_url: &str,
    db_schema: Option<&str>,
) -> anyhow::Result<PgPool> {
    use anyhow::{Context, ensure};
    let schema = db_schema
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let mut opts = sqlx::postgres::PgPoolOptions::new().max_connections(2);
    if let Some(ref s) = schema {
        ensure!(
            s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'),
            "DATABASE_SCHEMA must contain only ASCII alphanumeric characters and underscores"
        );
        let q = format!("SET search_path TO \"{s}\";");
        opts = opts.after_connect(move |conn, _| {
            let q = q.clone();
            Box::pin(async move { conn.execute(sqlx::AssertSqlSafe(q)).await.map(|_| ()) })
        });
    }
    let pool = opts
        .connect(db_url)
        .await
        .context("failed to connect to Postgres")?;
    if let Some(ref s) = schema {
        let exists: bool = sc_one! { &pool, "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname = $1)", s }.context("failed to verify DATABASE_SCHEMA existence")?;
        ensure!(exists, "DATABASE_SCHEMA `{s}` does not exist");
        for tbl in ["users", "email_tokens", "oauth_identities"] {
            let ok: bool = sc_one! { &pool, "SELECT EXISTS (SELECT 1 FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND c.relname = $2 AND c.relkind IN ('r', 'p'))", s, tbl }
                .with_context(|| format!("failed to verify table `{s}.{tbl}`"))?;
            ensure!(ok, "required recovery table `{s}.{tbl}` does not exist");
        }
        let cols_ok: bool = sc_one! { &pool, "SELECT count(*) = 5 FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid = a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1 AND a.attnum > 0 AND NOT a.attisdropped AND ((c.relname = 'users' AND a.attname IN ('email_reset_blocked', 'recovery_email', 'email_version')) OR (c.relname = 'email_tokens' AND a.attname IN ('target_email', 'email_version')))", s }
            .with_context(|| format!("failed to verify recovery schema version on `{s}`"))?;
        ensure!(
            cols_ok,
            "schema `{s}` is missing migration 0032 recovery columns; run migrations first"
        );
    }
    Ok(pool)
}

async fn insert_owned_workspace_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    name: String,
    slug_ws_len: usize,
    default_channel_name: &str,
) -> ApiResult<WorkspaceDto> {
    let ws_id = Uuid::new_v4();
    let ch_name = normalize_default_channel_name(default_channel_name);
    let slug = format!(
        "ws-{}-{}",
        &user_id.simple().to_string()[..8],
        &ws_id.simple().to_string()[..slug_ws_len]
    );
    q_exec! { &mut **tx, "INSERT INTO workspaces (id, name, slug, created_by) VALUES ($1, $2, $3, $4)", ws_id, &name, &slug, user_id }?;
    q_exec! { &mut **tx, "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'owner')", ws_id, user_id }?;
    q_exec! { &mut **tx, "UPDATE users SET default_workspace_pending = FALSE WHERE id = $1", user_id }?;
    insert_channel_with_creator_in_tx(
        tx,
        Uuid::new_v4(),
        ws_id,
        &ch_name,
        "团队公告与日常同步",
        "public",
        user_id,
    )
    .await?;
    let mut plans_cfg: crate::dynamic_config::PlansDomainConfig = sc_opt! {
        &mut **tx,
        "SELECT config_public FROM platform_settings WHERE domain = 'plans'"
    }?
    .and_then(|v: Value| {
        crate::dynamic_config::PlansDomainConfig::from_json_with_env_overrides(&v).ok()
    })
    .unwrap_or_else(crate::dynamic_config::PlansDomainConfig::default_with_env_overrides);
    let billing_enabled = sc_opt! {
        &mut **tx,
        "SELECT config_public FROM platform_settings WHERE domain = 'billing'"
    }?
    .and_then(|v: Value| v.get("enabled").and_then(Value::as_bool))
    .unwrap_or(false);
    plans_cfg.self_hosted_unrestricted = plans_cfg.is_self_hosted_unrestricted(billing_enabled);
    if !plans_cfg.self_hosted_unrestricted && plans_cfg.is_cloud_trial_enabled() {
        crate::billing::provision_trial_workspace_in_tx(tx, ws_id, &plans_cfg).await?;
    }
    Ok(mk! { => WorkspaceDto { id: ws_id, name, slug, version: 1 } })
}

pub async fn create_workspace_for_user(
    pool: &PgPool,
    user_id: Uuid,
    raw_name: &str,
    default_channel_name: &str,
    require_verify_for_create_ws: bool,
    max_free_workspaces_per_user: i64,
) -> ApiResult<WorkspaceDto> {
    let name = normalize_workspace_name(raw_name)?;
    let mut tx = pool.begin().await?;
    let st = lock_active_user_auth_state(&mut tx, user_id).await?;
    let guest_only: bool = sc_one! {
        &mut *tx,
        "SELECT EXISTS (
             SELECT 1 FROM memberships
             WHERE user_id = $1 AND role = 'guest' AND deactivated_at IS NULL
         ) AND NOT EXISTS (
             SELECT 1 FROM memberships
             WHERE user_id = $1 AND role <> 'guest' AND deactivated_at IS NULL
         )",
        user_id
    }?;
    if guest_only {
        return Err(ApiError::forbidden(
            "guest_workspace_create_forbidden",
            "外部访客账号无法创建新工作区",
        ));
    }
    bad_if! { require_verify_for_create_ws && !st.email_verified => ("email_not_verified", "创建工作区前请先完成邮箱验证"); }
    // Prevent an SSO-enforced single-workspace user/owner from creating a second workspace,
    // which would immediately trigger cross-workspace SSO blocking on their next SSO login.
    match crate::sso::ensure_user_not_sso_enforced_in_tx(&mut tx, user_id, &st.email_lower).await {
        Ok(()) => {}
        Err(err) if err.code() == "sso_enforced" => {
            return Err(ApiError::conflict(
                "sso_enforce_single_workspace_only",
                "当前账号受企业强制 SSO 策略约束，无法创建新工作区以免触发跨工作区 SSO 登录拦截",
            ));
        }
        Err(e) => return Err(e),
    }
    if max_free_workspaces_per_user >= 0 {
        let n: i64 = sc_one! { &mut *tx, "SELECT COUNT(*)::bigint FROM workspaces w LEFT JOIN workspace_quotas wq ON wq.workspace_id = w.id WHERE w.created_by = $1 AND (COALESCE(wq.plan_tier, 'free') = 'free' OR wq.lifecycle_status IN ('trialing', 'read_only_frozen'))", user_id }?;
        bad_if! { n >= max_free_workspaces_per_user => ("workspace_limit_reached", "已达到免费工作区创建数量上限"); }
    }
    let ws = insert_owned_workspace_in_tx(&mut tx, user_id, name, 12, default_channel_name).await?;
    tx.commit().await?;
    Ok(ws)
}

pub async fn update_group_direct_title(
    pool: &PgPool,
    channel_id: Uuid,
    actor_id: Uuid,
    raw_title: &str,
) -> ApiResult<Vec<Uuid>> {
    let title = raw_title.trim();
    bad_if! { title.chars().count() > 80 => ("name_length", "频道名需在 1–80 个字符之间"); }
    let mut tx = pool.begin().await?;
    match lock_channel_membership(&mut tx, channel_id, actor_id).await {
        Err(ApiError::NotChannelMember) => return Err(ApiError::Forbidden),
        res => res?,
    }
    let ch_ws: Option<Uuid> =
        sc_opt! { &mut *tx, "SELECT workspace_id FROM channels WHERE id = $1", channel_id }?;
    if let Some(ws_id) = ch_ws {
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws_id).await?;
    }
    let dm_key: Option<String> = sc_opt! { &mut *tx, "SELECT dm_key FROM channels WHERE id = $1 AND kind = 'direct' FOR NO KEY UPDATE", channel_id }?.flatten();
    let participants: Vec<Uuid> = sc_all! { &mut *tx, "SELECT user_id FROM channel_members WHERE channel_id = $1 ORDER BY user_id ASC", channel_id }?;
    let is_group_dm =
        participants.len() >= 3 || dm_key.as_deref().is_some_and(|k| k.starts_with("group:"));
    bad_if! { !is_group_dm => ("direct_channel_immutable", "1v1 私信不可重命名，仅支持多人私信自定义群名"); }
    q_exec! { &mut *tx, "UPDATE channels SET topic = $2 WHERE id = $1 AND kind = 'direct'", channel_id, title }?;
    tx.commit().await?;
    Ok(participants)
}

pub async fn public_channel_directory(
    pool: &PgPool,
    workspace_id: Uuid,
    user_id: Uuid,
) -> ApiResult<Vec<ChannelDirectoryItemDto>> {
    let Some(role) = workspace_role(pool, workspace_id, user_id).await? else {
        return Err(ApiError::Forbidden);
    };
    if role == "guest" {
        return Err(ApiError::forbidden(
            "guest_channel_directory_forbidden",
            "外部访客不可浏览工作区公开频道目录",
        ));
    }
    let rows = q_all! { pool, "SELECT c.id, c.workspace_id, c.name, c.topic, (SELECT count(*) FROM channel_members cm_all JOIN memberships m_all ON m_all.workspace_id = c.workspace_id AND m_all.user_id = cm_all.user_id WHERE cm_all.channel_id = c.id AND m_all.deactivated_at IS NULL) AS member_count, EXISTS (SELECT 1 FROM channel_members cm_me WHERE cm_me.channel_id = c.id AND cm_me.user_id = $2) AS joined FROM channels c WHERE c.workspace_id = $1 AND c.kind = 'public' ORDER BY c.name ASC", workspace_id, user_id }?;
    Ok(rows.into_iter().map(|r| from_row! { r => ChannelDirectoryItemDto { id, workspace_id, name, topic, member_count, joined } }).collect())
}

pub async fn join_public_channel_with_default(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
    default_channel_name: &str,
) -> ApiResult<(ChannelDto, bool)> {
    let brief = channel_brief(pool, channel_id).await?;
    let mut tx = pool.begin().await?;
    lock_workspace_memberships(&mut tx, brief.workspace_id, &[user_id]).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, brief.workspace_id).await?;
    let role: Option<String> = sc_opt! { &mut *tx, "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL", brief.workspace_id, user_id }?;
    if role.as_deref() == Some("guest") {
        return Err(ApiError::forbidden(
            "guest_cannot_join_channels",
            "外部访客仅可访问管理员授权的频道",
        ));
    }
    if lock_channel_name_and_kind(&mut tx, channel_id).await?.1 != "public" {
        return Err(ApiError::Forbidden);
    }
    let ins = q_opt! { &mut *tx, "INSERT INTO channel_members (channel_id, user_id, last_read_seq) SELECT id, $2, last_seq FROM channels WHERE id = $1 ON CONFLICT (channel_id, user_id) DO NOTHING RETURNING 1", channel_id, user_id }?;
    tx.commit().await?;
    let dto =
        channels_for_user_with_default(pool, brief.workspace_id, user_id, default_channel_name)
            .await?
            .into_iter()
            .find(|c| c.id == channel_id)
            .ok_or(ApiError::NotFound)?;
    Ok((dto, ins.is_some()))
}

pub struct LeaveChannelOutcome {
    pub workspace_id: Uuid,
    pub remaining_dm_members: Vec<Uuid>,
}

pub async fn leave_channel_detailed_with_default(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
    default_channel_name: &str,
) -> ApiResult<LeaveChannelOutcome> {
    let brief = channel_brief(pool, channel_id).await?;
    let mut tx = pool.begin().await?;
    lock_workspace_memberships(&mut tx, brief.workspace_id, &[user_id]).await?;
    // Lock `channel_members` row `FOR UPDATE` BEFORE `channels` so lock order
    // (`workspaces -> memberships -> channel_members -> channels`) matches
    // `create_message_detailed` and serializes against concurrent message writes (X-091fc55854).
    let is_mem = sc_opt! { &mut *tx, "SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2 FOR UPDATE", channel_id, user_id }?
        .map(|_: i32| ())
        .is_some();
    // `FOR NO KEY UPDATE` (leave only mutates `dm_key`, never PK `id`) stays
    // compatible with FK `FOR KEY SHARE` from concurrent note creates/shares.
    let row = q_opt! { &mut *tx, "SELECT name, kind, dm_key FROM channels WHERE id = $1 FOR NO KEY UPDATE", channel_id }?
        .ok_or(ApiError::NotFound)?;
    let (name, kind, dm_key) =
        row_tuple! { row => "name": String, "kind": String, "dm_key": Option<String> };
    if kind == "direct" {
        if !is_mem {
            return Err(ApiError::NotChannelMember);
        }
        let members: Vec<Uuid> = sc_all! { &mut *tx, "SELECT user_id FROM channel_members WHERE channel_id = $1 ORDER BY user_id ASC", channel_id }?;
        if !members.contains(&user_id) {
            return Err(ApiError::NotChannelMember);
        }
        let is_group_dm =
            members.len() >= 3 || dm_key.as_deref().is_some_and(|k| k.starts_with("group:"));
        bad_if! {
            !is_group_dm => ("direct_channel_membership_immutable", "1v1 私信不支持退出，请使用隐藏会话");
        }
        if !dm_key.as_deref().is_some_and(|k| k.starts_with("group:")) {
            let detached_key = format!("group:{channel_id}");
            q_exec! { &mut *tx, "UPDATE channels SET dm_key = $2 WHERE id = $1 AND kind = 'direct'", channel_id, detached_key }?;
        }
        q_exec! { &mut *tx, "DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2", channel_id, user_id }?;
        q_exec! { &mut *tx, "DELETE FROM drafts WHERE user_id = $1 AND channel_id = $2", user_id, channel_id }?;
        crate::schedules::cancel_user_scheduled_messages_in_channels_in_tx(
            &mut tx,
            user_id,
            &[channel_id],
            "channel_left",
        )
        .await?;
        tx.commit().await?;
        let remaining_dm_members = members.into_iter().filter(|id| *id != user_id).collect();
        return Ok(LeaveChannelOutcome {
            workspace_id: brief.workspace_id,
            remaining_dm_members,
        });
    }
    bad_if! {
        is_default_channel_name(&name, default_channel_name) => ("cannot_leave_general", "默认频道不可退出");
    }
    if !is_mem
        || q_exec! { &mut *tx, "DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2", channel_id, user_id }?.rows_affected() == 0
    {
        return Err(ApiError::NotChannelMember);
    }
    q_exec! { &mut *tx, "DELETE FROM drafts WHERE user_id = $1 AND channel_id = $2", user_id, channel_id }?;
    crate::schedules::cancel_user_scheduled_messages_in_channels_in_tx(
        &mut tx,
        user_id,
        &[channel_id],
        "channel_left",
    )
    .await?;
    tx.commit().await?;
    Ok(LeaveChannelOutcome {
        workspace_id: brief.workspace_id,
        remaining_dm_members: Vec::new(),
    })
}

pub async fn leave_channel_with_default(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
    default_channel_name: &str,
) -> ApiResult<Uuid> {
    Ok(
        leave_channel_detailed_with_default(pool, channel_id, user_id, default_channel_name)
            .await?
            .workspace_id,
    )
}

pub async fn hide_direct_channel(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
) -> ApiResult<Uuid> {
    let brief = channel_brief(pool, channel_id).await?;
    bad_if! { brief.kind != "direct" => ("only_direct_channel_can_hide", "仅私信支持从列表隐藏"); }
    let mut tx = pool.begin().await?;
    lock_channel_membership(&mut tx, channel_id, user_id).await?;
    // Acquire `FOR NO KEY UPDATE` on `channel_members` BEFORE locking `channels` so lock
    // order (`memberships -> channel_members -> channels`) matches `create_message_detailed`
    // and `leave_channel_detailed_with_default`, while still serializing against concurrent
    // `send_message` (`UPDATE channels SET last_seq = ...`) so an incoming message cannot
    // commit between reading `last_seq` and setting `hidden_at`.
    if sc_opt! { &mut *tx, "SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2 FOR NO KEY UPDATE", channel_id, user_id }?
        .map(|_: i32| ())
        .is_none()
    {
        return Err(ApiError::NotChannelMember);
    }
    let last_seq: i64 = sc_opt! { &mut *tx, "SELECT last_seq FROM channels WHERE id = $1 AND kind = 'direct' FOR UPDATE", channel_id }?
        .ok_or(ApiError::NotFound)?;
    q_exec! {
        &mut *tx,
        "UPDATE channel_members SET hidden_at = now(), last_read_seq = GREATEST(last_read_seq, $3), updated_at = now() WHERE channel_id = $1 AND user_id = $2",
        channel_id,
        user_id,
        last_seq
    }?;
    tx.commit().await?;
    Ok(brief.workspace_id)
}

pub async fn clear_direct_channel_history(
    pool: &PgPool,
    channel_id: Uuid,
    user_id: Uuid,
) -> ApiResult<(Uuid, i64, i64)> {
    let brief = channel_brief(pool, channel_id).await?;
    bad_if! { brief.kind != "direct" => ("only_direct_channel_can_clear", "仅私信支持清空聊天记录"); }
    let mut tx = pool.begin().await?;
    lock_channel_membership(&mut tx, channel_id, user_id).await?;
    if sc_opt! { &mut *tx, "SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2 FOR NO KEY UPDATE", channel_id, user_id }?
        .map(|_: i32| ())
        .is_none()
    {
        return Err(ApiError::NotChannelMember);
    }
    let last_seq: i64 = sc_opt! { &mut *tx, "SELECT last_seq FROM channels WHERE id = $1 AND kind = 'direct' FOR UPDATE", channel_id }?
        .ok_or(ApiError::NotFound)?;
    let row = q_opt! {
        &mut *tx,
        "UPDATE channel_members
         SET cleared_before_seq = GREATEST(cleared_before_seq, $3),
             last_read_seq = GREATEST(last_read_seq, $3),
             updated_at = now()
         WHERE channel_id = $1 AND user_id = $2
         RETURNING cleared_before_seq, last_read_seq",
        channel_id,
        user_id,
        last_seq
    }?
    .ok_or(ApiError::NotChannelMember)?;
    let (cleared_before_seq, last_read_seq) =
        row_tuple! { row => "cleared_before_seq": i64, "last_read_seq": i64 };
    tx.commit().await?;
    Ok((brief.workspace_id, cleared_before_seq, last_read_seq))
}

pub async fn deactivate_workspace_member(
    pool: &PgPool,
    workspace_id: Uuid,
    target_user_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<(Option<i32>, Vec<Uuid>)> {
    let mut tx = pool.begin().await?;
    let roles =
        lock_workspace_roles_for_seat_change(&mut tx, workspace_id, actor_id, target_user_id)
            .await?;
    check_member_target_moderation(&roles, actor_id, target_user_id, "不能停用工作区所有者")?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    q_exec! { &mut *tx, "UPDATE workspace_invites SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL", workspace_id, target_user_id }?;
    q_exec! { &mut *tx, "UPDATE siem_audit_tokens SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL", workspace_id, target_user_id }?;
    q_exec! { &mut *tx, "UPDATE analytics_api_tokens SET revoked_at = now() WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL", workspace_id, target_user_id }?;
    let target_email_lower: Option<String> =
        sc_opt! { &mut *tx, "SELECT lower(email) FROM users WHERE id = $1", target_user_id }?;
    q_exec! {
        &mut *tx,
        "UPDATE guest_magic_links SET revoked_at = now()
         WHERE workspace_id = $1
           AND consumed_at IS NULL
           AND revoked_at IS NULL
           AND (created_by = $2 OR user_id = $2 OR ($3::text IS NOT NULL AND lower(email) = $3))",
        workspace_id,
        target_user_id,
        target_email_lower.as_deref()
    }?;
    q_exec! {
        &mut *tx,
        "UPDATE data_export_jobs
         SET status = 'canceled',
             error_message = COALESCE(error_message, 'membership_revoked'),
             completed_at = COALESCE(completed_at, now())
         WHERE scope = 'personal'
           AND requested_by = $1
           AND status IN ('queued', 'running', 'ready')
           AND $2 = ANY(source_workspace_ids)",
        target_user_id,
        workspace_id
    }?;
    q_exec! {
        &mut *tx,
        "UPDATE data_import_jobs
         SET status = 'canceled',
             error_message = COALESCE(error_message, 'membership_revoked'),
             completed_at = COALESCE(completed_at, now())
         WHERE workspace_id = $1
           AND requested_by = $2
           AND status IN ('queued', 'running')",
        workspace_id,
        target_user_id
    }?;
    crate::schedules::cancel_user_scheduled_messages_in_workspace_in_tx(
        &mut tx,
        workspace_id,
        target_user_id,
        "member_deactivated",
    )
    .await?;
    lock_account_status(&mut tx, target_user_id).await?;
    let cids = sc_all! { &mut *tx, "SELECT cm.channel_id FROM channel_members cm JOIN channels c ON c.id = cm.channel_id WHERE c.workspace_id = $1 AND cm.user_id = $2", workspace_id, target_user_id }?;
    q_exec! { &mut *tx, "UPDATE memberships SET deactivated_at = COALESCE(deactivated_at, now()) WHERE workspace_id = $1 AND user_id = $2", workspace_id, target_user_id }?;
    let global_deactivation: Option<(i32, String)> = sqlx::query_as(
        "UPDATE users u
         SET deactivated_at = now(),
             token_version = token_version + 1,
             auth_revoked_at = clock_timestamp()
         WHERE u.id = $1
           AND u.deactivated_at IS NULL
           AND NOT EXISTS (SELECT 1 FROM memberships m WHERE m.user_id = u.id AND m.deactivated_at IS NULL)
         RETURNING u.token_version, lower(u.email)",
    )
    .bind(target_user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let bumped_tv = if let Some((tv, locked_email)) = global_deactivation {
        q_exec! { &mut *tx, "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND used_at IS NULL", target_user_id }?;
        q_exec! { &mut *tx, "DELETE FROM oauth_login_attempts WHERE lower(identity->'email'->>'address') = $1", &locked_email }?;
        q_exec! { &mut *tx, "DELETE FROM sso_auth_attempts WHERE lower(verified_email) = $1", &locked_email }?;
        crate::auth::revoke_all_user_sessions_in_tx(&mut tx, target_user_id).await?;
        Some(tv)
    } else {
        None
    };
    tx.commit().await?;
    Ok((bumped_tv, cids))
}

pub async fn reactivate_workspace_member_with_plans(
    pool: &PgPool,
    workspace_id: Uuid,
    target_user_id: Uuid,
    actor_id: Uuid,
    plans: &PlansDomainConfig,
) -> ApiResult<Vec<Uuid>> {
    let (cids, _) = reactivate_workspace_member_with_plans_and_analytics_unlinks(
        pool,
        workspace_id,
        target_user_id,
        actor_id,
        plans,
    )
    .await?;
    Ok(cids)
}

pub async fn reactivate_workspace_member_with_plans_and_analytics_unlinks(
    pool: &PgPool,
    workspace_id: Uuid,
    target_user_id: Uuid,
    actor_id: Uuid,
    plans: &PlansDomainConfig,
) -> ApiResult<(Vec<Uuid>, Vec<String>)> {
    let mut tx = pool.begin().await?;
    let roles =
        lock_workspace_roles_for_seat_change(&mut tx, workspace_id, actor_id, target_user_id)
            .await?;
    let actor_role = workspace_manager_role(&roles, actor_id)?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let target = roles.get(&target_user_id).ok_or(ApiError::NotFound)?;
    if actor_role == "admin" && target.name != "member" {
        return Err(ApiError::Forbidden);
    }
    let is_guest = target.name == "guest";
    if target.deactivated {
        enforce_workspace_seat_quota_in_tx(&mut tx, workspace_id, plans).await?;
    }
    let target_user_row: Option<(bool, String)> = sqlx::query_as(
        "SELECT (platform_deactivated_at IS NOT NULL), lower(email) FROM users WHERE id = $1 FOR NO KEY UPDATE",
    )
    .bind(target_user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((platform_banned, target_email_lower)) = target_user_row else {
        return Err(ApiError::NotFound);
    };
    if platform_banned {
        return Err(ApiError::forbidden(
            "account_platform_deactivated",
            "该账号已被平台全局封禁，工作区管理员无法重新启用",
        ));
    }
    // Security (REG-sso-owner-lockout & F-43df24a987): Never allow an external workspace admin
    // to reactivate a dormant membership for a user bound by another workspace's `enforce_sso`
    // policy (which would immediately break the victim's single-workspace enterprise SSO login).
    if target.deactivated {
        crate::sso::ensure_user_not_sso_enforced_outside_workspace_in_tx(
            &mut tx,
            target_user_id,
            &target_email_lower,
            workspace_id,
        )
        .await?;
    }
    q_exec! { &mut *tx, "UPDATE memberships SET deactivated_at = NULL WHERE workspace_id = $1 AND user_id = $2", workspace_id, target_user_id }?;
    let reactivated_user = q_exec! { &mut *tx, "UPDATE users SET deactivated_at = NULL WHERE id = $1 AND deactivated_at IS NOT NULL AND platform_deactivated_at IS NULL", target_user_id }?.rows_affected();
    if reactivated_user > 0 {
        q_exec! { &mut *tx, "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND used_at IS NULL", target_user_id }?;
    }
    let cids = sc_all! { &mut *tx, "SELECT cm.channel_id FROM channel_members cm JOIN channels c ON c.id = cm.channel_id WHERE c.workspace_id = $1 AND cm.user_id = $2 ORDER BY cm.channel_id ASC", workspace_id, target_user_id }?;
    // Reactivating a Guest with retained channel memberships must unlink Pulse and Beacon
    // alert channels on those channels to prevent alert leakage (Round-2 High #6).
    let unlinked_analytics_sites: Vec<String> = if is_guest && !cids.is_empty() {
        sqlx::query(
            "SELECT id FROM channels WHERE id = ANY($1::uuid[]) ORDER BY id ASC FOR UPDATE",
        )
        .bind(&cids)
        .fetch_all(&mut *tx)
        .await?;
        crate::monitor::unbind_alert_channels_in_tx(&mut tx, workspace_id, &cids).await?;
        sqlx::query_scalar(
            "UPDATE analytics_sites
             SET linked_channel_id = NULL, push_alerts_enabled = false, updated_at = now()
             WHERE workspace_id = $1 AND linked_channel_id = ANY($2::uuid[]) AND deleted_at IS NULL
             RETURNING id",
        )
        .bind(workspace_id)
        .bind(&cids)
        .fetch_all(&mut *tx)
        .await?
    } else {
        Vec::new()
    };
    tx.commit().await?;
    Ok((cids, unlinked_analytics_sites))
}

pub async fn user_privacy_flags(pool: &PgPool, user_id: Uuid) -> ApiResult<(bool, bool)> {
    let r = q_opt! { pool, "SELECT NOT (jsonb_typeof(data->'privacy') = 'object' AND lower(COALESCE(data->'privacy'->>'show_online_status', 'true')) = 'false') AS show_online_status, NOT (jsonb_typeof(data->'privacy') = 'object' AND lower(COALESCE(data->'privacy'->>'show_typing_indicator', 'true')) = 'false') AS show_typing_indicator FROM user_preferences WHERE user_id = $1", user_id }?;
    Ok(r.map_or(
        (true, true),
        |r| row_tuple! { r => "show_online_status", "show_typing_indicator" },
    ))
}

pub async fn hidden_online_user_ids(pool: &PgPool, user_ids: &[Uuid]) -> ApiResult<HashSet<Uuid>> {
    if user_ids.is_empty() {
        return Ok(HashSet::new());
    }
    Ok(sc_all! { pool, "SELECT user_id FROM user_preferences WHERE user_id = ANY($1) AND jsonb_typeof(data->'privacy') = 'object' AND lower(COALESCE(data->'privacy'->>'show_online_status', 'true')) = 'false'", user_ids }?.into_iter().collect())
}

pub async fn purge_soft_deleted_messages(pool: &PgPool, retention_days: i32) -> ApiResult<u64> {
    if retention_days <= 0 {
        return Ok(0);
    }
    let mut tx = pool.begin().await?;
    let candidate_file_ids: Vec<Uuid> = sc_all! {
        &mut *tx,
        "WITH RECURSIVE to_purge AS (
             SELECT id, body FROM messages WHERE deleted_at IS NOT NULL AND deleted_at < now() - make_interval(days => $1)
             UNION SELECT child.id, child.body FROM messages child INNER JOIN to_purge parent ON child.parent_id = parent.id
         )
         SELECT DISTINCT (att->>'file_id')::uuid
         FROM to_purge p,
              LATERAL jsonb_array_elements(COALESCE(p.body->'attachments', '[]'::jsonb)) AS att
         WHERE jsonb_typeof(p.body->'attachments') = 'array'
           AND (att->>'file_id') ~* '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'",
        retention_days
    }?;
    let purged: i64 = sc_one! {
        &mut *tx,
        "WITH RECURSIVE to_purge AS (
             SELECT id, channel_id, seq FROM messages WHERE deleted_at IS NOT NULL AND deleted_at < now() - make_interval(days => $1)
             UNION SELECT child.id, child.channel_id, child.seq FROM messages child INNER JOIN to_purge parent ON child.parent_id = parent.id
         ),
         scrubbed_events AS (
             UPDATE channel_events ce SET payload = (ce.payload - 'body') || jsonb_build_object('purged', true)
             FROM to_purge p WHERE ce.channel_id = p.channel_id AND (ce.seq = p.seq OR ce.payload->>'message_id' = p.id::text)
         ),
         deleted_messages AS (DELETE FROM messages WHERE id IN (SELECT id FROM to_purge) RETURNING id)
         SELECT COUNT(*)::bigint FROM to_purge",
        retention_days
    }?;
    crate::files::reclaim_unreferenced_attachment_files_in_tx(&mut tx, None, &candidate_file_ids)
        .await?;
    tx.commit().await?;
    Ok(u64::try_from(purged).unwrap_or(0))
}

async_fns! {
    pub fn find_user_by_id(pool: &PgPool, user_id: Uuid) -> ApiResult<Option<UserDto>>
        => async { Ok(q_opt! { pool, sqlx::AssertSqlSafe(format!("SELECT {USER_COLS} FROM users WHERE id = $1")), user_id }?.map(|r| user_dto(&r))) };
    pub fn workspace_role(pool: &PgPool, workspace_id: Uuid, user_id: Uuid) -> ApiResult<Option<String>>
        => async { Ok(sc_opt! { pool, "SELECT m.role FROM memberships m JOIN workspaces w ON w.id = m.workspace_id WHERE m.workspace_id = $1 AND m.user_id = $2 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL", workspace_id, user_id }?) };
    pub fn channel_brief(pool: &PgPool, channel_id: Uuid) -> ApiResult<ChannelBrief>
        => async { let r = q_opt! { pool, "SELECT id, workspace_id, created_by, name, kind FROM channels WHERE id = $1", channel_id }?.ok_or(ApiError::NotFound)?; Ok(from_row! { r => ChannelBrief { id, workspace_id, created_by, name, kind } }) };
    fn lock_workspace_roles<'a>(tx: &mut Transaction<'a, Postgres>, workspace_id: Uuid, actor_id: Uuid, target_user_id: Uuid) -> ApiResult<HashMap<Uuid, LockedWorkspaceRole>>
        => lock_workspace_roles_with_mode(tx, workspace_id, actor_id, target_user_id, false);
    fn lock_workspace_roles_for_seat_change<'a>(tx: &mut Transaction<'a, Postgres>, workspace_id: Uuid, actor_id: Uuid, target_user_id: Uuid) -> ApiResult<HashMap<Uuid, LockedWorkspaceRole>>
        => lock_workspace_roles_with_mode(tx, workspace_id, actor_id, target_user_id, true);
    fn lock_account_status<'a>(tx: &mut Transaction<'a, Postgres>, user_id: Uuid) -> ApiResult<Option<bool>>
        => async { Ok(sc_opt! { &mut **tx, "SELECT deactivated_at IS NOT NULL FROM users WHERE id = $1 FOR NO KEY UPDATE", user_id }?) };
    fn lock_channel_name_and_kind<'a>(tx: &mut Transaction<'a, Postgres>, channel_id: Uuid) -> ApiResult<(String, String)>
        => async { sqlx::query_as("SELECT name, kind FROM channels WHERE id = $1 FOR NO KEY UPDATE").bind(channel_id).fetch_optional(&mut **tx).await?.ok_or(ApiError::NotFound) };
    pub fn workspace_ids_for_user(pool: &PgPool, user_id: Uuid) -> ApiResult<Vec<Uuid>>
        => async { Ok(sc_all! { pool, "SELECT m.workspace_id FROM memberships m JOIN workspaces w ON w.id = m.workspace_id WHERE m.user_id = $1 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL", user_id }?) };
    pub fn workspace_roles_for_user(pool: &PgPool, user_id: Uuid) -> ApiResult<HashMap<Uuid, String>>
        => async {
            let rows: Vec<(Uuid, String)> = sqlx::query_as("SELECT m.workspace_id, m.role FROM memberships m JOIN workspaces w ON w.id = m.workspace_id WHERE m.user_id = $1 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL")
                .bind(user_id)
                .fetch_all(pool)
                .await?;
            Ok(rows.into_iter().collect())
        };
    pub fn channel_ids_for_user(pool: &PgPool, user_id: Uuid) -> ApiResult<Vec<Uuid>>
        => async { Ok(sc_all! { pool, sqlx::AssertSqlSafe(format!("SELECT cm.channel_id {ACTIVE_CHAN_MEMBER_FROM} WHERE cm.user_id = $1 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL")), user_id }?) };
    pub fn workspace_channel_ids_for_user(pool: &PgPool, workspace_id: Uuid, user_id: Uuid) -> ApiResult<Vec<Uuid>>
        => async { Ok(sc_all! { pool, sqlx::AssertSqlSafe(format!("SELECT cm.channel_id {ACTIVE_CHAN_MEMBER_FROM} WHERE c.workspace_id = $1 AND cm.user_id = $2 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL")), workspace_id, user_id }?) };
    pub fn channel_member_workspace(pool: &PgPool, channel_id: Uuid, user_id: Uuid) -> ApiResult<Option<Uuid>>
        => async { Ok(sc_opt! { pool, sqlx::AssertSqlSafe(format!("SELECT c.workspace_id {ACTIVE_CHAN_MEMBER_FROM} WHERE cm.channel_id = $1 AND cm.user_id = $2 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL")), channel_id, user_id }?) };
    pub fn channel_member_cleared_before_seq(pool: &PgPool, channel_id: Uuid, user_id: Uuid) -> ApiResult<Option<i64>>
        => async { Ok(sc_opt! { pool, sqlx::AssertSqlSafe(format!("SELECT cm.cleared_before_seq {ACTIVE_CHAN_MEMBER_FROM} WHERE cm.channel_id = $1 AND cm.user_id = $2 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL")), channel_id, user_id }?) };
    pub fn is_channel_member(pool: &PgPool, channel_id: Uuid, user_id: Uuid) -> ApiResult<bool>
        => async { Ok(channel_member_workspace(pool, channel_id, user_id).await?.is_some()) };
    pub(crate) fn lock_channel_membership<'a>(tx: &mut Transaction<'a, Postgres>, channel_id: Uuid, user_id: Uuid) -> ApiResult<()>
        => async { sc_opt! { &mut **tx, sqlx::AssertSqlSafe(format!("SELECT 1 {ACTIVE_CHAN_MEMBER_FROM} WHERE cm.channel_id = $1 AND cm.user_id = $2 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL FOR SHARE OF m FOR KEY SHARE OF cm")), channel_id, user_id }?.map(|_: i32| ()).ok_or(ApiError::NotChannelMember) };
    pub(crate) fn lock_channel_membership_access<'a>(tx: &mut Transaction<'a, Postgres>, channel_id: Uuid, user_id: Uuid) -> ApiResult<(Uuid, i64)>
        => async { sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT c.workspace_id, cm.cleared_before_seq {ACTIVE_CHAN_MEMBER_FROM} WHERE cm.channel_id = $1 AND cm.user_id = $2 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL FOR SHARE OF m FOR KEY SHARE OF cm"))).bind(channel_id).bind(user_id).fetch_optional(&mut **tx).await?.ok_or(ApiError::NotChannelMember) };
    pub(crate) fn lock_channel_membership_access_with_kind<'a>(tx: &mut Transaction<'a, Postgres>, channel_id: Uuid, user_id: Uuid) -> ApiResult<(Uuid, i64, String)>
        => async { sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT c.workspace_id, cm.cleared_before_seq, c.kind {ACTIVE_CHAN_MEMBER_FROM} WHERE cm.channel_id = $1 AND cm.user_id = $2 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL FOR SHARE OF m FOR KEY SHARE OF cm"))).bind(channel_id).bind(user_id).fetch_optional(&mut **tx).await?.ok_or(ApiError::NotChannelMember) };
    pub fn register_user_with_workspace_policy(pool: &PgPool, email: &str, password: &str, display_name: &str, require_verify_for_create_ws: bool) -> ApiResult<(UserDto, Vec<WorkspaceDto>)>
        => async { let hash = crate::auth::hash_password_limited(password).await?; register_user_with_hashed_password_and_policy(pool, email, &hash, display_name, require_verify_for_create_ws, "general").await };
    pub fn password_hash_for_user(pool: &PgPool, user_id: Uuid) -> ApiResult<Option<String>>
        => async { Ok(sc_opt! { pool, "SELECT password_hash FROM users WHERE id = $1", user_id }?) };
    pub fn user_credentials_for_change(pool: &PgPool, user_id: Uuid) -> ApiResult<Option<(i32, String)>>
        => async { Ok(sqlx::query_as("SELECT token_version, password_hash FROM users WHERE id = $1 AND deactivated_at IS NULL").bind(user_id).fetch_optional(pool).await?) };
    pub fn user_credentials_and_email_for_change(pool: &PgPool, user_id: Uuid) -> ApiResult<Option<UserChangePasswordState>>
        => async { Ok(q_opt! { pool, "SELECT token_version, password_hash, email_verified, lower(email) AS email_lower, email_version FROM users WHERE id = $1 AND deactivated_at IS NULL", user_id }?.map(|r| from_row! { r => UserChangePasswordState { token_version, password_hash, email_verified, email_lower, email_version } })) };
    pub fn find_user_email_status(pool: &PgPool, user_id: Uuid) -> ApiResult<Option<UserEmailStatus>>
        => async { Ok(q_opt! { pool, sqlx::AssertSqlSafe(format!("SELECT u.email, lower(u.email) AS email_lower, u.email_verified, (u.email_reset_blocked OR (u.email_version = 1 AND {LEGACY_GITHUB_ONLY_COND})) AS effective_email_reset_blocked, lower(u.recovery_email) AS recovery_email_lower FROM users u WHERE u.id = $1 AND u.deactivated_at IS NULL AND u.platform_deactivated_at IS NULL")), user_id }?.map(|r| from_row! { r => UserEmailStatus { email, email_lower, email_verified, email_reset_blocked: "effective_email_reset_blocked", recovery_email_lower } })) };
    #[allow(dead_code)]
    pub(crate) fn lock_active_user_credentials<'a>(tx: &mut Transaction<'a, Postgres>, user_id: Uuid) -> ApiResult<(i32, String)>
        => async { let st = lock_active_user_auth_state(tx, user_id).await?; Ok((st.token_version, st.password_hash)) };
    pub fn set_recovery_email(pool: &PgPool, user_id: Uuid, new_email: &str) -> ApiResult<UserDto>
        => async { let mut tx = pool.begin().await?; let (user, _, _, _) = set_recovery_email_in_tx(&mut tx, user_id, new_email).await?; tx.commit().await?; Ok(user) };
    pub fn list_legacy_github_only_accounts(pool: &PgPool) -> anyhow::Result<Vec<(Uuid, String, String)>>
        => async { Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!("SELECT u.id, u.email, u.display_name FROM users u WHERE u.deactivated_at IS NULL AND {LEGACY_GITHUB_ONLY_COND} ORDER BY u.created_at ASC"))).fetch_all(pool).await?) };
    pub(crate) fn create_default_workspace_in_tx<'a>(tx: &mut Transaction<'a, Postgres>, user: &UserDto) -> ApiResult<WorkspaceDto>
        => create_default_workspace_with_channel_in_tx(tx, user, "general");
    pub(crate) fn create_default_workspace_with_channel_in_tx<'a>(tx: &mut Transaction<'a, Postgres>, user: &UserDto, default_channel_name: &str) -> ApiResult<WorkspaceDto>
        => insert_owned_workspace_in_tx(tx, user.id, format!("{} 的工作区", user.display_name), 4, default_channel_name);
    pub fn update_user_profile(pool: &PgPool, user_id: Uuid, display_name: Option<&str>, avatar_file_id: Option<Uuid>) -> ApiResult<UserDto>
        => update_user_profile_with_max_avatar(pool, user_id, display_name, avatar_file_id.map(Some), None, 2 * 1024 * 1024);
    pub fn channels_for_user(pool: &PgPool, workspace_id: Uuid, user_id: Uuid) -> ApiResult<Vec<ChannelDto>>
        => channels_for_user_with_default(pool, workspace_id, user_id, "general");
    pub fn update_channel_row(pool: &PgPool, channel_id: Uuid, actor_id: Uuid, name: Option<&str>, topic: Option<&str>, kind: Option<&str>) -> ApiResult<Vec<Uuid>>
        => update_channel_row_with_default(pool, channel_id, actor_id, name, topic, kind, "general");
    pub fn delete_channel_row(pool: &PgPool, channel_id: Uuid, actor_id: Uuid) -> ApiResult<Vec<Uuid>>
        => delete_channel_row_with_default(pool, channel_id, actor_id, "general");
    pub fn add_workspace_member(pool: &PgPool, workspace_id: Uuid, target_user_id: Uuid, actor_id: Uuid) -> ApiResult<bool>
        => add_workspace_member_with_plans(pool, workspace_id, target_user_id, actor_id, &PlansDomainConfig::default());
    pub fn remove_workspace_member(pool: &PgPool, workspace_id: Uuid, target_user_id: Uuid, actor_id: Uuid) -> ApiResult<Vec<Uuid>>
        => async { Ok(remove_workspace_member_with_outcome(pool, workspace_id, target_user_id, actor_id).await?.removed_channels) };
    pub fn create_channel(pool: &PgPool, workspace_id: Uuid, user_id: Uuid, name: &str, topic: &str, kind: &str) -> ApiResult<ChannelDto>
        => create_channel_with_default(pool, workspace_id, user_id, name, topic, kind, "general");
    pub fn create_direct_channel(pool: &PgPool, workspace_id: Uuid, creator_id: Uuid, user_ids: &[Uuid]) -> ApiResult<ChannelDto>
        => create_direct_channel_with_limit(pool, workspace_id, creator_id, user_ids, 8);
    #[allow(dead_code)]
    pub fn ensure_default_workspace_for_verified_user(pool: &PgPool, user_id: Uuid) -> ApiResult<Option<WorkspaceDto>>
        => ensure_default_workspace_for_verified_user_inner(pool, user_id, "general", false);
    pub fn ensure_default_workspace_for_verified_user_with_channel(pool: &PgPool, user_id: Uuid, default_channel_name: &str) -> ApiResult<Option<WorkspaceDto>>
        => ensure_default_workspace_for_verified_user_inner(pool, user_id, default_channel_name, false);
    pub fn ensure_pending_default_workspace_for_verified_user_with_channel(pool: &PgPool, user_id: Uuid, default_channel_name: &str) -> ApiResult<Option<WorkspaceDto>>
        => ensure_default_workspace_for_verified_user_inner(pool, user_id, default_channel_name, true);
    pub fn join_public_channel(pool: &PgPool, channel_id: Uuid, user_id: Uuid) -> ApiResult<(ChannelDto, bool)>
        => join_public_channel_with_default(pool, channel_id, user_id, "general");
    pub fn leave_channel(pool: &PgPool, channel_id: Uuid, user_id: Uuid) -> ApiResult<Uuid>
        => leave_channel_with_default(pool, channel_id, user_id, "general");
    pub fn reactivate_workspace_member(pool: &PgPool, workspace_id: Uuid, target_user_id: Uuid, actor_id: Uuid) -> ApiResult<Vec<Uuid>>
        => reactivate_workspace_member_with_plans(pool, workspace_id, target_user_id, actor_id, &PlansDomainConfig::default());
    #[allow(clippy::too_many_arguments)]
    pub fn change_password(pool: &PgPool, user_id: Uuid, expected_token_version: i32, expected_password_hash: &str, new_hash: &str, caller_session_id: Option<Uuid>, jwt_secret: &str, access_ttl_seconds: i64, refresh_ttl_days: i64, refresh_sliding: bool, meta: &SessionMetadata) -> ApiResult<(i32, IssuedSession)>
        => change_password_inner(pool, user_id, expected_token_version, expected_password_hash, new_hash, None, caller_session_id, jwt_secret, access_ttl_seconds, refresh_ttl_days, refresh_sliding, meta);
    #[allow(clippy::too_many_arguments)]
    pub fn change_password_with_otp(pool: &PgPool, user_id: Uuid, expected_token_version: i32, expected_password_hash: &str, new_hash: &str, otp_token_id: Uuid, verification_code: &str, caller_session_id: Option<Uuid>, jwt_secret: &str, access_ttl_seconds: i64, refresh_ttl_days: i64, refresh_sliding: bool, meta: &SessionMetadata) -> ApiResult<(i32, IssuedSession)>
        => change_password_inner(pool, user_id, expected_token_version, expected_password_hash, new_hash, Some((otp_token_id, verification_code)), caller_session_id, jwt_secret, access_ttl_seconds, refresh_ttl_days, refresh_sliding, meta);
}
