//! PostgreSQL 16 Analytical Queries for OarChat Pulse.
//!
//! Guarantees (P0-5 & P1-8):
//! - Runs strictly on dedicated `query_pool` with `SET LOCAL statement_timeout = '3000ms'`.
//! - Honors site IANA `timezone` (`pg_timezone_names`) for `"today"` boundaries and hourly/daily
//!   trend series buckets (DST-safe via PostgreSQL `date_trunc(..., tz)`).
//! - Uses pre-aggregated `analytics_rollup_hourly` / `analytics_rollup_daily` + `analytics_sessions`
//!   for large unfiltered long-range windows and >90d `prev` period comparisons.
//! - Uses session-scoped acquisition filtering so filtering by `source` / `channel` / `utm_*`
//!   preserves multi-page session depth, `leave` engagement duration, bounce rate, and conversions.
//! - Honors `analytics_verdict_overrides` on every raw query so Rollups and raw drills stay closed.
//! - Computes `clean_pages_per_visitor = clean_pv / uv` (never inflated by bots/crawlers).

use crate::analytics::AnalyticsRuntime;
use crate::analytics::scoring::{
    FLAG_DATACENTER_ASN, FLAG_SPOOFED_CRAWLER, FLAG_ZERO_INTERACTION, SIGNAL_CATALOG,
    decode_bot_flags,
};
use crate::error::{ApiError, ApiResult};
use chrono::{DateTime, Duration, NaiveDate, Utc};
use oarchat_protocol::{
    AnalyticsAdguardResponse, AnalyticsAdguardTierEstimateDto, AnalyticsBreakdownResponse,
    AnalyticsBreakdownRowDto, AnalyticsCrawlerBucketDto, AnalyticsEdgeAgentDto,
    AnalyticsFunnelEvaluateResponse, AnalyticsFunnelStepInput, AnalyticsFunnelStepResultDto,
    AnalyticsMultiSiteRankingResponse, AnalyticsOverviewPrevDto, AnalyticsOverviewResponse,
    AnalyticsQualityResponse, AnalyticsSeriesPointDto, AnalyticsSignalCountDto,
    AnalyticsSiteRankRowDto, AnalyticsSlowPageDto, AnalyticsVisitorDetailResponse,
    AnalyticsVisitorSummaryDto, AnalyticsVisitorTimelineItemDto, AnalyticsVisitorsResponse,
    AnalyticsVitalMetricDto, AnalyticsVitalsResponse,
};
use redis::aio::ConnectionManager;
use sqlx::{PgConnection, PgPool, Row};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, Default)]
pub struct AnalyticsFilter {
    pub period: String, // "today" | "24h" | "7d" | "30d" | "90d"
    pub source: Option<String>,
    pub page: Option<String>,
    pub country: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
    pub device: Option<String>,
    pub browser: Option<String>,
    pub os: Option<String>,
    pub screen: Option<String>,
    pub channel: Option<String>,
    pub utm_source: Option<String>,
    pub utm_campaign: Option<String>,
    pub utm_medium: Option<String>,
    pub ft_source: Option<String>,
}

impl AnalyticsFilter {
    pub fn has_cross_filters(&self) -> bool {
        self.has_acquisition_filters()
            || self.page.is_some()
            || self.country.is_some()
            || self.region.is_some()
            || self.city.is_some()
            || self.device.is_some()
            || self.browser.is_some()
            || self.os.is_some()
            || self.screen.is_some()
    }

    /// True when filtering by session-entry acquisition dimensions (`source`, `channel`, `utm_*`,
    /// `ft_source`), which must retain subsequent pages, `leave` engagement, and `event` conversions
    /// within matching sessions!
    pub fn has_acquisition_filters(&self) -> bool {
        self.source.is_some()
            || self.channel.is_some()
            || self.utm_source.is_some()
            || self.utm_campaign.is_some()
            || self.utm_medium.is_some()
            || self.ft_source.is_some()
    }

    pub fn period_window(&self) -> (&'static str, DateTime<Utc>, DateTime<Utc>, bool) {
        let now = Utc::now();
        match self.period.trim().to_ascii_lowercase().as_str() {
            "today" => {
                let start = now
                    .date_naive()
                    .and_hms_opt(0, 0, 0)
                    .map(|n| DateTime::<Utc>::from_naive_utc_and_offset(n, Utc))
                    .unwrap_or(now - Duration::hours(24));
                ("today", start, now, true)
            }
            "24h" => ("24h", now - Duration::hours(24), now, true),
            "30d" => ("30d", now - Duration::days(30), now, false),
            "90d" => ("90d", now - Duration::days(90), now, false),
            _ => ("7d", now - Duration::days(7), now, false),
        }
    }

    pub fn prev_period_window(
        period: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> (DateTime<Utc>, DateTime<Utc>, Duration) {
        match period {
            "today" => {
                let shift = Duration::days(1);
                (start - shift, end - shift, shift)
            }
            "24h" => {
                let shift = Duration::hours(24);
                (start - shift, start, shift)
            }
            "30d" => {
                let shift = Duration::days(30);
                (start - shift, start, shift)
            }
            "90d" => {
                let shift = Duration::days(90);
                (start - shift, start, shift)
            }
            _ => {
                let shift = Duration::days(7);
                (start - shift, start, shift)
            }
        }
    }
}

/// Resolves a safe PostgreSQL IANA timezone for a site (falling back to `'UTC'`), per-site
/// `raw_retain_days`, and timezone-aligned `[start, end]` / `[prev_start, prev_end]` bounds.
#[allow(clippy::type_complexity)]
async fn resolve_site_window_and_meta(
    conn: &mut PgConnection,
    site_id: &str,
    period_raw: &str,
) -> ApiResult<(
    &'static str,
    DateTime<Utc>,
    DateTime<Utc>,
    DateTime<Utc>,
    DateTime<Utc>,
    bool,
    String,
    i64,
    i32,
    i32,
    i32,
)> {
    let meta: Option<(String, i32, i32)> = sqlx::query_as(
        "SELECT timezone, engaged_threshold_sec, raw_retain_days FROM analytics_sites WHERE id = $1",
    )
    .bind(site_id)
    .fetch_optional(&mut *conn)
    .await?;
    let (raw_tz, eng_sec, raw_retain_days) = meta.unwrap_or_else(|| ("UTC".to_string(), 15, 90));
    let engaged_threshold_ms = i64::from(eng_sec.clamp(1, 300)) * 1000;
    let site_retain_days = raw_retain_days.clamp(7, 730);

    let clean_tz = raw_tz.trim();
    let site_tz = if clean_tz.is_empty() || clean_tz.eq_ignore_ascii_case("UTC") {
        "UTC".to_string()
    } else {
        let valid: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM pg_timezone_names
                WHERE name = $1
                  AND name NOT LIKE 'posix/%'
                  AND name NOT LIKE 'Etc/GMT+%'
                  AND name NOT LIKE 'Etc/GMT-%'
             )",
        )
        .bind(clean_tz)
        .fetch_one(&mut *conn)
        .await
        .unwrap_or(false);
        if valid {
            clean_tz.to_string()
        } else {
            "UTC".to_string()
        }
    };

    let (norm_period, cur_window_days, prev_window_days) =
        match period_raw.trim().to_ascii_lowercase().as_str() {
            "today" => ("today", 1, 2),
            "24h" => ("24h", 1, 2),
            "30d" => ("30d", 30, 60),
            "90d" => ("90d", 90, 180),
            _ => ("7d", 7, 14),
        };
    let hourly = matches!(norm_period, "today" | "24h");

    let (start, end, prev_start, prev_end): (
        DateTime<Utc>,
        DateTime<Utc>,
        DateTime<Utc>,
        DateTime<Utc>,
    ) = match norm_period {
        "today" => {
            sqlx::query_as(
                "SELECT
                    date_trunc('day', now(), $1) AS cur_start,
                    now() AS cur_end,
                    ((date_trunc('day', now(), $1) AT TIME ZONE $1 - interval '1 day') AT TIME ZONE $1) AS prev_start,
                    ((now() AT TIME ZONE $1 - interval '1 day') AT TIME ZONE $1) AS prev_end",
            )
            .bind(&site_tz)
            .fetch_one(&mut *conn)
            .await?
        }
        "24h" => {
            let now = Utc::now();
            let s = now - Duration::hours(24);
            (s, now, s - Duration::hours(24), s)
        }
        _ => {
            sqlx::query_as(
                "SELECT
                    now() - make_interval(days => $1) AS cur_start,
                    now() AS cur_end,
                    now() - make_interval(days => $2) AS prev_start,
                    now() - make_interval(days => $1) AS prev_end",
            )
            .bind(cur_window_days)
            .bind(prev_window_days)
            .fetch_one(&mut *conn)
            .await?
        }
    };

    Ok((
        norm_period,
        start,
        end,
        prev_start,
        prev_end,
        hourly,
        site_tz,
        engaged_threshold_ms,
        site_retain_days,
        cur_window_days,
        prev_window_days,
    ))
}

/// Returns the UTC start timestamp of the oldest attached daily `analytics_events_YYYY_MM_DD`
/// partition so `90d` `prev` comparisons know when raw partitions have been partially or fully pruned.
async fn earliest_attached_raw_partition_start(conn: &mut PgConnection) -> Option<DateTime<Utc>> {
    let min_name: Option<String> = sqlx::query_scalar(
        "SELECT MIN(c.relname::text)
         FROM pg_inherits i
         JOIN pg_class p ON p.oid = i.inhparent
         JOIN pg_class c ON c.oid = i.inhrelid
         JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE p.relname = 'analytics_events'
           AND n.nspname = current_schema()
           AND NOT i.inhdetachpending
           AND c.relname ~ '^analytics_events_[0-9]{4}_[0-9]{2}_[0-9]{2}$'",
    )
    .fetch_one(&mut *conn)
    .await
    .ok()
    .flatten();

    let day = min_name
        .as_deref()?
        .strip_prefix("analytics_events_")
        .and_then(|d| NaiveDate::parse_from_str(d, "%Y_%m_%d").ok())?;
    let naive = day.and_hms_opt(0, 0, 0)?;
    Some(DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc))
}

/// Computes consistent-hash sample percentage (100 = exact, 20 = 20% unbiased visitor hash sample)
/// for long-range cross-filtered raw scans.
pub fn consistent_hash_sample_pct(period: &str, has_filters: bool, estimated_rows: i64) -> i32 {
    if !has_filters {
        return 100;
    }
    if matches!(period, "30d" | "90d") && estimated_rows > 250_000 {
        20
    } else if period == "90d" && estimated_rows > 100_000 {
        50
    } else {
        100
    }
}

pub async fn realtime_online_for_site(
    runtime: &AnalyticsRuntime,
    redis: Option<ConnectionManager>,
    site_id: &str,
) -> (i64, i64, Vec<i64>) {
    let now_ts = Utc::now().timestamp();
    if let Some(mut r) = redis {
        let key = format!("pulse:rt:{site_id}");
        let pv_key = format!("pulse:rt_pv:{site_id}");
        let cutoff = now_ts - 300;
        let cur_bucket = now_ts / 60;
        let res: Result<(i64, HashMap<i64, i64>), _> = redis::pipe()
            .cmd("ZCOUNT")
            .arg(&key)
            .arg(cutoff)
            .arg("+inf")
            .cmd("HGETALL")
            .arg(&pv_key)
            .query_async(&mut r)
            .await;
        if let Ok((cnt, pv_map)) = res {
            let mut spark = Vec::with_capacity(30);
            let mut total = 0i64;
            for offset in (0..30).rev() {
                let c = pv_map.get(&(cur_bucket - offset)).copied().unwrap_or(0);
                total += c;
                spark.push(c);
            }
            if pv_map.len() > 45 {
                let stale_fields: Vec<i64> = pv_map
                    .keys()
                    .copied()
                    .filter(|&b| b < cur_bucket - 35)
                    .collect();
                if !stale_fields.is_empty() {
                    let mut clean_cmd = redis::cmd("HDEL");
                    clean_cmd.arg(&pv_key);
                    for f in stale_fields {
                        clean_cmd.arg(f);
                    }
                    let _: Result<(), _> = clean_cmd.query_async(&mut r).await;
                }
            }
            return (cnt.max(0), total, spark);
        }
    }
    let (rt_pv_30m, rt_spark) = runtime.realtime_mem.spark_30m(site_id, now_ts);
    let online = runtime.realtime_mem.online_count(site_id, now_ts);
    (online, rt_pv_30m, rt_spark)
}

