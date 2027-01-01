//! Multi-Node Safe Background Jobs for OarChat Pulse (`pg_try_advisory_xact_lock` +
//! zero connection-pool advisory-lock leaks):
//! 1. Daily Partition Pre-Creator (next 7 days on server `received_at`, zero PG DEFAULT deadlock).
//! 2. Incremental Hourly/Daily/Session/Dimension Rollup Worker (processes `analytics_rollup_dirty`,
//!    joins `analytics_verdict_overrides` so `clean + suspect + bot + crawler === 100%` stays closed!).
//! 3. Layer-2/3 Append-Only Cross-Visitor Clusterer (writes to `analytics_verdict_overrides` AND
//!    short-TTL `analytics_blocklist`, NEVER mutating `analytics_events`!).
//! 4. Automated Anomaly Traffic Alert Evaluator & Channel Card Dispatcher.
//! 5. Per-Site & Instance-Level Retention (`DETACH PARTITION CONCURRENTLY` + `DROP TABLE` +
//!    bounded sweeps across all non-partitioned auxiliary tables).

use crate::analytics::scoring::{
    FLAG_DATACENTER_ASN, FLAG_SPOOFED_CRAWLER, FLAG_ZERO_INTERACTION, truncate_clean_text,
};
use crate::models::{attach_analytics_card, normalize_body_full_with_limits_and_card};
use crate::state::AppState;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use oarchat_protocol::AnalyticsCardDto;
use serde_json::Value;
use sqlx::{PgPool, Row};
use std::time::Duration as StdDuration;
use tokio::sync::watch;
use uuid::Uuid;

pub const PULSE_SYSTEM_SENDER_NAME: &str = "OarChat Pulse";
pub const PULSE_SYSTEM_ICON_EMOJI: &str = "📊";

const LOCK_PARTITIONS: i32 = 7_042_001;
const LOCK_ROLLUP: i32 = 7_042_002;
const LOCK_CLUSTER: i32 = 7_042_003;
const LOCK_RETENTION: i32 = 7_042_004;
const LOCK_ALERTS: i32 = 7_042_005;

/// Formats a safe SQL daily partition identifier (`analytics_events_YYYY_MM_DD`).
pub fn daily_partition_name(day: NaiveDate) -> String {
    format!("analytics_events_{}", day.format("%Y_%m_%d"))
}

/// Ensures daily partitions exist for `[today - 1, today + 7]` on `received_at`.
/// Uses transaction-scoped `pg_try_advisory_xact_lock` so early errors/cancellation NEVER leak a lock (Critical #4).
pub async fn ensure_future_daily_partitions(pool: &PgPool) -> anyhow::Result<usize> {
    let mut tx = pool.begin().await?;
    let got_lock: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(hashtext(COALESCE(current_schema(), '')), $1)",
    )
    .bind(LOCK_PARTITIONS)
    .fetch_one(&mut *tx)
    .await?;
    if !got_lock {
        return Ok(0);
    }
    sqlx::query("SET LOCAL lock_timeout = '5s'")
        .execute(&mut *tx)
        .await?;

    let today = Utc::now().date_naive();
    let mut created = 0usize;
    for offset in -1i64..=7i64 {
        let day = today + Duration::days(offset);
        let next = day + Duration::days(1);
        let part_name = daily_partition_name(day);
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {part_name} PARTITION OF analytics_events \
             FOR VALUES FROM ('{} 00:00:00+00') TO ('{} 00:00:00+00')",
            day.format("%Y-%m-%d"),
            next.format("%Y-%m-%d")
        );
        match sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *tx)
            .await
        {
            Ok(_) => created += 1,
            Err(err) => {
                tracing::warn!(%err, partition = %part_name, "failed to create daily analytics partition");
                return Err(err.into());
            }
        }
    }

    let _ = sqlx::query(
        "INSERT INTO analytics_job_runs (job_kind, scope_key, bucket_key, ran_at)
         VALUES ('ensure_partitions', 'global', $1, now())
         ON CONFLICT (job_kind, scope_key, bucket_key) DO UPDATE SET ran_at = now()",
    )
    .bind(today.format("%Y-%m-%d").to_string())
    .execute(&mut *tx)
    .await;

    tx.commit().await?;
    Ok(created)
}

