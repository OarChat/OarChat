//! Scheduled messages & `/remind` recurring schedules (single PG16 table + SKIP LOCKED worker).

use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use chrono::{
    DateTime, Datelike, Duration, FixedOffset, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc,
    Weekday,
};
use oarchat_protocol::{
    CreateScheduledMessageRequest, ScheduledMessageDto, StructuredCardDto,
    UpdateScheduledMessageRequest,
};
use serde_json::{Value, json};
use sqlx::{Acquire, PgConnection, PgPool, Postgres, Row, Transaction};
use std::time::Duration as StdDuration;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use uuid::Uuid;

pub const ALLOWED_RECURRENCES: &[&str] = &["none", "daily", "weekdays", "weekly", "monthly"];
const MAX_PENDING_PER_USER_PER_WORKSPACE: i64 = 100;

pub fn normalize_recurrence(raw: &str) -> ApiResult<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "none" | "once" => Ok("none"),
        "daily" => Ok("daily"),
        "weekdays" => Ok("weekdays"),
        "weekly" => Ok("weekly"),
        "monthly" => Ok("monthly"),
        _ => Err(ApiError::bad_request(
            "invalid_recurrence",
            "重复周期仅支持 none / daily / weekdays / weekly / monthly",
        )),
    }
}

#[derive(Debug, Clone, Copy)]
enum DstRule {
    None,
    /// US & Canada: 2nd Sunday of March 02:00 local -> 1st Sunday of November 02:00 local (+1h).
    NorthAmerica,
    /// EU & UK: Last Sunday of March 01:00 UTC -> Last Sunday of October 01:00 UTC (+1h).
    Europe,
    /// Australia (NSW/VIC/SA): 1st Sunday of October 02:00 local -> 1st Sunday of April 03:00 local (+1h).
    Australia,
    /// New Zealand: Last Sunday of September 02:00 local -> 1st Sunday of April 03:00 local (+1h).
    NewZealand,
}

#[derive(Debug, Clone, Copy)]
struct TzSpec {
    std_offset_secs: i32,
    dst_rule: DstRule,
}

fn nth_sunday_of_month(year: i32, month: u32, nth: u32) -> NaiveDate {
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap();
    let offset_to_sun = (7 - first.weekday().num_days_from_sunday()) % 7;
    first + Duration::days(i64::from(offset_to_sun + (nth - 1) * 7))
}

fn last_sunday_of_month(year: i32, month: u32) -> NaiveDate {
    let last_day = days_in_month(year, month);
    let last = NaiveDate::from_ymd_opt(year, month, last_day).unwrap();
    let back = last.weekday().num_days_from_sunday();
    last - Duration::days(i64::from(back))
}

fn lookup_builtin_tz(tz: &str) -> Option<TzSpec> {
    let t = tz.trim();
    let spec = match t {
        "UTC" | "Etc/UTC" | "GMT" => TzSpec {
            std_offset_secs: 0,
            dst_rule: DstRule::None,
        },
        "Europe/London" | "Europe/Dublin" | "Europe/Lisbon" => TzSpec {
            std_offset_secs: 0,
            dst_rule: DstRule::Europe,
        },
        "Europe/Berlin" | "Europe/Paris" | "Europe/Amsterdam" | "Europe/Zurich"
        | "Europe/Madrid" | "Europe/Rome" | "Europe/Stockholm" | "Europe/Warsaw"
        | "Europe/Vienna" | "Europe/Brussels" | "Europe/Prague" | "Europe/Copenhagen" => TzSpec {
            std_offset_secs: 3600,
            dst_rule: DstRule::Europe,
        },
        "Europe/Helsinki" | "Europe/Athens" | "Europe/Bucharest" | "Europe/Kyiv" => TzSpec {
            std_offset_secs: 2 * 3600,
            dst_rule: DstRule::Europe,
        },
        "Asia/Shanghai" | "Asia/Hong_Kong" | "Asia/Taipei" | "Asia/Singapore"
        | "Asia/Chongqing" | "Asia/Kuala_Lumpur" | "Asia/Manila" | "Australia/Perth" => TzSpec {
            std_offset_secs: 8 * 3600,
            dst_rule: DstRule::None,
        },
        "Asia/Tokyo" | "Asia/Seoul" => TzSpec {
            std_offset_secs: 9 * 3600,
            dst_rule: DstRule::None,
        },
        "Asia/Bangkok" | "Asia/Jakarta" | "Asia/Ho_Chi_Minh" => TzSpec {
            std_offset_secs: 7 * 3600,
            dst_rule: DstRule::None,
        },
        "Asia/Kolkata" | "Asia/Calcutta" => TzSpec {
            std_offset_secs: 5 * 3600 + 1800,
            dst_rule: DstRule::None,
        },
        "Asia/Dubai" => TzSpec {
            std_offset_secs: 4 * 3600,
            dst_rule: DstRule::None,
        },
        "America/New_York" | "America/Toronto" | "America/Detroit" => TzSpec {
            std_offset_secs: -5 * 3600,
            dst_rule: DstRule::NorthAmerica,
        },
        "America/Chicago" | "America/Winnipeg" => TzSpec {
            std_offset_secs: -6 * 3600,
            dst_rule: DstRule::NorthAmerica,
        },
        "America/Denver" | "America/Edmonton" => TzSpec {
            std_offset_secs: -7 * 3600,
            dst_rule: DstRule::NorthAmerica,
        },
        "America/Phoenix" => TzSpec {
            std_offset_secs: -7 * 3600,
            dst_rule: DstRule::None,
        },
        "America/Los_Angeles" | "America/Vancouver" => TzSpec {
            std_offset_secs: -8 * 3600,
            dst_rule: DstRule::NorthAmerica,
        },
        "America/Sao_Paulo" => TzSpec {
            std_offset_secs: -3 * 3600,
            dst_rule: DstRule::None,
        },
        "Australia/Sydney" | "Australia/Melbourne" | "Australia/Hobart" => TzSpec {
            std_offset_secs: 10 * 3600,
            dst_rule: DstRule::Australia,
        },
        "Australia/Brisbane" => TzSpec {
            std_offset_secs: 10 * 3600,
            dst_rule: DstRule::None,
        },
        "Australia/Adelaide" => TzSpec {
            std_offset_secs: 9 * 3600 + 1800,
            dst_rule: DstRule::Australia,
        },
        "Pacific/Auckland" => TzSpec {
            std_offset_secs: 12 * 3600,
            dst_rule: DstRule::NewZealand,
        },
        _ => {
            let off = parse_explicit_offset(t)?;
            return Some(TzSpec {
                std_offset_secs: off.local_minus_utc(),
                dst_rule: DstRule::None,
            });
        }
    };
    Some(spec)
}