#[allow(clippy::too_many_arguments)]
pub async fn compute_overview(
    pool: &PgPool,
    runtime: &AnalyticsRuntime,
    redis: Option<ConnectionManager>,
    site_id: &str,
    filter: &AnalyticsFilter,
) -> ApiResult<AnalyticsOverviewResponse> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let (
        period,
        start,
        end,
        prev_start,
        prev_end,
        hourly,
        site_tz,
        engaged_threshold_ms,
        site_retain_days,
        cur_window_days,
        prev_window_days,
    ) = resolve_site_window_and_meta(&mut tx, site_id, &filter.period).await?;

    let approx_rows: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(pv), 0)::bigint FROM analytics_rollup_daily
         WHERE site_id = $1 AND bucket_date >= ($2 AT TIME ZONE 'UTC')::date",
    )
    .bind(site_id)
    .bind(start)
    .fetch_one(&mut *tx)
    .await?;

    let earliest_raw = earliest_attached_raw_partition_start(&mut tx).await;
    let cur_outside_raw_retention =
        cur_window_days > site_retain_days || earliest_raw.is_some_and(|min_ts| start < min_ts);
    let prev_outside_raw_retention = prev_window_days > site_retain_days
        || earliest_raw.is_some_and(|min_ts| prev_start < min_ts);
    let has_filters = filter.has_cross_filters();
    let has_acq = filter.has_acquisition_filters();
    let sample_pct = consistent_hash_sample_pct(period, has_filters, approx_rows);
    let scale = 100.0 / f64::from(sample_pct);
    let scale_i64 = |v: i64| -> i64 { ((v as f64) * scale).round() as i64 };

    // Rollup-accelerated fast path for huge unfiltered 30d/90d datasets (>200k rows) OR sites whose
    // per-site `raw_retain_days` is shorter than the requested 30d/90d window:
    // reads clean rolled-up hours from `analytics_rollup_hourly` + deduplicated sessions/UV from
    // `analytics_sessions` + live dirty/current-hour rows from `analytics_events` (`tail_evs`).
    let use_rollup_fast_path = !has_filters
        && matches!(period, "30d" | "90d")
        && (approx_rows > 200_000 || (cur_outside_raw_retention && approx_rows > 0));

    let (
        pv,
        clean_pv,
        suspect_pv,
        bot_pv,
        crawler_pv,
        uv,
        suspect_uv,
        bot_uv,
        crawler_uv,
        sessions,
        single_page_sessions,
        unengaged_sessions,
        avg_engaged_ms,
        dc_count,
        zero_interaction_count,
        fake_search_count,
        search_pv,
        conversions,
        revenue_cents,
        mut prev_pv,
        mut prev_clean_pv,
        mut prev_uv,
        mut prev_sessions,
        mut prev_bounce_engaged_ratio,
        mut prev_avg_engaged_ms,
    ) = if use_rollup_fast_path {
        let cur_row = sqlx::query(
            "WITH dirty_h AS (
                SELECT bucket_hour FROM analytics_rollup_dirty
                WHERE site_id = $1 AND bucket_hour >= date_trunc('hour', $2, 'UTC')
                UNION
                SELECT date_trunc('hour', now(), 'UTC')
             ),
             roll AS (
                SELECT
                    COALESCE(SUM(h.pv), 0)::bigint AS pv,
                    COALESCE(SUM(h.clean_pv), 0)::bigint AS clean_pv,
                    COALESCE(SUM(h.suspect_pv), 0)::bigint AS suspect_pv,
                    COALESCE(SUM(h.bot_pv), 0)::bigint AS bot_pv,
                    COALESCE(SUM(h.crawler_pv), 0)::bigint AS crawler_pv,
                    COALESCE(SUM(h.dc_count), 0)::bigint AS dc_count,
                    COALESCE(SUM(h.zero_int_count), 0)::bigint AS zero_int_count,
                    COALESCE(SUM(h.fake_search_count), 0)::bigint AS fake_search_count,
                    COALESCE(SUM(h.search_pv), 0)::bigint AS search_pv,
                    COALESCE(SUM(h.conversions), 0)::bigint AS conversions,
                    COALESCE(SUM(h.revenue_cents), 0)::bigint AS revenue_cents
                FROM analytics_rollup_hourly h
                WHERE h.site_id = $1
                  AND h.bucket_hour >= date_trunc('hour', $2, 'UTC')
                  AND h.bucket_hour <= $3
                  AND NOT EXISTS (SELECT 1 FROM dirty_h d WHERE d.bucket_hour = h.bucket_hour)
             ),
             tail_evs AS (
                SELECT e.kind, e.visitor_id, e.session_id, e.engaged_ms, e.revenue_cents,
                       e.channel_group, e.bot_flags, e.event_name, e.received_at,
                       COALESCE(o.verdict, e.verdict) AS eff_verdict
                FROM analytics_events e
                JOIN dirty_h d ON d.bucket_hour = date_trunc('hour', e.received_at, 'UTC')
                LEFT JOIN analytics_verdict_overrides o
                  ON o.site_id = e.site_id
                 AND o.visitor_id = e.visitor_id
                 AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
                WHERE e.site_id = $1 AND e.received_at >= $2 AND e.received_at <= $3
             ),
             active_sess_evs AS (
                SELECT e.session_id, e.visitor_id, e.kind, e.engaged_ms,
                       COALESCE(o.verdict, e.verdict) AS eff_verdict
                FROM analytics_events e
                LEFT JOIN analytics_verdict_overrides o
                  ON o.site_id = e.site_id
                 AND o.visitor_id = e.visitor_id
                 AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
                WHERE e.site_id = $1
                  AND e.received_at >= GREATEST(
                      $2,
                      COALESCE(
                          (SELECT MIN(bucket_hour) FROM dirty_h),
                          date_trunc('hour', now(), 'UTC')
                      ) - interval '2 hours'
                  )
                  AND e.received_at <= $3
                  AND e.session_id IN (SELECT DISTINCT session_id FROM tail_evs)
             ),
             merged_sess AS (
                SELECT
                    s.session_id,
                    s.visitor_id,
                    s.pageviews::bigint AS pv_cnt,
                    s.engaged_ms::bigint AS eng_ms,
                    s.verdict
                FROM analytics_sessions s
                WHERE s.site_id = $1
                  AND s.started_at >= $2
                  AND s.started_at <= $3
                  AND NOT EXISTS (SELECT 1 FROM tail_evs t WHERE t.session_id = s.session_id)
                UNION ALL
                SELECT
                    a.session_id,
                    (ARRAY_AGG(a.visitor_id))[1] AS visitor_id,
                    COUNT(*) FILTER (WHERE a.kind = 'pageview' AND a.eff_verdict = 'clean')::bigint AS pv_cnt,
                    COALESCE(SUM(a.engaged_ms) FILTER (WHERE a.eff_verdict IN ('clean', 'suspect')), 0)::bigint AS eng_ms,
                    CASE
                        WHEN BOOL_OR(a.eff_verdict = 'bot') THEN 'bot'
                        WHEN COUNT(*) FILTER (WHERE a.kind = 'pageview' AND a.eff_verdict = 'clean') > 0 THEN 'clean'
                        WHEN BOOL_OR(a.eff_verdict = 'suspect') THEN 'suspect'
                        ELSE 'crawler'
                    END AS verdict
                FROM active_sess_evs a
                GROUP BY a.session_id
                HAVING COUNT(*) FILTER (WHERE a.kind = 'pageview') > 0
             ),
             clean_sess AS (
                SELECT session_id, pv_cnt, eng_ms
                FROM merged_sess
                WHERE verdict = 'clean'
             ),
             uv_collapsed AS (
                SELECT
                    visitor_id,
                    CASE MAX(
                        CASE verdict
                            WHEN 'bot' THEN 4
                            WHEN 'clean' THEN 3
                            WHEN 'suspect' THEN 2
                            ELSE 1
                        END
                    )
                        WHEN 4 THEN 'bot'
                        WHEN 3 THEN 'clean'
                        WHEN 2 THEN 'suspect'
                        ELSE 'crawler'
                    END AS verdict
                FROM (
                    SELECT visitor_id, verdict
                    FROM analytics_sessions
                    WHERE site_id = $1 AND started_at >= $2 AND started_at <= $3
                    UNION ALL
                    SELECT visitor_id, eff_verdict AS verdict
                    FROM tail_evs
                    WHERE kind = 'pageview'
                ) raw_uv
                GROUP BY visitor_id
             )
             SELECT
                (roll.pv + (SELECT COUNT(*) FILTER (WHERE kind = 'pageview') FROM tail_evs))::bigint AS pv,
                (roll.clean_pv + (SELECT COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean') FROM tail_evs))::bigint AS clean_pv,
                (roll.suspect_pv + (SELECT COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'suspect') FROM tail_evs))::bigint AS suspect_pv,
                (roll.bot_pv + (SELECT COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'bot') FROM tail_evs))::bigint AS bot_pv,
                (roll.crawler_pv + (SELECT COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'crawler') FROM tail_evs))::bigint AS crawler_pv,
                (SELECT COUNT(*) FILTER (WHERE verdict = 'clean') FROM uv_collapsed)::bigint AS uv,
                (SELECT COUNT(*) FILTER (WHERE verdict = 'suspect') FROM uv_collapsed)::bigint AS suspect_uv,
                (SELECT COUNT(*) FILTER (WHERE verdict = 'bot') FROM uv_collapsed)::bigint AS bot_uv,
                (SELECT COUNT(*) FILTER (WHERE verdict = 'crawler') FROM uv_collapsed)::bigint AS crawler_uv,
                (SELECT COUNT(*) FROM clean_sess)::bigint AS sessions,
                (SELECT COUNT(*) FROM clean_sess WHERE pv_cnt <= 1)::bigint AS single_page_sessions,
                (SELECT COUNT(*) FROM clean_sess WHERE pv_cnt <= 1 AND eng_ms < $7)::bigint AS unengaged_sessions,
                (SELECT COUNT(*) FROM clean_sess WHERE eng_ms > 0)::bigint AS engaged_sessions,
                (SELECT COALESCE(SUM(eng_ms), 0) FROM clean_sess)::bigint AS engaged_ms_sum,
                (roll.dc_count + (SELECT COUNT(*) FILTER (WHERE kind = 'pageview' AND (bot_flags & $4) <> 0) FROM tail_evs))::bigint AS dc_count,
                (roll.zero_int_count + (SELECT COUNT(*) FILTER (WHERE kind = 'leave' AND (bot_flags & $5) <> 0) FROM tail_evs))::bigint AS zero_int_count,
                (roll.fake_search_count + (SELECT COUNT(*) FILTER (WHERE kind = 'pageview' AND (bot_flags & $6) <> 0) FROM tail_evs))::bigint AS fake_search_count,
                (roll.search_pv + (SELECT COUNT(*) FILTER (WHERE kind = 'pageview' AND channel_group IN ('Organic Search', 'AI Search')) FROM tail_evs))::bigint AS search_pv,
                (roll.conversions + (SELECT COUNT(*) FILTER (WHERE kind = 'event' AND eff_verdict = 'clean' AND COALESCE(event_name, '') <> 'identify') FROM tail_evs))::bigint AS conversions,
                (roll.revenue_cents + (SELECT COALESCE(SUM(revenue_cents) FILTER (WHERE eff_verdict = 'clean'), 0) FROM tail_evs))::bigint AS revenue_cents
             FROM roll",
        )
        .bind(site_id)
        .bind(start)
        .bind(end)
        .bind(FLAG_DATACENTER_ASN)
        .bind(FLAG_ZERO_INTERACTION)
        .bind(FLAG_SPOOFED_CRAWLER)
        .bind(engaged_threshold_ms)
        .fetch_one(&mut *tx)
        .await?;

        let eng_sess: i64 = cur_row.get("engaged_sessions");
        let eng_sum: i64 = cur_row.get("engaged_ms_sum");
        let avg_eng = if eng_sess > 0 { eng_sum / eng_sess } else { 0 };
        (
            cur_row.get("pv"),
            cur_row.get("clean_pv"),
            cur_row.get("suspect_pv"),
            cur_row.get("bot_pv"),
            cur_row.get("crawler_pv"),
            cur_row.get("uv"),
            cur_row.get("suspect_uv"),
            cur_row.get("bot_uv"),
            cur_row.get("crawler_uv"),
            cur_row.get("sessions"),
            cur_row.get("single_page_sessions"),
            cur_row.get("unengaged_sessions"),
            avg_eng,
            cur_row.get("dc_count"),
            cur_row.get("zero_int_count"),
            cur_row.get("fake_search_count"),
            cur_row.get("search_pv"),
            cur_row.get("conversions"),
            cur_row.get("revenue_cents"),
            0i64,
            0i64,
            0i64,
            0i64,
            0.0,
            0i64,
        )
    } else {
        // When `prev` falls outside attached raw event partitions on unfiltered queries, skip
        // scanning partial remnant hours of day -90 in `analytics_events` and read `prev` from
        // `analytics_rollup_daily` + `analytics_sessions` below!
        let raw_scan_start = if !has_filters && prev_outside_raw_retention {
            start
        } else {
            prev_start
        };

        let row = sqlx::query(
            "WITH session_entries AS (
                SELECT DISTINCT ON (s_e.session_id)
                       s_e.session_id,
                       s_e.referrer_host,
                       s_e.channel_group,
                       s_e.utm_campaign,
                       s_e.utm_medium,
                       s_e.ft_source,
                       s_e.utm_source
                FROM analytics_events s_e
                WHERE $23::bool
                  AND s_e.site_id = $1
                  AND s_e.kind = 'pageview'
                  AND s_e.received_at >= ($21 - interval '30 minutes')
                  AND s_e.received_at <= $3
                ORDER BY s_e.session_id, s_e.received_at ASC, s_e.id ASC
             ),
             acq_sessions AS (
                SELECT se.session_id
                FROM session_entries se
                WHERE ($5::text IS NULL OR COALESCE(NULLIF(se.referrer_host, ''), 'Direct') = $5)
                  AND ($11::text IS NULL OR se.channel_group = $11)
                  AND ($12::text IS NULL OR COALESCE(NULLIF(se.utm_campaign, ''), '(none)') = $12)
                  AND ($13::text IS NULL OR COALESCE(NULLIF(se.utm_medium, ''), '(none)') = $13)
                  AND ($14::text IS NULL OR COALESCE(NULLIF(se.ft_source, ''), 'Direct') = $14)
                  AND ($24::text IS NULL OR COALESCE(NULLIF(se.utm_source, ''), '(none)') = $24)
             ),
             filtered AS (
                SELECT e.kind, e.visitor_id, e.session_id, e.engaged_ms, e.revenue_cents,
                       e.channel_group, e.bot_flags, e.event_name,
                       (e.received_at >= $2) AS is_cur,
                       COALESCE(o.verdict, e.verdict) AS eff_verdict
                FROM analytics_events e
                LEFT JOIN analytics_verdict_overrides o
                  ON o.site_id = e.site_id
                 AND o.visitor_id = e.visitor_id
                 AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
                WHERE e.site_id = $1
                  AND e.received_at >= $21
                  AND e.received_at <= $3
                  AND (e.received_at >= $2 OR e.received_at < $22)
                  AND ($4::int >= 100 OR abs(hashtext(e.visitor_id)::bigint) % 100 < $4)
                  AND (NOT $23::bool OR e.session_id IN (SELECT session_id FROM acq_sessions))
                  AND ($6::text IS NULL OR e.path = $6)
                  AND ($7::text IS NULL OR COALESCE(NULLIF(e.country, ''), 'Unknown') = $7)
                  AND ($8::text IS NULL OR e.device = $8)
                  AND ($9::text IS NULL OR e.browser = $9)
                  AND ($10::text IS NULL OR e.os = $10)
                  AND ($19::text IS NULL OR COALESCE(NULLIF(e.region, ''), 'Unknown') = $19)
                  AND ($20::text IS NULL OR COALESCE(NULLIF(e.city, ''), 'Unknown') = $20)
                  AND ($25::text IS NULL OR COALESCE(NULLIF(e.screen_size, ''), 'Unknown') = $25)
             ),
             sess_cur AS (
                SELECT session_id,
                       COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean') AS pv_cnt,
                       COALESCE(SUM(engaged_ms) FILTER (WHERE eff_verdict IN ('clean', 'suspect')), 0) AS eng_ms
                FROM filtered
                WHERE is_cur
                GROUP BY session_id
                HAVING COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean') > 0
                   AND COUNT(*) FILTER (WHERE eff_verdict = 'bot') = 0
             ),
             sess_prev AS (
                SELECT session_id,
                       COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean') AS pv_cnt,
                       COALESCE(SUM(engaged_ms) FILTER (WHERE eff_verdict IN ('clean', 'suspect')), 0) AS eng_ms
                FROM filtered
                WHERE NOT is_cur
                GROUP BY session_id
                HAVING COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean') > 0
                   AND COUNT(*) FILTER (WHERE eff_verdict = 'bot') = 0
             )
             SELECT
                COUNT(*) FILTER (WHERE is_cur AND kind = 'pageview')::bigint AS pv,
                COUNT(*) FILTER (WHERE is_cur AND kind = 'pageview' AND eff_verdict = 'clean')::bigint AS clean_pv,
                COUNT(*) FILTER (WHERE is_cur AND kind = 'pageview' AND eff_verdict = 'suspect')::bigint AS suspect_pv,
                COUNT(*) FILTER (WHERE is_cur AND kind = 'pageview' AND eff_verdict = 'bot')::bigint AS bot_pv,
                COUNT(*) FILTER (WHERE is_cur AND kind = 'pageview' AND eff_verdict = 'crawler')::bigint AS crawler_pv,
                COUNT(DISTINCT visitor_id) FILTER (WHERE is_cur AND kind = 'pageview' AND eff_verdict = 'clean')::bigint AS uv,
                COUNT(DISTINCT visitor_id) FILTER (WHERE is_cur AND kind = 'pageview' AND eff_verdict = 'suspect')::bigint AS suspect_uv,
                COUNT(DISTINCT visitor_id) FILTER (WHERE is_cur AND kind = 'pageview' AND eff_verdict = 'bot')::bigint AS bot_uv,
                COUNT(DISTINCT visitor_id) FILTER (WHERE is_cur AND kind = 'pageview' AND eff_verdict = 'crawler')::bigint AS crawler_uv,
                (SELECT COUNT(*)::bigint FROM sess_cur) AS sessions,
                (SELECT COUNT(*)::bigint FROM sess_cur WHERE pv_cnt <= 1) AS single_page_sessions,
                (SELECT COUNT(*)::bigint FROM sess_cur WHERE pv_cnt <= 1 AND eng_ms < $18) AS unengaged_sessions,
                (SELECT COALESCE(AVG(eng_ms), 0)::bigint FROM sess_cur WHERE eng_ms > 0) AS avg_engaged_ms,
                COUNT(*) FILTER (WHERE is_cur AND kind = 'pageview' AND (bot_flags & $15) <> 0)::bigint AS dc_count,
                COUNT(*) FILTER (WHERE is_cur AND kind = 'leave' AND (bot_flags & $16) <> 0)::bigint AS zero_int_count,
                COUNT(*) FILTER (WHERE is_cur AND kind = 'pageview' AND (bot_flags & $17) <> 0)::bigint AS fake_search_count,
                COUNT(*) FILTER (WHERE is_cur AND kind = 'pageview' AND channel_group IN ('Organic Search', 'AI Search'))::bigint AS search_pv,
                COUNT(*) FILTER (WHERE is_cur AND kind = 'event' AND eff_verdict = 'clean' AND COALESCE(event_name, '') <> 'identify')::bigint AS conversions,
                COALESCE(SUM(revenue_cents) FILTER (WHERE is_cur AND eff_verdict = 'clean'), 0)::bigint AS revenue_cents,
                COUNT(*) FILTER (WHERE NOT is_cur AND kind = 'pageview')::bigint AS prev_pv,
                COUNT(*) FILTER (WHERE NOT is_cur AND kind = 'pageview' AND eff_verdict = 'clean')::bigint AS prev_clean_pv,
                COUNT(DISTINCT visitor_id) FILTER (WHERE NOT is_cur AND kind = 'pageview' AND eff_verdict = 'clean')::bigint AS prev_uv,
                (SELECT COUNT(*)::bigint FROM sess_prev) AS prev_sessions,
                (SELECT COUNT(*)::bigint FROM sess_prev WHERE pv_cnt <= 1 AND eng_ms < $18) AS prev_unengaged_sessions,
                (SELECT COALESCE(AVG(eng_ms), 0)::bigint FROM sess_prev WHERE eng_ms > 0) AS prev_avg_engaged_ms
             FROM filtered",
        )
        .bind(site_id)
        .bind(start)
        .bind(end)
        .bind(sample_pct)
        .bind(filter.source.as_deref())
        .bind(filter.page.as_deref())
        .bind(filter.country.as_deref())
        .bind(filter.device.as_deref())
        .bind(filter.browser.as_deref())
        .bind(filter.os.as_deref())
        .bind(filter.channel.as_deref())
        .bind(filter.utm_campaign.as_deref())
        .bind(filter.utm_medium.as_deref())
        .bind(filter.ft_source.as_deref())
        .bind(FLAG_DATACENTER_ASN)
        .bind(FLAG_ZERO_INTERACTION)
        .bind(FLAG_SPOOFED_CRAWLER)
        .bind(engaged_threshold_ms)
        .bind(filter.region.as_deref())
        .bind(filter.city.as_deref())
        .bind(raw_scan_start)
        .bind(prev_end)
        .bind(has_acq)
        .bind(filter.utm_source.as_deref())
        .bind(filter.screen.as_deref())
        .fetch_one(&mut *tx)
        .await?;

        let p_sess = scale_i64(row.get("prev_sessions"));
        let p_uneng = scale_i64(row.get("prev_unengaged_sessions"));
        let p_bounce = if p_sess > 0 {
            (p_uneng as f64) / (p_sess as f64)
        } else {
            0.0
        };
        (
            scale_i64(row.get("pv")),
            scale_i64(row.get("clean_pv")),
            scale_i64(row.get("suspect_pv")),
            scale_i64(row.get("bot_pv")),
            scale_i64(row.get("crawler_pv")),
            scale_i64(row.get("uv")),
            scale_i64(row.get("suspect_uv")),
            scale_i64(row.get("bot_uv")),
            scale_i64(row.get("crawler_uv")),
            scale_i64(row.get("sessions")),
            scale_i64(row.get("single_page_sessions")),
            scale_i64(row.get("unengaged_sessions")),
            row.get("avg_engaged_ms"),
            scale_i64(row.get("dc_count")),
            scale_i64(row.get("zero_int_count")),
            scale_i64(row.get("fake_search_count")),
            scale_i64(row.get("search_pv")),
            scale_i64(row.get("conversions")),
            scale_i64(row.get("revenue_cents")),
            scale_i64(row.get("prev_pv")),
            scale_i64(row.get("prev_clean_pv")),
            scale_i64(row.get("prev_uv")),
            p_sess,
            p_bounce,
            row.get("prev_avg_engaged_ms"),
        )
    };

    // Unfiltered `prev` comparison from `analytics_rollup_daily` + `analytics_sessions` whenever
    // `use_rollup_fast_path` is active OR `prev_start` predates the oldest attached raw partition!
    // Restricted to multi-day periods (`!hourly`, i.e. `7d`/`30d`/`90d`) because UTC daily rollups
    // cannot represent sub-day/hourly windows and `raw_retain_days >= 7` always covers `today`/`24h`.
    if !has_filters
        && !hourly
        && matches!(period, "7d" | "30d" | "90d")
        && (use_rollup_fast_path || prev_outside_raw_retention || prev_pv == 0)
    {
        let rollup = sqlx::query(
            "SELECT
                COALESCE(SUM(pv), 0)::bigint AS pv,
                COALESCE(SUM(clean_pv), 0)::bigint AS clean_pv,
                COALESCE(SUM(uv), 0)::bigint AS sum_daily_uv,
                COALESCE(SUM(sessions), 0)::bigint AS sessions,
                COALESCE(SUM(unengaged_sessions), 0)::bigint AS unengaged_sessions,
                COALESCE(SUM(engaged_sessions), 0)::bigint AS engaged_sessions,
                COALESCE(SUM(engaged_ms_sum), 0)::bigint AS engaged_ms_sum
             FROM analytics_rollup_daily
             WHERE site_id = $1
               AND bucket_date >= ($2 AT TIME ZONE 'UTC')::date
               AND bucket_date < ($3 AT TIME ZONE 'UTC')::date",
        )
        .bind(site_id)
        .bind(prev_start)
        .bind(prev_end)
        .fetch_one(&mut *tx)
        .await?;
        let r_pv: i64 = rollup.get("pv");
        if r_pv > 0 {
            let exact_sess_uv: i64 = sqlx::query_scalar(
                "SELECT COUNT(DISTINCT visitor_id)::bigint
                 FROM analytics_sessions
                 WHERE site_id = $1
                   AND started_at >= $2
                   AND started_at < $3
                   AND verdict = 'clean'",
            )
            .bind(site_id)
            .bind(prev_start)
            .bind(prev_end)
            .fetch_one(&mut *tx)
            .await
            .unwrap_or(0);

            prev_pv = r_pv;
            prev_clean_pv = rollup.get("clean_pv");
            prev_sessions = rollup.get("sessions");
            prev_uv = if exact_sess_uv > 0 {
                exact_sess_uv
            } else {
                // Legacy pre-0087 fallback bounded by `prev_sessions`
                let sum_daily_uv: i64 = rollup.get("sum_daily_uv");
                sum_daily_uv.min(prev_sessions.max(sum_daily_uv.min(prev_clean_pv)))
            };
            let uneng_sess: i64 = rollup.get("unengaged_sessions");
            let eng_sess: i64 = rollup.get("engaged_sessions");
            let eng_sum: i64 = rollup.get("engaged_ms_sum");
            prev_avg_engaged_ms = if eng_sess > 0 {
                eng_sum / eng_sess
            } else if prev_sessions > 0 {
                eng_sum / prev_sessions
            } else {
                0
            };
            prev_bounce_engaged_ratio = if prev_sessions > 0 {
                (uneng_sess as f64) / (prev_sessions as f64)
            } else {
                0.0
            };
        }
    }

    let prev = (prev_pv > 0).then(|| AnalyticsOverviewPrevDto {
        uv: prev_uv,
        sessions: prev_sessions,
        pv: prev_pv,
        clean_pv: prev_clean_pv,
        clean_ratio: (prev_clean_pv as f64) / (prev_pv.max(1) as f64),
        bounce_engaged_ratio: prev_bounce_engaged_ratio,
        avg_engaged_ms: prev_avg_engaged_ms,
    });

    // Closed mutually exclusive denominators (P2-1 & P3-14):
    // clean_pv + suspect_pv + bot_pv + crawler_pv === pv
    // clean_pages_per_visitor = clean_pv / uv (never pv / uv!)
    let clean_pages_per_visitor = if uv > 0 {
        (clean_pv as f64) / (uv as f64)
    } else {
        0.0
    };
    let clean_ratio = if pv > 0 {
        (clean_pv as f64) / (pv as f64)
    } else {
        1.0
    };
    let risk_ratio = if pv > 0 {
        ((suspect_pv + bot_pv) as f64) / (pv as f64)
    } else {
        0.0
    };
    let bounce_engaged_ratio = if sessions > 0 {
        (unengaged_sessions as f64) / (sessions as f64)
    } else {
        0.0
    };
    let bounce_single_page_ratio = if sessions > 0 {
        (single_page_sessions as f64) / (sessions as f64)
    } else {
        0.0
    };

    // Time-series buckets anchored to `site_tz` (hourly for today/24h, daily for 7d/30d/90d)
    // Uses PostgreSQL local calendar `generate_series` so DST days align cleanly!
    let trunc_unit = if hourly { "hour" } else { "day" };
    let step_interval = if hourly { "1 hour" } else { "1 day" };
    let shift_days: i32 = match period {
        "today" | "24h" => 1,
        "30d" => 30,
        "90d" => 90,
        _ => 7,
    };

    let series_rows = if use_rollup_fast_path {
        sqlx::query(
            "WITH dirty_h AS (
                SELECT bucket_hour FROM analytics_rollup_dirty
                WHERE site_id = $1 AND bucket_hour >= date_trunc('hour', $6, 'UTC')
                UNION
                SELECT date_trunc('hour', now(), 'UTC')
             ),
             tail_evs AS (
                SELECT e.kind, e.visitor_id, e.session_id, e.received_at,
                       COALESCE(o.verdict, e.verdict) AS eff_verdict
                FROM analytics_events e
                JOIN dirty_h d ON d.bucket_hour = date_trunc('hour', e.received_at, 'UTC')
                LEFT JOIN analytics_verdict_overrides o
                  ON o.site_id = e.site_id
                 AND o.visitor_id = e.visitor_id
                 AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
                WHERE e.site_id = $1 AND e.received_at >= $6 AND e.received_at <= $3
             ),
             grid AS (
                SELECT
                    (gs AT TIME ZONE $4) AS cur_bucket,
                    ((gs - make_interval(days => $5)) AT TIME ZONE $4) AS prev_bucket,
                    to_char(gs, 'MM-DD') AS label,
                    (gs::date = (now() AT TIME ZONE $4)::date) AS partial
                FROM generate_series(
                    (date_trunc('day', $2, $4) AT TIME ZONE $4),
                    (date_trunc('day', $3, $4) AT TIME ZONE $4),
                    interval '1 day'
                ) AS gs
                LIMIT 128
             ),
             pv_agg AS (
                SELECT
                    bucket,
                    SUM(pv)::bigint AS pv,
                    SUM(clean_pv)::bigint AS clean_pv,
                    SUM(risk_pv)::bigint AS risk_pv
                FROM (
                    SELECT
                        date_trunc('day', h.bucket_hour, $4) AS bucket,
                        h.pv,
                        h.clean_pv,
                        (h.suspect_pv + h.bot_pv) AS risk_pv
                    FROM analytics_rollup_hourly h
                    WHERE h.site_id = $1
                      AND h.bucket_hour >= date_trunc('hour', $6, 'UTC')
                      AND h.bucket_hour <= $3
                      AND NOT EXISTS (SELECT 1 FROM dirty_h d WHERE d.bucket_hour = h.bucket_hour)
                    UNION ALL
                    SELECT
                        date_trunc('day', t.received_at, $4) AS bucket,
                        COUNT(*) FILTER (WHERE t.kind = 'pageview')::bigint AS pv,
                        COUNT(*) FILTER (WHERE t.kind = 'pageview' AND t.eff_verdict = 'clean')::bigint AS clean_pv,
                        COUNT(*) FILTER (WHERE t.kind = 'pageview' AND t.eff_verdict IN ('suspect', 'bot'))::bigint AS risk_pv
                    FROM tail_evs t
                    GROUP BY 1
                ) p
                GROUP BY bucket
             ),
             daily_raw_sess AS (
                SELECT
                    date_trunc('day', s.started_at, $4) AS bucket,
                    s.visitor_id,
                    s.session_id,
                    s.verdict
                FROM analytics_sessions s
                WHERE s.site_id = $1
                  AND s.started_at >= $6
                  AND s.started_at <= $3
                  AND NOT EXISTS (
                      SELECT 1 FROM tail_evs t
                      WHERE t.session_id = s.session_id
                        AND (t.kind = 'pageview' OR t.eff_verdict = 'bot')
                  )
                UNION ALL
                SELECT
                    date_trunc(
                        'day',
                        COALESCE(
                            (SELECT s2.started_at FROM analytics_sessions s2
                             WHERE s2.site_id = $1 AND s2.session_id = t.session_id),
                            MIN(t.received_at)
                        ),
                        $4
                    ) AS bucket,
                    (ARRAY_AGG(t.visitor_id))[1] AS visitor_id,
                    t.session_id,
                    CASE
                        WHEN BOOL_OR(t.eff_verdict = 'bot') THEN 'bot'
                        WHEN COUNT(*) FILTER (WHERE t.kind = 'pageview' AND t.eff_verdict = 'clean') > 0 THEN 'clean'
                        ELSE 'other'
                    END AS verdict
                FROM tail_evs t
                GROUP BY t.session_id
                HAVING COUNT(*) FILTER (WHERE t.kind = 'pageview') > 0
                    OR BOOL_OR(t.eff_verdict = 'bot')
             ),
             daily_uv_sess AS (
                SELECT
                    d.bucket,
                    COUNT(DISTINCT d.visitor_id) FILTER (
                        WHERE d.verdict = 'clean'
                          AND NOT EXISTS (
                              SELECT 1 FROM daily_raw_sess b2
                              WHERE b2.bucket = d.bucket
                                AND b2.visitor_id = d.visitor_id
                                AND b2.verdict = 'bot'
                          )
                    )::bigint AS uv,
                    COUNT(DISTINCT d.session_id) FILTER (WHERE d.verdict = 'clean')::bigint AS sessions
                FROM daily_raw_sess d
                GROUP BY d.bucket
             )
             SELECT
                g.cur_bucket AS bucket_start,
                g.label,
                g.partial,
                COALESCE(cp.pv, 0)::bigint AS pv,
                COALESCE(cp.clean_pv, 0)::bigint AS clean_pv,
                COALESCE(cu.uv, 0)::bigint AS uv,
                COALESCE(cu.sessions, 0)::bigint AS sessions,
                COALESCE(cp.risk_pv, 0)::bigint AS risk_pv,
                COALESCE(pp.pv, 0)::bigint AS prev_pv,
                COALESCE(pp.clean_pv, 0)::bigint AS prev_clean_pv,
                COALESCE(pu.uv, 0)::bigint AS prev_uv,
                COALESCE(pu.sessions, 0)::bigint AS prev_sessions,
                COALESCE(pp.risk_pv, 0)::bigint AS prev_risk_pv
             FROM grid g
             LEFT JOIN pv_agg cp ON cp.bucket = g.cur_bucket
             LEFT JOIN daily_uv_sess cu ON cu.bucket = g.cur_bucket
             LEFT JOIN pv_agg pp ON pp.bucket = g.prev_bucket
             LEFT JOIN daily_uv_sess pu ON pu.bucket = g.prev_bucket
             ORDER BY g.cur_bucket ASC",
        )
        .bind(site_id)
        .bind(start)
        .bind(end)
        .bind(&site_tz)
        .bind(shift_days)
        .bind(prev_start)
        .fetch_all(&mut *tx)
        .await?
    } else {
        let series_scan_start = if !has_filters && prev_outside_raw_retention {
            start
        } else {
            prev_start
        };
        let series_sql = format!(
            "WITH session_entries AS (
                SELECT DISTINCT ON (s_e.session_id)
                       s_e.session_id,
                       s_e.referrer_host,
                       s_e.channel_group,
                       s_e.utm_campaign,
                       s_e.utm_medium,
                       s_e.ft_source,
                       s_e.utm_source
                FROM analytics_events s_e
                WHERE $20::bool
                  AND s_e.site_id = $1
                  AND s_e.kind = 'pageview'
                  AND s_e.received_at >= ($18 - interval '30 minutes')
                  AND s_e.received_at <= $3
                ORDER BY s_e.session_id, s_e.received_at ASC, s_e.id ASC
             ),
             acq_sessions AS (
                SELECT se.session_id
                FROM session_entries se
                WHERE ($6::text IS NULL OR COALESCE(NULLIF(se.referrer_host, ''), 'Direct') = $6)
                  AND ($12::text IS NULL OR se.channel_group = $12)
                  AND ($13::text IS NULL OR COALESCE(NULLIF(se.utm_campaign, ''), '(none)') = $13)
                  AND ($14::text IS NULL OR COALESCE(NULLIF(se.utm_medium, ''), '(none)') = $14)
                  AND ($15::text IS NULL OR COALESCE(NULLIF(se.ft_source, ''), 'Direct') = $15)
                  AND ($21::text IS NULL OR COALESCE(NULLIF(se.utm_source, ''), '(none)') = $21)
             ),
             grid AS (
                SELECT
                    (gs AT TIME ZONE $23) AS cur_bucket,
                    ((gs - make_interval(days => $24)) AT TIME ZONE $23) AS prev_bucket,
                    to_char(gs, CASE WHEN $25::bool THEN 'HH24:00' ELSE 'MM-DD' END) AS label,
                    CASE
                        WHEN $25::bool THEN (now() - (gs AT TIME ZONE $23) < interval '1 hour')
                        ELSE (gs::date = (now() AT TIME ZONE $23)::date)
                    END AS partial
                FROM generate_series(
                    (date_trunc($4, $2, $23) AT TIME ZONE $23),
                    (date_trunc($4, $3, $23) AT TIME ZONE $23),
                    interval '{step_interval}'
                ) AS gs
                LIMIT 128
             ),
             agg AS (
                SELECT
                    (e.received_at >= $2) AS is_cur,
                    date_trunc($4, e.received_at, $23) AS bucket,
                    COUNT(*) FILTER (WHERE e.kind = 'pageview')::bigint AS pv,
                    COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS clean_pv,
                    COUNT(DISTINCT e.visitor_id) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS uv,
                    COUNT(DISTINCT e.session_id) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS sessions,
                    COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) IN ('suspect', 'bot'))::bigint AS risk_pv
                FROM analytics_events e
                LEFT JOIN analytics_verdict_overrides o
                  ON o.site_id = e.site_id
                 AND o.visitor_id = e.visitor_id
                 AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
                WHERE e.site_id = $1
                  AND e.received_at >= $18
                  AND e.received_at <= $3
                  AND (e.received_at >= $2 OR e.received_at < $19)
                  AND ($5::int >= 100 OR abs(hashtext(e.visitor_id)::bigint) % 100 < $5)
                  AND (NOT $20::bool OR e.session_id IN (SELECT session_id FROM acq_sessions))
                  AND ($7::text IS NULL OR e.path = $7)
                  AND ($8::text IS NULL OR COALESCE(NULLIF(e.country, ''), 'Unknown') = $8)
                  AND ($9::text IS NULL OR e.device = $9)
                  AND ($10::text IS NULL OR e.browser = $10)
                  AND ($11::text IS NULL OR e.os = $11)
                  AND ($16::text IS NULL OR COALESCE(NULLIF(e.region, ''), 'Unknown') = $16)
                  AND ($17::text IS NULL OR COALESCE(NULLIF(e.city, ''), 'Unknown') = $17)
                  AND ($22::text IS NULL OR COALESCE(NULLIF(e.screen_size, ''), 'Unknown') = $22)
                GROUP BY is_cur, bucket
             )
             SELECT
                g.cur_bucket AS bucket_start,
                g.label,
                g.partial,
                COALESCE(c.pv, 0)::bigint AS pv,
                COALESCE(c.clean_pv, 0)::bigint AS clean_pv,
                COALESCE(c.uv, 0)::bigint AS uv,
                COALESCE(c.sessions, 0)::bigint AS sessions,
                COALESCE(c.risk_pv, 0)::bigint AS risk_pv,
                COALESCE(p.pv, 0)::bigint AS prev_pv,
                COALESCE(p.clean_pv, 0)::bigint AS prev_clean_pv,
                COALESCE(p.uv, 0)::bigint AS prev_uv,
                COALESCE(p.sessions, 0)::bigint AS prev_sessions,
                COALESCE(p.risk_pv, 0)::bigint AS prev_risk_pv
             FROM grid g
             LEFT JOIN agg c ON c.is_cur AND c.bucket = g.cur_bucket
             LEFT JOIN agg p ON NOT p.is_cur AND p.bucket = g.prev_bucket
             ORDER BY g.cur_bucket ASC"
        );
        sqlx::query(sqlx::AssertSqlSafe(series_sql))
            .bind(site_id)
            .bind(start)
            .bind(end)
            .bind(trunc_unit)
            .bind(sample_pct)
            .bind(filter.source.as_deref())
            .bind(filter.page.as_deref())
            .bind(filter.country.as_deref())
            .bind(filter.device.as_deref())
            .bind(filter.browser.as_deref())
            .bind(filter.os.as_deref())
            .bind(filter.channel.as_deref())
            .bind(filter.utm_campaign.as_deref())
            .bind(filter.utm_medium.as_deref())
            .bind(filter.ft_source.as_deref())
            .bind(filter.region.as_deref())
            .bind(filter.city.as_deref())
            .bind(series_scan_start)
            .bind(prev_end)
            .bind(has_acq)
            .bind(filter.utm_source.as_deref())
            .bind(filter.screen.as_deref())
            .bind(&site_tz)
            .bind(shift_days)
            .bind(hourly)
            .fetch_all(&mut *tx)
            .await?
    };

    tx.commit().await?;

    let mut series = Vec::with_capacity(series_rows.len());
    for r in series_rows {
        series.push(AnalyticsSeriesPointDto {
            label: r.get("label"),
            bucket_start: r.get("bucket_start"),
            pv: scale_i64(r.get("pv")),
            clean_pv: scale_i64(r.get("clean_pv")),
            uv: scale_i64(r.get("uv")),
            sessions: scale_i64(r.get("sessions")),
            risk_pv: scale_i64(r.get("risk_pv")),
            partial: r.get("partial"),
            prev_pv: scale_i64(r.get("prev_pv")),
            prev_clean_pv: scale_i64(r.get("prev_clean_pv")),
            prev_uv: scale_i64(r.get("prev_uv")),
            prev_sessions: scale_i64(r.get("prev_sessions")),
            prev_risk_pv: scale_i64(r.get("prev_risk_pv")),
        });
    }

    let (online_now, rt_pv_30m, rt_spark) = realtime_online_for_site(runtime, redis, site_id).await;

    Ok(AnalyticsOverviewResponse {
        site_id: site_id.to_string(),
        period: period.to_string(),
        sampled: sample_pct < 100,
        sample_rate_pct: (sample_pct < 100).then_some(sample_pct),
        uv,
        suspect_uv,
        bot_uv,
        crawler_uv,
        sessions,
        pv,
        clean_pv,
        suspect_pv,
        bot_pv,
        crawler_pv,
        clean_pages_per_visitor,
        clean_ratio,
        risk_ratio,
        bounce_engaged_ratio,
        bounce_single_page_ratio,
        avg_engaged_ms,
        avg_visit_ms: avg_engaged_ms,
        dc_count,
        zero_interaction_count,
        fake_search_count,
        search_pv,
        conversions,
        revenue_cents,
        online_now,
        rt_pv_30m,
        rt_spark,
        series,
        prev,
        geoip_attribution: runtime.geoip_attribution(),
    })
}

