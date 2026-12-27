//! Multi-Node Safe Background Jobs for OarChat Pulse (`pg_try_advisory_xact_lock` +
//! zero connection-pool advisory-lock leaks):
//! 1. Daily Partition Pre-Creator (next 7 days on server `received_at`, zero PG DEFAULT deadlock).
//! 2. Incremental Hourly/Daily Rollup Worker (processes `analytics_rollup_dirty`, joins
//!    `analytics_verdict_overrides` so `clean + suspect + bot + crawler === 100%` stays closed!).
//! 3. Layer-2/3 Append-Only Cross-Visitor Clusterer (writes to `analytics_verdict_overrides`,
//!    NEVER mutating `analytics_events`!).
//! 4. Instance-Level Retention (`DETACH PARTITION CONCURRENTLY` + `DROP TABLE`) & Expired Blocklist Sweeper.

use crate::analytics::scoring::{FLAG_DATACENTER_ASN, FLAG_SPOOFED_CRAWLER, FLAG_ZERO_INTERACTION};
use crate::state::AppState;
use chrono::{DateTime, Duration, NaiveDate, Utc};
use sqlx::{PgPool, Row};
use std::time::Duration as StdDuration;
use tokio::sync::watch;

const LOCK_PARTITIONS: i32 = 7_042_001;
const LOCK_ROLLUP: i32 = 7_042_002;
const LOCK_CLUSTER: i32 = 7_042_003;
const LOCK_RETENTION: i32 = 7_042_004;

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

    tx.commit().await?;
    Ok(created)
}

