//! PostgreSQL 16 Analytical Queries for OarChat Pulse.
//!
//! Guarantees (P0-5 & P1-8):
//! - Runs strictly on dedicated `query_pool` with `SET LOCAL statement_timeout = '3000ms'`.
//! - Uses consistent-hash sampling (`abs(hashtext(visitor_id)) % 100 < k`) for long-range
//!   multi-filter raw queries so `COUNT(DISTINCT visitor_id)` scales mathematically unbiased.
//! - Honors `analytics_verdict_overrides` on every raw query so Rollups and raw drills stay closed.
//! - Computes `clean_pages_per_visitor = clean_pv / uv` (never inflated by bots/crawlers).

use crate::analytics::AnalyticsRuntime;
use crate::analytics::scoring::{
    FLAG_DATACENTER_ASN, FLAG_SPOOFED_CRAWLER, FLAG_ZERO_INTERACTION, SIGNAL_CATALOG,
    decode_bot_flags,
};
use crate::error::{ApiError, ApiResult};
use chrono::{DateTime, Duration, Utc};
use oarchat_protocol::{
    AnalyticsAdguardResponse, AnalyticsAdguardTierEstimateDto, AnalyticsBreakdownResponse,
    AnalyticsBreakdownRowDto, AnalyticsCrawlerBucketDto, AnalyticsEdgeAgentDto,
    AnalyticsFunnelEvaluateResponse, AnalyticsFunnelStepInput, AnalyticsFunnelStepResultDto,
    AnalyticsMultiSiteRankingResponse, AnalyticsOverviewResponse, AnalyticsQualityResponse,
    AnalyticsSeriesPointDto, AnalyticsSignalCountDto, AnalyticsSiteRankRowDto,
    AnalyticsSlowPageDto, AnalyticsVisitorDetailResponse, AnalyticsVisitorSummaryDto,
    AnalyticsVisitorTimelineItemDto, AnalyticsVisitorsResponse, AnalyticsVitalMetricDto,
    AnalyticsVitalsResponse,
};
use redis::aio::ConnectionManager;
use sqlx::{PgPool, Row};
use uuid::Uuid;

#[derive(Debug, Clone, Default)]
pub struct AnalyticsFilter {
    pub period: String, // "today" | "24h" | "7d" | "30d" | "90d"
    pub source: Option<String>,
    pub page: Option<String>,
    pub country: Option<String>,
    pub device: Option<String>,
    pub browser: Option<String>,
    pub os: Option<String>,
    pub channel: Option<String>,
    pub utm_campaign: Option<String>,
    pub utm_medium: Option<String>,
    pub ft_source: Option<String>,
}