/// Recomputes dirty hourly, daily, session, and daily-dimension rollups atomically inside a single
/// transaction (`pg_try_advisory_xact_lock`), strictly joining `analytics_verdict_overrides` and
/// deleting dirty markers ONLY after all rollups succeed with `marked_at <= $3` (High #13).
pub async fn run_incremental_rollup(pool: &PgPool) -> anyhow::Result<usize> {
    let mut tx = pool.begin().await?;
    let got_lock: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(hashtext(COALESCE(current_schema(), '')), $1)",
    )
    .bind(LOCK_ROLLUP)
    .fetch_one(&mut *tx)
    .await?;
    if !got_lock {
        return Ok(0);
    }
    sqlx::query("SET LOCAL statement_timeout = '15000ms'")
        .execute(&mut *tx)
        .await?;

    let dirty_rows: Vec<(String, DateTime<Utc>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT d.site_id, d.bucket_hour, d.marked_at
         FROM analytics_rollup_dirty d
         JOIN analytics_sites s ON s.id = d.site_id AND s.deleted_at IS NULL
         ORDER BY d.marked_at ASC
         LIMIT 64",
    )
    .fetch_all(&mut *tx)
    .await?;

    if dirty_rows.is_empty() {
        // Clean up any orphaned dirty rows for soft-deleted or cascaded hard-deleted sites.
        sqlx::query(
            "DELETE FROM analytics_rollup_dirty d
             WHERE NOT EXISTS (
                 SELECT 1 FROM analytics_sites s
                 WHERE s.id = d.site_id AND s.deleted_at IS NULL
             )",
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        return Ok(0);
    }

    let mut processed = 0usize;
    let mut touched_days: std::collections::HashSet<(String, NaiveDate)> =
        std::collections::HashSet::new();

    for (site_id, bucket_hour, _marked_at) in &dirty_rows {
        let next_hour = *bucket_hour + Duration::hours(1);
        let day = bucket_hour.date_naive();
        let eng_thresh_ms: i64 = sqlx::query_scalar::<_, i32>(
            "SELECT engaged_threshold_sec FROM analytics_sites WHERE id = $1",
        )
        .bind(site_id)
        .fetch_optional(&mut *tx)
        .await?
        .map(|sec| i64::from(sec.clamp(1, 300)) * 1000)
        .unwrap_or(15_000);

        sqlx::query(
            "WITH evs AS (
                SELECT e.kind, e.visitor_id, e.session_id, e.engaged_ms, e.revenue_cents,
                       e.channel_group, e.bot_flags, e.event_name,
                       COALESCE(o.verdict, e.verdict) AS eff_verdict
                FROM analytics_events e
                LEFT JOIN analytics_verdict_overrides o
                  ON o.site_id = e.site_id AND o.visitor_id = e.visitor_id AND o.bucket_date = $7
                WHERE e.site_id = $1
                  AND e.received_at >= $2
                  AND e.received_at < $3
             ),
             sess AS (
                SELECT session_id,
                       COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean') AS pv_cnt,
                       COALESCE(SUM(engaged_ms) FILTER (WHERE eff_verdict IN ('clean', 'suspect')), 0) AS eng_ms
                FROM evs
                GROUP BY session_id
                HAVING COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean') > 0
                   AND COUNT(*) FILTER (WHERE eff_verdict = 'bot') = 0
             )
             INSERT INTO analytics_rollup_hourly (
                site_id, bucket_hour, pv, clean_pv, suspect_pv, bot_pv, crawler_pv,
                uv, sessions, single_page_sessions, unengaged_sessions, engaged_sessions,
                dc_count, zero_int_count, fake_search_count,
                search_pv, conversions, revenue_cents, engaged_ms_sum, updated_at
             )
             SELECT
                $1,
                $2,
                COUNT(*) FILTER (WHERE kind = 'pageview'),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean'),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'suspect'),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'bot'),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'crawler'),
                COUNT(DISTINCT visitor_id) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean'),
                (SELECT COUNT(*) FROM sess),
                (SELECT COUNT(*) FROM sess WHERE pv_cnt <= 1),
                (SELECT COUNT(*) FROM sess WHERE pv_cnt <= 1 AND eng_ms < $8),
                (SELECT COUNT(*) FROM sess WHERE eng_ms > 0),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND (bot_flags & $4) <> 0),
                COUNT(*) FILTER (WHERE kind = 'leave' AND (bot_flags & $5) <> 0),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND (bot_flags & $6) <> 0),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND channel_group IN ('Organic Search', 'AI Search')),
                COUNT(*) FILTER (WHERE kind = 'event' AND eff_verdict = 'clean' AND COALESCE(event_name, '') <> 'identify'),
                COALESCE(SUM(revenue_cents) FILTER (WHERE eff_verdict = 'clean'), 0),
                (SELECT COALESCE(SUM(eng_ms), 0)::bigint FROM sess),
                now()
             FROM evs
             ON CONFLICT (site_id, bucket_hour) DO UPDATE SET
               pv = EXCLUDED.pv,
               clean_pv = EXCLUDED.clean_pv,
               suspect_pv = EXCLUDED.suspect_pv,
               bot_pv = EXCLUDED.bot_pv,
               crawler_pv = EXCLUDED.crawler_pv,
               uv = EXCLUDED.uv,
               sessions = EXCLUDED.sessions,
               single_page_sessions = EXCLUDED.single_page_sessions,
               unengaged_sessions = EXCLUDED.unengaged_sessions,
               engaged_sessions = EXCLUDED.engaged_sessions,
               dc_count = EXCLUDED.dc_count,
               zero_int_count = EXCLUDED.zero_int_count,
               fake_search_count = EXCLUDED.fake_search_count,
               search_pv = EXCLUDED.search_pv,
               conversions = EXCLUDED.conversions,
               revenue_cents = EXCLUDED.revenue_cents,
               engaged_ms_sum = EXCLUDED.engaged_ms_sum,
               updated_at = now()",
        )
        .bind(site_id)
        .bind(*bucket_hour)
        .bind(next_hour)
        .bind(FLAG_DATACENTER_ASN)
        .bind(FLAG_ZERO_INTERACTION)
        .bind(FLAG_SPOOFED_CRAWLER)
        .bind(day)
        .bind(eng_thresh_ms)
        .execute(&mut *tx)
        .await?;

        touched_days.insert((site_id.clone(), day));
        processed += 1;
    }

    for (site_id, day) in touched_days {
        let day_start =
            DateTime::<Utc>::from_naive_utc_and_offset(day.and_hms_opt(0, 0, 0).unwrap(), Utc);
        let day_end = day_start + Duration::days(1);
        let eng_thresh_ms: i64 = sqlx::query_scalar::<_, i32>(
            "SELECT engaged_threshold_sec FROM analytics_sites WHERE id = $1",
        )
        .bind(&site_id)
        .fetch_optional(&mut *tx)
        .await?
        .map(|sec| i64::from(sec.clamp(1, 300)) * 1000)
        .unwrap_or(15_000);

        sqlx::query(
            "WITH evs AS (
                SELECT e.kind, e.visitor_id, e.session_id, e.engaged_ms, e.revenue_cents,
                       e.channel_group, e.bot_flags, e.event_name,
                       COALESCE(o.verdict, e.verdict) AS eff_verdict
                FROM analytics_events e
                LEFT JOIN analytics_verdict_overrides o
                  ON o.site_id = e.site_id AND o.visitor_id = e.visitor_id AND o.bucket_date = $4
                WHERE e.site_id = $1
                  AND e.received_at >= $2
                  AND e.received_at < $3
             ),
             sess AS (
                SELECT session_id,
                       COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean') AS pv_cnt,
                       COALESCE(SUM(engaged_ms) FILTER (WHERE eff_verdict IN ('clean', 'suspect')), 0) AS eng_ms
                FROM evs
                GROUP BY session_id
                HAVING COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean') > 0
                   AND COUNT(*) FILTER (WHERE eff_verdict = 'bot') = 0
             )
             INSERT INTO analytics_rollup_daily (
                site_id, bucket_date, pv, clean_pv, suspect_pv, bot_pv, crawler_pv,
                uv, sessions, single_page_sessions, unengaged_sessions, engaged_sessions,
                dc_count, zero_int_count, fake_search_count,
                search_pv, conversions, revenue_cents, engaged_ms_sum, updated_at
             )
             SELECT
                $1,
                $4,
                COUNT(*) FILTER (WHERE kind = 'pageview'),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean'),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'suspect'),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'bot'),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'crawler'),
                COUNT(DISTINCT visitor_id) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean'),
                (SELECT COUNT(*) FROM sess),
                (SELECT COUNT(*) FROM sess WHERE pv_cnt <= 1),
                (SELECT COUNT(*) FROM sess WHERE pv_cnt <= 1 AND eng_ms < $8),
                (SELECT COUNT(*) FROM sess WHERE eng_ms > 0),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND (bot_flags & $5) <> 0),
                COUNT(*) FILTER (WHERE kind = 'leave' AND (bot_flags & $6) <> 0),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND (bot_flags & $7) <> 0),
                COUNT(*) FILTER (WHERE kind = 'pageview' AND channel_group IN ('Organic Search', 'AI Search')),
                COUNT(*) FILTER (WHERE kind = 'event' AND eff_verdict = 'clean' AND COALESCE(event_name, '') <> 'identify'),
                COALESCE(SUM(revenue_cents) FILTER (WHERE eff_verdict = 'clean'), 0),
                (SELECT COALESCE(SUM(eng_ms), 0)::bigint FROM sess),
                now()
             FROM evs
             ON CONFLICT (site_id, bucket_date) DO UPDATE SET
               pv = EXCLUDED.pv,
               clean_pv = EXCLUDED.clean_pv,
               suspect_pv = EXCLUDED.suspect_pv,
               bot_pv = EXCLUDED.bot_pv,
               crawler_pv = EXCLUDED.crawler_pv,
               uv = EXCLUDED.uv,
               sessions = EXCLUDED.sessions,
               single_page_sessions = EXCLUDED.single_page_sessions,
               unengaged_sessions = EXCLUDED.unengaged_sessions,
               engaged_sessions = EXCLUDED.engaged_sessions,
               dc_count = EXCLUDED.dc_count,
               zero_int_count = EXCLUDED.zero_int_count,
               fake_search_count = EXCLUDED.fake_search_count,
               search_pv = EXCLUDED.search_pv,
               conversions = EXCLUDED.conversions,
               revenue_cents = EXCLUDED.revenue_cents,
               engaged_ms_sum = EXCLUDED.engaged_ms_sum,
               updated_at = now()",
        )
        .bind(&site_id)
        .bind(day_start)
        .bind(day_end)
        .bind(day)
        .bind(FLAG_DATACENTER_ASN)
        .bind(FLAG_ZERO_INTERACTION)
        .bind(FLAG_SPOOFED_CRAWLER)
        .bind(eng_thresh_ms)
        .execute(&mut *tx)
        .await?;

        // Populate compact `analytics_sessions` across adjacent 2h midnight boundaries so 30d/90d
        // & >90d `prev` visitor/session deduplication stays exact without scanning massive raw partitions!
        sqlx::query(
            "WITH day_sids AS (
                SELECT DISTINCT session_id
                FROM analytics_events
                WHERE site_id = $1 AND received_at >= $2 AND received_at < $3
             )
             INSERT INTO analytics_sessions (
                site_id, session_id, visitor_id, started_at, ended_at,
                entry_path, exit_path, pageviews, engaged_ms, has_leave, verdict, bot_score
             )
             SELECT
                $1,
                e.session_id,
                (ARRAY_AGG(e.visitor_id ORDER BY e.received_at ASC))[1] AS visitor_id,
                MIN(e.received_at) AS started_at,
                MAX(e.received_at) AS ended_at,
                COALESCE((ARRAY_AGG(e.path ORDER BY e.received_at ASC) FILTER (WHERE e.kind = 'pageview'))[1], '/') AS entry_path,
                COALESCE((ARRAY_AGG(e.path ORDER BY e.received_at DESC) FILTER (WHERE e.kind = 'pageview'))[1], '/') AS exit_path,
                GREATEST(COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean'), 1)::int AS pageviews,
                LEAST(COALESCE(SUM(e.engaged_ms) FILTER (WHERE COALESCE(o.verdict, e.verdict) IN ('clean', 'suspect')), 0), 86400000)::int AS engaged_ms,
                BOOL_OR(e.kind = 'leave') AS has_leave,
                CASE
                    WHEN COUNT(*) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'bot') > 0 THEN 'bot'
                    WHEN COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean') > 0 THEN 'clean'
                    WHEN COUNT(*) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'suspect') > 0 THEN 'suspect'
                    ELSE 'crawler'
                END AS verdict,
                MAX(COALESCE(o.bot_score, e.bot_score))::smallint AS bot_score
             FROM analytics_events e
             JOIN day_sids ds ON ds.session_id = e.session_id
             LEFT JOIN analytics_verdict_overrides o
               ON o.site_id = e.site_id
              AND o.visitor_id = e.visitor_id
              AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
             WHERE e.site_id = $1
               AND e.received_at >= ($2 - interval '2 hours')
               AND e.received_at < ($3 + interval '2 hours')
             GROUP BY e.session_id
             HAVING COUNT(*) FILTER (WHERE e.kind = 'pageview') > 0
             ON CONFLICT (site_id, session_id) DO UPDATE SET
               started_at = LEAST(analytics_sessions.started_at, EXCLUDED.started_at),
               ended_at = GREATEST(analytics_sessions.ended_at, EXCLUDED.ended_at),
               exit_path = EXCLUDED.exit_path,
               pageviews = GREATEST(analytics_sessions.pageviews, EXCLUDED.pageviews),
               engaged_ms = GREATEST(analytics_sessions.engaged_ms, EXCLUDED.engaged_ms),
               has_leave = analytics_sessions.has_leave OR EXCLUDED.has_leave,
               verdict = CASE
                   WHEN analytics_sessions.verdict = 'bot' OR EXCLUDED.verdict = 'bot' THEN 'bot'
                   WHEN analytics_sessions.verdict = 'clean' OR EXCLUDED.verdict = 'clean' THEN 'clean'
                   WHEN analytics_sessions.verdict = 'suspect' OR EXCLUDED.verdict = 'suspect' THEN 'suspect'
                   ELSE 'crawler'
               END,
               bot_score = GREATEST(analytics_sessions.bot_score, EXCLUDED.bot_score)",
        )
        .bind(&site_id)
        .bind(day_start)
        .bind(day_end)
        .execute(&mut *tx)
        .await?;

        // Recompute top daily dimension rollups (`page`, `source`, `channel`, `country`,
        // `device`, `browser`, `os`) in a SINGLE scan of the day's pageviews (plus 30m
        // cross-midnight session-entry lookback so `'source'` and `'channel'` attribute every
        // pageview to its session's entry referrer/channel, matching `compute_breakdown`).
        sqlx::query(
            "DELETE FROM analytics_rollup_dim_daily WHERE site_id = $1 AND bucket_date = $2",
        )
        .bind(&site_id)
        .bind(day)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "WITH windowed_pvs AS (
                SELECT
                    e.received_at,
                    e.visitor_id,
                    e.session_id,
                    e.path,
                    FIRST_VALUE(COALESCE(NULLIF(e.referrer_host, ''), 'Direct')) OVER (
                        PARTITION BY e.session_id ORDER BY e.received_at ASC, e.id ASC
                    ) AS source_key,
                    FIRST_VALUE(e.channel_group) OVER (
                        PARTITION BY e.session_id ORDER BY e.received_at ASC, e.id ASC
                    ) AS channel_group,
                    COALESCE(NULLIF(e.country, ''), 'Unknown') AS country_key,
                    e.device,
                    e.browser,
                    e.os,
                    (COALESCE(o.verdict, e.verdict) = 'clean') AS is_clean
                FROM analytics_events e
                LEFT JOIN analytics_verdict_overrides o
                  ON o.site_id = e.site_id AND o.visitor_id = e.visitor_id AND o.bucket_date = $4
                WHERE e.site_id = $1
                  AND e.kind = 'pageview'
                  AND e.received_at >= ($2 - interval '30 minutes')
                  AND e.received_at < $3
             ),
             day_pvs AS (
                SELECT
                    visitor_id,
                    session_id,
                    path,
                    source_key,
                    channel_group,
                    country_key,
                    device,
                    browser,
                    os,
                    is_clean
                FROM windowed_pvs
                WHERE received_at >= $2
             ),
             dim_agg AS (
                SELECT
                    d.dimension,
                    d.dim_key,
                    COUNT(*)::bigint AS pv,
                    COUNT(*) FILTER (WHERE p.is_clean)::bigint AS clean_pv,
                    COUNT(DISTINCT p.visitor_id) FILTER (WHERE p.is_clean)::bigint AS uv,
                    COUNT(DISTINCT p.session_id) FILTER (WHERE p.is_clean)::bigint AS sessions,
                    ROW_NUMBER() OVER (
                        PARTITION BY d.dimension
                        ORDER BY COUNT(*) FILTER (WHERE p.is_clean) DESC, COUNT(*) DESC, d.dim_key ASC
                    ) AS rn
                FROM day_pvs p
                CROSS JOIN LATERAL (
                    VALUES
                        ('page', p.path),
                        ('source', p.source_key),
                        ('channel', p.channel_group),
                        ('country', p.country_key),
                        ('device', p.device),
                        ('browser', p.browser),
                        ('os', p.os)
                ) AS d(dimension, dim_key)
                GROUP BY d.dimension, d.dim_key
             )
             INSERT INTO analytics_rollup_dim_daily (
                site_id, bucket_date, dimension, dim_key, pv, clean_pv, uv, sessions, bounces
             )
             SELECT $1, $4, dimension, dim_key, pv, clean_pv, uv, sessions, 0::bigint
             FROM dim_agg
             WHERE rn <= 50
             ON CONFLICT (site_id, bucket_date, dimension, dim_key) DO UPDATE SET
               pv = EXCLUDED.pv,
               clean_pv = EXCLUDED.clean_pv,
               uv = EXCLUDED.uv,
               sessions = EXCLUDED.sessions",
        )
        .bind(&site_id)
        .bind(day_start)
        .bind(day_end)
        .bind(day)
        .execute(&mut *tx)
        .await?;
    }

    // Only delete dirty markers AFTER all rollups succeeded, preserving newer writes (`marked_at <= $3`).
    for (site_id, bucket_hour, marked_at) in dirty_rows {
        sqlx::query(
            "DELETE FROM analytics_rollup_dirty
             WHERE site_id = $1 AND bucket_hour = $2 AND marked_at <= $3",
        )
        .bind(&site_id)
        .bind(bucket_hour)
        .bind(marked_at)
        .execute(&mut *tx)
        .await?;
    }

    let _ = sqlx::query(
        "INSERT INTO analytics_job_runs (job_kind, scope_key, bucket_key, ran_at)
         VALUES ('incremental_rollup', 'global', $1, now())
         ON CONFLICT (job_kind, scope_key, bucket_key) DO UPDATE SET ran_at = now()",
    )
    .bind(Utc::now().format("%Y-%m-%dT%H:%M").to_string())
    .execute(&mut *tx)
    .await;

    tx.commit().await?;
    Ok(processed)
}