/// Recomputes dirty hourly and daily rollups atomically inside a single transaction
/// (`pg_try_advisory_xact_lock`), strictly joining `analytics_verdict_overrides` and deleting
/// dirty markers ONLY after BOTH hourly & daily rollups succeed with `marked_at <= $3` (High #13).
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
        "SELECT site_id, bucket_hour, marked_at
         FROM analytics_rollup_dirty
         ORDER BY marked_at ASC
         LIMIT 64",
    )
    .fetch_all(&mut *tx)
    .await?;

    if dirty_rows.is_empty() {
        tx.commit().await?;
        return Ok(0);
    }

    let mut processed = 0usize;
    let mut touched_days: std::collections::HashSet<(String, NaiveDate)> =
        std::collections::HashSet::new();

    for (site_id, bucket_hour, _marked_at) in &dirty_rows {
        let next_hour = *bucket_hour + Duration::hours(1);
        let day = bucket_hour.date_naive();

        sqlx::query(
            "INSERT INTO analytics_rollup_hourly (
                site_id, bucket_hour, pv, clean_pv, suspect_pv, bot_pv, crawler_pv,
                uv, sessions, dc_count, zero_int_count, fake_search_count,
                search_pv, conversions, revenue_cents, engaged_ms_sum, updated_at
             )
             SELECT
                $1,
                $2,
                COUNT(*) FILTER (WHERE e.kind = 'pageview'),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean'),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'suspect'),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'bot'),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'crawler'),
                COUNT(DISTINCT e.visitor_id) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean'),
                COUNT(DISTINCT e.session_id) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean'),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND (e.bot_flags & $4) <> 0),
                COUNT(*) FILTER (WHERE e.kind = 'leave' AND (e.bot_flags & $5) <> 0),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND (e.bot_flags & $6) <> 0),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND e.channel_group IN ('Organic Search', 'AI Search')),
                COUNT(*) FILTER (WHERE e.kind = 'event' AND COALESCE(o.verdict, e.verdict) = 'clean'),
                COALESCE(SUM(e.revenue_cents) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean'), 0),
                COALESCE(SUM(e.engaged_ms) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean'), 0),
                now()
             FROM analytics_events e
             LEFT JOIN analytics_verdict_overrides o
               ON o.site_id = e.site_id AND o.visitor_id = e.visitor_id AND o.bucket_date = $7
             WHERE e.site_id = $1
               AND e.received_at >= $2
               AND e.received_at < $3
             ON CONFLICT (site_id, bucket_hour) DO UPDATE SET
               pv = EXCLUDED.pv,
               clean_pv = EXCLUDED.clean_pv,
               suspect_pv = EXCLUDED.suspect_pv,
               bot_pv = EXCLUDED.bot_pv,
               crawler_pv = EXCLUDED.crawler_pv,
               uv = EXCLUDED.uv,
               sessions = EXCLUDED.sessions,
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
        .execute(&mut *tx)
        .await?;

        touched_days.insert((site_id.clone(), day));
        processed += 1;
    }

    for (site_id, day) in touched_days {
        let day_start =
            DateTime::<Utc>::from_naive_utc_and_offset(day.and_hms_opt(0, 0, 0).unwrap(), Utc);
        let day_end = day_start + Duration::days(1);

        sqlx::query(
            "INSERT INTO analytics_rollup_daily (
                site_id, bucket_date, pv, clean_pv, suspect_pv, bot_pv, crawler_pv,
                uv, sessions, dc_count, zero_int_count, fake_search_count,
                search_pv, conversions, revenue_cents, engaged_ms_sum, updated_at
             )
             SELECT
                $1,
                $4,
                COUNT(*) FILTER (WHERE e.kind = 'pageview'),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean'),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'suspect'),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'bot'),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'crawler'),
                COUNT(DISTINCT e.visitor_id) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean'),
                COUNT(DISTINCT e.session_id) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean'),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND (e.bot_flags & $5) <> 0),
                COUNT(*) FILTER (WHERE e.kind = 'leave' AND (e.bot_flags & $6) <> 0),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND (e.bot_flags & $7) <> 0),
                COUNT(*) FILTER (WHERE e.kind = 'pageview' AND e.channel_group IN ('Organic Search', 'AI Search')),
                COUNT(*) FILTER (WHERE e.kind = 'event' AND COALESCE(o.verdict, e.verdict) = 'clean'),
                COALESCE(SUM(e.revenue_cents) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean'), 0),
                COALESCE(SUM(e.engaged_ms) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean'), 0),
                now()
             FROM analytics_events e
             LEFT JOIN analytics_verdict_overrides o
               ON o.site_id = e.site_id AND o.visitor_id = e.visitor_id AND o.bucket_date = $4
             WHERE e.site_id = $1
               AND e.received_at >= $2
               AND e.received_at < $3
             ON CONFLICT (site_id, bucket_date) DO UPDATE SET
               pv = EXCLUDED.pv,
               clean_pv = EXCLUDED.clean_pv,
               suspect_pv = EXCLUDED.suspect_pv,
               bot_pv = EXCLUDED.bot_pv,
               crawler_pv = EXCLUDED.crawler_pv,
               uv = EXCLUDED.uv,
               sessions = EXCLUDED.sessions,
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
        .execute(&mut *tx)
        .await?;
    }

    // Only delete dirty markers AFTER both hourly & daily rollups succeeded, preserving newer writes (`marked_at <= $3`).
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

    tx.commit().await?;
    Ok(processed)
}

/// Layer-2/3 Append-Only Cross-Visitor Clusterer: writes overrides into
/// `analytics_verdict_overrides` (NEVER mutating `analytics_events`) and marks ALL affected UTC
/// `bucket_hour`s for that day dirty so hourly & daily rollups stay 100% consistent (High #14).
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
    let rows = sqlx::query(
        "WITH clusters AS (
            SELECT e.site_id, e.ip_subnet_hash, e.fp_hash,
                   COUNT(DISTINCT e.visitor_id) AS vids,
                   AVG(e.bot_score) AS avg_score
            FROM analytics_events e
            JOIN analytics_sites s ON s.id = e.site_id AND s.deleted_at IS NULL
            WHERE e.received_at >= $1
              AND e.ip_subnet_hash IS NOT NULL
              AND e.fp_hash IS NOT NULL
              AND e.verdict IN ('clean', 'suspect')
            GROUP BY e.site_id, e.ip_subnet_hash, e.fp_hash
            HAVING COUNT(DISTINCT e.visitor_id) >= 5 AND AVG(e.bot_score) >= 35
         )
         SELECT DISTINCT e.site_id, e.visitor_id,
                (e.received_at AT TIME ZONE 'UTC')::date AS bucket_date
         FROM analytics_events e
         JOIN analytics_sites s ON s.id = e.site_id AND s.deleted_at IS NULL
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

    let mut overridden = 0usize;
    for row in rows {
        let site_id: String = row.get("site_id");
        let visitor_id: String = row.get("visitor_id");
        let bucket_date: NaiveDate = row.get("bucket_date");
        let day_start = DateTime::<Utc>::from_naive_utc_and_offset(
            bucket_date.and_hms_opt(0, 0, 0).unwrap(),
            Utc,
        );
        let day_end = day_start + Duration::days(1);

        sqlx::query(
            "INSERT INTO analytics_verdict_overrides
             (site_id, visitor_id, bucket_date, verdict, bot_score, stage, reason, updated_at)
             VALUES ($1, $2, $3, 'bot', 85, 'batch', 'layer3_subnet_fp_cluster', now())
             ON CONFLICT (site_id, visitor_id, bucket_date) DO UPDATE SET
               bot_score = GREATEST(analytics_verdict_overrides.bot_score, EXCLUDED.bot_score),
               verdict = 'bot',
               stage = 'batch',
               reason = EXCLUDED.reason,
               updated_at = now()",
        )
        .bind(&site_id)
        .bind(&visitor_id)
        .bind(bucket_date)
        .execute(&mut *tx)
        .await?;

        // Mark EVERY UTC hour of `bucket_date` where this visitor appeared dirty (High #14c & #14e).
        // Deduplicate `bucket_hour` in a subquery BEFORE projecting volatile `clock_timestamp()` so
        // multiple events in the same hour never produce duplicate conflict keys (`ERROR 21000`),
        // and use monotonic `clock_timestamp()` (NEVER transaction-start `now()`) so a long Layer-3
        // transaction can never move `marked_at` backwards and cause `run_incremental_rollup` to
        // delete the dirty marker prematurely.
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
        .bind(&site_id)
        .bind(&visitor_id)
        .bind(day_start)
        .bind(day_end)
        .execute(&mut *tx)
        .await?;

        overridden += 1;
    }

    tx.commit().await?;
    Ok(overridden)
}