pub async fn compute_breakdown(
    pool: &PgPool,
    site_id: &str,
    consent_free: bool,
    dimension: &str,
    filter: &AnalyticsFilter,
    limit: i64,
) -> ApiResult<AnalyticsBreakdownResponse> {
    let dim = dimension.trim().to_ascii_lowercase();
    if dim == "ft_source" && consent_free {
        return Ok(AnalyticsBreakdownResponse {
            site_id: site_id.to_string(),
            dimension: dim,
            disabled_by_consent_free: true,
            sampled: false,
            rows: Vec::new(),
        });
    }

    let (col_expr, entry_col_expr, rollup_dim_name, kind_filter): (
        &'static str,
        Option<&'static str>,
        Option<&'static str>,
        &'static str,
    ) = match dim.as_str() {
        "source" | "sources" | "referrer" => (
            "COALESCE(NULLIF(e.referrer_host, ''), 'Direct')",
            Some("COALESCE(NULLIF(se.referrer_host, ''), 'Direct')"),
            Some("source"),
            "pageview",
        ),
        "page" | "pages" => ("e.path", None, Some("page"), "pageview"),
        "channel" | "channels" => (
            "e.channel_group",
            Some("se.channel_group"),
            Some("channel"),
            "pageview",
        ),
        "country" | "countries" => (
            "COALESCE(NULLIF(e.country, ''), 'Unknown')",
            None,
            Some("country"),
            "pageview",
        ),
        "region" | "regions" => (
            "COALESCE(NULLIF(e.region, ''), 'Unknown')",
            None,
            None,
            "pageview",
        ),
        "city" | "cities" => (
            "COALESCE(NULLIF(e.city, ''), 'Unknown')",
            None,
            None,
            "pageview",
        ),
        "device" | "devices" => ("e.device", None, Some("device"), "pageview"),
        "browser" | "browsers" => ("e.browser", None, Some("browser"), "pageview"),
        "os" => ("e.os", None, Some("os"), "pageview"),
        "screen" | "screens" => (
            "COALESCE(NULLIF(e.screen_size, ''), 'Unknown')",
            None,
            None,
            "pageview",
        ),
        "utm_source" => (
            "COALESCE(NULLIF(e.utm_source, ''), '(none)')",
            Some("COALESCE(NULLIF(se.utm_source, ''), '(none)')"),
            None,
            "pageview",
        ),
        "utm_campaign" | "campaign" | "campaigns" => (
            "COALESCE(NULLIF(e.utm_campaign, ''), '(none)')",
            Some("COALESCE(NULLIF(se.utm_campaign, ''), '(none)')"),
            None,
            "pageview",
        ),
        "utm_medium" | "medium" => (
            "COALESCE(NULLIF(e.utm_medium, ''), '(none)')",
            Some("COALESCE(NULLIF(se.utm_medium, ''), '(none)')"),
            None,
            "pageview",
        ),
        "ft_source" => (
            "COALESCE(NULLIF(e.ft_source, ''), 'Direct')",
            Some("COALESCE(NULLIF(se.ft_source, ''), 'Direct')"),
            None,
            "pageview",
        ),
        "event" | "events" => (
            "COALESCE(NULLIF(e.event_name, ''), '(unnamed)')",
            None,
            None,
            "event",
        ),
        _ => {
            return Err(ApiError::bad_request(
                "invalid_dimension",
                "不支持的统计维度",
            ));
        }
    };

    let lim = limit.clamp(1, 50);
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let (period, start, end, _, _, _, _, _, site_retain_days, cur_window_days, _) =
        resolve_site_window_and_meta(&mut tx, site_id, &filter.period).await?;

    let approx_rows: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(pv), 0)::bigint FROM analytics_rollup_daily
         WHERE site_id = $1 AND bucket_date >= ($2 AT TIME ZONE 'UTC')::date",
    )
    .bind(site_id)
    .bind(start)
    .fetch_one(&mut *tx)
    .await?;
    let earliest_raw = earliest_attached_raw_partition_start(&mut tx).await;
    let cur_outside_raw_retention =
        cur_window_days > site_retain_days || earliest_raw.is_some_and(|min_ts| start < min_ts);
    let has_filters = filter.has_cross_filters();

    // Fast path via `analytics_rollup_dim_daily` for large unfiltered 30d/90d windows (or sites
    // whose `raw_retain_days` is shorter than 30d/90d), merging clean rolled-up UTC days with live
    // dirty/boundary days from `analytics_events`.
    let use_dim_rollup = !has_filters
        && matches!(period, "30d" | "90d")
        && rollup_dim_name.is_some()
        && (approx_rows > 200_000 || (cur_outside_raw_retention && approx_rows > 0));
    if let (true, Some(rdim)) = (use_dim_rollup, rollup_dim_name) {
        let include_start_boundary_raw = !cur_outside_raw_retention;
        let dim_rollup_sql = if entry_col_expr.is_some() {
            let live_dim_expr = if rdim == "source" {
                "p.entry_source"
            } else {
                "p.entry_channel"
            };
            format!(
                "WITH dirty_days AS (
                    SELECT DISTINCT (bucket_hour AT TIME ZONE 'UTC')::date AS d
                    FROM analytics_rollup_dirty
                    WHERE site_id = $1 AND bucket_hour >= date_trunc('hour', $3, 'UTC')
                    UNION
                    SELECT ($4 AT TIME ZONE 'UTC')::date
                    UNION
                    SELECT ($3 AT TIME ZONE 'UTC')::date WHERE $6::bool
                 ),
                 dirty_ranges AS (
                    SELECT
                        CASE
                            WHEN EXISTS (SELECT 1 FROM dirty_days prev WHERE prev.d = dd.d - 1)
                            THEN (dd.d::timestamp AT TIME ZONE 'UTC')
                            ELSE (dd.d::timestamp AT TIME ZONE 'UTC') - interval '30 minutes'
                        END AS r_start,
                        ((dd.d + 1)::timestamp AT TIME ZONE 'UTC') AS r_end
                    FROM dirty_days dd
                 ),
                 dirty_pvs AS (
                    SELECT
                        e.received_at,
                        e.visitor_id,
                        e.session_id,
                        FIRST_VALUE(COALESCE(NULLIF(e.referrer_host, ''), 'Direct')) OVER (
                            PARTITION BY e.session_id ORDER BY e.received_at ASC, e.id ASC
                        ) AS entry_source,
                        FIRST_VALUE(e.channel_group) OVER (
                            PARTITION BY e.session_id ORDER BY e.received_at ASC, e.id ASC
                        ) AS entry_channel,
                        COALESCE(o.verdict, e.verdict) AS eff_verdict
                    FROM dirty_ranges dr
                    JOIN analytics_events e
                      ON e.site_id = $1
                     AND e.kind = 'pageview'
                     AND e.received_at >= GREATEST($3 - interval '30 minutes', dr.r_start)
                     AND e.received_at < dr.r_end
                     AND e.received_at <= $4
                    LEFT JOIN analytics_verdict_overrides o
                      ON o.site_id = e.site_id
                     AND o.visitor_id = e.visitor_id
                     AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
                 ),
                 combined AS (
                    SELECT
                        r.dim_key,
                        r.pv,
                        r.clean_pv,
                        r.uv,
                        r.sessions
                    FROM analytics_rollup_dim_daily r
                    WHERE r.site_id = $1
                      AND r.dimension = $2
                      AND r.bucket_date >= ($3 AT TIME ZONE 'UTC')::date
                      AND r.bucket_date <= ($4 AT TIME ZONE 'UTC')::date
                      AND NOT EXISTS (SELECT 1 FROM dirty_days dd WHERE dd.d = r.bucket_date)
                    UNION ALL
                    SELECT
                        {live_dim_expr} AS dim_key,
                        COUNT(*)::bigint AS pv,
                        COUNT(*) FILTER (WHERE p.eff_verdict = 'clean')::bigint AS clean_pv,
                        COUNT(DISTINCT p.visitor_id) FILTER (WHERE p.eff_verdict = 'clean')::bigint AS uv,
                        COUNT(DISTINCT p.session_id) FILTER (WHERE p.eff_verdict = 'clean')::bigint AS sessions
                    FROM dirty_pvs p
                    JOIN dirty_days dd ON dd.d = (p.received_at AT TIME ZONE 'UTC')::date
                    WHERE p.received_at >= $3
                      AND p.received_at <= $4
                    GROUP BY 1
                 )
                 SELECT
                    dim_key,
                    SUM(pv)::bigint AS pv,
                    SUM(clean_pv)::bigint AS clean_pv,
                    LEAST(SUM(uv), SUM(clean_pv))::bigint AS uv,
                    LEAST(SUM(sessions), SUM(clean_pv))::bigint AS sessions
                 FROM combined
                 GROUP BY dim_key
                 ORDER BY clean_pv DESC, pv DESC
                 LIMIT $5"
            )
        } else {
            format!(
                "WITH dirty_days AS (
                    SELECT DISTINCT (bucket_hour AT TIME ZONE 'UTC')::date AS d
                    FROM analytics_rollup_dirty
                    WHERE site_id = $1 AND bucket_hour >= date_trunc('hour', $3, 'UTC')
                    UNION
                    SELECT ($4 AT TIME ZONE 'UTC')::date
                    UNION
                    SELECT ($3 AT TIME ZONE 'UTC')::date WHERE $6::bool
                 ),
                 combined AS (
                    SELECT
                        r.dim_key,
                        r.pv,
                        r.clean_pv,
                        r.uv,
                        r.sessions
                    FROM analytics_rollup_dim_daily r
                    WHERE r.site_id = $1
                      AND r.dimension = $2
                      AND r.bucket_date >= ($3 AT TIME ZONE 'UTC')::date
                      AND r.bucket_date <= ($4 AT TIME ZONE 'UTC')::date
                      AND NOT EXISTS (SELECT 1 FROM dirty_days dd WHERE dd.d = r.bucket_date)
                    UNION ALL
                    SELECT
                        {col_expr} AS dim_key,
                        COUNT(*)::bigint AS pv,
                        COUNT(*) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS clean_pv,
                        COUNT(DISTINCT e.visitor_id) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS uv,
                        COUNT(DISTINCT e.session_id) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS sessions
                    FROM analytics_events e
                    JOIN dirty_days dd ON dd.d = (e.received_at AT TIME ZONE 'UTC')::date
                    LEFT JOIN analytics_verdict_overrides o
                      ON o.site_id = e.site_id
                     AND o.visitor_id = e.visitor_id
                     AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
                    WHERE e.site_id = $1
                      AND e.kind = 'pageview'
                      AND e.received_at >= $3
                      AND e.received_at <= $4
                    GROUP BY 1
                 )
                 SELECT
                    dim_key,
                    SUM(pv)::bigint AS pv,
                    SUM(clean_pv)::bigint AS clean_pv,
                    LEAST(SUM(uv), SUM(clean_pv))::bigint AS uv,
                    LEAST(SUM(sessions), SUM(clean_pv))::bigint AS sessions
                 FROM combined
                 GROUP BY dim_key
                 ORDER BY clean_pv DESC, pv DESC
                 LIMIT $5"
            )
        };
        let rows = sqlx::query(sqlx::AssertSqlSafe(dim_rollup_sql))
            .bind(site_id)
            .bind(rdim)
            .bind(start)
            .bind(end)
            .bind(lim)
            .bind(include_start_boundary_raw)
            .fetch_all(&mut *tx)
            .await?;
        tx.commit().await?;
        let out = rows
            .into_iter()
            .map(|r| AnalyticsBreakdownRowDto {
                key: r.get("dim_key"),
                pv: r.get("pv"),
                clean_pv: r.get("clean_pv"),
                uv: r.get("uv"),
                sessions: r.get("sessions"),
                bounces: 0,
            })
            .collect();
        return Ok(AnalyticsBreakdownResponse {
            site_id: site_id.to_string(),
            dimension: dim,
            disabled_by_consent_free: false,
            sampled: false,
            rows: out,
        });
    }

    // Whenever any acquisition filter (`source`, `channel`, `utm_*`, `ft_source`) is active OR
    // the requested breakdown dimension itself is an acquisition dimension (`entry_col_expr.is_some()`),
    // evaluate acquisition predicates and grouping strictly against each session's ENTRY `pageview`
    // so page 2+ internal navigations and `leave` events never cross-contaminate `Direct` / `(none)`!
    let use_session_acq = filter.has_acquisition_filters() || entry_col_expr.is_some();
    let sample_pct = consistent_hash_sample_pct(period, has_filters, approx_rows);
    let scale = 100.0 / f64::from(sample_pct);

    let sql = if use_session_acq {
        let active_col_expr = entry_col_expr.unwrap_or(col_expr);
        format!(
            "WITH session_entries AS (
                SELECT DISTINCT ON (s_e.session_id)
                       s_e.session_id,
                       s_e.referrer_host,
                       s_e.channel_group,
                       s_e.utm_campaign,
                       s_e.utm_medium,
                       s_e.ft_source,
                       s_e.utm_source
                FROM analytics_events s_e
                WHERE s_e.site_id = $1
                  AND s_e.kind = 'pageview'
                  AND s_e.received_at >= ($3 - interval '30 minutes')
                  AND s_e.received_at <= $4
                ORDER BY s_e.session_id, s_e.received_at ASC, s_e.id ASC
             ),
             acq_sessions AS (
                SELECT se.*
                FROM session_entries se
                WHERE ($6::text IS NULL OR COALESCE(NULLIF(se.referrer_host, ''), 'Direct') = $6)
                  AND ($12::text IS NULL OR se.channel_group = $12)
                  AND ($13::text IS NULL OR COALESCE(NULLIF(se.utm_campaign, ''), '(none)') = $13)
                  AND ($14::text IS NULL OR COALESCE(NULLIF(se.utm_medium, ''), '(none)') = $14)
                  AND ($15::text IS NULL OR COALESCE(NULLIF(se.ft_source, ''), 'Direct') = $15)
                  AND ($19::text IS NULL OR COALESCE(NULLIF(se.utm_source, ''), '(none)') = $19)
             )
             SELECT
                {active_col_expr} AS dim_key,
                COUNT(*)::bigint AS pv,
                COUNT(*) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS clean_pv,
                COUNT(DISTINCT e.visitor_id) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS uv,
                COUNT(DISTINCT e.session_id) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS sessions
             FROM analytics_events e
             JOIN acq_sessions se ON se.session_id = e.session_id
             LEFT JOIN analytics_verdict_overrides o
               ON o.site_id = e.site_id
              AND o.visitor_id = e.visitor_id
              AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
             WHERE e.site_id = $1
               AND e.kind = $2
               AND e.received_at >= $3
               AND e.received_at <= $4
               AND ($5::int >= 100 OR abs(hashtext(e.visitor_id)::bigint) % 100 < $5)
               AND ($7::text IS NULL OR e.path = $7)
               AND ($8::text IS NULL OR COALESCE(NULLIF(e.country, ''), 'Unknown') = $8)
               AND ($9::text IS NULL OR e.device = $9)
               AND ($10::text IS NULL OR e.browser = $10)
               AND ($11::text IS NULL OR e.os = $11)
               AND ($16::text IS NULL OR COALESCE(NULLIF(e.region, ''), 'Unknown') = $16)
               AND ($17::text IS NULL OR COALESCE(NULLIF(e.city, ''), 'Unknown') = $17)
               AND ($18::text IS NULL OR COALESCE(NULLIF(e.screen_size, ''), 'Unknown') = $18)
               AND ($2 != 'event' OR COALESCE(e.event_name, '') <> 'identify')
             GROUP BY dim_key
             ORDER BY clean_pv DESC, pv DESC
             LIMIT $20"
        )
    } else {
        format!(
            "SELECT
                {col_expr} AS dim_key,
                COUNT(*)::bigint AS pv,
                COUNT(*) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS clean_pv,
                COUNT(DISTINCT e.visitor_id) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS uv,
                COUNT(DISTINCT e.session_id) FILTER (WHERE COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS sessions
             FROM analytics_events e
             LEFT JOIN analytics_verdict_overrides o
               ON o.site_id = e.site_id
              AND o.visitor_id = e.visitor_id
              AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
             WHERE e.site_id = $1
               AND e.kind = $2
               AND e.received_at >= $3
               AND e.received_at <= $4
               AND ($5::int >= 100 OR abs(hashtext(e.visitor_id)::bigint) % 100 < $5)
               AND ($6::text IS NULL OR COALESCE(NULLIF(e.referrer_host, ''), 'Direct') = $6)
               AND ($7::text IS NULL OR e.path = $7)
               AND ($8::text IS NULL OR COALESCE(NULLIF(e.country, ''), 'Unknown') = $8)
               AND ($9::text IS NULL OR e.device = $9)
               AND ($10::text IS NULL OR e.browser = $10)
               AND ($11::text IS NULL OR e.os = $11)
               AND ($12::text IS NULL OR e.channel_group = $12)
               AND ($13::text IS NULL OR COALESCE(NULLIF(e.utm_campaign, ''), '(none)') = $13)
               AND ($14::text IS NULL OR COALESCE(NULLIF(e.utm_medium, ''), '(none)') = $14)
               AND ($15::text IS NULL OR COALESCE(NULLIF(e.ft_source, ''), 'Direct') = $15)
               AND ($16::text IS NULL OR COALESCE(NULLIF(e.region, ''), 'Unknown') = $16)
               AND ($17::text IS NULL OR COALESCE(NULLIF(e.city, ''), 'Unknown') = $17)
               AND ($18::text IS NULL OR COALESCE(NULLIF(e.screen_size, ''), 'Unknown') = $18)
               AND ($19::text IS NULL OR COALESCE(NULLIF(e.utm_source, ''), '(none)') = $19)
               AND ($2 != 'event' OR COALESCE(e.event_name, '') <> 'identify')
             GROUP BY dim_key
             ORDER BY clean_pv DESC, pv DESC
             LIMIT $20"
        )
    };

    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(site_id)
        .bind(kind_filter)
        .bind(start)
        .bind(end)
        .bind(sample_pct)
        .bind(filter.source.as_deref())
        .bind(filter.page.as_deref())
        .bind(filter.country.as_deref())
        .bind(filter.device.as_deref())
        .bind(filter.browser.as_deref())
        .bind(filter.os.as_deref())
        .bind(filter.channel.as_deref())
        .bind(filter.utm_campaign.as_deref())
        .bind(filter.utm_medium.as_deref())
        .bind(filter.ft_source.as_deref())
        .bind(filter.region.as_deref())
        .bind(filter.city.as_deref())
        .bind(filter.screen.as_deref())
        .bind(filter.utm_source.as_deref())
        .bind(lim)
        .fetch_all(&mut *tx)
        .await?;
    tx.commit().await?;

    let scale_i64 = |v: i64| -> i64 { ((v as f64) * scale).round() as i64 };
    let out = rows
        .into_iter()
        .map(|r| AnalyticsBreakdownRowDto {
            key: r.get("dim_key"),
            pv: scale_i64(r.get("pv")),
            clean_pv: scale_i64(r.get("clean_pv")),
            uv: scale_i64(r.get("uv")),
            sessions: scale_i64(r.get("sessions")),
            bounces: 0,
        })
        .collect();

    Ok(AnalyticsBreakdownResponse {
        site_id: site_id.to_string(),
        dimension: dim,
        disabled_by_consent_free: false,
        sampled: sample_pct < 100,
        rows: out,
    })
}