fn parse_explicit_offset(t: &str) -> Option<FixedOffset> {
    let s = t
        .strip_prefix("UTC")
        .or_else(|| t.strip_prefix("GMT"))
        .unwrap_or(t);
    let (sign, rest) = if let Some(r) = s.strip_prefix('+') {
        (1i32, r)
    } else {
        (-1i32, s.strip_prefix('-')?)
    };
    let (hh, mm) = match rest.split_once(':') {
        Some((h, m)) => {
            if h.is_empty()
                || m.len() != 2
                || !h.bytes().all(|b| b.is_ascii_digit())
                || !m.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?)
        }
        None => {
            if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (rest.parse::<u32>().ok()?, 0u32)
        }
    };
    if hh > 14 || mm >= 60 || (hh == 14 && mm > 0) {
        return None;
    }
    FixedOffset::east_opt(sign * (hh as i32 * 3600 + mm as i32 * 60))
}

fn is_dst_active_at_utc(spec: TzSpec, utc: DateTime<Utc>) -> bool {
    let year = utc.year();
    match spec.dst_rule {
        DstRule::None => false,
        DstRule::NorthAmerica => {
            let start_utc = nth_sunday_of_month(year, 3, 2)
                .and_hms_opt(2, 0, 0)
                .unwrap()
                - Duration::seconds(i64::from(spec.std_offset_secs));
            let end_utc = nth_sunday_of_month(year, 11, 1)
                .and_hms_opt(2, 0, 0)
                .unwrap()
                - Duration::seconds(i64::from(spec.std_offset_secs + 3600));
            let u = utc.naive_utc();
            u >= start_utc && u < end_utc
        }
        DstRule::Europe => {
            let start_utc = last_sunday_of_month(year, 3).and_hms_opt(1, 0, 0).unwrap();
            let end_utc = last_sunday_of_month(year, 10).and_hms_opt(1, 0, 0).unwrap();
            let u = utc.naive_utc();
            u >= start_utc && u < end_utc
        }
        DstRule::Australia => {
            // Southern hemisphere: DST spans Oct -> Apr across year boundary
            let end_utc = nth_sunday_of_month(year, 4, 1)
                .and_hms_opt(3, 0, 0)
                .unwrap()
                - Duration::seconds(i64::from(spec.std_offset_secs + 3600));
            let start_utc = nth_sunday_of_month(year, 10, 1)
                .and_hms_opt(2, 0, 0)
                .unwrap()
                - Duration::seconds(i64::from(spec.std_offset_secs));
            let u = utc.naive_utc();
            u < end_utc || u >= start_utc
        }
        DstRule::NewZealand => {
            let end_utc = nth_sunday_of_month(year, 4, 1)
                .and_hms_opt(3, 0, 0)
                .unwrap()
                - Duration::seconds(i64::from(spec.std_offset_secs + 3600));
            let start_utc = last_sunday_of_month(year, 9).and_hms_opt(2, 0, 0).unwrap()
                - Duration::seconds(i64::from(spec.std_offset_secs));
            let u = utc.naive_utc();
            u < end_utc || u >= start_utc
        }
    }
}

fn resolve_tz_offset_at(tz: &str, utc: DateTime<Utc>) -> Option<FixedOffset> {
    let spec = lookup_builtin_tz(tz)?;
    let secs = if is_dst_active_at_utc(spec, utc) {
        spec.std_offset_secs + 3600
    } else {
        spec.std_offset_secs
    };
    FixedOffset::east_opt(secs)
}

fn local_naive_to_utc(tz: &str, local_naive: NaiveDateTime) -> Option<DateTime<Utc>> {
    let spec = lookup_builtin_tz(tz)?;
    // Try DST offset first if active, else standard offset (handles spring-forward gap cleanly).
    let dst_cand = Utc.from_utc_datetime(
        &(local_naive - Duration::seconds(i64::from(spec.std_offset_secs + 3600))),
    );
    if is_dst_active_at_utc(spec, dst_cand) {
        return Some(dst_cand);
    }
    let std_cand =
        Utc.from_utc_datetime(&(local_naive - Duration::seconds(i64::from(spec.std_offset_secs))));
    Some(std_cand)
}

/// Validates a timezone against built-in DST zones / offsets, plus PostgreSQL `pg_timezone_names`
/// on an existing DB connection / transaction.
async fn normalize_timezone_with_conn(conn: &mut PgConnection, raw: &str) -> ApiResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("UTC".to_string());
    }
    if trimmed.len() > 64 || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ApiError::bad_request("invalid_timezone", "时区格式不合法"));
    }
    if lookup_builtin_tz(trimmed).is_some() {
        return Ok(trimmed.to_string());
    }
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_timezone_names WHERE name = $1)")
            .bind(trimmed)
            .fetch_one(&mut *conn)
            .await
            .unwrap_or(false);
    if exists {
        return Ok(trimmed.to_string());
    }
    Err(ApiError::bad_request(
        "unsupported_timezone",
        format!("不支持的时区：{trimmed}"),
    ))
}

/// Validates a timezone against built-in DST zones / offsets, plus PostgreSQL `pg_timezone_names`
/// when a DB pool is available.
pub async fn normalize_timezone_with_db(pool: &PgPool, raw: &str) -> ApiResult<String> {
    let mut conn = pool.acquire().await?;
    normalize_timezone_with_conn(&mut conn, raw).await
}

pub fn normalize_timezone(raw: &str) -> ApiResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("UTC".to_string());
    }
    if trimmed.len() > 64 || trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ApiError::bad_request("invalid_timezone", "时区格式不合法"));
    }
    if lookup_builtin_tz(trimmed).is_none() {
        return Err(ApiError::bad_request(
            "unsupported_timezone",
            format!(
                "暂不支持的时区：{trimmed}（可使用 Asia/Shanghai、UTC、America/New_York 或 +08:00）"
            ),
        ));
    }
    Ok(trimmed.to_string())
}

/// Computes the next UTC fire time for a recurring schedule while preserving local wall-clock time
/// across Daylight Saving Time (DST) transitions.
pub fn compute_next_recurrence(
    current_utc: DateTime<Utc>,
    recurrence: &str,
    timezone: &str,
) -> Option<DateTime<Utc>> {
    let offset = resolve_tz_offset_at(timezone, current_utc)
        .unwrap_or_else(|| FixedOffset::east_opt(0).unwrap());
    let local = current_utc.with_timezone(&offset).naive_local();
    let next_date = match recurrence {
        "none" => return None,
        "daily" => local.date() + Duration::days(1),
        "weekdays" => {
            let mut d = local.date() + Duration::days(1);
            while matches!(d.weekday(), Weekday::Sat | Weekday::Sun) {
                d += Duration::days(1);
            }
            d
        }
        "weekly" => local.date() + Duration::days(7),
        "monthly" => {
            let (y, m) = if local.month() == 12 {
                (local.year() + 1, 1)
            } else {
                (local.year(), local.month() + 1)
            };
            let day = local.day().min(days_in_month(y, m));
            NaiveDate::from_ymd_opt(y, m, day)?
        }
        _ => return None,
    };
    let next_naive = next_date.and_hms_opt(local.hour(), local.minute(), local.second())?;
    local_naive_to_utc(timezone, next_naive).or_else(|| {
        offset
            .from_local_datetime(&next_naive)
            .single()
            .map(|d| d.with_timezone(&Utc))
    })
}