impl AnalyticsFilter {
    pub fn has_cross_filters(&self) -> bool {
        self.source.is_some()
            || self.page.is_some()
            || self.country.is_some()
            || self.device.is_some()
            || self.browser.is_some()
            || self.os.is_some()
            || self.channel.is_some()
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
    let (rt_pv_30m, rt_spark) = runtime.realtime_mem.spark_30m(site_id, now_ts);
    if let Some(mut r) = redis {
        let key = format!("pulse:rt:{site_id}");
        let cutoff = now_ts - 300;
        let res: Result<i64, _> = redis::cmd("ZCOUNT")
            .arg(&key)
            .arg(cutoff)
            .arg("+inf")
            .query_async(&mut r)
            .await;
        if let Ok(cnt) = res {
            return (cnt.max(0), rt_pv_30m, rt_spark);
        }
    }
    let online = runtime.realtime_mem.online_count(site_id, now_ts);
    (online, rt_pv_30m, rt_spark)
}

pub async fn compute_overview(
    pool: &PgPool,
    runtime: &AnalyticsRuntime,
    redis: Option<ConnectionManager>,
    site_id: &str,
    filter: &AnalyticsFilter,
) -> ApiResult<AnalyticsOverviewResponse> {
    let (period, start, end, hourly) = filter.period_window();
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let approx_rows: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(pv), 0)::bigint FROM analytics_rollup_daily
         WHERE site_id = $1 AND bucket_date >= ($2 AT TIME ZONE 'UTC')::date",
    )
    .bind(site_id)
    .bind(start)
    .fetch_one(&mut *tx)
    .await?;
    let engaged_threshold_ms: i64 = sqlx::query_scalar::<_, i32>(
        "SELECT engaged_threshold_sec FROM analytics_sites WHERE id = $1",
    )
    .bind(site_id)
    .fetch_optional(&mut *tx)
    .await?
    .map(|sec| i64::from(sec.clamp(1, 300)) * 1000)
    .unwrap_or(15_000);
    let sample_pct = consistent_hash_sample_pct(period, filter.has_cross_filters(), approx_rows);
    let scale = 100.0 / f64::from(sample_pct);

    // Aggregate core KPIs directly over partitioned events + verdict overrides (fast via index + timeout)
    // Uses `abs(hashtext(...)::bigint)` (avoids INT4_MIN overflow) and symmetric sentinel COALESCE filters (Item #47).
    let row = sqlx::query(
        "WITH filtered AS (
            SELECT e.kind, e.visitor_id, e.session_id, e.engaged_ms, e.revenue_cents,
                   e.channel_group, e.bot_flags,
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
              AND ($5::text IS NULL OR COALESCE(NULLIF(e.referrer_host, ''), 'Direct') = $5)
              AND ($6::text IS NULL OR e.path = $6)
              AND ($7::text IS NULL OR COALESCE(NULLIF(e.country, ''), 'Unknown') = $7)
              AND ($8::text IS NULL OR e.device = $8)
              AND ($9::text IS NULL OR e.browser = $9)
              AND ($10::text IS NULL OR e.os = $10)
              AND ($11::text IS NULL OR e.channel_group = $11)
              AND ($12::text IS NULL OR COALESCE(NULLIF(e.utm_campaign, ''), '(none)') = $12)
              AND ($13::text IS NULL OR COALESCE(NULLIF(e.utm_medium, ''), '(none)') = $13)
              AND ($14::text IS NULL OR COALESCE(NULLIF(e.ft_source, ''), 'Direct') = $14)
         ),
         sess AS (
            SELECT session_id,
                   COUNT(*) FILTER (WHERE kind = 'pageview') AS pv_cnt,
                   COALESCE(SUM(engaged_ms), 0) AS eng_ms
            FROM filtered
            WHERE eff_verdict = 'clean'
            GROUP BY session_id
            HAVING COUNT(*) FILTER (WHERE kind = 'pageview') > 0
         )
         SELECT
            COUNT(*) FILTER (WHERE kind = 'pageview')::bigint AS pv,
            COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean')::bigint AS clean_pv,
            COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'suspect')::bigint AS suspect_pv,
            COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'bot')::bigint AS bot_pv,
            COUNT(*) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'crawler')::bigint AS crawler_pv,
            COUNT(DISTINCT visitor_id) FILTER (WHERE kind = 'pageview' AND eff_verdict = 'clean')::bigint AS uv,
            (SELECT COUNT(*)::bigint FROM sess) AS sessions,
            (SELECT COUNT(*)::bigint FROM sess WHERE pv_cnt <= 1) AS single_page_sessions,
            (SELECT COUNT(*)::bigint FROM sess WHERE pv_cnt <= 1 AND eng_ms < $18) AS unengaged_sessions,
            (SELECT COALESCE(AVG(eng_ms), 0)::bigint FROM sess WHERE eng_ms > 0) AS avg_engaged_ms,
            COUNT(*) FILTER (WHERE kind = 'pageview' AND (bot_flags & $15) <> 0)::bigint AS dc_count,
            COUNT(*) FILTER (WHERE kind = 'leave' AND (bot_flags & $16) <> 0)::bigint AS zero_int_count,
            COUNT(*) FILTER (WHERE kind = 'pageview' AND (bot_flags & $17) <> 0)::bigint AS fake_search_count,
            COUNT(*) FILTER (WHERE kind = 'pageview' AND channel_group IN ('Organic Search', 'AI Search'))::bigint AS search_pv,
            COUNT(*) FILTER (WHERE kind = 'event' AND eff_verdict = 'clean')::bigint AS conversions,
            COALESCE(SUM(revenue_cents) FILTER (WHERE eff_verdict = 'clean'), 0)::bigint AS revenue_cents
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
    .fetch_one(&mut *tx)
    .await?;

    let scale_i64 = |v: i64| -> i64 { ((v as f64) * scale).round() as i64 };
    let pv = scale_i64(row.get("pv"));
    let clean_pv = scale_i64(row.get("clean_pv"));
    let suspect_pv = scale_i64(row.get("suspect_pv"));
    let bot_pv = scale_i64(row.get("bot_pv"));
    let crawler_pv = scale_i64(row.get("crawler_pv"));
    let uv = scale_i64(row.get("uv"));
    let sessions = scale_i64(row.get("sessions"));
    let single_page_sessions = scale_i64(row.get("single_page_sessions"));
    let unengaged_sessions = scale_i64(row.get("unengaged_sessions"));
    let avg_engaged_ms: i64 = row.get("avg_engaged_ms");
    let dc_count = scale_i64(row.get("dc_count"));
    let zero_interaction_count = scale_i64(row.get("zero_int_count"));
    let fake_search_count = scale_i64(row.get("fake_search_count"));
    let search_pv = scale_i64(row.get("search_pv"));
    let conversions = scale_i64(row.get("conversions"));
    let revenue_cents = scale_i64(row.get("revenue_cents"));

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

    // Time-series buckets anchored to UTC (hourly for today/24h, daily for 7d/30d/90d — Round-2 Medium #13)
    let trunc_unit = if hourly { "hour" } else { "day" };
    let series_rows = sqlx::query(
        "SELECT
            date_trunc($4, e.received_at, 'UTC') AS bucket,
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
           AND e.received_at >= $2
           AND e.received_at <= $3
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
         GROUP BY bucket
         ORDER BY bucket ASC",
    )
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
    .fetch_all(&mut *tx)
    .await?;

    tx.commit().await?;

    let now = Utc::now();
    let series: Vec<AnalyticsSeriesPointDto> = series_rows
        .into_iter()
        .map(|r| {
            let bucket: DateTime<Utc> = r.get("bucket");
            let label = if hourly {
                bucket.format("%H:00").to_string()
            } else {
                bucket.format("%m-%d").to_string()
            };
            let partial = if hourly {
                now - bucket < Duration::hours(1)
            } else {
                bucket.date_naive() == now.date_naive()
            };
            AnalyticsSeriesPointDto {
                label,
                bucket_start: bucket,
                pv: scale_i64(r.get("pv")),
                clean_pv: scale_i64(r.get("clean_pv")),
                uv: scale_i64(r.get("uv")),
                sessions: scale_i64(r.get("sessions")),
                risk_pv: scale_i64(r.get("risk_pv")),
                partial,
            }
        })
        .collect();

    let (online_now, rt_pv_30m, rt_spark) = realtime_online_for_site(runtime, redis, site_id).await;

    Ok(AnalyticsOverviewResponse {
        site_id: site_id.to_string(),
        period: period.to_string(),
        sampled: sample_pct < 100,
        sample_rate_pct: (sample_pct < 100).then_some(sample_pct),
        uv,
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

    let (col_expr, kind_filter): (&'static str, &'static str) = match dim.as_str() {
        "source" | "sources" | "referrer" => (
            "COALESCE(NULLIF(e.referrer_host, ''), 'Direct')",
            "pageview",
        ),
        "page" | "pages" => ("e.path", "pageview"),
        "channel" | "channels" => ("e.channel_group", "pageview"),
        "country" | "countries" => ("COALESCE(NULLIF(e.country, ''), 'Unknown')", "pageview"),
        "region" | "regions" => ("COALESCE(NULLIF(e.region, ''), 'Unknown')", "pageview"),
        "city" | "cities" => ("COALESCE(NULLIF(e.city, ''), 'Unknown')", "pageview"),
        "device" | "devices" => ("e.device", "pageview"),
        "browser" | "browsers" => ("e.browser", "pageview"),
        "os" => ("e.os", "pageview"),
        "screen" | "screens" => ("COALESCE(NULLIF(e.screen_size, ''), 'Unknown')", "pageview"),
        "utm_campaign" | "campaign" | "campaigns" => {
            ("COALESCE(NULLIF(e.utm_campaign, ''), '(none)')", "pageview")
        }
        "utm_medium" | "medium" => ("COALESCE(NULLIF(e.utm_medium, ''), '(none)')", "pageview"),
        "ft_source" => ("COALESCE(NULLIF(e.ft_source, ''), 'Direct')", "pageview"),
        "event" | "events" => ("COALESCE(NULLIF(e.event_name, ''), '(unnamed)')", "event"),
        _ => {
            return Err(ApiError::bad_request(
                "invalid_dimension",
                "不支持的统计维度",
            ));
        }
    };

    let (period, start, end, _) = filter.period_window();
    let lim = limit.clamp(1, 50);
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let approx_rows: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(pv), 0)::bigint FROM analytics_rollup_daily
         WHERE site_id = $1 AND bucket_date >= ($2 AT TIME ZONE 'UTC')::date",
    )
    .bind(site_id)
    .bind(start)
    .fetch_one(&mut *tx)
    .await?;
    let sample_pct = consistent_hash_sample_pct(period, filter.has_cross_filters(), approx_rows);
    let scale = 100.0 / f64::from(sample_pct);

    let sql = format!(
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
         GROUP BY dim_key
         ORDER BY clean_pv DESC, pv DESC
         LIMIT $16"
    );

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
    let filter = AnalyticsFilter {
        period: period_raw.to_string(),
        ..Default::default()
    };
    let (period, start, end, _) = filter.period_window();

    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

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

    // Fetch distinct flag masks and aggregate in Rust (single index scan instead of 18 queries!)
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
         WHERE site_id = $1 AND bucket_hour >= $2 AND bucket_hour <= $3",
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
    current_mode: &str,
    consent_free: bool,
    shadow_until: Option<DateTime<Utc>>,
    timeout_ms: i32,
) -> ApiResult<AnalyticsAdguardResponse> {
    let start = Utc::now() - Duration::days(7);
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let row = sqlx::query(
        "SELECT
            COUNT(*)::bigint AS total_pv,
            COUNT(*) FILTER (WHERE COALESCE(o.bot_score, e.bot_score) >= 75)::bigint AS loose_blk,
            COUNT(*) FILTER (WHERE COALESCE(o.bot_score, e.bot_score) >= 55)::bigint AS balanced_blk,
            COUNT(*) FILTER (WHERE COALESCE(o.bot_score, e.bot_score) >= 35)::bigint AS strict_blk
         FROM analytics_events e
         LEFT JOIN analytics_verdict_overrides o
           ON o.site_id = e.site_id
          AND o.visitor_id = e.visitor_id
          AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
         WHERE e.site_id = $1 AND e.kind = 'pageview' AND e.received_at >= $2",
    )
    .bind(site_id)
    .bind(start)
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
    let filter = AnalyticsFilter {
        period: period_raw.to_string(),
        ..Default::default()
    };
    let (period, start, end, _) = filter.period_window();
    let bounded_steps: Vec<&AnalyticsFunnelStepInput> = steps.iter().take(10).collect();
    if bounded_steps.is_empty() {
        return Ok(AnalyticsFunnelEvaluateResponse {
            site_id: site_id.to_string(),
            period: period.to_string(),
            steps: Vec::new(),
        });
    }

    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let approx_rows: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(pv), 0)::bigint FROM analytics_rollup_daily
         WHERE site_id = $1 AND bucket_date >= ($2 AT TIME ZONE 'UTC')::date",
    )
    .bind(site_id)
    .bind(start)
    .fetch_one(&mut *tx)
    .await?;
    let sample_pct = consistent_hash_sample_pct(period, true, approx_rows);
    let scale = 100.0 / f64::from(sample_pct);
    let scale_i64 = |v: i64| -> i64 { ((v as f64) * scale).round() as i64 };

    // Single-query pure-SQL time-ordered funnel evaluation (`step_k.received_at >= step_{k-1}.first_at`)
    // returning aggregated metrics for ALL steps in ONE round trip (O(N) CTEs instead of N queries / O(N^2)),
    // with zero unbounded visitor lists in Rust memory (High #23).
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
    let mut cte_parts = Vec::with_capacity(step_count + 1);
    cte_parts.push(
        "base AS (
            SELECT e.visitor_id, e.received_at, e.kind, e.path, e.event_name,
                   e.engaged_ms, e.scroll_pct, e.rage_clicks, e.dead_clicks, e.js_errors
            FROM analytics_events e
            LEFT JOIN analytics_verdict_overrides o
              ON o.site_id = e.site_id
             AND o.visitor_id = e.visitor_id
             AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
            WHERE e.site_id = $1
              AND e.received_at >= $2
              AND e.received_at <= $3
              AND ($4::int >= 100 OR abs(hashtext(e.visitor_id)::bigint) % 100 < $4)
              AND COALESCE(o.verdict, e.verdict) = 'clean'
        )"
        .to_string(),
    );

    let mut select_parts = Vec::with_capacity(step_count);
    for k in 0..step_count {
        let p_bool = 5 + k * 2;
        let p_val = 6 + k * 2;
        let cond = format!(
            "((\x24{p_bool}::bool AND b.kind = 'event' AND b.event_name = \x24{p_val}) \
              OR (NOT \x24{p_bool}::bool AND b.kind IN ('pageview', 'leave') AND b.path = \x24{p_val}))"
        );
        if k == 0 {
            cte_parts.push(format!(
                "s0 AS (
                    SELECT b.visitor_id,
                           MIN(b.received_at) AS first_at,
                           MAX(b.engaged_ms)::bigint AS eng_ms,
                           MAX(b.scroll_pct)::int AS scroll_pct,
                           SUM(b.rage_clicks)::bigint AS rc,
                           SUM(b.dead_clicks)::bigint AS dc,
                           SUM(b.js_errors)::bigint AS je
                    FROM base b
                    WHERE {cond}
                    GROUP BY b.visitor_id
                )"
            ));
        } else {
            let prev_k = k - 1;
            cte_parts.push(format!(
                "s{k} AS (
                    SELECT b.visitor_id,
                           MIN(b.received_at) AS first_at,
                           MAX(b.engaged_ms)::bigint AS eng_ms,
                           MAX(b.scroll_pct)::int AS scroll_pct,
                           SUM(b.rage_clicks)::bigint AS rc,
                           SUM(b.dead_clicks)::bigint AS dc,
                           SUM(b.js_errors)::bigint AS je
                    FROM base b
                    JOIN s{prev_k} p ON p.visitor_id = b.visitor_id AND b.received_at >= p.first_at
                    WHERE {cond}
                    GROUP BY b.visitor_id
                )"
            ));
        }

        select_parts.push(format!(
            "SELECT
                {k}::int AS step_idx,
                COUNT(*)::bigint AS visitors,
                COALESCE(AVG(eng_ms), 0)::double precision AS avg_eng_ms,
                COALESCE(AVG(scroll_pct), 0)::double precision AS avg_scroll,
                COUNT(*) FILTER (WHERE rc > 0)::bigint AS rage_vids,
                COUNT(*) FILTER (WHERE dc > 0)::bigint AS dead_vids,
                COUNT(*) FILTER (WHERE je > 0)::bigint AS err_vids
             FROM s{k}"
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
    let filter = AnalyticsFilter {
        period: period_raw.to_string(),
        ..Default::default()
    };
    let (period, start, end, _) = filter.period_window();
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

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
           AND COALESCE(o.verdict, e.verdict) = 'clean'",
    )
    .bind(site_id)
    .bind(start)
    .bind(end)
    .fetch_one(&mut *tx)
    .await?;

    let rate = |val: f64, good: f64, poor: f64| -> String {
        if val <= good {
            "good".to_string()
        } else if val <= poor {
            "needs_improvement".to_string()
        } else {
            "poor".to_string()
        }
    };

    let lcp: f64 = row.get("lcp_p75");
    let inp: f64 = row.get("inp_p75");
    let cls: f64 = row.get("cls_p75");
    let fcp: f64 = row.get("fcp_p75");
    let ttfb: f64 = row.get("ttfb_p75");

    let metrics = vec![
        AnalyticsVitalMetricDto {
            name: "LCP".to_string(),
            p75: lcp,
            unit: "ms".to_string(),
            rating: rate(lcp, 2500.0, 4000.0),
            samples: row.get("lcp_n"),
        },
        AnalyticsVitalMetricDto {
            name: "INP".to_string(),
            p75: inp,
            unit: "ms".to_string(),
            rating: rate(inp, 200.0, 500.0),
            samples: row.get("inp_n"),
        },
        AnalyticsVitalMetricDto {
            name: "CLS".to_string(),
            p75: cls,
            unit: "".to_string(),
            rating: rate(cls, 0.1, 0.25),
            samples: row.get("cls_n"),
        },
        AnalyticsVitalMetricDto {
            name: "FCP".to_string(),
            p75: fcp,
            unit: "ms".to_string(),
            rating: rate(fcp, 1800.0, 3000.0),
            samples: row.get("fcp_n"),
        },
        AnalyticsVitalMetricDto {
            name: "TTFB".to_string(),
            p75: ttfb,
            unit: "ms".to_string(),
            rating: rate(ttfb, 800.0, 1800.0),
            samples: row.get("ttfb_n"),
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
           AND COALESCE(o.verdict, e.verdict) = 'clean' AND e.lcp_ms IS NOT NULL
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
            AnalyticsSlowPageDto {
                path: r.get("path"),
                samples: r.get("samples"),
                lcp_p75_ms: p75,
                rating: rate(p75, 2500.0, 4000.0),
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

fn verdict_severity_rank(verdict: &str) -> i16 {
    match verdict {
        "bot" => 4,
        "suspect" => 3,
        "crawler" => 2,
        _ => 1,
    }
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
    verdict_filter: Option<&str>,
    limit: i64,
) -> ApiResult<AnalyticsVisitorsResponse> {
    let since = Utc::now() - Duration::days(7);
    let lim = limit.clamp(1, 100);
    let vf = verdict_filter
        .map(str::trim)
        .filter(|s| matches!(*s, "clean" | "suspect" | "bot" | "crawler"));

    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    // Map verdicts by severity (`bot=4 > suspect=3 > crawler=2 > clean=1`) instead of lexicographical MAX (High #22).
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
                BIT_OR(e.bot_flags)::int AS flags_mask
            FROM analytics_events e
            LEFT JOIN analytics_verdict_overrides o
              ON o.site_id = e.site_id
             AND o.visitor_id = e.visitor_id
             AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
            WHERE e.site_id = $1 AND e.received_at >= $2
            GROUP BY e.visitor_id
         )
         SELECT * FROM agg
         WHERE ($3::text IS NULL OR verdict = $3)
         ORDER BY bot_score DESC, last_seen DESC
         LIMIT $4",
    )
    .bind(site_id)
    .bind(since)
    .bind(vf)
    .bind(lim)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let visitors = rows
        .into_iter()
        .map(|r| {
            let sub: Option<String> = r.get("ip_subnet_hash");
            let fp: Option<String> = r.get("fp_hash");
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
) -> ApiResult<AnalyticsVisitorDetailResponse> {
    let since = Utc::now() - Duration::days(30);
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '3000ms'")
        .execute(&mut *tx)
        .await?;

    let rows = sqlx::query(
        "SELECT
            e.received_at, e.kind, e.path, e.event_name, e.engaged_ms, e.scroll_pct,
            e.country, e.asn_label, e.browser, e.os, e.ip_subnet_hash, e.fp_hash,
            e.session_id, e.bot_flags,
            COALESCE(o.verdict, e.verdict) AS verdict,
            COALESCE(o.bot_score, e.bot_score) AS bot_score,
            CASE WHEN o.stage IS NOT NULL THEN 'batch' ELSE 'realtime' END AS stage
         FROM analytics_events e
         LEFT JOIN analytics_verdict_overrides o
           ON o.site_id = e.site_id
          AND o.visitor_id = e.visitor_id
          AND o.bucket_date = (e.received_at AT TIME ZONE 'UTC')::date
         WHERE e.site_id = $1 AND e.visitor_id = $2 AND e.received_at >= $3
         ORDER BY e.received_at DESC
         LIMIT 100",
    )
    .bind(site_id)
    .bind(visitor_id)
    .bind(since)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    if rows.is_empty() {
        return Err(ApiError::NotFound);
    }

    let first = &rows[0];
    let mut sessions = std::collections::HashSet::new();
    let mut max_score = 0i16;
    let mut max_verdict_rank = 1i16;
    let mut any_batch = false;
    let mut all_mask = 0i32;
    let mut sub: Option<String> = None;
    let mut fp: Option<String> = None;
    let mut timeline = Vec::with_capacity(rows.len());

    for r in &rows {
        let sid: String = r.get("session_id");
        sessions.insert(sid);
        let sc: i16 = r.get("bot_score");
        if sc > max_score {
            max_score = sc;
        }
        let m: i32 = r.get("bot_flags");
        all_mask |= m;
        if sub.is_none() {
            sub = r.get("ip_subnet_hash");
        }
        if fp.is_none() {
            fp = r.get("fp_hash");
        }
        let kind: String = r.get("kind");
        let path: String = r.get("path");
        let ev_name: Option<String> = r.get("event_name");
        let eng_ms: i32 = r.get("engaged_ms");
        let scr: i16 = r.get("scroll_pct");
        let v: String = r.get("verdict");
        let stage_str: String = r.get("stage");
        if stage_str == "batch" {
            any_batch = true;
        }
        let rank = verdict_severity_rank(&v);
        if rank > max_verdict_rank {
            max_verdict_rank = rank;
        }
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
        events: rows.len() as i64,
        sessions: sessions.len() as i64,
        last_seen: first.get("received_at"),
        country: first.get("country"),
        asn_label: first.get("asn_label"),
        user_agent_summary: format!("{browser} / {os}"),
        can_blocklist: sub.as_deref().is_some_and(|s| !s.is_empty()),
        ip_subnet_hash: sub,
        fp_hash: fp,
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

    let mut all_ws_domains: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut site_ids: Vec<String> = Vec::with_capacity(sites.len());
    for (sid, _, doms, _) in &sites {
        site_ids.push(sid.clone());
        for d in doms {
            let norm = crate::net_guard::normalize_host(d)
                .trim_start_matches("*.")
                .trim_start_matches("www.")
                .to_string();
            if !norm.is_empty() {
                all_ws_domains.insert(norm);
            }
        }
    }
    let dom_vec: Vec<String> = all_ws_domains.into_iter().collect();

    // Single batched query across all workspace sites with `analytics_verdict_overrides` & statement_timeout (High #24).
    let stat_rows: Vec<(String, i64, i64, i64)> = sqlx::query_as(
        "SELECT
            e.site_id,
            COUNT(*) FILTER (WHERE e.kind = 'pageview')::bigint AS pv,
            COUNT(*) FILTER (WHERE e.kind = 'pageview' AND COALESCE(o.verdict, e.verdict) = 'clean')::bigint AS clean_pv,
            COUNT(*) FILTER (
                WHERE e.kind = 'pageview'
                  AND COALESCE(o.verdict, e.verdict) = 'clean'
                  AND COALESCE(e.referrer_host, '') = ANY($4)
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
    .bind(&dom_vec)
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
        // Small dataset on 30d/90d with cross-filters MUST stay exact (100%), not hardcoded 50%
        assert_eq!(consistent_hash_sample_pct("30d", true, 5_000), 100);
        assert_eq!(consistent_hash_sample_pct("90d", true, 50_000), 100);
        // Unfiltered stays exact regardless of row count
        assert_eq!(consistent_hash_sample_pct("90d", false, 5_000_000), 100);
        // Large 90d filtered uses 50% above 100k, 20% above 250k
        assert_eq!(consistent_hash_sample_pct("90d", true, 150_000), 50);
        assert_eq!(consistent_hash_sample_pct("30d", true, 300_000), 20);
        assert_eq!(consistent_hash_sample_pct("90d", true, 300_000), 20);
    }

    #[test]
    fn funnel_evaluation_sql_builds_single_query_with_chained_ctes_and_union_all() {
        let sql = build_funnel_evaluation_sql(3);
        assert!(sql.starts_with("WITH base AS ("));
        assert!(sql.contains("s0 AS ("));
        assert!(sql.contains("s1 AS ("));
        assert!(
            sql.contains(
                "JOIN s0 p ON p.visitor_id = b.visitor_id AND b.received_at >= p.first_at"
            )
        );
        assert!(sql.contains("s2 AS ("));
        assert!(
            sql.contains(
                "JOIN s1 p ON p.visitor_id = b.visitor_id AND b.received_at >= p.first_at"
            )
        );
        assert!(sql.contains("0::int AS step_idx"));
        assert!(sql.contains("1::int AS step_idx"));
        assert!(sql.contains("2::int AS step_idx"));
        assert_eq!(sql.matches("UNION ALL").count(), 2);
        assert!(sql.ends_with("ORDER BY step_idx ASC"));
        // Verify parameter slots for 3 steps: ($5,$6), ($7,$8), ($9,$10)
        assert!(sql.contains("$5::bool"));
        assert!(sql.contains("$6)"));
        assert!(sql.contains("$9::bool"));
        assert!(sql.contains("$10)"));
    }
}