/// Layer-2/3 Append-Only Cross-Visitor Clusterer: writes overrides into
/// `analytics_verdict_overrides` AND persists short-TTL composite `analytics_blocklist` rows
/// (so `/v` AdGuard and Layer-1 `/in` immediately block Layer-3 bot clusters!), NEVER mutating
/// `analytics_events`, and marks ALL affected UTC `bucket_hour`s dirty (High #14).
pub async fn run_layer3_cluster_reclassification(pool: &PgPool) -> anyhow::Result<usize> {
    let mut tx = pool.begin().await?;
    let got_lock: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(hashtext(COALESCE(current_schema(), '')), $1)",
    )
    .bind(LOCK_CLUSTER)
    .fetch_one(&mut *tx)
    .await?;
    if !got_lock {
        return Ok(0);
    }
    sqlx::query("SET LOCAL statement_timeout = '15000ms'")
        .execute(&mut *tx)
        .await?;

    let since = Utc::now() - Duration::hours(1);

    // Upsert 12-hour composite blocklist entries for newly detected Layer-3 bot clusters so
    // `/v` and `/in` block them immediately upon `sync_blocklist_from_db`.
    // Join `analytics_verdict_overrides` so already-overridden `'bot'` visitors never
    // resurrect deleted `layer3_cluster_auto` rows or accumulate phantom hits / rolling TTLs.
    sqlx::query(
        "WITH clusters AS (
            SELECT e.site_id,
                   e.ip_subnet_hash,
                   e.fp_hash,
                   COALESCE(MAX(e.subnet_kind), 'v4_24') AS subnet_kind
            FROM analytics_events e
            JOIN analytics_sites s ON s.id = e.site_id AND s.deleted_at IS NULL
            JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
            LEFT JOIN analytics_verdict_overrides o
              ON o.site_id = e.site_id
             AND o.visitor_id = e.visitor_id
             AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
            WHERE e.received_at >= $1
              AND e.ip_subnet_hash IS NOT NULL AND e.ip_subnet_hash <> ''
              AND e.fp_hash IS NOT NULL AND e.fp_hash <> '' AND e.fp_hash <> '*'
              AND COALESCE(o.verdict, e.verdict) IN ('clean', 'suspect')
            GROUP BY e.site_id, e.ip_subnet_hash, e.fp_hash
            HAVING COUNT(DISTINCT e.visitor_id) >= 5 AND AVG(COALESCE(o.bot_score, e.bot_score)) >= 35
            LIMIT 200
         )
         INSERT INTO analytics_blocklist (
            site_id, subnet_kind, ip_subnet_hash, fp_hash, reason, updated_at, expires_at
         )
         SELECT c.site_id,
                CASE WHEN c.subnet_kind = 'v6_64' THEN 'v6_64' ELSE 'v4_24' END,
                c.ip_subnet_hash,
                c.fp_hash,
                'layer3_cluster_auto',
                now(),
                now() + interval '12 hours'
         FROM clusters c
         ON CONFLICT (site_id, ip_subnet_hash, fp_hash) DO UPDATE SET
           updated_at = now(),
           expires_at = GREATEST(analytics_blocklist.expires_at, now() + interval '12 hours'),
           hits = analytics_blocklist.hits + 1",
    )
    .bind(since)
    .execute(&mut *tx)
    .await?;

    let rows = sqlx::query(
        "WITH clusters AS (
            SELECT e.site_id, e.ip_subnet_hash, e.fp_hash
            FROM analytics_events e
            JOIN analytics_sites s ON s.id = e.site_id AND s.deleted_at IS NULL
            JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
            WHERE e.received_at >= $1
              AND e.ip_subnet_hash IS NOT NULL AND e.ip_subnet_hash <> ''
              AND e.fp_hash IS NOT NULL AND e.fp_hash <> '' AND e.fp_hash <> '*'
              AND e.verdict IN ('clean', 'suspect')
            GROUP BY e.site_id, e.ip_subnet_hash, e.fp_hash
            HAVING COUNT(DISTINCT e.visitor_id) >= 5 AND AVG(e.bot_score) >= 35
         )
         SELECT DISTINCT e.site_id, e.visitor_id,
                (e.received_at AT TIME ZONE 'UTC')::date AS bucket_date
         FROM analytics_events e
         JOIN analytics_sites s ON s.id = e.site_id AND s.deleted_at IS NULL
         JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
         JOIN clusters c
           ON c.site_id = e.site_id
          AND c.ip_subnet_hash = e.ip_subnet_hash
          AND c.fp_hash = e.fp_hash
         LEFT JOIN analytics_verdict_overrides o
           ON o.site_id = e.site_id
          AND o.visitor_id = e.visitor_id
          AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
         WHERE e.received_at >= $1
           AND e.verdict IN ('clean', 'suspect')
           AND (o.verdict IS NULL OR o.verdict <> 'bot')
         LIMIT 500",
    )
    .bind(since)
    .fetch_all(&mut *tx)
    .await?;

    if rows.is_empty() {
        tx.commit().await?;
        return Ok(0);
    }

    let mut sids = Vec::with_capacity(rows.len());
    let mut vids = Vec::with_capacity(rows.len());
    let mut bdates = Vec::with_capacity(rows.len());
    for row in &rows {
        sids.push(row.get::<String, _>("site_id"));
        vids.push(row.get::<String, _>("visitor_id"));
        bdates.push(row.get::<NaiveDate, _>("bucket_date"));
    }

    // Batch upsert all overrides in ONE UNNEST statement rather than 500 round-trips.
    sqlx::query(
        "INSERT INTO analytics_verdict_overrides
         (site_id, visitor_id, bucket_date, verdict, bot_score, stage, reason, updated_at)
         SELECT t.sid, t.vid, t.bdate, 'bot', 85, 'batch', 'layer3_subnet_fp_cluster', now()
         FROM UNNEST($1::text[], $2::text[], $3::date[]) AS t(sid, vid, bdate)
         ON CONFLICT (site_id, visitor_id, bucket_date) DO UPDATE SET
           bot_score = GREATEST(analytics_verdict_overrides.bot_score, EXCLUDED.bot_score),
           verdict = 'bot',
           stage = 'batch',
           reason = EXCLUDED.reason,
           updated_at = now()",
    )
    .bind(&sids)
    .bind(&vids)
    .bind(&bdates)
    .execute(&mut *tx)
    .await?;

    for ((site_id, visitor_id), bucket_date) in sids.iter().zip(vids.iter()).zip(bdates.iter()) {
        let day_start = DateTime::<Utc>::from_naive_utc_and_offset(
            bucket_date.and_hms_opt(0, 0, 0).unwrap(),
            Utc,
        );
        let day_end = day_start + Duration::days(1);
        sqlx::query(
            "INSERT INTO analytics_rollup_dirty (site_id, bucket_hour, marked_at)
             SELECT $1, h.bucket_hour, clock_timestamp()
             FROM (
                 SELECT DISTINCT (date_trunc('hour', e.received_at AT TIME ZONE 'UTC') AT TIME ZONE 'UTC') AS bucket_hour
                 FROM analytics_events e
                 WHERE e.site_id = $1
                   AND e.visitor_id = $2
                   AND e.received_at >= $3
                   AND e.received_at < $4
             ) h
             ON CONFLICT (site_id, bucket_hour) DO UPDATE
             SET marked_at = GREATEST(analytics_rollup_dirty.marked_at + interval '1 microsecond', clock_timestamp())",
        )
        .bind(site_id)
        .bind(visitor_id)
        .bind(day_start)
        .bind(day_end)
        .execute(&mut *tx)
        .await?;
    }

    let _ = sqlx::query(
        "INSERT INTO analytics_job_runs (job_kind, scope_key, bucket_key, ran_at)
         VALUES ('layer3_cluster', 'global', $1, now())
         ON CONFLICT (job_kind, scope_key, bucket_key) DO UPDATE SET ran_at = now()",
    )
    .bind(Utc::now().format("%Y-%m-%dT%H:%M").to_string())
    .execute(&mut *tx)
    .await;

    tx.commit().await?;
    Ok(rows.len())
}