pub async fn compute_quality(
    pool: &PgPool,
    site_id: &str,
    period_raw: &str,
    invalid_alert_pct: f64,
    dc_alert_pct: f64,
    fake_search_alert_pct: f64,
) -> ApiResult<AnalyticsQualityResponse> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let (period, start, end, _, _, _, _, _, _, _, _) =
        resolve_site_window_and_meta(&mut tx, site_id, period_raw).await?;

    let summary = sqlx::query(
        "SELECT
            COUNT(*) FILTER (WHERE e.kind = 'pageview')::bigint AS pv,
            COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS clean_pv,
            COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'suspect')::bigint AS suspect_pv,
            COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'bot')::bigint AS bot_pv,
            COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'crawler')::bigint AS crawler_pv,
            COUNT(*) FILTER (WHERE e.kind = 'pageview' AND (e.bot_flags & $4) <> 0)::bigint AS dc_count,
            COUNT(*) FILTER (WHERE e.kind = 'leave' AND (e.bot_flags & $5) <> 0)::bigint AS zero_int_count,
            COUNT(*) FILTER (WHERE e.kind = 'pageview' AND (e.bot_flags & $6) <> 0)::bigint AS fake_search_count,
            BOOL_OR(e.proxied) AS any_proxied
         FROM analytics_events e
         LEFT JOIN analytics_verdict_overrides o
           ON o.site_id = e.site_id
          AND o.visitor_id = e.visitor_id
          AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
         WHERE e.site_id = $1 AND e.received_at >= $2 AND e.received_at <= $3",
    )
    .bind(site_id)
    .bind(start)
    .bind(end)
    .bind(FLAG_DATACENTER_ASN)
    .bind(FLAG_ZERO_INTERACTION)
    .bind(FLAG_SPOOFED_CRAWLER)
    .fetch_one(&mut *tx)
    .await?;

    let pv: i64 = summary.get("pv");
    let clean_pv: i64 = summary.get("clean_pv");
    let suspect_pv: i64 = summary.get("suspect_pv");
    let bot_pv: i64 = summary.get("bot_pv");
    let crawler_pv: i64 = summary.get("crawler_pv");
    let dc_count: i64 = summary.get("dc_count");
    let zero_interaction_count: i64 = summary.get("zero_int_count");
    let fake_search_count: i64 = summary.get("fake_search_count");
    let any_proxied: bool = summary
        .get::<Option<bool>, _>("any_proxied")
        .unwrap_or(false);

    let flag_rows: Vec<(i32, i64)> = sqlx::query_as(
        "SELECT bot_flags, COUNT(*)::bigint
         FROM analytics_events
         WHERE site_id = $1 AND received_at >= $2 AND received_at <= $3 AND bot_flags <> 0
         GROUP BY bot_flags",
    )
    .bind(site_id)
    .bind(start)
    .bind(end)
    .fetch_all(&mut *tx)
    .await?;

    let mut signals: Vec<AnalyticsSignalCountDto> = SIGNAL_CATALOG
        .iter()
        .map(|&(bit, key, name, stage, skip_when_proxied)| {
            let count: i64 = flag_rows
                .iter()
                .filter(|(m, _)| (m & bit) != 0)
                .map(|(_, c)| *c)
                .sum();
            AnalyticsSignalCountDto {
                key: key.to_string(),
                name: name.to_string(),
                stage: stage.to_string(),
                count,
                skipped_behind_proxy: skip_when_proxied && any_proxied,
            }
        })
        .filter(|s| s.count > 0 || s.skipped_behind_proxy)
        .collect();
    signals.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.key.cmp(&b.key)));

    let crawler_rows: Vec<(String, bool, i64)> = sqlx::query_as(
        "SELECT COALESCE(crawler_category, 'Other'), crawler_verified, COUNT(*)::bigint
         FROM analytics_events
         WHERE site_id = $1 AND received_at >= $2 AND received_at <= $3 AND crawler_category IS NOT NULL
         GROUP BY 1, 2
         ORDER BY 3 DESC
         LIMIT 20",
    )
    .bind(site_id)
    .bind(start)
    .bind(end)
    .fetch_all(&mut *tx)
    .await?;
    let crawlers: Vec<AnalyticsCrawlerBucketDto> = crawler_rows
        .into_iter()
        .map(|(category, verified_by_ip, pv)| AnalyticsCrawlerBucketDto {
            category,
            pv,
            verified_by_ip,
        })
        .collect();

    let edge_rows = sqlx::query(
        "SELECT html_requests, top_agents
         FROM analytics_edge_hourly
         WHERE site_id = $1 AND bucket_hour >= date_trunc('hour', $2, 'UTC') AND bucket_hour <= $3",
    )
    .bind(site_id)
    .bind(start)
    .bind(end)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let mut edge_html_requests = 0i64;
    let mut agent_map: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for er in edge_rows {
        edge_html_requests += er.get::<i64, _>("html_requests");
        let arr: serde_json::Value = er.get("top_agents");
        if let Some(items) = arr.as_array() {
            for item in items {
                if let Some(ua) = item.get("user_agent").and_then(serde_json::Value::as_str) {
                    let reqs = item
                        .get("requests")
                        .and_then(serde_json::Value::as_i64)
                        .unwrap_or(0);
                    *agent_map.entry(ua.to_string()).or_insert(0) += reqs;
                }
            }
        }
    }
    let mut edge_agents: Vec<AnalyticsEdgeAgentDto> = agent_map
        .into_iter()
        .map(|(user_agent, requests)| AnalyticsEdgeAgentDto {
            user_agent,
            requests,
        })
        .collect();
    edge_agents.sort_by_key(|a| std::cmp::Reverse(a.requests));
    edge_agents.truncate(15);

    let edge_gap = (edge_html_requests - pv).max(0);

    Ok(AnalyticsQualityResponse {
        site_id: site_id.to_string(),
        period: period.to_string(),
        pv,
        clean_pv,
        suspect_pv,
        bot_pv,
        crawler_pv,
        dc_count,
        zero_interaction_count,
        fake_search_count,
        invalid_alert_pct,
        dc_alert_pct,
        fake_search_alert_pct,
        signals,
        crawlers,
        edge_html_requests,
        edge_browser_pv: pv,
        edge_gap,
        edge_agents,
    })
}