/// Instance-level retention sweeper: finalizes any pending detached partitions first, then
/// detaches (`CONCURRENTLY`, non-blocking!) and drops daily partitions older than `retention_days`,
/// and removes expired composite blocklist entries.
/// Guarantees zero advisory-lock leaks even on task cancellation by detaching the connection from
/// `PgPool` for Step 2 (Critical #4, Item #39, Round-2 High #5 & Medium #12).
pub async fn run_retention_sweep(pool: &PgPool, retention_days: u32) -> anyhow::Result<usize> {
    let cutoff = Utc::now().date_naive() - Duration::days(i64::from(retention_days.clamp(7, 730)));

    // Step 1: Transaction-scoped lock to sweep expired blocklist rows & discover pending/expired partitions.
    let target_parts: Vec<(String, bool, bool)> = {
        let mut tx = pool.begin().await?;
        let got_lock: bool = sqlx::query_scalar(
            "SELECT pg_try_advisory_xact_lock(hashtext(COALESCE(current_schema(), '')), $1)",
        )
        .bind(LOCK_RETENTION)
        .fetch_one(&mut *tx)
        .await?;
        if !got_lock {
            return Ok(0);
        }
        sqlx::query("SET LOCAL statement_timeout = '10000ms'")
            .execute(&mut *tx)
            .await?;

        // Propagate errors cleanly instead of swallowing inside tx (avoids 25P02 — Round-2 Medium #12).
        sqlx::query("DELETE FROM analytics_blocklist WHERE expires_at <= now()")
            .execute(&mut *tx)
            .await?;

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
        .fetch_all(&mut *tx)
        .await?;

        tx.commit().await?;
        parts
            .into_iter()
            .filter_map(|(name, detach_pending)| {
                let is_expired = name
                    .strip_prefix("analytics_events_")
                    .and_then(|d| NaiveDate::parse_from_str(d, "%Y_%m_%d").ok())
                    .is_some_and(|day| day < cutoff);
                (detach_pending || is_expired).then_some((name, detach_pending, is_expired))
            })
            .collect()
    };

    if target_parts.is_empty() {
        return Ok(0);
    }

    // Step 2: `DETACH PARTITION ... CONCURRENTLY / FINALIZE` cannot run inside a transaction block.
    // Detach the connection from `PgPool` BEFORE acquiring session-level advisory lock / setting
    // `lock_timeout` so cancellation or drop closes the raw PgConnection instead of leaking state
    // back into the pool (Round-2 Medium #12).
    use sqlx::Connection;
    let mut conn = pool.acquire().await?.detach();
    let got_lock: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_lock(hashtext(COALESCE(current_schema(), '')), $1)",
    )
    .bind(LOCK_RETENTION)
    .fetch_one(&mut conn)
    .await?;
    if !got_lock {
        let _ = conn.close().await;
        return Ok(0);
    }

    let mut dropped = 0usize;
    let work_res: anyhow::Result<()> = async {
        sqlx::query("SET lock_timeout = '3s'")
            .execute(&mut conn)
            .await?;
        for (name, detach_pending, is_expired) in target_parts {
            // Finalize any interrupted `DETACH PARTITION CONCURRENTLY` first so PG does not stay
            // permanently stuck on `inhdetachpending = true` (Round-2 High #5).
            let detach_sql = if detach_pending {
                format!("ALTER TABLE analytics_events DETACH PARTITION {name} FINALIZE")
            } else {
                format!("ALTER TABLE analytics_events DETACH PARTITION {name} CONCURRENTLY")
            };
            if let Err(err) = sqlx::query(sqlx::AssertSqlSafe(detach_sql))
                .execute(&mut conn)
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
                    .execute(&mut conn)
                    .await
                {
                    Ok(_) => dropped += 1,
                    Err(err) => {
                        tracing::warn!(%err, partition = %name, "failed to drop detached analytics partition");
                    }
                }
            }
        }
        Ok(())
    }
    .await;

    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext(COALESCE(current_schema(), '')), $1)")
        .bind(LOCK_RETENTION)
        .execute(&mut conn)
        .await;
    let _ = conn.close().await;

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
        }

        let mut rollup_tick = tokio::time::interval(StdDuration::from_secs(60));
        let mut cluster_tick = tokio::time::interval(StdDuration::from_secs(300));
        let mut maint_tick = tokio::time::interval(StdDuration::from_secs(3600));
        rollup_tick.tick().await;
        cluster_tick.tick().await;
        maint_tick.tick().await;

        loop {
            tokio::select! {
                () = crate::state::wait_for_shutdown(&mut shutdown_rx) => break,
                _ = rollup_tick.tick() => {
                    // Run read-heavy analytics rollups on `query_pool` so `ingest_pool` is never starved (Item #40).
                    if let Err(err) = run_incremental_rollup(&state.analytics.query_pool).await {
                        tracing::warn!(?err, "analytics incremental rollup tick failed");
                    }
                    let _ = state.analytics.sync_blocklist_from_db().await;
                }
                _ = cluster_tick.tick() => {
                    if let Err(err) = run_layer3_cluster_reclassification(&state.analytics.query_pool).await {
                        tracing::warn!(?err, "analytics layer3 cluster tick failed");
                    }
                }
                _ = maint_tick.tick() => {
                    if let Err(err) = ensure_future_daily_partitions(&state.analytics.ingest_pool).await {
                        tracing::warn!(?err, "analytics periodic partition creation failed");
                    }
                    if let Err(err) = run_retention_sweep(
                        &state.analytics.query_pool,
                        state.analytics.config.retention_days,
                    ).await {
                        tracing::warn!(?err, "analytics periodic retention sweep failed");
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