/// Computes next recurrence using PostgreSQL 16's full IANA tzdata (`AT TIME ZONE`) inside a SQL
/// savepoint on an existing transaction when the timezone is outside our built-in DST table,
/// falling back seamlessly to `compute_next_recurrence` without aborting the outer transaction.
async fn compute_next_recurrence_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    current_utc: DateTime<Utc>,
    recurrence: &str,
    timezone: &str,
) -> Option<DateTime<Utc>> {
    if recurrence == "none" {
        return None;
    }
    if lookup_builtin_tz(timezone).is_some() {
        return compute_next_recurrence(current_utc, recurrence, timezone);
    }
    let sql = match recurrence {
        "daily" => {
            "SELECT ((($1::timestamptz AT TIME ZONE $2) + interval '1 day') AT TIME ZONE $2)"
        }
        "weekly" => {
            "SELECT ((($1::timestamptz AT TIME ZONE $2) + interval '7 days') AT TIME ZONE $2)"
        }
        "monthly" => {
            "SELECT ((($1::timestamptz AT TIME ZONE $2) + interval '1 month') AT TIME ZONE $2)"
        }
        "weekdays" => {
            "SELECT ((
                CASE EXTRACT(DOW FROM ($1::timestamptz AT TIME ZONE $2))
                    WHEN 5 THEN ($1::timestamptz AT TIME ZONE $2) + interval '3 days'
                    WHEN 6 THEN ($1::timestamptz AT TIME ZONE $2) + interval '2 days'
                    ELSE ($1::timestamptz AT TIME ZONE $2) + interval '1 day'
                END
            ) AT TIME ZONE $2)"
        }
        _ => return None,
    };
    let pg_res = if let Ok(mut sp) = tx.begin().await {
        match sqlx::query_scalar::<_, DateTime<Utc>>(sql)
            .bind(current_utc)
            .bind(timezone)
            .fetch_optional(&mut *sp)
            .await
        {
            Ok(val) => {
                let _ = sp.commit().await;
                val
            }
            Err(err) => {
                tracing::warn!(
                    timezone = %timezone,
                    error = %err,
                    "AT TIME ZONE recurrence query failed; rolling back savepoint and falling back"
                );
                let _ = sp.rollback().await;
                None
            }
        }
    } else {
        None
    };
    pg_res.or_else(|| compute_next_recurrence(current_utc, recurrence, timezone))
}

fn occurrence_client_msg_id(schedule_id: Uuid, occurrence_at: DateTime<Utc>) -> Uuid {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"oarchat:sched:v1:");
    h.update(schedule_id.as_bytes());
    h.update(b":");
    h.update(occurrence_at.timestamp_millis().to_be_bytes());
    let digest = h.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    Uuid::from_bytes(bytes)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    let cur = NaiveDate::from_ymd_opt(year, month, 1);
    match (cur, next) {
        (Some(c), Some(n)) => (n - c).num_days() as u32,
        _ => 28,
    }
}

pub async fn list_scheduled_messages(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    is_ws_admin: bool,
    channel_id: Option<Uuid>,
) -> ApiResult<Vec<ScheduledMessageDto>> {
    let rows = sqlx::query(
        "SELECT s.id, s.workspace_id, s.channel_id, c.name AS channel_name, s.parent_id,
                s.author_id, s.target_ephemeral_user_id, s.text, s.card_json,
                s.recurrence, s.timezone, s.next_run_at, s.last_run_at, s.status,
                s.last_error, s.created_at
         FROM scheduled_messages s
         JOIN channels c ON c.id = s.channel_id
         JOIN channel_members cm ON cm.channel_id = s.channel_id AND cm.user_id = $2
         WHERE s.workspace_id = $1
           AND s.status IN ('pending', 'paused', 'failed')
           AND ($3::uuid IS NULL OR s.channel_id = $3)
           AND (
               s.author_id = $2
               OR ($4::bool AND s.target_ephemeral_user_id IS NULL AND c.kind <> 'direct')
           )
         ORDER BY s.next_run_at ASC
         LIMIT 200",
    )
    .bind(workspace_id)
    .bind(actor_id)
    .bind(channel_id)
    .bind(is_ws_admin)
    .fetch_all(pool)
    .await?;

    Ok(rows.into_iter().map(row_to_dto).collect())
}