pub async fn compute_adguard(
    pool: &PgPool,
    site_id: &str,
    period_raw: &str,
    current_mode: &str,
    consent_free: bool,
    shadow_until: Option<DateTime<Utc>>,
    timeout_ms: i32,
) -> ApiResult<AnalyticsAdguardResponse> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let (_, start, end, _, _, _, _, _, _, _, _) =
        resolve_site_window_and_meta(&mut tx, site_id, period_raw).await?;

    // Match `score_request` AdGuard blocking rules across all 3 tiers:
    // - All tiers block detected crawlers (`eff_verdict = 'crawler' OR e.crawler_category IS NOT NULL`)
    // - Thresholds: Loose >= 75, Balanced >= 55, Strict >= 35
    // - Strict also blocks Datacenter ASN requests without human interaction!
    let row = sqlx::query(
        "SELECT
            COUNT(*)::bigint AS total_pv,
            COUNT(*) FILTER (
                WHERE COALESCE(o.verdict, e.verdict) = 'crawler'
                   OR e.crawler_category IS NOT NULL
                   OR COALESCE(o.bot_score, e.bot_score) >= 75
            )::bigint AS loose_blk,
            COUNT(*) FILTER (
                WHERE COALESCE(o.verdict, e.verdict) = 'crawler'
                   OR e.crawler_category IS NOT NULL
                   OR COALESCE(o.bot_score, e.bot_score) >= 55
            )::bigint AS balanced_blk,
            COUNT(*) FILTER (
                WHERE COALESCE(o.verdict, e.verdict) = 'crawler'
                   OR e.crawler_category IS NOT NULL
                   OR COALESCE(o.bot_score, e.bot_score) >= 35
                   OR (e.bot_flags & $4) <> 0
            )::bigint AS strict_blk
         FROM analytics_events e
         LEFT JOIN analytics_verdict_overrides o
           ON o.site_id = e.site_id
          AND o.visitor_id = e.visitor_id
          AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
         WHERE e.site_id = $1
           AND e.kind = 'pageview'
           AND e.received_at >= $2
           AND e.received_at <= $3",
    )
    .bind(site_id)
    .bind(start)
    .bind(end)
    .bind(FLAG_DATACENTER_ASN)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let total: i64 = row.get("total_pv");
    let ratio = |n: i64| {
        if total > 0 {
            (n as f64) / (total as f64)
        } else {
            0.0
        }
    };
    let loose_blk: i64 = row.get("loose_blk");
    let balanced_blk: i64 = row.get("balanced_blk");
    let strict_blk: i64 = row.get("strict_blk");

    let shadow_days_remaining = shadow_until
        .map(|u| (u - Utc::now()).num_days().max(0))
        .unwrap_or(0);

    Ok(AnalyticsAdguardResponse {
        site_id: site_id.to_string(),
        current_mode: current_mode.to_string(),
        consent_free,
        shadow_days_remaining,
        timeout_ms,
        cls_placeholder_snippet: r#"<div style="min-height:250px;contain:layout style;"><ins class="adsbygoogle" style="display:block;min-height:250px"></ins></div>"#.to_string(),
        tiers: vec![
            AnalyticsAdguardTierEstimateDto {
                tier: "loose".to_string(),
                blocked_pv: loose_blk,
                blocked_ratio: ratio(loose_blk),
                estimated_false_positive_ratio: 0.002,
            },
            AnalyticsAdguardTierEstimateDto {
                tier: "balanced".to_string(),
                blocked_pv: balanced_blk,
                blocked_ratio: ratio(balanced_blk),
                estimated_false_positive_ratio: 0.008,
            },
            AnalyticsAdguardTierEstimateDto {
                tier: "strict".to_string(),
                blocked_pv: strict_blk,
                blocked_ratio: ratio(strict_blk),
                estimated_false_positive_ratio: 0.025,
            },
        ],
    })
}