/// Evaluates hourly IVT anomaly thresholds (`invalid_alert_pct`, `dc_alert_pct`,
/// `fake_search_alert_pct`) across active sites, updates `analytics_sites.active_alert_count`,
/// and posts automated alert cards to Guest-free `linked_channel_id`s (with a 6-hour per-site cooldown).
pub async fn run_anomaly_alert_evaluation(state: &AppState) -> anyhow::Result<usize> {
    struct PendingChannelAlert {
        site_id: String,
        site_name: String,
        workspace_id: Uuid,
        channel_id: Uuid,
        ai_lang: String,
        pv: i64,
        risk_pct: f64,
        dc_count: i64,
        fake_search_count: i64,
    }

    let pending_pushes: Vec<PendingChannelAlert> = {
        let mut tx = state.analytics.query_pool.begin().await?;
        let got_lock: bool = sqlx::query_scalar(
            "SELECT pg_try_advisory_xact_lock(hashtext(COALESCE(current_schema(), '')), $1)",
        )
        .bind(LOCK_ALERTS)
        .fetch_one(&mut *tx)
        .await?;
        if !got_lock {
            return Ok(0);
        }
        sqlx::query("SET LOCAL statement_timeout = '10000ms'")
            .execute(&mut *tx)
            .await?;

        let since = Utc::now() - Duration::hours(1);
        let site_rows = sqlx::query(
            "SELECT s.id, s.workspace_id, s.name, s.linked_channel_id, s.push_alerts_enabled,
                    s.invalid_alert_pct, s.dc_alert_pct, s.fake_search_alert_pct,
                    s.ai_lang, s.last_alert_at, s.active_alert_count,
                    COALESCE(m.pv, 0)::bigint AS pv,
                    COALESCE(m.risk_pv, 0)::bigint AS risk_pv,
                    COALESCE(m.dc_count, 0)::bigint AS dc_count,
                    COALESCE(m.fake_search_count, 0)::bigint AS fake_search_count
             FROM analytics_sites s
             JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
             LEFT JOIN (
                 SELECT e.site_id,
                        COUNT(*) FILTER (WHERE e.kind = 'pageview') AS pv,
                        COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) IN ('suspect', 'bot')) AS risk_pv,
                        COUNT(*) FILTER (WHERE e.kind = 'pageview' AND (e.bot_flags & $2) <> 0) AS dc_count,
                        COUNT(*) FILTER (WHERE e.kind = 'pageview' AND (e.bot_flags & $3) <> 0) AS fake_search_count
                 FROM analytics_events e
                 LEFT JOIN analytics_verdict_overrides o
                   ON o.site_id = e.site_id
                  AND o.visitor_id = e.visitor_id
                  AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
                 WHERE e.received_at >= $1
                 GROUP BY e.site_id
             ) m ON m.site_id = s.id
             WHERE s.deleted_at IS NULL",
        )
        .bind(since)
        .bind(FLAG_DATACENTER_ASN)
        .bind(FLAG_SPOOFED_CRAWLER)
        .fetch_all(&mut *tx)
        .await?;

        let mut pushes = Vec::new();
        let cooldown_cutoff = Utc::now() - Duration::hours(6);

        for r in site_rows {
            let sid: String = r.get("id");
            let pv: i64 = r.get("pv");
            let risk_pv: i64 = r.get("risk_pv");
            let dc_count: i64 = r.get("dc_count");
            let fake_search_count: i64 = r.get("fake_search_count");
            let inv_thresh: f64 = r.get("invalid_alert_pct");
            let dc_thresh: f64 = r.get("dc_alert_pct");
            let fake_thresh: f64 = r.get("fake_search_alert_pct");
            let prev_count: i32 = r.get("active_alert_count");

            let (alert_count, risk_pct) = if pv >= 25 {
                let r_pct = (risk_pv as f64) * 100.0 / (pv as f64);
                let d_pct = (dc_count as f64) * 100.0 / (pv as f64);
                let f_pct = (fake_search_count as f64) * 100.0 / (pv as f64);
                let cnt = i32::from(r_pct >= inv_thresh)
                    + i32::from(d_pct >= dc_thresh)
                    + i32::from(f_pct >= fake_thresh);
                (cnt, r_pct)
            } else {
                (0, 0.0)
            };

            if alert_count != prev_count {
                sqlx::query("UPDATE analytics_sites SET active_alert_count = $2 WHERE id = $1")
                    .bind(&sid)
                    .bind(alert_count)
                    .execute(&mut *tx)
                    .await?;
            }

            let push_enabled: bool = r.get("push_alerts_enabled");
            let linked_ch: Option<Uuid> = r.get("linked_channel_id");
            let last_alert_at: Option<DateTime<Utc>> = r.get("last_alert_at");
            if alert_count > 0
                && push_enabled
                && let Some(channel_id) = linked_ch
                && last_alert_at.is_none_or(|ts| ts < cooldown_cutoff)
            {
                pushes.push(PendingChannelAlert {
                    site_id: sid,
                    site_name: r.get("name"),
                    workspace_id: r.get("workspace_id"),
                    channel_id,
                    ai_lang: r.get("ai_lang"),
                    pv,
                    risk_pct,
                    dc_count,
                    fake_search_count,
                });
            }
        }
        tx.commit().await?;
        pushes
    };

    let mut sent = 0usize;
    for alert in pending_pushes {
        let is_en = alert.ai_lang.eq_ignore_ascii_case("en");
        let clean_name = truncate_clean_text(&alert.site_name, 60);
        let (title, badge, summary) = if is_en {
            (
                format!("{clean_name} · Abnormal Traffic Alert"),
                Some(format!("Risk {:.1}%", alert.risk_pct)),
                format!(
                    "Last 1h: {} PV · Datacenter ASN {} · Spoofed crawlers {}",
                    alert.pv, alert.dc_count, alert.fake_search_count
                ),
            )
        } else {
            (
                format!("{clean_name} · 异常流量自动预警"),
                Some(format!("风险 {:.1}%", alert.risk_pct)),
                format!(
                    "近 1 小时：总浏览 {} PV · 机房 ASN {} 次 · 伪造爬虫 {} 次",
                    alert.pv, alert.dc_count, alert.fake_search_count
                ),
            )
        };
        let card = AnalyticsCardDto {
            redacted: false,
            site_id: Some(alert.site_id.clone()),
            site_name: Some(clean_name),
            card_kind: "alert".to_string(),
            title,
            badge,
            summary,
            visitor_id: None,
            target_section: Some("quality".to_string()),
            period: None,
            uv: None,
            clean_pv: None,
            pv: Some(alert.pv),
            online_now: None,
            clean_ratio_pct: None,
            risk_ratio_pct: Some(alert.risk_pct),
            bounce_pct: None,
            dc_count: Some(alert.dc_count),
            fake_search_count: Some(alert.fake_search_count),
            generated_at: Some(Utc::now()),
        };

        let Ok(mut body) = normalize_body_full_with_limits_and_card(
            "",
            &[],
            None,
            true,
            crate::models::DEFAULT_MAX_MESSAGE_CHARS,
            10,
        ) else {
            continue;
        };
        attach_analytics_card(&mut body, &card);
        body["sender_name"] = Value::String(PULSE_SYSTEM_SENDER_NAME.to_string());
        body["icon_emoji"] = Value::String(PULSE_SYSTEM_ICON_EMOJI.to_string());
        body["system_source"] = Value::String("pulse".to_string());

        // Single atomic dispatch transaction following global lock order
        // (`workspaces FOR SHARE` -> `channels FOR NO KEY UPDATE` -> `analytics_sites FOR NO KEY UPDATE`)
        // so concurrent guest joins cannot race with card insertion, private/owner-unjoined channels
        // receive alerts via the dedicated `OarChat Pulse` system identity, and failed posts never
        // burn the 6-hour cooldown.
        let mut tx = state.db.begin().await?;
        let anchor_user_id: Option<Uuid> = sqlx::query_scalar(
            "SELECT w.created_by
             FROM workspaces w
             WHERE w.id = $1 AND w.suspended_at IS NULL
             FOR SHARE",
        )
        .bind(alert.workspace_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(anchor_user_id) = anchor_user_id else {
            continue;
        };
        if crate::billing::ensure_workspace_writable_in_tx(&mut tx, alert.workspace_id)
            .await
            .is_err()
        {
            continue;
        }

        let ch_kind: Option<String> = sqlx::query_scalar(
            "SELECT kind FROM channels WHERE id = $1 AND workspace_id = $2 FOR NO KEY UPDATE",
        )
        .bind(alert.channel_id)
        .bind(alert.workspace_id)
        .fetch_optional(&mut *tx)
        .await?;
        if !matches!(ch_kind.as_deref(), Some("public" | "private")) {
            continue;
        }

        let has_guest: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1
                FROM channel_members cm
                JOIN memberships wm
                  ON wm.workspace_id = $1 AND wm.user_id = cm.user_id AND wm.deactivated_at IS NULL
                WHERE cm.channel_id = $2 AND wm.role = 'guest'
            )",
        )
        .bind(alert.workspace_id)
        .bind(alert.channel_id)
        .fetch_one(&mut *tx)
        .await?;
        if has_guest {
            continue;
        }

        let site_ready: Option<String> = sqlx::query_scalar(
            "SELECT id
             FROM analytics_sites
             WHERE id = $1
               AND workspace_id = $2
               AND deleted_at IS NULL
               AND push_alerts_enabled = true
               AND linked_channel_id = $3
               AND (last_alert_at IS NULL OR last_alert_at < now() - interval '6 hours')
             FOR NO KEY UPDATE",
        )
        .bind(&alert.site_id)
        .bind(alert.workspace_id)
        .bind(alert.channel_id)
        .fetch_optional(&mut *tx)
        .await?;
        if site_ready.is_none() {
            continue;
        }

        sqlx::query("UPDATE analytics_sites SET last_alert_at = now() WHERE id = $1")
            .bind(&alert.site_id)
            .execute(&mut *tx)
            .await?;

        match crate::messages::create_integration_message_detailed_in_tx(
            &mut tx,
            alert.channel_id,
            anchor_user_id,
            None,
            Uuid::new_v4(),
            body,
            true,
        )
        .await
        {
            Ok(created) => {
                tx.commit().await?;
                crate::api::broadcast_server_message(state, &created).await;
                sent += 1;
            }
            Err(err) => {
                tracing::warn!(
                    ?err,
                    site_id = %alert.site_id,
                    channel_id = %alert.channel_id,
                    "failed to post pulse anomaly alert card"
                );
            }
        }
    }
    Ok(sent)
}