pub async fn create_scheduled_message(
    pool: &PgPool,
    workspace_id: Uuid,
    channel_id: Uuid,
    actor_id: Uuid,
    req: &CreateScheduledMessageRequest,
    max_message_chars: usize,
) -> ApiResult<ScheduledMessageDto> {
    let text = req.text.trim();
    if text.is_empty() && req.card.is_none() {
        return Err(ApiError::bad_request(
            "message_empty",
            "定时消息内容不能为空",
        ));
    }
    if text.chars().count() > max_message_chars.clamp(1, 100_000) {
        return Err(ApiError::bad_request(
            "message_too_long",
            "定时消息内容超过长度上限",
        ));
    }
    let card_json = if let Some(ref card) = req.card {
        if card
            .callback_url
            .as_deref()
            .is_some_and(|u| !u.trim().is_empty())
        {
            return Err(ApiError::forbidden(
                "card_callback_url_forbidden",
                "普通用户定时消息不允许设置卡片回调 URL",
            ));
        }
        if card.resolved.is_some() {
            return Err(ApiError::bad_request(
                "card_resolved_forbidden",
                "新发送的卡片不能预置已完成状态",
            ));
        }
        card.validate()
            .map_err(|(code, msg)| ApiError::bad_request(code, msg))?;
        Some(serde_json::to_value(card).unwrap_or(Value::Null))
    } else {
        None
    };
    let recurrence = normalize_recurrence(&req.recurrence)?;
    let timezone = normalize_timezone_with_db(pool, &req.timezone).await?;
    let now = Utc::now();
    if req.next_run_at < now - Duration::minutes(1) {
        return Err(ApiError::bad_request(
            "schedule_time_in_past",
            "定时发送时间不能早于当前时间",
        ));
    }
    if req.next_run_at > now + Duration::days(366) {
        return Err(ApiError::bad_request(
            "schedule_time_too_far",
            "定时发送时间不能超过 1 年以后",
        ));
    }
    if let Some(pid) = req.parent_id {
        crate::messages::ensure_accessible_thread_root(pool, channel_id, pid, actor_id).await?;
    }

    let mut tx = pool.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    // Serialize concurrent creates/resumes per `(workspace_id, author_id)` under canonical
    // lock order (`workspaces -> memberships -> scheduled_messages`).
    let active_mem: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM memberships
         WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL
         FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(actor_id)
    .fetch_optional(&mut *tx)
    .await?;
    if active_mem.is_none() {
        return Err(ApiError::Forbidden);
    }
    if let Some(pid) = req.parent_id {
        let valid_parent: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                 SELECT 1 FROM messages
                 WHERE id = $1 AND channel_id = $2 AND deleted_at IS NULL AND parent_id IS NULL
             )",
        )
        .bind(pid)
        .bind(channel_id)
        .fetch_one(&mut *tx)
        .await?;
        if !valid_parent {
            return Err(ApiError::NotFound);
        }
    }
    let pending_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM scheduled_messages
         WHERE workspace_id = $1 AND author_id = $2 AND status IN ('pending', 'paused')",
    )
    .bind(workspace_id)
    .bind(actor_id)
    .fetch_one(&mut *tx)
    .await?;
    if pending_count >= MAX_PENDING_PER_USER_PER_WORKSPACE {
        return Err(ApiError::bad_request(
            "scheduled_message_limit",
            format!(
                "每位成员在同一工作区最多保留 {MAX_PENDING_PER_USER_PER_WORKSPACE} 条待发送定时任务"
            ),
        ));
    }

    let channel_name: String =
        sqlx::query_scalar("SELECT name FROM channels WHERE id = $1 AND workspace_id = $2")
            .bind(channel_id)
            .bind(workspace_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;

    // Personal ephemeral reminders can only target the author themselves.
    let target_ephemeral_user_id = req.target_ephemeral_user_id.map(|_| actor_id);
    let id = Uuid::new_v4();
    let created_at = Utc::now();
    sqlx::query(
        "INSERT INTO scheduled_messages
         (id, workspace_id, channel_id, parent_id, author_id, target_ephemeral_user_id,
          text, card_json, recurrence, timezone, next_run_at, status, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'pending', $12, $12)",
    )
    .bind(id)
    .bind(workspace_id)
    .bind(channel_id)
    .bind(req.parent_id)
    .bind(actor_id)
    .bind(target_ephemeral_user_id)
    .bind(text)
    .bind(&card_json)
    .bind(recurrence)
    .bind(&timezone)
    .bind(req.next_run_at)
    .bind(created_at)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(ScheduledMessageDto {
        id,
        workspace_id,
        channel_id,
        channel_name,
        parent_id: req.parent_id,
        author_id: actor_id,
        target_ephemeral_user_id,
        text: text.to_string(),
        card: req.card.clone(),
        recurrence: recurrence.to_string(),
        timezone,
        next_run_at: req.next_run_at,
        last_run_at: None,
        status: "pending".to_string(),
        last_error: None,
        created_at,
    })
}

pub async fn update_scheduled_message(
    pool: &PgPool,
    schedule_id: Uuid,
    actor_id: Uuid,
    req: &UpdateScheduledMessageRequest,
    max_message_chars: usize,
) -> ApiResult<ScheduledMessageDto> {
    let peek_ws: Option<Uuid> = sqlx::query_scalar(
        "SELECT workspace_id FROM scheduled_messages
         WHERE id = $1 AND status IN ('pending', 'paused', 'failed')",
    )
    .bind(schedule_id)
    .fetch_optional(pool)
    .await?;
    let Some(peek_ws_id) = peek_ws else {
        return Err(ApiError::NotFound);
    };

    let mut tx = pool.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, peek_ws_id).await?;
    let active_mem: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM memberships
         WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL
         FOR UPDATE",
    )
    .bind(peek_ws_id)
    .bind(actor_id)
    .fetch_optional(&mut *tx)
    .await?;
    if active_mem.is_none() {
        return Err(ApiError::NotFound);
    }
    let row = sqlx::query(
        "SELECT s.id, s.workspace_id, s.channel_id, c.name AS channel_name, s.parent_id,
                s.author_id, s.target_ephemeral_user_id, s.text, s.card_json,
                s.recurrence, s.timezone, s.next_run_at, s.last_run_at, s.status,
                s.last_error, s.created_at
         FROM scheduled_messages s
         JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
         JOIN channels c ON c.id = s.channel_id
         JOIN channel_members cm ON cm.channel_id = s.channel_id AND cm.user_id = $2
         WHERE s.id = $1 AND s.workspace_id = $3 AND s.status IN ('pending', 'paused', 'failed')
         FOR UPDATE OF s",
    )
    .bind(schedule_id)
    .bind(actor_id)
    .bind(peek_ws_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let author_id: Uuid = row.get("author_id");
    let target_eph: Option<Uuid> = row.get("target_ephemeral_user_id");
    if author_id != actor_id {
        return Err(ApiError::Forbidden);
    }

    let workspace_id: Uuid = row.get("workspace_id");
    let old_status: String = row.get("status");

    let text: String = match req.text.as_deref() {
        Some(t) => {
            let trimmed = t.trim();
            if trimmed.chars().count() > max_message_chars.clamp(1, 100_000) {
                return Err(ApiError::bad_request(
                    "message_too_long",
                    "定时消息内容超过长度上限",
                ));
            }
            trimmed.to_string()
        }
        None => row.get("text"),
    };
    let card_json: Option<Value> = row.get("card_json");
    if text.is_empty() && card_json.is_none() {
        return Err(ApiError::bad_request(
            "message_empty",
            "定时消息内容不能为空",
        ));
    }
    let recurrence: String = match req.recurrence.as_deref() {
        Some(r) => normalize_recurrence(r)?.to_string(),
        None => row.get("recurrence"),
    };
    let timezone: String = match req.timezone.as_deref() {
        Some(tz) => normalize_timezone_with_conn(&mut tx, tz).await?,
        None => row.get("timezone"),
    };
    let next_run_at: DateTime<Utc> = match req.next_run_at {
        Some(dt) => {
            if dt < Utc::now() - Duration::minutes(1) {
                return Err(ApiError::bad_request(
                    "schedule_time_in_past",
                    "定时发送时间不能早于当前时间",
                ));
            }
            if dt > Utc::now() + Duration::days(366) {
                return Err(ApiError::bad_request(
                    "schedule_time_too_far",
                    "定时发送时间不能超过 1 年以后",
                ));
            }
            dt
        }
        None => row.get("next_run_at"),
    };
    let status: String = match req.status.as_deref().map(str::trim) {
        Some("paused") => "paused".to_string(),
        Some("pending") => "pending".to_string(),
        Some(other) => {
            return Err(ApiError::bad_request(
                "invalid_schedule_status",
                format!("定时任务状态仅支持 pending / paused（收到 {other}）"),
            ));
        }
        None => old_status.clone(),
    };
    if old_status == "failed" && matches!(status.as_str(), "pending" | "paused") {
        let pending_count: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM scheduled_messages
             WHERE workspace_id = $1 AND author_id = $2 AND status IN ('pending', 'paused')",
        )
        .bind(workspace_id)
        .bind(author_id)
        .fetch_one(&mut *tx)
        .await?;
        if pending_count >= MAX_PENDING_PER_USER_PER_WORKSPACE {
            return Err(ApiError::bad_request(
                "scheduled_message_limit",
                format!(
                    "每位成员在同一工作区最多保留 {MAX_PENDING_PER_USER_PER_WORKSPACE} 条待发送定时任务"
                ),
            ));
        }
    }

    sqlx::query(
        "UPDATE scheduled_messages
         SET text = $2, card_json = $3, recurrence = $4, timezone = $5,
             next_run_at = $6, status = $7, last_error = NULL, updated_at = now()
         WHERE id = $1",
    )
    .bind(schedule_id)
    .bind(&text)
    .bind(&card_json)
    .bind(&recurrence)
    .bind(&timezone)
    .bind(next_run_at)
    .bind(&status)
    .execute(&mut *tx)
    .await?;

    let updated = ScheduledMessageDto {
        id: schedule_id,
        workspace_id,
        channel_id: row.get("channel_id"),
        channel_name: row.get("channel_name"),
        parent_id: row.get("parent_id"),
        author_id,
        target_ephemeral_user_id: target_eph,
        text,
        card: card_json.and_then(|v| serde_json::from_value(v).ok()),
        recurrence,
        timezone,
        next_run_at,
        last_run_at: row.get("last_run_at"),
        status,
        last_error: None,
        created_at: row.get("created_at"),
    };
    tx.commit().await?;
    Ok(updated)
}