pub async fn evaluate_funnel(
    pool: &PgPool,
    site_id: &str,
    period_raw: &str,
    steps: &[AnalyticsFunnelStepInput],
) -> ApiResult<AnalyticsFunnelEvaluateResponse> {
    let bounded_steps: Vec<&AnalyticsFunnelStepInput> = steps.iter().take(10).collect();
    if bounded_steps.is_empty() {
        let norm_period = match period_raw.trim().to_ascii_lowercase().as_str() {
            "today" => "today",
            "24h" => "24h",
            "30d" => "30d",
            "90d" => "90d",
            _ => "7d",
        };
        return Ok(AnalyticsFunnelEvaluateResponse {
            site_id: site_id.to_string(),
            period: norm_period.to_string(),
            steps: Vec::new(),
        });
    }

    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let (period, start, end, _, _, _, _, _, _, _, _) =
        resolve_site_window_and_meta(&mut tx, site_id, period_raw).await?;

    let approx_rows: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(pv), 0)::bigint FROM analytics_rollup_daily
         WHERE site_id = $1 AND bucket_date >= ($2 AT TIME ZONE 'UTC')::date",
    )
    .bind(site_id)
    .bind(start)
    .fetch_one(&mut *tx)
    .await?;
    // Only sample huge datasets (>250k rows on 30d/90d) so normal funnel evaluations stay 100% exact!
    let sample_pct = consistent_hash_sample_pct(period, approx_rows > 250_000, approx_rows);
    let scale = 100.0 / f64::from(sample_pct);
    let scale_i64 = |v: i64| -> i64 { ((v as f64) * scale).round() as i64 };

    let sql = build_funnel_evaluation_sql(bounded_steps.len());
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(site_id)
        .bind(start)
        .bind(end)
        .bind(sample_pct);
    for s in &bounded_steps {
        q = q.bind(s.step_type == "event").bind(&s.value);
    }
    let rows = q.fetch_all(&mut *tx).await?;
    tx.commit().await?;

    let mut by_idx: std::collections::HashMap<usize, (i64, f64, f64, i64, i64, i64)> =
        std::collections::HashMap::with_capacity(rows.len());
    for r in rows {
        let idx = r.get::<i32, _>("step_idx") as usize;
        by_idx.insert(
            idx,
            (
                r.get("visitors"),
                r.get("avg_eng_ms"),
                r.get("avg_scroll"),
                r.get("rage_vids"),
                r.get("dead_vids"),
                r.get("err_vids"),
            ),
        );
    }

    let mut results = Vec::with_capacity(bounded_steps.len());
    let mut first_count: i64 = 0;
    let mut prev_count: i64 = 0;

    for (idx, step) in bounded_steps.iter().enumerate() {
        let (raw_visitors, avg_eng_ms, avg_scroll, rage_vids, dead_vids, err_vids) =
            by_idx.get(&idx).copied().unwrap_or((0, 0.0, 0.0, 0, 0, 0));
        let visitors = scale_i64(raw_visitors);

        if idx == 0 {
            first_count = visitors;
            prev_count = visitors;
        }
        let drop_count = (prev_count - visitors).max(0);
        let drop_pct = if prev_count > 0 {
            (drop_count as f64) * 100.0 / (prev_count as f64)
        } else {
            0.0
        };
        let conversion_pct = if first_count > 0 {
            (visitors as f64) * 100.0 / (first_count as f64)
        } else {
            0.0
        };
        let denom = raw_visitors.max(1) as f64;

        results.push(AnalyticsFunnelStepResultDto {
            step_type: step.step_type.clone(),
            value: step.value.clone(),
            visitors,
            conversion_pct,
            drop_count,
            drop_pct,
            avg_engaged_sec: (avg_eng_ms / 1000.0).round() as i64,
            avg_scroll_pct: avg_scroll.round() as i32,
            rage_click_pct: (rage_vids as f64) * 100.0 / denom,
            dead_click_pct: (dead_vids as f64) * 100.0 / denom,
            js_error_pct: (err_vids as f64) * 100.0 / denom,
        });
        prev_count = visitors;
    }

    Ok(AnalyticsFunnelEvaluateResponse {
        site_id: site_id.to_string(),
        period: period.to_string(),
        steps: results,
    })
}