/// Instance-level & per-site retention sweeper:
/// 1. Discovers and detaches (`CONCURRENTLY`/`FINALIZE`) + drops expired daily partitions FIRST,
///    decoupled from row-level deletions so large orphan sweeps can never starve partition expiry.
/// 2. Sweeps expired composite blocklist entries, tombstoned/orphan site events (using a recursive
///    loose index skip-scan over `analytics_events_site_time_idx` so the hourly check is
///    `O(distinct_sites * log N)` and only runs indexed `DELETE ... WHERE site_id = ANY($1)` when
///    orphan/deleted sites actually exist), per-site `raw_retain_days` expirations, and bounded
///    retention windows across ALL non-partitioned analytics tables.
///
/// Guarantees zero advisory-lock leaks even on task cancellation by holding `LOCK_RETENTION` on a
/// connection detached from `PgPool` across all phases.
pub async fn run_retention_sweep(pool: &PgPool, retention_days: u32) -> anyhow::Result<usize> {
    let base_retain = retention_days.clamp(7, 730);

    use sqlx::Connection;
    let mut lock_conn = pool.acquire().await?.detach();
    let got_lock: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_lock(hashtext(COALESCE(current_schema(), '')), $1)",
    )
    .bind(LOCK_RETENTION)
    .fetch_one(&mut lock_conn)
    .await?;
    if !got_lock {
        let _ = lock_conn.close().await;
        return Ok(0);
    }

    let mut dropped = 0usize;
    let work_res: anyhow::Result<()> = async {
        // Phase 1: Lightweight metadata discovery of effective retention horizon and expired /
        // detach-pending partitions (decoupled from any row-level DELETE work).
        let (eff_part_retain, cutoff, hourly_cutoff, target_parts) = {
            let mut meta_tx = pool.begin().await?;
            sqlx::query("SET LOCAL statement_timeout = '5000ms'")
                .execute(&mut *meta_tx)
                .await?;
            let max_site_retain: Option<i32> = sqlx::query_scalar(
                "SELECT MAX(raw_retain_days) FROM analytics_sites WHERE deleted_at IS NULL",
            )
            .fetch_one(&mut *meta_tx)
            .await?;
            let eff_part_retain = max_site_retain
                .map(|d| (d.clamp(7, 365) as u32).max(base_retain))
                .unwrap_or(base_retain)
                .clamp(7, 730);
            let cutoff = Utc::now().date_naive() - Duration::days(i64::from(eff_part_retain));
            let hourly_cutoff = Utc::now() - Duration::days(i64::from(eff_part_retain.max(180)));

            let parts: Vec<(String, bool)> = sqlx::query_as(
                "SELECT c.relname::text, i.inhdetachpending
                 FROM pg_inherits i
                 JOIN pg_class p ON p.oid = i.inhparent
                 JOIN pg_class c ON c.oid = i.inhrelid
                 JOIN pg_namespace n ON n.oid = c.relnamespace
                 WHERE p.relname = 'analytics_events'
                   AND n.nspname = current_schema()
                   AND c.relname ~ '^analytics_events_[0-9]{4}_[0-9]{2}_[0-9]{2}$'
                 ORDER BY i.inhdetachpending DESC, c.relname ASC",
            )
            .fetch_all(&mut *meta_tx)
            .await?;
            meta_tx.commit().await?;

            let target_parts: Vec<(String, bool, bool)> = parts
                .into_iter()
                .filter_map(|(name, detach_pending)| {
                    let is_expired = name
                        .strip_prefix("analytics_events_")
                        .and_then(|d| NaiveDate::parse_from_str(d, "%Y_%m_%d").ok())
                        .is_some_and(|day| day < cutoff);
                    (detach_pending || is_expired).then_some((name, detach_pending, is_expired))
                })
                .collect();
            (eff_part_retain, cutoff, hourly_cutoff, target_parts)
        };

        // Phase 2: Detach & drop expired daily partitions FIRST (`DETACH PARTITION CONCURRENTLY /
        // FINALIZE` cannot run inside a transaction block; runs directly on `lock_conn`).
        if !target_parts.is_empty() {
            sqlx::query("SET lock_timeout = '3s'")
                .execute(&mut lock_conn)
                .await?;
            for (name, detach_pending, is_expired) in target_parts {
                let detach_sql = if detach_pending {
                    format!("ALTER TABLE analytics_events DETACH PARTITION {name} FINALIZE")
                } else {
                    format!("ALTER TABLE analytics_events DETACH PARTITION {name} CONCURRENTLY")
                };
                if let Err(err) = sqlx::query(sqlx::AssertSqlSafe(detach_sql))
                    .execute(&mut lock_conn)
                    .await
                {
                    tracing::warn!(
                        %err,
                        partition = %name,
                        detach_pending,
                        "failed to detach expired analytics partition"
                    );
                    continue;
                }
                if is_expired {
                    let drop_sql = format!("DROP TABLE IF EXISTS {name}");
                    match sqlx::query(sqlx::AssertSqlSafe(drop_sql))
                        .execute(&mut lock_conn)
                        .await
                    {
                        Ok(_) => dropped += 1,
                        Err(err) => {
                            tracing::warn!(%err, partition = %name, "failed to drop detached analytics partition");
                        }
                    }
                }
            }
        }

        // Phase 3: Sweep blocklist, quarantine, orphan/deleted sites (via loose index skip-scan),
        // per-site `raw_retain_days`, and bounded non-partitioned auxiliary tables.
        let mut tx = pool.begin().await?;
        sqlx::query("SET LOCAL statement_timeout = '15000ms'")
            .execute(&mut *tx)
            .await?;

        sqlx::query("DELETE FROM analytics_blocklist WHERE expires_at <= now()")
            .execute(&mut *tx)
            .await?;

        sqlx::query(
            "DELETE FROM analytics_events_quarantine q
             WHERE NOT EXISTS (
                 SELECT 1 FROM analytics_sites s
                 WHERE s.id = q.site_id AND s.deleted_at IS NULL
             )",
        )
        .execute(&mut *tx)
        .await?;

        // Recursive loose index skip-scan over `analytics_events_site_time_idx (site_id, received_at DESC)`
        // discovers distinct `site_id`s in `O(distinct_sites * log N)` and only touches rows when
        // orphan or soft-deleted `site_id`s actually exist.
        let orphan_site_ids: Vec<String> = sqlx::query_scalar(
            "WITH RECURSIVE distinct_sites AS (
                (
                    SELECT e.site_id
                    FROM analytics_events e
                    ORDER BY e.site_id ASC
                    LIMIT 1
                )
                UNION ALL
                SELECT (
                    SELECT e.site_id
                    FROM analytics_events e
                    WHERE e.site_id > ds.site_id
                    ORDER BY e.site_id ASC
                    LIMIT 1
                )
                FROM distinct_sites ds
                WHERE ds.site_id IS NOT NULL
             )
             SELECT ds.site_id
             FROM distinct_sites ds
             WHERE ds.site_id IS NOT NULL
               AND NOT EXISTS (
                   SELECT 1 FROM analytics_sites s
                   WHERE s.id = ds.site_id AND s.deleted_at IS NULL
               )",
        )
        .fetch_all(&mut *tx)
        .await?;

        if !orphan_site_ids.is_empty() {
            sqlx::query("DELETE FROM analytics_events WHERE site_id = ANY($1::text[])")
                .bind(&orphan_site_ids)
                .execute(&mut *tx)
                .await?;
        }

        // Respect per-site `raw_retain_days` shorter than the shared partition retention horizon.
        sqlx::query(
            "DELETE FROM analytics_events e
             USING analytics_sites s
             WHERE e.site_id = s.id
               AND s.deleted_at IS NULL
               AND s.raw_retain_days < $1
               AND e.received_at < now() - make_interval(days => s.raw_retain_days)",
        )
        .bind(eff_part_retain as i32)
        .execute(&mut *tx)
        .await?;

        // Sweep all non-partitioned auxiliary tables so none grow without bound.
        sqlx::query(
            "DELETE FROM analytics_events_quarantine WHERE received_at < now() - interval '14 days'",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM analytics_verdict_overrides WHERE bucket_date < $1")
            .bind(cutoff)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM analytics_rollup_hourly WHERE bucket_hour < $1")
            .bind(hourly_cutoff)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM analytics_edge_hourly WHERE bucket_hour < $1")
            .bind(hourly_cutoff)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "DELETE FROM analytics_sessions WHERE started_at < now() - interval '365 days'",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM analytics_rollup_dim_daily WHERE bucket_date < current_date - 730",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM analytics_rollup_daily WHERE bucket_date < current_date - 730")
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "DELETE FROM analytics_ai_reports WHERE generated_at < now() - interval '180 days'",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM analytics_job_runs WHERE ran_at < now() - interval '30 days'")
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(())
    }
    .await;

    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext(COALESCE(current_schema(), '')), $1)")
        .bind(LOCK_RETENTION)
        .execute(&mut lock_conn)
        .await;
    let _ = lock_conn.close().await;

    work_res?;
    Ok(dropped)
}