pub async fn cancel_scheduled_message(
    pool: &PgPool,
    schedule_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<()> {
    let mut tx = pool.begin().await?;
    let row = sqlx::query(
        "SELECT s.author_id, s.target_ephemeral_user_id, wm.role AS actor_role, c.kind AS channel_kind
         FROM scheduled_messages s
         JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
         JOIN channels c ON c.id = s.channel_id
         JOIN channel_members cm ON cm.channel_id = s.channel_id AND cm.user_id = $2
         JOIN memberships wm ON wm.workspace_id = s.workspace_id AND wm.user_id = $2 AND wm.deactivated_at IS NULL
         WHERE s.id = $1 AND s.status IN ('pending', 'paused', 'failed')
         FOR UPDATE OF s",
    )
    .bind(schedule_id)
    .bind(actor_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let author_id: Uuid = row.get("author_id");
    let actor_role: String = row.get("actor_role");
    let channel_kind: String = row.get("channel_kind");
    let target_eph: Option<Uuid> = row.get("target_ephemeral_user_id");
    let is_admin = matches!(actor_role.as_str(), "owner" | "admin");
    if author_id != actor_id && !(is_admin && target_eph.is_none() && channel_kind != "direct") {
        return Err(ApiError::Forbidden);
    }

    sqlx::query(
        "UPDATE scheduled_messages SET status = 'cancelled', updated_at = now() WHERE id = $1",
    )
    .bind(schedule_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn scheduled_message_channel_id(
    pool: &PgPool,
    schedule_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<Uuid> {
    let cid: Option<Uuid> = sqlx::query_scalar(
        "SELECT s.channel_id
         FROM scheduled_messages s
         JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
         JOIN channel_members cm ON cm.channel_id = s.channel_id AND cm.user_id = $2
         JOIN memberships wm ON wm.workspace_id = s.workspace_id AND wm.user_id = $2 AND wm.deactivated_at IS NULL
         WHERE s.id = $1 AND s.author_id = $2 AND s.status IN ('pending', 'paused', 'failed')",
    )
    .bind(schedule_id)
    .bind(actor_id)
    .fetch_optional(pool)
    .await?;
    cid.ok_or(ApiError::NotFound)
}

pub(crate) async fn cancel_user_scheduled_messages_in_workspace_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    user_id: Uuid,
    reason: &str,
) -> ApiResult<u64> {
    let res = sqlx::query(
        "UPDATE scheduled_messages
         SET status = 'cancelled',
             last_error = COALESCE(last_error, $3),
             updated_at = now()
         WHERE workspace_id = $1
           AND (author_id = $2 OR target_ephemeral_user_id = $2)
           AND status IN ('pending', 'paused', 'failed')",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    Ok(res.rows_affected())
}

pub(crate) async fn cancel_user_scheduled_messages_in_channels_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    channel_ids: &[Uuid],
    reason: &str,
) -> ApiResult<u64> {
    if channel_ids.is_empty() {
        return Ok(0);
    }
    let res = sqlx::query(
        "UPDATE scheduled_messages
         SET status = 'cancelled',
             last_error = COALESCE(last_error, $3),
             updated_at = now()
         WHERE channel_id = ANY($1)
           AND (author_id = $2 OR target_ephemeral_user_id = $2)
           AND status IN ('pending', 'paused', 'failed')",
    )
    .bind(channel_ids)
    .bind(user_id)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    Ok(res.rows_affected())
}

pub(crate) async fn cancel_all_user_scheduled_messages_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    user_id: Uuid,
    reason: &str,
) -> ApiResult<u64> {
    let res = sqlx::query(
        "UPDATE scheduled_messages
         SET status = 'cancelled',
             last_error = COALESCE(last_error, $2),
             updated_at = now()
         WHERE (author_id = $1 OR target_ephemeral_user_id = $1)
           AND status IN ('pending', 'paused', 'failed')",
    )
    .bind(user_id)
    .bind(reason)
    .execute(&mut **tx)
    .await?;
    Ok(res.rows_affected())
}

/// Immediately delivers a scheduled message (either channel message or personal reminder) and
/// advances/completes it atomically inside a single DB transaction before publishing realtime events.
pub async fn send_scheduled_message_now(
    state: &AppState,
    schedule_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<Option<oarchat_protocol::MessageDto>> {
    let mut tx = state.db.begin().await?;
    let row = sqlx::query(
        "SELECT s.id, s.workspace_id, s.channel_id, s.parent_id, s.author_id,
                s.target_ephemeral_user_id, s.text, s.card_json, s.recurrence, s.timezone,
                s.next_run_at
         FROM scheduled_messages s
         JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
         JOIN channel_members cm ON cm.channel_id = s.channel_id AND cm.user_id = $2
         JOIN memberships wm ON wm.workspace_id = s.workspace_id AND wm.user_id = $2 AND wm.deactivated_at IS NULL
         WHERE s.id = $1 AND s.status IN ('pending', 'paused', 'failed')
         FOR UPDATE OF s",
    )
    .bind(schedule_id)
    .bind(actor_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let workspace_id: Uuid = row.get("workspace_id");
    let author_id: Uuid = row.get("author_id");
    let target_eph: Option<Uuid> = row.get("target_ephemeral_user_id");
    if author_id != actor_id {
        return Err(ApiError::Forbidden);
    }
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    let channel_id: Uuid = row.get("channel_id");
    let parent_id: Option<Uuid> = row.get("parent_id");
    let text: String = row.get("text");
    let card_json: Option<Value> = row.get("card_json");
    let recurrence: String = row.get("recurrence");
    let timezone: String = row.get("timezone");
    let scheduled_at: DateTime<Utc> = row.get("next_run_at");

    let check_uid = target_eph.unwrap_or(author_id);
    if !is_active_channel_participant_in_tx(&mut tx, channel_id, check_uid).await? {
        sqlx::query(
            "UPDATE scheduled_messages
             SET status = 'cancelled', last_error = 'recipient_or_membership_inactive', updated_at = now()
             WHERE id = $1",
        )
        .bind(schedule_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Err(ApiError::Forbidden);
    }

    let client_msg_id = occurrence_client_msg_id(schedule_id, scheduled_at);
    let delivery = deliver_scheduled_row_in_tx(
        &mut tx,
        state,
        channel_id,
        parent_id,
        author_id,
        target_eph,
        client_msg_id,
        &text,
        card_json.as_ref(),
    )
    .await?;

    let now = Utc::now();
    if let Some(next_dt) = compute_next_recurrence_in_tx(&mut tx, now, &recurrence, &timezone).await
    {
        sqlx::query(
            "UPDATE scheduled_messages
             SET last_run_at = $2, next_run_at = $3, status = 'pending', last_error = NULL, updated_at = now()
             WHERE id = $1",
        )
        .bind(schedule_id)
        .bind(now)
        .bind(next_dt)
        .execute(&mut *tx)
        .await?;
    } else {
        sqlx::query(
            "UPDATE scheduled_messages
             SET last_run_at = $2, status = 'sent', last_error = NULL, updated_at = now()
             WHERE id = $1",
        )
        .bind(schedule_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }

    tx.commit().await?;
    let delivered_msg = delivery.message.clone();
    publish_scheduled_delivery(state, delivery).await;
    Ok(Some(delivered_msg))
}

async fn is_active_channel_participant_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    channel_id: Uuid,
    user_id: Uuid,
) -> ApiResult<bool> {
    let active_member: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1
             FROM channel_members cm
             JOIN channels c ON c.id = cm.channel_id
             JOIN workspaces w ON w.id = c.workspace_id
             JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id
             JOIN users u ON u.id = cm.user_id
             WHERE cm.channel_id = $1
               AND cm.user_id = $2
               AND w.suspended_at IS NULL
               AND wm.deactivated_at IS NULL
               AND u.deactivated_at IS NULL
               AND u.platform_deactivated_at IS NULL
         )",
    )
    .bind(channel_id)
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?;
    Ok(active_member)
}

/// Processes up to `limit` due scheduled messages safely across replicas (`FOR UPDATE SKIP LOCKED`),
/// performing all DB mutations inside a single transaction (no nested pool acquisitions or Redis I/O
/// while holding the lock) and publishing realtime events strictly after commit.
pub async fn process_due_scheduled_messages_batch(
    state: &AppState,
    limit: i64,
) -> anyhow::Result<usize> {
    let mut processed = 0usize;
    for _ in 0..limit.clamp(1, 50) {
        let mut tx = state.db.begin().await?;
        let row = sqlx::query(
            "SELECT id, channel_id, parent_id, author_id, target_ephemeral_user_id,
                    text, card_json, recurrence, timezone, next_run_at
             FROM scheduled_messages
             WHERE status = 'pending' AND next_run_at <= now()
             ORDER BY next_run_at ASC
             LIMIT 1
             FOR UPDATE SKIP LOCKED",
        )
        .fetch_optional(&mut *tx)
        .await?;
        let Some(row) = row else {
            tx.rollback().await?;
            break;
        };
        let id: Uuid = row.get("id");
        let channel_id: Uuid = row.get("channel_id");
        let parent_id: Option<Uuid> = row.get("parent_id");
        let author_id: Uuid = row.get("author_id");
        let target_eph: Option<Uuid> = row.get("target_ephemeral_user_id");
        let text: String = row.get("text");
        let card_json: Option<Value> = row.get("card_json");
        let recurrence: String = row.get("recurrence");
        let timezone: String = row.get("timezone");
        let scheduled_at: DateTime<Utc> = row.get("next_run_at");

        // Compute next recurrence inside a savepoint on the SAME transaction (no 2nd pool conn).
        let now = Utc::now();
        let next_run = if recurrence != "none" {
            let mut candidate =
                compute_next_recurrence_in_tx(&mut tx, scheduled_at, &recurrence, &timezone).await;
            // Catch up if server was down across multiple cycles without flooding.
            let mut guard = 0;
            while let Some(dt) = candidate
                && dt <= now
                && guard < 366
            {
                candidate =
                    compute_next_recurrence_in_tx(&mut tx, dt, &recurrence, &timezone).await;
                guard += 1;
            }
            candidate
        } else {
            None
        };

        // Re-check author & target active status + channel membership before delivering.
        let check_uid = target_eph.unwrap_or(author_id);
        let active_member =
            is_active_channel_participant_in_tx(&mut tx, channel_id, check_uid).await?;
        if !active_member {
            sqlx::query(
                "UPDATE scheduled_messages
                 SET status = 'cancelled', last_error = 'recipient_or_membership_inactive', updated_at = now()
                 WHERE id = $1",
            )
            .bind(id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            processed += 1;
            continue;
        }

        let client_msg_id = occurrence_client_msg_id(id, scheduled_at);
        let delivery_result = {
            let mut sp = tx.begin().await?;
            match deliver_scheduled_row_in_tx(
                &mut sp,
                state,
                channel_id,
                parent_id,
                author_id,
                target_eph,
                client_msg_id,
                &text,
                card_json.as_ref(),
            )
            .await
            {
                Ok(delivery) => {
                    sp.commit().await?;
                    Ok(delivery)
                }
                Err(err) => {
                    sp.rollback().await?;
                    Err(err)
                }
            }
        };

        let post_commit_delivery = match delivery_result {
            Ok(delivery) => {
                if let Some(next_dt) = next_run {
                    sqlx::query(
                        "UPDATE scheduled_messages
                         SET last_run_at = $2, next_run_at = $3, last_error = NULL, updated_at = now()
                         WHERE id = $1",
                    )
                    .bind(id)
                    .bind(now)
                    .bind(next_dt)
                    .execute(&mut *tx)
                    .await?;
                } else {
                    sqlx::query(
                        "UPDATE scheduled_messages
                         SET last_run_at = $2, status = 'sent', last_error = NULL, updated_at = now()
                         WHERE id = $1",
                    )
                    .bind(id)
                    .bind(now)
                    .execute(&mut *tx)
                    .await?;
                }
                Some(delivery)
            }
            Err(err) => {
                let err_msg: String = err.to_string().chars().take(400).collect();
                tracing::warn!(schedule_id = %id, error = %err_msg, "scheduled message delivery failed");
                sqlx::query(
                    "UPDATE scheduled_messages
                     SET status = 'failed', last_error = $2, updated_at = now()
                     WHERE id = $1",
                )
                .bind(id)
                .bind(&err_msg)
                .execute(&mut *tx)
                .await?;
                None
            }
        };
        tx.commit().await?;
        if let Some(delivery) = post_commit_delivery {
            publish_scheduled_delivery(state, delivery).await;
        }
        processed += 1;
    }
    Ok(processed)
}

struct ScheduledDelivery {
    message: oarchat_protocol::MessageDto,
    created: bool,
    workspace_id: Option<Uuid>,
    channel_kind: String,
    unhidden_members: Vec<(Uuid, String)>,
    event: Value,
}

#[allow(clippy::too_many_arguments)]
async fn deliver_scheduled_row_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    state: &AppState,
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    author_id: Uuid,
    target_ephemeral_user_id: Option<Uuid>,
    client_msg_id: Uuid,
    text: &str,
    card_json: Option<&Value>,
) -> ApiResult<ScheduledDelivery> {
    let snap = state.runtime.load();
    let max_chars = snap.messaging.max_message_chars.clamp(1, 100_000);
    let allow_http_local = !state.is_deployed_env();
    let mut card: Option<StructuredCardDto> =
        card_json.and_then(|v| serde_json::from_value(v.clone()).ok());
    if let Some(ref mut c) = card {
        c.resolved = None;
    }
    if let Some(target_uid) = target_ephemeral_user_id {
        if let Some(pid) = parent_id {
            let parent_check: Option<(bool, bool)> = sqlx::query_as(
                "SELECT COALESCE((m.body ->> 'internal_only')::boolean, false),
                        COALESCE((
                            SELECT wm.role = 'guest'
                            FROM memberships wm
                            JOIN channels c ON c.workspace_id = wm.workspace_id
                            WHERE c.id = m.channel_id
                              AND wm.user_id = $3
                              AND wm.deactivated_at IS NULL
                        ), true)
                 FROM messages m
                 WHERE m.id = $1 AND m.channel_id = $2 AND m.deleted_at IS NULL",
            )
            .bind(pid)
            .bind(channel_id)
            .bind(target_uid)
            .fetch_optional(&mut **tx)
            .await?;
            match parent_check {
                None => return Err(ApiError::NotFound),
                Some((true, true)) => return Err(ApiError::Forbidden),
                Some(_) => {}
            }
        }
        // Persist personal `/remind` strictly scoped to `target_uid` so offline users NEVER lose
        // reminders and native APNs/FCM/WebPush alerts fire via `push_message_intents`.
        let mut body = crate::models::normalize_body_full_with_limits_and_card(
            text,
            &[],
            None,
            card.is_some(),
            max_chars,
            10,
        )?;
        if let Some(ref c) = card {
            crate::models::attach_structured_card_with_opts(&mut body, c, allow_http_local)?;
            if let Some(card_obj) = body.get_mut("card").and_then(Value::as_object_mut) {
                card_obj.remove("resolved");
            }
        }
        body["sender_name"] = Value::String("Reminder".to_string());
        body["icon_emoji"] = Value::String("⏰".to_string());
        body["only_visible_to_user_id"] = Value::String(target_uid.to_string());
        let outcome = crate::messages::create_integration_message_detailed_in_tx(
            tx,
            channel_id,
            target_uid,
            parent_id,
            client_msg_id,
            body,
            true,
        )
        .await?;
        let mut ev = json!({
            "type": "message.created",
            "channel_id": outcome.message.channel_id,
            "message": &outcome.message,
            "direct_mentions": &outcome.direct_mentions,
            "_only_user_id": target_uid,
        });
        if let Some(obj) = ev.as_object_mut()
            && let Some(cnt) = outcome.parent_reply_count
        {
            obj.insert("parent_reply_count".into(), json!(cnt));
        }
        return Ok(ScheduledDelivery {
            message: outcome.message,
            created: outcome.created,
            workspace_id: outcome.workspace_id,
            channel_kind: outcome.channel_kind,
            unhidden_members: outcome.unhidden_members,
            event: ev,
        });
    }

    let mut body = crate::models::normalize_body_full_with_limits_and_card(
        text,
        &[],
        None,
        card.is_some(),
        max_chars,
        10,
    )?;
    if let Some(ref c) = card {
        crate::models::attach_structured_card_with_opts(&mut body, c, allow_http_local)?;
        if let Some(card_obj) = body.get_mut("card").and_then(Value::as_object_mut) {
            card_obj.remove("resolved");
        }
    }
    let outcome = crate::messages::create_message_detailed_in_tx(
        tx,
        channel_id,
        author_id,
        client_msg_id,
        body,
        parent_id,
    )
    .await?;
    let mut ev = json!({
        "type": "message.created",
        "channel_id": outcome.message.channel_id,
        "message": &outcome.message,
        "direct_mentions": &outcome.direct_mentions,
    });
    if let Some(obj) = ev.as_object_mut() {
        if let Some(cnt) = outcome.parent_reply_count {
            obj.insert("parent_reply_count".into(), json!(cnt));
        }
        if !outcome.suppressed_user_ids.is_empty() {
            obj.insert(
                "_suppressed_user_ids".into(),
                json!(outcome.suppressed_user_ids),
            );
        }
    }
    Ok(ScheduledDelivery {
        message: outcome.message,
        created: outcome.created,
        workspace_id: outcome.workspace_id,
        channel_kind: outcome.channel_kind,
        unhidden_members: outcome.unhidden_members,
        event: ev,
    })
}

async fn publish_scheduled_delivery(state: &AppState, delivery: ScheduledDelivery) {
    if !delivery.created {
        return;
    }
    state.metrics.record_message(delivery.message.channel_id);
    for (uid, notify_level) in &delivery.unhidden_members {
        let mut grant = json!({
            "type": "channel.granted",
            "channel_id": delivery.message.channel_id,
            "target_user_id": uid,
        });
        if let Some(obj) = grant.as_object_mut() {
            if let Some(ws_id) = delivery.workspace_id {
                obj.insert("workspace_id".to_string(), json!(ws_id));
            }
            if !delivery.channel_kind.is_empty() {
                obj.insert("channel_kind".to_string(), json!(&delivery.channel_kind));
            }
            if !notify_level.is_empty() {
                obj.insert("notify_level".to_string(), json!(notify_level));
            }
        }
        publish_raw_event(state, grant).await;
    }
    publish_raw_event(state, delivery.event).await;
    if let Some(ws_id) = delivery.workspace_id
        && let Some(text) = delivery.message.body.get("text").and_then(Value::as_str)
        && let Some(pilot_prompt) = text.trim().strip_prefix("/pilot ")
    {
        let _ = crate::pilot::api::dispatch_pilot_slash_prompt(
            state,
            ws_id,
            delivery.message.sender_id,
            pilot_prompt,
        )
        .await;
    }
    if crate::push::has_any_push_channel_enabled(&state.runtime.load()) {
        state.push_wakeup.notify_one();
    }
}

async fn publish_raw_event(state: &AppState, event: Value) {
    if let Some(mut redis) = state.redis.clone() {
        if let Err(err) = crate::realtime::publish(&mut redis, &event).await {
            tracing::warn!(
                ?err,
                "redis publish failed in schedules worker; falling back to local hub"
            );
            let _ = state.hub.send(event);
        }
    } else {
        let _ = state.hub.send(event);
    }
}

pub fn spawn_scheduled_messages_worker(
    state: AppState,
    mut shutdown_rx: watch::Receiver<bool>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(StdDuration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = shutdown_rx.wait_for(|&s| s) => break,
                _ = tick.tick() => {}
            }
            if let Err(err) = process_due_scheduled_messages_batch(&state, 20).await {
                tracing::warn!(%err, "scheduled messages worker tick failed");
            }
        }
    })
}

fn row_to_dto(row: sqlx::postgres::PgRow) -> ScheduledMessageDto {
    let card_json: Option<Value> = row.get("card_json");
    ScheduledMessageDto {
        id: row.get("id"),
        workspace_id: row.get("workspace_id"),
        channel_id: row.get("channel_id"),
        channel_name: row.get("channel_name"),
        parent_id: row.get("parent_id"),
        author_id: row.get("author_id"),
        target_ephemeral_user_id: row.get("target_ephemeral_user_id"),
        text: row.get("text"),
        card: card_json.and_then(|v| serde_json::from_value(v).ok()),
        recurrence: row.get("recurrence"),
        timezone: row.get("timezone"),
        next_run_at: row.get("next_run_at"),
        last_run_at: row.get("last_run_at"),
        status: row.get("status"),
        last_error: row.get("last_error"),
        created_at: row.get("created_at"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weekdays_recurrence_skips_weekend_in_shanghai_timezone() {
        // Friday 2026-05-01 09:00 Asia/Shanghai == 2026-05-01 01:00 UTC
        let fri = Utc.with_ymd_and_hms(2026, 5, 1, 1, 0, 0).unwrap();
        let next = compute_next_recurrence(fri, "weekdays", "Asia/Shanghai").unwrap();
        // Monday 2026-05-04 09:00 Asia/Shanghai == 2026-05-04 01:00 UTC
        assert_eq!(next, Utc.with_ymd_and_hms(2026, 5, 4, 1, 0, 0).unwrap());
    }

    #[test]
    fn monthly_recurrence_clamps_end_of_month_cleanly() {
        // 2026-01-31 09:00 UTC -> 2026-02-28 09:00 UTC
        let jan31 = Utc.with_ymd_and_hms(2026, 1, 31, 9, 0, 0).unwrap();
        let next = compute_next_recurrence(jan31, "monthly", "UTC").unwrap();
        assert_eq!(next, Utc.with_ymd_and_hms(2026, 2, 28, 9, 0, 0).unwrap());
        assert!(compute_next_recurrence(jan31, "none", "UTC").is_none());
    }

    #[test]
    fn timezone_validation_accepts_iana_and_offsets_and_rejects_garbage() {
        assert_eq!(
            normalize_timezone("Asia/Shanghai").unwrap(),
            "Asia/Shanghai"
        );
        assert_eq!(normalize_timezone("+08:00").unwrap(), "+08:00");
        assert_eq!(
            normalize_timezone("America/New_York").unwrap(),
            "America/New_York"
        );
        assert!(normalize_timezone("Mars/Olympus").is_err());
        // Strict explicit offset validation (#40a)
        assert!(normalize_timezone("+14:00").is_ok());
        assert!(normalize_timezone("+14:30").is_err());
        assert!(normalize_timezone("+-05:00").is_err());
        assert!(normalize_timezone("+08:-30").is_err());
    }

    #[test]
    fn dst_transitions_preserve_local_wall_clock_time_in_us_and_eu() {
        // US Spring-Forward (2026-03-08 02:00 EST -> 03:00 EDT):
        // 2026-03-07 09:00 EST = 14:00Z -> next day 2026-03-08 09:00 EDT = 13:00Z
        let pre_us_spring = Utc.with_ymd_and_hms(2026, 3, 7, 14, 0, 0).unwrap();
        assert_eq!(
            compute_next_recurrence(pre_us_spring, "daily", "America/New_York").unwrap(),
            Utc.with_ymd_and_hms(2026, 3, 8, 13, 0, 0).unwrap()
        );

        // US Fall-Back (2026-11-01 02:00 EDT -> 01:00 EST):
        // 2026-10-31 09:00 EDT = 13:00Z -> next day 2026-11-01 09:00 EST = 14:00Z
        let pre_us_fall = Utc.with_ymd_and_hms(2026, 10, 31, 13, 0, 0).unwrap();
        assert_eq!(
            compute_next_recurrence(pre_us_fall, "daily", "America/New_York").unwrap(),
            Utc.with_ymd_and_hms(2026, 11, 1, 14, 0, 0).unwrap()
        );

        // Europe Spring-Forward (2026-03-29 01:00 UTC):
        // 2026-03-28 09:00 CET (+01:00) = 08:00Z -> 2026-03-29 09:00 CEST (+02:00) = 07:00Z
        let pre_eu_spring = Utc.with_ymd_and_hms(2026, 3, 28, 8, 0, 0).unwrap();
        assert_eq!(
            compute_next_recurrence(pre_eu_spring, "daily", "Europe/Berlin").unwrap(),
            Utc.with_ymd_and_hms(2026, 3, 29, 7, 0, 0).unwrap()
        );

        // Europe Fall-Back (2026-10-25 01:00 UTC):
        // 2026-10-24 09:00 CEST (+02:00) = 07:00Z -> 2026-10-25 09:00 CET (+01:00) = 08:00Z
        let pre_eu_fall = Utc.with_ymd_and_hms(2026, 10, 24, 7, 0, 0).unwrap();
        assert_eq!(
            compute_next_recurrence(pre_eu_fall, "daily", "Europe/Berlin").unwrap(),
            Utc.with_ymd_and_hms(2026, 10, 25, 8, 0, 0).unwrap()
        );
    }
}