fn build_funnel_evaluation_sql(step_count: usize) -> String {
    // Parameter layout: $1=site_id, $2=start, $3=end, $4=sample_pct, then pairs ($5,$6), ($7,$8), ...
    // Page steps match strictly `b.kind = 'pageview'` (delayed `leave` beacons can NEVER falsely
    // advance a visitor to a later page step!), and `b.id != p.first_id` prevents a single event
    // row from matching repeated identical steps, while `leave_agg` attaches cumulative tab-visible
    // engagement & friction metrics from corresponding `leave` events!
    let mut cte_parts = Vec::with_capacity(step_count + 2);
    cte_parts.push(
        "base AS (
            SELECT e.id, e.visitor_id, e.received_at, e.kind, e.path, e.event_name,
                   e.engaged_ms, e.scroll_pct, e.rage_clicks, e.dead_clicks, e.js_errors,
                   COALESCE(o.verdict, e.verdict) AS eff_verdict
            FROM analytics_events e
            LEFT JOIN analytics_verdict_overrides o
              ON o.site_id = e.site_id
             AND o.visitor_id = e.visitor_id
             AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
            WHERE e.site_id = $1
              AND e.received_at >= $2
              AND e.received_at <= $3
              AND ($4::int >= 100 OR abs(hashtext(e.visitor_id)::bigint) % 100 < $4)
              AND COALESCE(o.verdict, e.verdict) IN ('clean', 'suspect')
        )"
        .to_string(),
    );

    let mut select_parts = Vec::with_capacity(step_count);
    for k in 0..step_count {
        let p_bool = 5 + k * 2;
        let p_val = 6 + k * 2;
        let cond = format!(
            "b.eff_verdict = 'clean' AND ((\x24{p_bool}::bool AND b.kind = 'event' AND b.event_name = \x24{p_val} AND COALESCE(b.event_name, '') <> 'identify') \
              OR (NOT \x24{p_bool}::bool AND b.kind = 'pageview' AND b.path = \x24{p_val}))"
        );
        if k == 0 {
            cte_parts.push(format!(
                "s0 AS (
                    SELECT DISTINCT ON (b.visitor_id)
                           b.visitor_id,
                           b.received_at AS first_at,
                           b.id AS first_id
                    FROM base b
                    WHERE {cond}
                    ORDER BY b.visitor_id, b.received_at ASC, b.id ASC
                )"
            ));
        } else {
            let prev_k = k - 1;
            cte_parts.push(format!(
                "s{k} AS (
                    SELECT DISTINCT ON (b.visitor_id)
                           b.visitor_id,
                           b.received_at AS first_at,
                           b.id AS first_id
                    FROM base b
                    JOIN s{prev_k} p
                      ON p.visitor_id = b.visitor_id
                     AND (b.received_at > p.first_at OR (b.received_at = p.first_at AND b.id > p.first_id))
                    WHERE {cond}
                    ORDER BY b.visitor_id, b.received_at ASC, b.id ASC
                )"
            ));
        }

        select_parts.push(format!(
            "SELECT
                {k}::int AS step_idx,
                COUNT(*)::bigint AS visitors,
                COALESCE(AVG(COALESCE(lv.eng_ms, 0)), 0)::double precision AS avg_eng_ms,
                COALESCE(AVG(COALESCE(lv.scroll_pct, 0)), 0)::double precision AS avg_scroll,
                COUNT(*) FILTER (WHERE COALESCE(lv.rc, 0) > 0)::bigint AS rage_vids,
                COUNT(*) FILTER (WHERE COALESCE(lv.dc, 0) > 0)::bigint AS dead_vids,
                COUNT(*) FILTER (WHERE COALESCE(lv.je, 0) > 0)::bigint AS err_vids
             FROM s{k} s
             LEFT JOIN LATERAL (
                SELECT COALESCE(SUM(l.engaged_ms), 0)::bigint AS eng_ms,
                       COALESCE(MAX(l.scroll_pct), 0)::int AS scroll_pct,
                       COALESCE(SUM(l.rage_clicks), 0)::bigint AS rc,
                       COALESCE(SUM(l.dead_clicks), 0)::bigint AS dc,
                       COALESCE(SUM(l.js_errors), 0)::bigint AS je
                FROM base l
                WHERE NOT \x24{p_bool}::bool
                  AND l.visitor_id = s.visitor_id
                  AND l.kind = 'leave'
                  AND l.path = \x24{p_val}
                  AND l.received_at >= s.first_at
             ) lv ON true"
        ));
    }

    format!(
        "WITH {} {} ORDER BY step_idx ASC",
        cte_parts.join(", "),
        select_parts.join(" UNION ALL ")
    )
}

pub async fn compute_vitals(
    pool: &PgPool,
    site_id: &str,
    period_raw: &str,
) -> ApiResult<AnalyticsVitalsResponse> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let (period, start, end, _, _, _, _, _, _, _, _) =
        resolve_site_window_and_meta(&mut tx, site_id, period_raw).await?;

    // Include `clean` & `suspect` human sessions so static-reading `leave` beacons with Web Vitals
    // (`FLAG_ZERO_INTERACTION`) are not discarded.
    let row = sqlx::query(
        "SELECT
            COALESCE(percentile_cont(0.75) WITHIN GROUP (ORDER BY e.lcp_ms) FILTER (WHERE e.lcp_ms IS NOT NULL), 0)::double precision AS lcp_p75,
            COUNT(*) FILTER (WHERE e.lcp_ms IS NOT NULL)::bigint AS lcp_n,
            COALESCE(percentile_cont(0.75) WITHIN GROUP (ORDER BY e.inp_ms) FILTER (WHERE e.inp_ms IS NOT NULL), 0)::double precision AS inp_p75,
            COUNT(*) FILTER (WHERE e.inp_ms IS NOT NULL)::bigint AS inp_n,
            COALESCE(percentile_cont(0.75) WITHIN GROUP (ORDER BY e.cls_score) FILTER (WHERE e.cls_score IS NOT NULL), 0)::double precision AS cls_p75,
            COUNT(*) FILTER (WHERE e.cls_score IS NOT NULL)::bigint AS cls_n,
            COALESCE(percentile_cont(0.75) WITHIN GROUP (ORDER BY e.fcp_ms) FILTER (WHERE e.fcp_ms IS NOT NULL), 0)::double precision AS fcp_p75,
            COUNT(*) FILTER (WHERE e.fcp_ms IS NOT NULL)::bigint AS fcp_n,
            COALESCE(percentile_cont(0.75) WITHIN GROUP (ORDER BY e.ttfb_ms) FILTER (WHERE e.ttfb_ms IS NOT NULL), 0)::double precision AS ttfb_p75,
            COUNT(*) FILTER (WHERE e.ttfb_ms IS NOT NULL)::bigint AS ttfb_n
         FROM analytics_events e
         LEFT JOIN analytics_verdict_overrides o
           ON o.site_id = e.site_id
          AND o.visitor_id = e.visitor_id
          AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
         WHERE e.site_id = $1 AND e.received_at >= $2 AND e.received_at <= $3
           AND COALESCE(o.verdict, e.verdict) IN ('clean', 'suspect')
           AND e.bot_score <= 50",
    )
    .bind(site_id)
    .bind(start)
    .bind(end)
    .fetch_one(&mut *tx)
    .await?;

    let rate = |val: f64, samples: i64, good: f64, poor: f64| -> String {
        if samples <= 0 {
            "no_data".to_string()
        } else if val <= good {
            "good".to_string()
        } else if val <= poor {
            "needs_improvement".to_string()
        } else {
            "poor".to_string()
        }
    };

    let lcp: f64 = row.get("lcp_p75");
    let lcp_n: i64 = row.get("lcp_n");
    let inp: f64 = row.get("inp_p75");
    let inp_n: i64 = row.get("inp_n");
    let cls: f64 = row.get("cls_p75");
    let cls_n: i64 = row.get("cls_n");
    let fcp: f64 = row.get("fcp_p75");
    let fcp_n: i64 = row.get("fcp_n");
    let ttfb: f64 = row.get("ttfb_p75");
    let ttfb_n: i64 = row.get("ttfb_n");

    let metrics = vec![
        AnalyticsVitalMetricDto {
            name: "LCP".to_string(),
            p75: lcp,
            unit: "ms".to_string(),
            rating: rate(lcp, lcp_n, 2500.0, 4000.0),
            samples: lcp_n,
        },
        AnalyticsVitalMetricDto {
            name: "INP".to_string(),
            p75: inp,
            unit: "ms".to_string(),
            rating: rate(inp, inp_n, 200.0, 500.0),
            samples: inp_n,
        },
        AnalyticsVitalMetricDto {
            name: "CLS".to_string(),
            p75: cls,
            unit: "".to_string(),
            rating: rate(cls, cls_n, 0.1, 0.25),
            samples: cls_n,
        },
        AnalyticsVitalMetricDto {
            name: "FCP".to_string(),
            p75: fcp,
            unit: "ms".to_string(),
            rating: rate(fcp, fcp_n, 1800.0, 3000.0),
            samples: fcp_n,
        },
        AnalyticsVitalMetricDto {
            name: "TTFB".to_string(),
            p75: ttfb,
            unit: "ms".to_string(),
            rating: rate(ttfb, ttfb_n, 800.0, 1800.0),
            samples: ttfb_n,
        },
    ];

    let slow_rows = sqlx::query(
        "SELECT
            e.path,
            COUNT(*)::bigint AS samples,
            percentile_cont(0.75) WITHIN GROUP (ORDER BY e.lcp_ms)::double precision AS lcp_p75
         FROM analytics_events e
         LEFT JOIN analytics_verdict_overrides o
           ON o.site_id = e.site_id
          AND o.visitor_id = e.visitor_id
          AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
         WHERE e.site_id = $1 AND e.received_at >= $2 AND e.received_at <= $3
           AND COALESCE(o.verdict, e.verdict) IN ('clean', 'suspect')
           AND e.bot_score <= 50
           AND e.lcp_ms IS NOT NULL
         GROUP BY e.path
         ORDER BY lcp_p75 DESC
         LIMIT 10",
    )
    .bind(site_id)
    .bind(start)
    .bind(end)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let slow_pages = slow_rows
        .into_iter()
        .map(|r| {
            let p75: f64 = r.get("lcp_p75");
            let samples: i64 = r.get("samples");
            AnalyticsSlowPageDto {
                path: r.get("path"),
                samples,
                lcp_p75_ms: p75,
                rating: rate(p75, samples, 2500.0, 4000.0),
            }
        })
        .collect();

    Ok(AnalyticsVitalsResponse {
        site_id: site_id.to_string(),
        period: period.to_string(),
        metrics,
        slow_pages,
    })
}

fn verdict_from_severity_rank(rank: i16) -> &'static str {
    match rank {
        4 => "bot",
        3 => "suspect",
        2 => "crawler",
        _ => "clean",
    }
}

