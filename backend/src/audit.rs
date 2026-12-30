use crate::error::{ApiError, ApiResult};
use crate::models::AuditLogDto;
use axum::http::{HeaderMap, HeaderValue};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgPool;
use std::net::IpAddr;
use uuid::Uuid;

type Res<T = ()> = ApiResult<T>;
macro_rules! qexec { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query($s)$(.bind($a))*.execute($e).await }; }
macro_rules! qas_all { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_as($s)$(.bind($a))*.fetch_all($e).await }; }
macro_rules! fwd {
    ($($(#[$m:meta])* $v:vis fn $n:ident($($p:ident : $t:ty),*) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v fn $n($($p: $t),*) $(-> $r)? { $b })+
    };
}
macro_rules! afwd {
    ($($(#[$m:meta])* $v:vis async fn $n:ident($($p:ident : $t:ty),*) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v async fn $n($($p: $t),*) $(-> $r)? { $b })+
    };
}

#[derive(Debug, Default, Clone)]
pub struct AuditLogFilter<'a> {
    pub action: Option<&'a str>,
    pub category: Option<&'a str>,
    pub actor_id: Option<Uuid>,
    pub system_only: bool,
    pub query: Option<&'a str>,
    pub since: Option<DateTime<Utc>>,
}
impl<'a> AuditLogFilter<'a> {
    fn of_action(action: Option<&'a str>) -> Self {
        Self {
            action,
            ..Default::default()
        }
    }
}

pub struct AuditEntry<'a> {
    pub workspace_id: Option<Uuid>,
    pub actor_id: Option<Uuid>,
    pub action: &'a str,
    pub target_type: &'a str,
    pub target_id: String,
    pub meta: Value,
    pub ip: Option<String>,
}

fwd! {
    fn category_action_patterns(cat: Option<&str>) -> Res<Option<Vec<&'static str>>> => { let Some(raw) = cat.map(str::trim).filter(|v| !v.is_empty() && *v != "all") else { return Ok(None) }; let p: &'static [&'static str] = match raw { "members" => &["workspace.%", "user.%", "auth.%"], "channels" => &["channel.%"], "messages" | "messages_files" => &["message.%", "file.%"], "integrations" => &["webhook.%", "billing.%"], "exports" | "data_export" => &["workspace.export.%", "workspace.import.%", "channel.export.%", "user.export_%", "audit.export%", "siem.%"], "security" => &["auth.%", "user.password%", "user.session%", "user.export_%", "siem.%"], _ => return Err(ApiError::bad_request("invalid_audit_category", "Unknown audit log category")) }; Ok(Some(p.to_vec())) };
    fn escape_like_pattern(input: &str) -> String => { let mut out = String::from("%"); for ch in input.chars().take(120) { if matches!(ch, '\\' | '%' | '_') { out.push('\\'); } out.push(ch); } out.push('%'); out };
    pub fn resolve_trusted_client_ip(h: &HeaderMap, trusted_cidrs: &[String]) -> Option<IpAddr> => {
        let mut saw_xff = false;
        for xff in h.get_all("x-forwarded-for").iter().rev() {
            saw_xff = true;
            for raw_part in xff.as_bytes().rsplit(|&b| b == b',') {
                let s = std::str::from_utf8(raw_part).ok()?.trim_ascii();
                let ip = s.parse::<IpAddr>().ok()?;
                if !trusted_cidrs.is_empty()
                    && crate::dynamic_config::ip_matches_any_cidr(&ip.to_string(), trusted_cidrs)
                {
                    continue;
                }
                return Some(ip);
            }
        }
        if saw_xff {
            return None;
        }
        let real_ip = h
            .get_all("x-real-ip")
            .iter()
            .next_back()?
            .to_str()
            .ok()?
            .trim_ascii()
            .parse::<IpAddr>()
            .ok()?;
        if !trusted_cidrs.is_empty()
            && crate::dynamic_config::ip_matches_any_cidr(&real_ip.to_string(), trusted_cidrs)
        {
            return None;
        }
        Some(real_ip)
    };
    pub fn client_ip(h: &HeaderMap) -> Option<String> => resolve_trusted_client_ip(h, &[]).map(|ip| ip.to_string());
    pub fn sanitize_forwarded_headers(h: &mut HeaderMap, peer: Option<IpAddr>, trust: bool) => sanitize_forwarded_headers_with_trusted_proxies(h, peer, trust, &[]);
    pub fn sanitize_forwarded_headers_with_trusted_proxies(h: &mut HeaderMap, peer: Option<IpAddr>, trust: bool, trusted_cidrs: &[String]) => {
        let peer_is_trusted_proxy = trust
            && (trusted_cidrs.is_empty()
                || peer.is_some_and(|ip| crate::dynamic_config::ip_matches_any_cidr(&ip.to_string(), trusted_cidrs)));
        if !peer_is_trusted_proxy {
            h.remove("x-forwarded-for");
            h.remove("x-real-ip");
            h.remove("x-forwarded-proto");
            h.remove("x-forwarded-host");
            h.remove("forwarded");
            h.remove("cf-ipcountry");
            h.remove("cf-region");
            h.remove("cf-ipcity");
            h.remove("cloudfront-viewer-country");
            h.remove("cloudfront-viewer-country-region-name");
            h.remove("cloudfront-viewer-city");
            h.remove("x-vercel-ip-country");
            h.remove("x-vercel-ip-country-region");
            h.remove("x-vercel-ip-city");
            h.remove("eo-client-ipcountry");
            h.remove("x-geo-country");
            h.remove("x-geo-region");
            h.remove("x-geo-city");
            h.remove("x-client-country");
            h.remove("x-client-region");
            h.remove("x-client-city");
            h.remove("x-country-code");
            if let Some(ip) = peer && let Ok(v) = HeaderValue::from_str(&ip.to_string()) {
                h.insert("x-real-ip", v);
            }
        } else {
            let has_forwarded =
                h.contains_key("x-forwarded-for") || h.contains_key("x-real-ip");
            let resolved = if has_forwarded {
                resolve_trusted_client_ip(h, trusted_cidrs)
            } else {
                peer
            };
            h.remove("x-forwarded-for");
            h.remove("x-real-ip");
            if let Some(ip) = resolved && let Ok(v) = HeaderValue::from_str(&ip.to_string()) {
                h.insert("x-real-ip", v);
            }
        }
    };
}

pub async fn record(p: &PgPool, e: AuditEntry<'_>) -> Res {
    record_with_executor(p, e).await
}
pub async fn record_with_executor<'e>(
    ex: impl sqlx::Executor<'e, Database = sqlx::Postgres>,
    e: AuditEntry<'_>,
) -> Res {
    let sql = "INSERT INTO audit_logs (workspace_id, actor_id, action, target_type, target_id, meta, ip) VALUES ($1, $2, $3, $4, $5, $6, $7)";
    let (ws, ac, act, tt, tid, m, ip) = (
        e.workspace_id,
        e.actor_id,
        e.action,
        e.target_type,
        e.target_id,
        e.meta,
        e.ip,
    );
    qexec!(ex, sql, ws, ac, act, tt, tid, m, ip)?;
    Ok(())
}
#[allow(clippy::too_many_arguments)]
pub async fn log(
    p: &PgPool,
    ws: Option<Uuid>,
    actor: Option<Uuid>,
    act: &str,
    tt: &str,
    tid: impl Into<String>,
    meta: Value,
    ip: Option<String>,
) {
    if let Err(error) = record(
        p,
        AuditEntry {
            workspace_id: ws,
            actor_id: actor,
            action: act,
            target_type: tt,
            target_id: tid.into(),
            meta,
            ip,
        },
    )
    .await
    {
        tracing::warn!(?error, action = act, "failed to write audit log");
    }
}

afwd! {
    pub async fn list_logs_for_user(p: &PgPool, ws: Uuid, uid: Uuid, lim: i64, bef: Option<i64>, act: Option<&str>) -> Res<Vec<AuditLogDto>> => list_logs_for_user_filtered(p, ws, uid, lim, bef, &AuditLogFilter::of_action(act)).await;
    pub async fn list_logs(p: &PgPool, ws: Uuid, lim: i64, bef: Option<i64>, act: Option<&str>) -> Res<Vec<AuditLogDto>> => list_logs_filtered(p, ws, lim, bef, &AuditLogFilter::of_action(act)).await;
}

pub async fn list_logs_for_user_filtered(
    p: &PgPool,
    ws: Uuid,
    uid: Uuid,
    lim: i64,
    bef: Option<i64>,
    f: &AuditLogFilter<'_>,
) -> Res<Vec<AuditLogDto>> {
    if !matches!(
        crate::db::workspace_role(p, ws, uid).await?.as_deref(),
        Some("owner" | "admin")
    ) {
        return Err(ApiError::Forbidden);
    }
    list_logs_filtered(p, ws, lim, bef, f).await
}
pub async fn list_logs_filtered(
    p: &PgPool,
    ws: Uuid,
    lim: i64,
    bef: Option<i64>,
    f: &AuditLogFilter<'_>,
) -> Res<Vec<AuditLogDto>> {
    list_logs_filtered_capped(p, ws, lim, 100, bef, f).await
}

async fn list_logs_filtered_capped(
    p: &PgPool,
    ws: Uuid,
    lim: i64,
    max_lim: i64,
    bef: Option<i64>,
    f: &AuditLogFilter<'_>,
) -> Res<Vec<AuditLogDto>> {
    let act = f.action.map(str::trim).filter(|v| !v.is_empty());
    let (cats, lim) = (category_action_patterns(f.category)?, lim.clamp(1, max_lim));
    let pat = f
        .query
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(escape_like_pattern);
    type R = (
        i64,
        Option<Uuid>,
        Option<Uuid>,
        Option<String>,
        String,
        String,
        String,
        Value,
        Option<String>,
        DateTime<Utc>,
    );
    let sql = "SELECT a.id, a.workspace_id, a.actor_id, u.display_name, a.action, a.target_type, a.target_id, a.meta, a.ip, a.created_at FROM audit_logs a LEFT JOIN users u ON u.id = a.actor_id WHERE a.workspace_id = $1 AND ($2::bigint IS NULL OR a.id < $2) AND ($3::text IS NULL OR a.action = $3) AND ($4::text[] IS NULL OR a.action LIKE ANY($4)) AND ($5::uuid IS NULL OR a.actor_id = $5) AND (NOT $6::bool OR a.actor_id IS NULL) AND ($7::text IS NULL OR a.action ILIKE $7 ESCAPE '\\' OR a.target_type ILIKE $7 ESCAPE '\\' OR a.target_id ILIKE $7 ESCAPE '\\' OR COALESCE(u.display_name, '') ILIKE $7 ESCAPE '\\' OR COALESCE(a.ip, '') ILIKE $7 ESCAPE '\\' OR a.meta::text ILIKE $7 ESCAPE '\\') AND ($8::timestamptz IS NULL OR a.created_at >= $8) ORDER BY a.id DESC LIMIT $9";
    let (aid, sys, snc) = (f.actor_id, f.system_only, f.since);
    let rows: Vec<R> = qas_all!(p, sql, ws, bef, act, cats, aid, sys, pat, snc, lim)?;
    Ok(rows
        .into_iter()
        .map(|r| AuditLogDto {
            id: r.0,
            workspace_id: r.1,
            actor_id: r.2,
            actor_name: r.3,
            action: r.4,
            target_type: r.5,
            target_id: r.6,
            meta: r.7,
            ip: r.8,
            created_at: r.9,
        })
        .collect())
}

/// Paginates all matching audit logs (up to `max_rows`, default 10,000) for full CSV/JSONL export.
pub async fn list_logs_for_export(
    p: &PgPool,
    ws: Uuid,
    uid: Uuid,
    f: &AuditLogFilter<'_>,
    max_rows: usize,
) -> Res<Vec<AuditLogDto>> {
    if !matches!(
        crate::db::workspace_role(p, ws, uid).await?.as_deref(),
        Some("owner" | "admin")
    ) {
        return Err(ApiError::Forbidden);
    }
    let cap = max_rows.clamp(1, 50_000);
    let (mut out, mut before_id) = (Vec::new(), None);
    while out.len() < cap {
        let take = (cap - out.len()).min(2_000) as i64;
        let page = list_logs_filtered_capped(p, ws, take, 2_000, before_id, f).await?;
        if page.is_empty() {
            break;
        }
        before_id = page.last().map(|x| x.id);
        let done = page.len() < take as usize;
        out.extend(page);
        if done {
            break;
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SiemCursor {
    /// Explicit composite `"<tx_xid>:<id>"` cursor (including `"0:<id>"` for pre-0062 rows).
    Exact(i64, i64),
    /// Legacy pure numeric `after_id` or `"<id>"` cursor without a `tx_xid` component.
    LegacyId(i64),
}

/// Parse SIEM opaque cursor (`"<tx_xid>:<id>"`) or legacy non-negative integer `after_id`,
/// distinguishing explicit `"0:<id>"` cursors from legacy numeric `"<id>"` cursors.
pub fn parse_siem_cursor_typed(raw: &str) -> Option<SiemCursor> {
    let s = raw.trim();
    if let Some((x, id)) = s.split_once(':') {
        let xid = x.trim().parse::<i64>().ok()?;
        let row_id = id.trim().parse::<i64>().ok()?;
        if xid < 0 || row_id < 0 {
            return None;
        }
        Some(SiemCursor::Exact(xid, row_id))
    } else {
        let row_id = s.parse::<i64>().ok()?;
        if row_id < 0 {
            return None;
        }
        Some(SiemCursor::LegacyId(row_id))
    }
}

/// Parse SIEM opaque cursor (`"<tx_xid>:<id>"`) or legacy non-negative integer `after_id`.
pub fn parse_siem_cursor(raw: &str) -> Option<(i64, i64)> {
    match parse_siem_cursor_typed(raw)? {
        SiemCursor::Exact(xid, id) => Some((xid, id)),
        SiemCursor::LegacyId(id) => Some((0, id)),
    }
}

/// Commit-order gap-free ascending stream for SIEM collectors.
/// Only yields events whose `tx_xid < pg_snapshot_xmin(pg_current_snapshot())` ordered by
/// `(tx_xid, id)`, guaranteeing late-committing transactions with smaller `bigserial` IDs
/// are never skipped permanently.
pub async fn list_logs_siem_stream(
    p: &PgPool,
    ws: Uuid,
    cursor: Option<(i64, i64)>,
    after_id: Option<i64>,
    lim: i64,
) -> Res<(Vec<AuditLogDto>, String)> {
    let typed = match cursor {
        Some((0, id)) if id > 0 => Some(SiemCursor::LegacyId(id)),
        Some((x, id)) => Some(SiemCursor::Exact(x, id)),
        None => None,
    };
    list_logs_siem_stream_typed(p, ws, typed, after_id, lim).await
}

pub async fn list_logs_siem_stream_typed(
    p: &PgPool,
    ws: Uuid,
    cursor: Option<SiemCursor>,
    after_id: Option<i64>,
    lim: i64,
) -> Res<(Vec<AuditLogDto>, String)> {
    let lim = lim.clamp(1, 500);
    let resolved_cursor = match cursor {
        Some(c) => c,
        None => {
            let id = after_id.unwrap_or(0).max(0);
            if id > 0 {
                SiemCursor::LegacyId(id)
            } else {
                SiemCursor::Exact(0, 0)
            }
        }
    };

    match resolved_cursor {
        SiemCursor::Exact(after_xid, after_row_id) => {
            type R = (
                i64,
                i64,
                Option<Uuid>,
                Option<Uuid>,
                Option<String>,
                String,
                String,
                String,
                Value,
                Option<String>,
                DateTime<Utc>,
            );
            let sql = "WITH snap AS (
                           SELECT pg_snapshot_xmin(pg_current_snapshot())::text::bigint AS xmin
                       )
                       SELECT a.id, a.tx_xid, a.workspace_id, a.actor_id, u.display_name,
                              a.action, a.target_type, a.target_id, a.meta, a.ip, a.created_at
                       FROM audit_logs a
                       CROSS JOIN snap
                       LEFT JOIN users u ON u.id = a.actor_id
                       WHERE a.workspace_id = $1
                         AND a.tx_xid < snap.xmin
                         AND (a.tx_xid, a.id) > ($2, $3)
                       ORDER BY a.tx_xid ASC, a.id ASC
                       LIMIT $4";
            let rows: Vec<R> = qas_all!(p, sql, ws, after_xid, after_row_id, lim)?;
            let next_cursor = rows
                .last()
                .map(|r| format!("{}:{}", r.1, r.0))
                .unwrap_or_else(|| format!("{after_xid}:{after_row_id}"));
            let out = rows
                .into_iter()
                .map(|r| AuditLogDto {
                    id: r.0,
                    workspace_id: r.2,
                    actor_id: r.3,
                    actor_name: r.4,
                    action: r.5,
                    target_type: r.6,
                    target_id: r.7,
                    meta: r.8,
                    ip: r.9,
                    created_at: r.10,
                })
                .collect();
            Ok((out, next_cursor))
        }
        SiemCursor::LegacyId(raw_row_id) => {
            // Single-statement CTE evaluating `pg_snapshot_xmin(pg_current_snapshot())` once:
            // Priority 0 matches the exact `id = $2` row in this workspace so an out-of-order
            // late-committing transaction `(tx_xid=101, id=50)` is never jumped over when
            // resuming from `after_id=51` (`tx_xid=100, id=51`). Priority 1 falls back to
            // `id < $2` only when `id = $2` does not belong to this workspace.
            type R = (
                Option<i64>,
                Option<i64>,
                Option<Uuid>,
                Option<Uuid>,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
                Option<Value>,
                Option<String>,
                Option<DateTime<Utc>>,
                i64,
                i64,
            );
            let sql = "WITH snap AS (
                           SELECT pg_snapshot_xmin(pg_current_snapshot())::text::bigint AS xmin
                       ),
                       anchor AS (
                           SELECT tx_xid, id
                           FROM (
                               SELECT 0 AS prio, a.tx_xid, a.id
                               FROM audit_logs a
                               CROSS JOIN snap
                               WHERE a.workspace_id = $1
                                 AND a.id = $2
                                 AND a.tx_xid < snap.xmin
                               UNION ALL
                               SELECT 1 AS prio, a.tx_xid, a.id
                               FROM audit_logs a
                               CROSS JOIN snap
                               WHERE a.workspace_id = $1
                                 AND a.id < $2
                                 AND a.tx_xid < snap.xmin
                           ) candidates
                           ORDER BY prio ASC, tx_xid DESC, id DESC
                           LIMIT 1
                       ),
                       eff AS (
                           SELECT
                               COALESCE((SELECT tx_xid FROM anchor), 0::bigint) AS after_xid,
                               COALESCE((SELECT id FROM anchor), $2::bigint) AS after_row_id
                       )
                       SELECT a.id, a.tx_xid, a.workspace_id, a.actor_id, u.display_name,
                              a.action, a.target_type, a.target_id, a.meta, a.ip, a.created_at,
                              eff.after_xid, eff.after_row_id
                       FROM eff
                       CROSS JOIN snap
                       LEFT JOIN LATERAL (
                           SELECT al.*
                           FROM audit_logs al
                           WHERE al.workspace_id = $1
                             AND al.tx_xid < snap.xmin
                             AND (al.tx_xid, al.id) > (eff.after_xid, eff.after_row_id)
                           ORDER BY al.tx_xid ASC, al.id ASC
                           LIMIT $3
                       ) a ON TRUE
                       LEFT JOIN users u ON u.id = a.actor_id
                       ORDER BY a.tx_xid ASC NULLS LAST, a.id ASC NULLS LAST";
            let rows: Vec<R> = qas_all!(p, sql, ws, raw_row_id, lim)?;
            let (eff_xid, eff_row_id) = rows
                .first()
                .map(|r| (r.11, r.12))
                .unwrap_or((0, raw_row_id));
            let mut last_pair: Option<(i64, i64)> = None;
            let mut out = Vec::with_capacity(rows.len());
            for r in rows {
                if let (
                    Some(id),
                    Some(tx_xid),
                    Some(action),
                    Some(target_type),
                    Some(target_id),
                    Some(meta),
                    Some(created_at),
                ) = (r.0, r.1, r.5, r.6, r.7, r.8, r.10)
                {
                    last_pair = Some((tx_xid, id));
                    out.push(AuditLogDto {
                        id,
                        workspace_id: r.2,
                        actor_id: r.3,
                        actor_name: r.4,
                        action,
                        target_type,
                        target_id,
                        meta,
                        ip: r.9,
                        created_at,
                    });
                }
            }
            let next_cursor = last_pair
                .map(|(x, id)| format!("{x}:{id}"))
                .unwrap_or_else(|| format!("{eff_xid}:{eff_row_id}"));
            Ok((out, next_cursor))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn client_ip_reads_rightmost_valid_forwarded_address_and_rejects_garbage() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.1, not-an-ip, 203.0.113.42"),
        );
        assert_eq!(client_ip(&headers).as_deref(), Some("203.0.113.42"));

        let mut spoofed = HeaderMap::new();
        spoofed.insert("x-forwarded-for", HeaderValue::from_static("evil-bucket"));
        spoofed.insert("x-real-ip", HeaderValue::from_static("also-invalid"));
        assert_eq!(client_ip(&spoofed), None);
    }

    #[test]
    fn client_ip_uses_last_xff_header_when_multiple_headers_present() {
        let mut headers = HeaderMap::new();
        headers.append("x-forwarded-for", HeaderValue::from_static("198.51.100.99"));
        headers.append(
            "x-forwarded-for",
            HeaderValue::from_static("10.0.0.1, 203.0.113.7"),
        );
        assert_eq!(client_ip(&headers).as_deref(), Some("203.0.113.7"));
    }

    #[test]
    fn client_ip_rejects_non_utf8_xff_without_falling_back_to_x_real_ip() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_bytes(&[0xff, 0xfe, b'1']).unwrap(),
        );
        headers.insert("x-real-ip", HeaderValue::from_static("198.51.100.55"));
        assert_eq!(client_ip(&headers), None);
    }

    #[test]
    fn client_ip_rejects_invalid_rightmost_hop_without_scanning_left_or_x_real_ip() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.1, invalid-rightmost"),
        );
        headers.insert("x-real-ip", HeaderValue::from_static("198.51.100.2"));
        assert_eq!(client_ip(&headers), None);
    }

    #[test]
    fn client_ip_preserves_rightmost_proxy_ip_after_non_utf8_prefix() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_bytes(b"\xff\xfe, 203.0.113.9").unwrap(),
        );
        headers.insert("x-real-ip", HeaderValue::from_static("9.9.9.9"));
        assert_eq!(client_ip(&headers).as_deref(), Some("203.0.113.9"));
    }

    #[test]
    fn client_ip_rejects_non_utf8_rightmost_hop_without_leftward_scan_or_x_real_ip() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_bytes(b"198.51.100.1, \xff\xfe").unwrap(),
        );
        headers.insert("x-real-ip", HeaderValue::from_static("9.9.9.9"));
        assert_eq!(client_ip(&headers), None);
    }

    #[test]
    fn strip_untrusted_forwarded_headers_respects_trust_proxy_headers_mode() {
        let proxy_peer: std::net::IpAddr = "10.0.0.2".parse().unwrap();
        let direct_peer: std::net::IpAddr = "198.51.100.77".parse().unwrap();

        // Untrusted proxy mode: strip client-supplied forwarded headers and inject peer_ip.
        let mut untrusted = HeaderMap::new();
        untrusted.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        untrusted.insert("x-real-ip", HeaderValue::from_static("203.0.113.10"));
        sanitize_forwarded_headers(&mut untrusted, Some(direct_peer), false);
        assert!(untrusted.get("x-forwarded-for").is_none());
        assert_eq!(client_ip(&untrusted).as_deref(), Some("198.51.100.77"));

        // Trusted proxy mode with malformed XFF: strip invalid headers and NEVER inject proxy peer_ip.
        let mut malformed_trusted = HeaderMap::new();
        malformed_trusted.insert(
            "x-forwarded-for",
            HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap(),
        );
        malformed_trusted.insert("x-real-ip", HeaderValue::from_static("9.9.9.9"));
        sanitize_forwarded_headers(&mut malformed_trusted, Some(proxy_peer), true);
        assert!(malformed_trusted.get("x-forwarded-for").is_none());
        assert!(malformed_trusted.get("x-real-ip").is_none());
        assert_eq!(client_ip(&malformed_trusted), None);

        // Trusted proxy mode with non-UTF-8 client prefix + valid rightmost proxy hop: keep real client IP.
        let mut merged_trusted = HeaderMap::new();
        merged_trusted.insert(
            "x-forwarded-for",
            HeaderValue::from_bytes(b"\xff\xfe, 203.0.113.9").unwrap(),
        );
        sanitize_forwarded_headers(&mut merged_trusted, Some(proxy_peer), true);
        assert_eq!(client_ip(&merged_trusted).as_deref(), Some("203.0.113.9"));

        // M20: Multi-hop trusted proxies skip trusted CIDRs right-to-left and reject all-trusted XFF / x-real-ip.
        let trusted_cidrs = vec!["10.0.0.0/8".to_string(), "127.0.0.1/32".to_string()];
        let mut multi_hop = HeaderMap::new();
        multi_hop.insert(
            "x-forwarded-for",
            HeaderValue::from_static("198.51.100.7, 203.0.113.42, 10.0.0.2"),
        );
        sanitize_forwarded_headers_with_trusted_proxies(
            &mut multi_hop,
            Some(proxy_peer),
            true,
            &trusted_cidrs,
        );
        assert_eq!(client_ip(&multi_hop).as_deref(), Some("203.0.113.42"));

        let mut all_trusted = HeaderMap::new();
        all_trusted.insert(
            "x-forwarded-for",
            HeaderValue::from_static("10.99.99.99, 10.0.0.2"),
        );
        sanitize_forwarded_headers_with_trusted_proxies(
            &mut all_trusted,
            Some(proxy_peer),
            true,
            &trusted_cidrs,
        );
        assert_eq!(client_ip(&all_trusted), None);

        let mut trusted_real_ip = HeaderMap::new();
        trusted_real_ip.insert("x-real-ip", HeaderValue::from_static("10.0.0.9"));
        sanitize_forwarded_headers_with_trusted_proxies(
            &mut trusted_real_ip,
            Some(proxy_peer),
            true,
            &trusted_cidrs,
        );
        assert_eq!(client_ip(&trusted_real_ip), None);

        // Direct connection from a trusted loopback/bridge peer without forwarding headers
        // (e.g., SSH-tunneled Ops Console traffic via Docker bridge) keeps peer IP.
        let mut direct_from_trusted_peer = HeaderMap::new();
        sanitize_forwarded_headers_with_trusted_proxies(
            &mut direct_from_trusted_peer,
            Some(proxy_peer),
            true,
            &trusted_cidrs,
        );
        assert_eq!(
            client_ip(&direct_from_trusted_peer).as_deref(),
            Some("10.0.0.2")
        );
    }

    #[test]
    fn client_ip_supports_ipv6_and_clean_x_real_ip_fallback() {
        let mut ipv6 = HeaderMap::new();
        ipv6.insert(
            "x-forwarded-for",
            HeaderValue::from_static("2001:db8::1,  2001:db8::42 "),
        );
        assert_eq!(client_ip(&ipv6).as_deref(), Some("2001:db8::42"));

        let mut real_ip = HeaderMap::new();
        real_ip.insert("x-real-ip", HeaderValue::from_static(" 2001:db8::99 "));
        assert_eq!(client_ip(&real_ip).as_deref(), Some("2001:db8::99"));
    }

    #[test]
    fn category_action_patterns_maps_known_buckets_and_rejects_unknown() {
        assert_eq!(category_action_patterns(None).unwrap(), None);
        assert_eq!(category_action_patterns(Some("")).unwrap(), None);
        assert_eq!(category_action_patterns(Some("all")).unwrap(), None);
        assert_eq!(
            category_action_patterns(Some("members")).unwrap(),
            Some(vec!["workspace.%", "user.%", "auth.%"])
        );
        assert_eq!(
            category_action_patterns(Some("channels")).unwrap(),
            Some(vec!["channel.%"])
        );
        assert_eq!(
            category_action_patterns(Some("messages_files")).unwrap(),
            Some(vec!["message.%", "file.%"])
        );
        assert_eq!(
            category_action_patterns(Some("integrations")).unwrap(),
            Some(vec!["webhook.%", "billing.%"])
        );
        assert!(category_action_patterns(Some("bogus")).is_err());
    }

    #[test]
    fn escape_like_pattern_escapes_wildcards_and_caps_length() {
        assert_eq!(escape_like_pattern(r"100%_done\ok"), r"%100\%\_done\\ok%");
        let long_input = "a".repeat(200);
        let escaped = escape_like_pattern(&long_input);
        assert_eq!(escaped.len(), 122);
    }

    #[test]
    fn sanitize_forwarded_headers_strips_proto_host_and_forwarded_for_untrusted_peers() {
        let untrusted_peer: IpAddr = "198.51.100.77".parse().unwrap();
        let trusted_proxy: IpAddr = "10.0.0.2".parse().unwrap();
        let trusted_cidrs = vec!["10.0.0.0/8".to_string()];

        // Direct untrusted peer (trust=false) cannot spoof proto/host/forwarded headers.
        let mut direct_hdrs = HeaderMap::new();
        direct_hdrs.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.5"));
        direct_hdrs.insert("x-real-ip", HeaderValue::from_static("203.0.113.5"));
        direct_hdrs.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        direct_hdrs.insert("x-forwarded-host", HeaderValue::from_static("evil.example"));
        direct_hdrs.insert(
            "forwarded",
            HeaderValue::from_static("for=203.0.113.5;proto=https;host=evil.example"),
        );
        sanitize_forwarded_headers_with_trusted_proxies(
            &mut direct_hdrs,
            Some(untrusted_peer),
            false,
            &trusted_cidrs,
        );
        assert!(direct_hdrs.get("x-forwarded-for").is_none());
        assert!(direct_hdrs.get("x-forwarded-proto").is_none());
        assert!(direct_hdrs.get("x-forwarded-host").is_none());
        assert!(direct_hdrs.get("forwarded").is_none());
        assert_eq!(client_ip(&direct_hdrs).as_deref(), Some("198.51.100.77"));

        // Peer outside trusted_cidrs when trust=true is also untrusted and stripped.
        let mut outside_hdrs = HeaderMap::new();
        outside_hdrs.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        outside_hdrs.insert("x-forwarded-host", HeaderValue::from_static("evil.example"));
        outside_hdrs.insert("forwarded", HeaderValue::from_static("proto=https"));
        sanitize_forwarded_headers_with_trusted_proxies(
            &mut outside_hdrs,
            Some(untrusted_peer),
            true,
            &trusted_cidrs,
        );
        assert!(outside_hdrs.get("x-forwarded-proto").is_none());
        assert!(outside_hdrs.get("x-forwarded-host").is_none());
        assert!(outside_hdrs.get("forwarded").is_none());

        // Peer inside trusted_cidrs retains x-forwarded-proto from the trusted reverse proxy.
        let mut proxy_hdrs = HeaderMap::new();
        proxy_hdrs.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.8"));
        proxy_hdrs.insert("x-forwarded-proto", HeaderValue::from_static("https"));
        sanitize_forwarded_headers_with_trusted_proxies(
            &mut proxy_hdrs,
            Some(trusted_proxy),
            true,
            &trusted_cidrs,
        );
        assert_eq!(
            proxy_hdrs
                .get("x-forwarded-proto")
                .and_then(|v| v.to_str().ok()),
            Some("https")
        );
        assert_eq!(client_ip(&proxy_hdrs).as_deref(), Some("203.0.113.8"));
    }

    #[test]
    fn sanitize_forwarded_headers_strips_cdn_geo_headers_for_untrusted_peers_only() {
        let untrusted_peer: IpAddr = "198.51.100.77".parse().unwrap();
        let trusted_proxy: IpAddr = "10.0.0.2".parse().unwrap();
        let trusted_cidrs = vec!["10.0.0.0/8".to_string()];

        let mut direct_hdrs = HeaderMap::new();
        direct_hdrs.insert("cf-ipcountry", HeaderValue::from_static("US"));
        direct_hdrs.insert("cf-ipcity", HeaderValue::from_static("New York"));
        direct_hdrs.insert("cf-region", HeaderValue::from_static("New York"));
        direct_hdrs.insert("cloudfront-viewer-country", HeaderValue::from_static("DE"));
        direct_hdrs.insert("x-vercel-ip-country", HeaderValue::from_static("JP"));
        direct_hdrs.insert("x-geo-country", HeaderValue::from_static("CN"));
        direct_hdrs.insert("x-geo-city", HeaderValue::from_static("Hangzhou"));
        direct_hdrs.insert("eo-client-ipcountry", HeaderValue::from_static("SG"));
        sanitize_forwarded_headers_with_trusted_proxies(
            &mut direct_hdrs,
            Some(untrusted_peer),
            true,
            &trusted_cidrs,
        );
        assert!(direct_hdrs.get("cf-ipcountry").is_none());
        assert!(direct_hdrs.get("cf-ipcity").is_none());
        assert!(direct_hdrs.get("cf-region").is_none());
        assert!(direct_hdrs.get("cloudfront-viewer-country").is_none());
        assert!(direct_hdrs.get("x-vercel-ip-country").is_none());
        assert!(direct_hdrs.get("x-geo-country").is_none());
        assert!(direct_hdrs.get("x-geo-city").is_none());
        assert!(direct_hdrs.get("eo-client-ipcountry").is_none());

        let mut proxy_hdrs = HeaderMap::new();
        proxy_hdrs.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.8"));
        proxy_hdrs.insert("cf-ipcountry", HeaderValue::from_static("JP"));
        proxy_hdrs.insert("cf-ipcity", HeaderValue::from_static("Tokyo"));
        sanitize_forwarded_headers_with_trusted_proxies(
            &mut proxy_hdrs,
            Some(trusted_proxy),
            true,
            &trusted_cidrs,
        );
        assert_eq!(
            proxy_hdrs.get("cf-ipcountry").and_then(|v| v.to_str().ok()),
            Some("JP")
        );
        assert_eq!(
            proxy_hdrs.get("cf-ipcity").and_then(|v| v.to_str().ok()),
            Some("Tokyo")
        );
    }
}