pub fn spawn_analytics_jobs(
    state: AppState,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if let Err(err) = ensure_future_daily_partitions(&state.analytics.ingest_pool).await {
            tracing::warn!(?err, "analytics startup partition bootstrap failed");
        }
        let synced = state.analytics.sync_blocklist_from_db().await;
        if synced > 0 {
            tracing::info!(synced, "synced active analytics composite blocklist");
        }
        if !state.analytics.config.air_gapped_offline {
            let http = state.http.clone();
            let crawlers = state.analytics.crawlers.clone();
            tokio::spawn(async move {
                let n = crawlers.refresh_official_ranges(&http).await;
                if n > 0 {
                    tracing::info!(
                        cidrs = n,
                        "refreshed official search & AI crawler IP ranges"
                    );
                }
            });
            if state.analytics.config.geoip_auto_download
                && state.analytics.config.geoip_path.is_none()
            {
                let http = state.http.clone();
                let geoip = state.analytics.geoip.clone();
                let edition = state.analytics.config.geoip_edition;
                let cache_dir = state.analytics.config.geoip_cache_dir.clone();
                tokio::spawn(async move {
                    let _ = geoip
                        .refresh_dbip_lite(&http, edition, cache_dir.as_deref())
                        .await;
                });
            }
        }

        let mut rollup_tick = tokio::time::interval(StdDuration::from_secs(60));
        let mut cluster_tick = tokio::time::interval(StdDuration::from_secs(300));
        let mut maint_tick = tokio::time::interval(StdDuration::from_secs(3600));
        rollup_tick.tick().await;
        cluster_tick.tick().await;
        maint_tick.tick().await;
        let mut maint_hours: u32 = 0;

        loop {
            tokio::select! {
                () = crate::state::wait_for_shutdown(&mut shutdown_rx) => break,
                _ = rollup_tick.tick() => {
                    if let Err(err) = run_incremental_rollup(&state.analytics.query_pool).await {
                        tracing::warn!(?err, "analytics incremental rollup tick failed");
                    }
                    let _ = state.analytics.sync_blocklist_from_db().await;
                }
                _ = cluster_tick.tick() => {
                    match run_layer3_cluster_reclassification(&state.analytics.query_pool).await {
                        Ok(n) if n > 0 => {
                            let _ = state.analytics.sync_blocklist_from_db().await;
                        }
                        Ok(_) => {}
                        Err(err) => {
                            tracing::warn!(?err, "analytics layer3 cluster tick failed");
                        }
                    }
                    if let Err(err) = run_anomaly_alert_evaluation(&state).await {
                        tracing::warn!(?err, "analytics anomaly alert evaluation tick failed");
                    }
                }
                _ = maint_tick.tick() => {
                    maint_hours = maint_hours.wrapping_add(1);
                    if let Err(err) = ensure_future_daily_partitions(&state.analytics.ingest_pool).await {
                        tracing::warn!(?err, "analytics periodic partition creation failed");
                    }
                    if let Err(err) = run_retention_sweep(
                        &state.analytics.query_pool,
                        state.analytics.config.retention_days,
                    ).await {
                        tracing::warn!(?err, "analytics periodic retention sweep failed");
                    }
                    if !state.analytics.config.air_gapped_offline && maint_hours.is_multiple_of(12) {
                        let n = state.analytics.crawlers.refresh_official_ranges(&state.http).await;
                        if n > 0 {
                            tracing::info!(cidrs = n, "periodically refreshed official search & AI crawler IP ranges");
                        }
                    }
                    if !state.analytics.config.air_gapped_offline
                        && state.analytics.config.geoip_auto_download
                        && state.analytics.config.geoip_path.is_none()
                        && (state
                            .analytics
                            .geoip
                            .needs_auto_refresh(state.analytics.config.geoip_edition)
                            || maint_hours.is_multiple_of(24))
                    {
                        let _ = state
                            .analytics
                            .geoip
                            .refresh_dbip_lite(
                                &state.http,
                                state.analytics.config.geoip_edition,
                                state.analytics.config.geoip_cache_dir.as_deref(),
                            )
                            .await;
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daily_partition_name_is_strictly_safe_identifier() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        assert_eq!(daily_partition_name(d), "analytics_events_2026_12_27");
    }
}