pub async fn list_visitors(
    pool: &PgPool,
    runtime: &AnalyticsRuntime,
    site_id: &str,
    period_raw: &str,
    verdict_filter: Option<&str>,
    limit: i64,
) -> ApiResult<AnalyticsVisitorsResponse> {
    let lim = limit.clamp(1, 100);
    let vf = verdict_filter
        .map(str::trim)
        .filter(|s| matches!(*s, "clean" | "suspect" | "bot" | "crawler"));

    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;
    let (_, start, end, _, _, _, _, _, _, _, _) =
        resolve_site_window_and_meta(&mut tx, site_id, period_raw).await?;

    let rows = sqlx::query(
        "WITH agg AS (
            SELECT
                e.visitor_id,
                CASE MAX(
                    CASE COALESCE(o.verdict, e.verdict)
                        WHEN 'bot' THEN 4
                        WHEN 'suspect' THEN 3
                        WHEN 'crawler' THEN 2
                        ELSE 1
                    END
                )
                    WHEN 4 THEN 'bot'
                    WHEN 3 THEN 'suspect'
                    WHEN 2 THEN 'crawler'
                    ELSE 'clean'
                END AS verdict,
                MAX(COALESCE(o.bot_score, e.bot_score))::smallint AS bot_score,
                CASE WHEN BOOL_OR(o.stage IS NOT NULL) THEN 'batch' ELSE 'realtime' END AS stage,
                COUNT(*)::bigint AS events,
                COUNT(DISTINCT e.session_id)::bigint AS sessions,
                MAX(e.received_at) AS last_seen,
                MAX(e.country) AS country,
                MAX(e.asn_label) AS asn_label,
                MAX(e.browser || ' / ' || e.os) AS ua_summary,
                MAX(e.ip_subnet_hash) AS ip_subnet_hash,
                MAX(e.fp_hash) AS fp_hash,
                MAX(e.subnet_kind) AS subnet_kind,
                BIT_OR(e.bot_flags)::int AS flags_mask
            FROM analytics_events e
            LEFT JOIN analytics_verdict_overrides o
              ON o.site_id = e.site_id
             AND o.visitor_id = e.visitor_id
             AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
            WHERE e.site_id = $1 AND e.received_at >= $2 AND e.received_at <= $5
            GROUP BY e.visitor_id
         )
         SELECT * FROM agg
         WHERE ($3::text IS NULL OR verdict = $3)
         ORDER BY bot_score DESC, last_seen DESC
         LIMIT $4",
    )
    .bind(site_id)
    .bind(start)
    .bind(vf)
    .bind(lim)
    .bind(end)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let visitors = rows
        .into_iter()
        .map(|r| {
            let sub: Option<String> = r.get("ip_subnet_hash");
            let fp: Option<String> = r.get("fp_hash");
            let skind: Option<String> = r.get("subnet_kind");
            let mask: i32 = r.get("flags_mask");
            let blocklisted =
                runtime.is_composite_blocklisted(site_id, sub.as_deref(), fp.as_deref());
            AnalyticsVisitorSummaryDto {
                visitor_id: r.get("visitor_id"),
                verdict: r.get("verdict"),
                bot_score: r.get("bot_score"),
                stage: r.get("stage"),
                events: r.get("events"),
                sessions: r.get("sessions"),
                last_seen: r.get("last_seen"),
                country: r.get("country"),
                asn_label: r.get("asn_label"),
                user_agent_summary: r.get("ua_summary"),
                can_blocklist: sub.as_deref().is_some_and(|s| !s.is_empty()),
                ip_subnet_hash: sub,
                fp_hash: fp,
                subnet_kind: skind,
                flags: decode_bot_flags(mask),
                blocklisted,
            }
        })
        .collect();

    Ok(AnalyticsVisitorsResponse {
        site_id: site_id.to_string(),
        visitors,
    })
}

pub async fn get_visitor_detail(
    pool: &PgPool,
    runtime: &AnalyticsRuntime,
    site_id: &str,
    visitor_id: &str,
    period_raw: Option<&str>,
) -> ApiResult<AnalyticsVisitorDetailResponse> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;
    let (_, start, end, _, _, _, _, _, _, _, _) =
        resolve_site_window_and_meta(&mut tx, site_id, period_raw.unwrap_or("30d")).await?;

    // Aggregate uncapped visitor totals across the full window (never truncated by timeline LIMIT 100).
    let agg_row = sqlx::query(
        "SELECT
            COUNT(*)::bigint AS total_events,
            COUNT(DISTINCT e.session_id)::bigint AS total_sessions,
            MAX(COALESCE(o.bot_score, e.bot_score))::smallint AS max_score,
            MAX(
                CASE COALESCE(o.verdict, e.verdict)
                    WHEN 'bot' THEN 4
                    WHEN 'suspect' THEN 3
                    WHEN 'crawler' THEN 2
                    ELSE 1
                END
            )::smallint AS max_verdict_rank,
            BOOL_OR(o.stage IS NOT NULL) AS any_batch,
            BIT_OR(e.bot_flags)::int AS flags_mask,
            MAX(e.ip_subnet_hash) FILTER (WHERE e.ip_subnet_hash IS NOT NULL AND e.ip_subnet_hash <> '') AS ip_subnet_hash,
            MAX(e.fp_hash) FILTER (WHERE e.fp_hash IS NOT NULL AND e.fp_hash <> '') AS fp_hash,
            MAX(e.subnet_kind) FILTER (WHERE e.subnet_kind IS NOT NULL AND e.subnet_kind <> '') AS subnet_kind
         FROM analytics_events e
         LEFT JOIN analytics_verdict_overrides o
           ON o.site_id = e.site_id
          AND o.visitor_id = e.visitor_id
          AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
         WHERE e.site_id = $1 AND e.visitor_id = $2 AND e.received_at >= $3 AND e.received_at <= $4",
    )
    .bind(site_id)
    .bind(visitor_id)
    .bind(start)
    .bind(end)
    .fetch_one(&mut *tx)
    .await?;

    let total_events: i64 = agg_row.get("total_events");
    if total_events <= 0 {
        tx.commit().await?;
        return Err(ApiError::NotFound);
    }

    let rows = sqlx::query(
        "SELECT
            e.received_at, e.kind, e.path, e.event_name, e.engaged_ms, e.scroll_pct,
            e.country, e.asn_label, e.browser, e.os,
            COALESCE(o.verdict, e.verdict) AS verdict,
            COALESCE(o.bot_score, e.bot_score) AS bot_score
         FROM analytics_events e
         LEFT JOIN analytics_verdict_overrides o
           ON o.site_id = e.site_id
          AND o.visitor_id = e.visitor_id
          AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
         WHERE e.site_id = $1 AND e.visitor_id = $2 AND e.received_at >= $3 AND e.received_at <= $4
         ORDER BY e.received_at DESC
         LIMIT 100",
    )
    .bind(site_id)
    .bind(visitor_id)
    .bind(start)
    .bind(end)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    if rows.is_empty() {
        return Err(ApiError::NotFound);
    }

    let first = &rows[0];
    let total_sessions: i64 = agg_row.get("total_sessions");
    let max_score: i16 = agg_row.get::<Option<i16>, _>("max_score").unwrap_or(0);
    let max_verdict_rank: i16 = agg_row
        .get::<Option<i16>, _>("max_verdict_rank")
        .unwrap_or(1);
    let any_batch: bool = agg_row.get::<Option<bool>, _>("any_batch").unwrap_or(false);
    let all_mask: i32 = agg_row.get::<Option<i32>, _>("flags_mask").unwrap_or(0);
    let sub: Option<String> = agg_row.get("ip_subnet_hash");
    let fp: Option<String> = agg_row.get("fp_hash");
    let skind: Option<String> = agg_row.get("subnet_kind");
    let mut timeline = Vec::with_capacity(rows.len());

    for r in &rows {
        let sc: i16 = r.get("bot_score");
        let kind: String = r.get("kind");
        let path: String = r.get("path");
        let ev_name: Option<String> = r.get("event_name");
        let eng_ms: i32 = r.get("engaged_ms");
        let scr: i16 = r.get("scroll_pct");
        let v: String = r.get("verdict");
        let meta = match kind.as_str() {
            "leave" => format!("engaged {}s · scroll {}%", eng_ms / 1000, scr),
            "event" => ev_name.unwrap_or_else(|| "event".to_string()),
            _ => format!("score {sc}"),
        };
        let tone = match v.as_str() {
            "bot" => "danger",
            "suspect" => "warn",
            "crawler" => "info",
            _ => "ok",
        }
        .to_string();
        timeline.push(AnalyticsVisitorTimelineItemDto {
            timestamp: r.get("received_at"),
            kind,
            path,
            meta,
            tone,
        });
    }

    let browser: String = first.get("browser");
    let os: String = first.get("os");
    let blocklisted = runtime.is_composite_blocklisted(site_id, sub.as_deref(), fp.as_deref());
    let summary = AnalyticsVisitorSummaryDto {
        visitor_id: visitor_id.to_string(),
        verdict: verdict_from_severity_rank(max_verdict_rank).to_string(),
        bot_score: max_score,
        stage: if any_batch {
            "batch".to_string()
        } else {
            "realtime".to_string()
        },
        events: total_events,
        sessions: total_sessions,
        last_seen: first.get("received_at"),
        country: first.get("country"),
        asn_label: first.get("asn_label"),
        user_agent_summary: format!("{browser} / {os}"),
        can_blocklist: sub.as_deref().is_some_and(|s| !s.is_empty()),
        ip_subnet_hash: sub,
        fp_hash: fp,
        subnet_kind: skind,
        flags: decode_bot_flags(all_mask),
        blocklisted,
    };

    Ok(AnalyticsVisitorDetailResponse {
        site_id: site_id.to_string(),
        visitor: summary,
        timeline,
    })
}

pub async fn compute_multisite_ranking(
    pool: &PgPool,
    runtime: &AnalyticsRuntime,
    redis: Option<ConnectionManager>,
    workspace_id: Uuid,
    period_raw: &str,
) -> ApiResult<AnalyticsMultiSiteRankingResponse> {
    let filter = AnalyticsFilter {
        period: period_raw.to_string(),
        ..Default::default()
    };
    let (period, start, end, _) = filter.period_window();

    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let sites: Vec<(String, String, Vec<String>, bool)> = sqlx::query_as(
        "SELECT id, name, allowed_domains, has_data
         FROM analytics_sites
         WHERE workspace_id = $1 AND deleted_at IS NULL
         ORDER BY created_at ASC",
    )
    .bind(workspace_id)
    .fetch_all(&mut *tx)
    .await?;

    if sites.is_empty() {
        tx.commit().await?;
        return Ok(AnalyticsMultiSiteRankingResponse {
            period: period.to_string(),
            rows: Vec::new(),
        });
    }

    let mut exact_ws_domains: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut wildcard_ws_suffixes: std::collections::HashSet<String> =
        std::collections::HashSet::new();
    let mut site_ids: Vec<String> = Vec::with_capacity(sites.len());

    for (sid, _, doms, _) in &sites {
        site_ids.push(sid.clone());
        for d in doms {
            let trimmed = d.trim().trim_end_matches('.').to_ascii_lowercase();
            if let Some(wild) = trimmed.strip_prefix("*.") {
                let clean = wild.trim_start_matches("www.").to_string();
                if !clean.is_empty() {
                    exact_ws_domains.insert(clean.clone());
                    wildcard_ws_suffixes.insert(format!(".{clean}"));
                }
            } else {
                let clean = crate::net_guard::normalize_host(&trimmed)
                    .trim_start_matches("www.")
                    .to_string();
                if !clean.is_empty() {
                    exact_ws_domains.insert(clean);
                }
            }
        }
    }
    let exact_vec: Vec<String> = exact_ws_domains.into_iter().collect();
    let wild_vec: Vec<String> = wildcard_ws_suffixes.into_iter().collect();

    let stat_rows: Vec<(String, i64, i64, i64)> = sqlx::query_as(
        "SELECT
            e.site_id,
            COUNT(*) FILTER (WHERE e.kind = 'pageview')::bigint AS pv,
            COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS clean_pv,
            COUNT(*) FILTER (
                WHERE e.kind = 'pageview'
                  AND COALESCE(o.verdict, e.verdict) = 'clean'
                  AND (
                      COALESCE(e.referrer_host, '') = ANY($4)
                      OR EXISTS (
                          SELECT 1 FROM UNNEST($5::text[]) suf
                          WHERE COALESCE(e.referrer_host, '') LIKE '%' || suf
                      )
                  )
            )::bigint AS mutual_pv
         FROM analytics_events e
         LEFT JOIN analytics_verdict_overrides o
           ON o.site_id = e.site_id
          AND o.visitor_id = e.visitor_id
          AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
         WHERE e.site_id = ANY($1) AND e.received_at >= $2 AND e.received_at <= $3
         GROUP BY e.site_id",
    )
    .bind(&site_ids)
    .bind(start)
    .bind(end)
    .bind(&exact_vec)
    .bind(&wild_vec)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let stats_by_site: std::collections::HashMap<String, (i64, i64, i64)> = stat_rows
        .into_iter()
        .map(|(sid, pv, clean_pv, mutual_pv)| (sid, (pv, clean_pv, mutual_pv)))
        .collect();

    let mut rows = Vec::with_capacity(sites.len());
    for (site_id, site_name, _, has_data) in sites {
        let (pv, total_clean_pv, internal_mutual_pv) =
            stats_by_site.get(&site_id).copied().unwrap_or((0, 0, 0));
        let external_clean_pv = (total_clean_pv - internal_mutual_pv).max(0);
        let clean_ratio = if pv > 0 {
            (total_clean_pv as f64) / (pv as f64)
        } else {
            1.0
        };
        let (online_now, _, _) = realtime_online_for_site(runtime, redis.clone(), &site_id).await;

        rows.push(AnalyticsSiteRankRowDto {
            site_id,
            site_name,
            external_clean_pv,
            internal_mutual_pv,
            total_clean_pv,
            clean_ratio,
            online_now,
            has_data,
        });
    }
    rows.sort_by_key(|a| std::cmp::Reverse(a.external_clean_pv));

    Ok(AnalyticsMultiSiteRankingResponse {
        period: period.to_string(),
        rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consistent_hash_sample_pct_scales_only_for_large_filtered_long_windows() {
        assert_eq!(consistent_hash_sample_pct("30d", true, 5_000), 100);
        assert_eq!(consistent_hash_sample_pct("90d", true, 50_000), 100);
        assert_eq!(consistent_hash_sample_pct("90d", false, 5_000_000), 100);
        assert_eq!(consistent_hash_sample_pct("90d", true, 150_000), 50);
        assert_eq!(consistent_hash_sample_pct("30d", true, 300_000), 20);
        assert_eq!(consistent_hash_sample_pct("90d", true, 300_000), 20);
    }

    #[test]
    fn funnel_evaluation_sql_enforces_pageview_only_and_distinct_event_ids() {
        let sql = build_funnel_evaluation_sql(3);
        assert!(sql.starts_with("WITH base AS ("));
        assert!(sql.contains("s0 AS ("));
        assert!(sql.contains("s1 AS ("));
        assert!(sql.contains("b.kind = 'pageview'"));
        assert!(!sql.contains("b.kind IN ('pageview', 'leave')"));
        assert!(sql.contains("b.id > p.first_id"));
        assert!(sql.contains("s2 AS ("));
        assert!(sql.contains("0::int AS step_idx"));
        assert!(sql.contains("1::int AS step_idx"));
        assert!(sql.contains("2::int AS step_idx"));
        assert_eq!(sql.matches("UNION ALL").count(), 2);
        assert!(sql.ends_with("ORDER BY step_idx ASC"));
        assert!(sql.contains("$5::bool"));
        assert!(sql.contains("$6"));
        assert!(sql.contains("$9::bool"));
        assert!(sql.contains("$10"));
    }
}
