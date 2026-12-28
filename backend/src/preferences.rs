use crate::error::{ApiError, ApiResult};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub const MAX_PREFERENCES_BYTES: usize = 16 * 1024;
pub const MAX_STORED_PREFERENCES_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct UserPreferences {
    pub data: Value,
    pub updated_at: Option<DateTime<Utc>>,
}

impl UserPreferences {
    fn new(data: Value, updated_at: Option<DateTime<Utc>>) -> Self {
        Self { data, updated_at }
    }
}

fn bad(c: &'static str, m: &'static str) -> ApiError {
    ApiError::bad_request(c, m)
}

pub fn parse_patch(body: &[u8]) -> ApiResult<Value> {
    if body.len() > MAX_PREFERENCES_BYTES {
        return Err(bad("preferences_too_large", "偏好设置不能超过 16KB"));
    }
    let p: Value = serde_json::from_slice(body)
        .map_err(|_| bad("invalid_preferences", "偏好设置必须是合法的 JSON"))?;
    if !p.is_object() {
        return Err(bad("invalid_preferences", "偏好设置必须是 JSON 对象"));
    }
    // Enforce strict boolean type for Zero-Peek DM export consent (#25).
    if let Some(priv_val) = p.get("privacy")
        && let Some(priv_obj) = priv_val.as_object()
        && let Some(consent_val) = priv_obj.get("export_dm_consent")
        && !consent_val.is_boolean()
    {
        return Err(bad(
            "invalid_preferences",
            "私聊迁出授权字段必须为布尔值（true/false）",
        ));
    }
    Ok(p)
}

pub fn deep_merge(current: &Value, patch: &Value) -> Value {
    match (current, patch) {
        (Value::Object(cur), Value::Object(pat)) => {
            let mut m = cur.clone();
            for (k, v) in pat {
                let next = m.get(k).map_or_else(|| v.clone(), |ex| deep_merge(ex, v));
                m.insert(k.clone(), next);
            }
            Value::Object(m)
        }
        _ => patch.clone(),
    }
}

fn split_legacy_custom_status(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    let first = trimmed.chars().next()?;
    let is_emoji_token = |s: &str| {
        let cnt = s.chars().count();
        cnt > 0
            && cnt <= 16
            && !s
                .chars()
                .any(|c| c.is_alphabetic() || c.is_numeric() || c.is_ascii_punctuation())
    };
    if !first.is_alphabetic() && !first.is_numeric() && !first.is_ascii_punctuation() {
        if let Some(idx) = trimmed.find(char::is_whitespace) {
            let lead = trimmed[..idx].trim();
            if is_emoji_token(lead) {
                return Some((lead.to_string(), trimmed[idx..].trim().to_string()));
            }
        } else if is_emoji_token(trimmed) {
            return Some((trimmed.to_string(), String::new()));
        }
    }
    Some((String::new(), trimmed.to_string()))
}

fn legacy_custom_status_from_status(status: &Value) -> String {
    let Some(obj) = status.as_object() else {
        return String::new();
    };
    let em = obj
        .get("emoji")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let tx = obj
        .get("text")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    match (em.is_empty(), tx.is_empty()) {
        (true, true) => String::new(),
        (false, true) => em.to_string(),
        (true, false) => tx.to_string(),
        (false, false) => format!("{em} {tx}"),
    }
}

/// Idempotently merges `emoji_memory` across concurrent devices by taking
/// `max(count)` (capped at 10,000) and `max(last_used_ms)` per emoji (top 32),
/// while letting the incoming patch update `skin_tone`.
fn merge_emoji_memory_objects(
    cur: Option<&serde_json::Map<String, Value>>,
    pat: &serde_json::Map<String, Value>,
) -> Value {
    let mut by_emoji: std::collections::BTreeMap<String, (u64, i64)> =
        std::collections::BTreeMap::new();
    let mut ingest = |obj: &serde_json::Map<String, Value>| {
        let Some(arr) = obj.get("items").and_then(Value::as_array) else {
            return;
        };
        for item in arr {
            let Some(m) = item.as_object() else { continue };
            let Some(em) = m
                .get("emoji")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 64)
            else {
                continue;
            };
            let count = m
                .get("count")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                .min(10_000);
            if count == 0 {
                continue;
            }
            let last_used_ms = m.get("last_used_ms").and_then(Value::as_i64).unwrap_or(0);
            by_emoji
                .entry(em.to_string())
                .and_modify(|(c, ts)| {
                    *c = (*c).max(count).min(10_000);
                    *ts = (*ts).max(last_used_ms);
                })
                .or_insert((count, last_used_ms));
        }
    };
    if let Some(c) = cur {
        ingest(c);
    }
    ingest(pat);

    let mut ranked: Vec<(String, u64, i64)> = by_emoji
        .into_iter()
        .map(|(e, (c, ts))| (e, c, ts))
        .collect();
    let max_last_used_ms = ranked.iter().map(|(_, _, ts)| *ts).max().unwrap_or(0);
    let ref_now_ms = Utc::now().timestamp_millis().max(max_last_used_ms);
    let frecency = |count: u64, last_used_ms: i64| -> f64 {
        let age_days = (ref_now_ms.saturating_sub(last_used_ms).max(0) as f64) / 86_400_000.0;
        ((count as f64) + 1.0).ln() / (1.0 + age_days / 7.0)
    };
    ranked.sort_by(|a, b| {
        frecency(b.1, b.2)
            .total_cmp(&frecency(a.1, a.2))
            .then_with(|| b.2.cmp(&a.2))
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.0.cmp(&b.0))
    });
    ranked.truncate(32);

    fn read_skin_tone(obj: &serde_json::Map<String, Value>) -> Option<&str> {
        obj.get("skin_tone")
            .and_then(Value::as_str)
            .filter(|s| s.len() <= 16)
    }
    fn read_skin_tone_ts(obj: &serde_json::Map<String, Value>) -> i64 {
        obj.get("skin_tone_updated_ms")
            .and_then(Value::as_i64)
            .unwrap_or(0)
            .max(0)
    }
    let cur_tone = cur.and_then(read_skin_tone);
    let cur_tone_ts = cur.map_or(0, read_skin_tone_ts);
    let pat_tone = read_skin_tone(pat);
    let pat_tone_ts = read_skin_tone_ts(pat);
    let (skin_tone, skin_tone_updated_ms) = match pat_tone {
        Some(p_tone) if pat_tone_ts >= cur_tone_ts => (p_tone, pat_tone_ts),
        _ => (cur_tone.unwrap_or(""), cur_tone_ts),
    };

    let items: Vec<Value> = ranked
        .into_iter()
        .map(|(emoji, count, last_used_ms)| {
            json!({
                "emoji": emoji,
                "count": count,
                "last_used_ms": last_used_ms,
            })
        })
        .collect();
    let mut out = serde_json::Map::new();
    out.insert("v".to_string(), json!(1));
    out.insert("skin_tone".to_string(), json!(skin_tone));
    if skin_tone_updated_ms > 0 {
        out.insert(
            "skin_tone_updated_ms".to_string(),
            json!(skin_tone_updated_ms),
        );
    }
    out.insert("items".to_string(), Value::Array(items));
    Value::Object(out)
}

/// Top-level preferences PATCH merge that keeps structured `status` and legacy
/// `custom_status` synchronized across alternating legacy and modern clients.
pub fn merge_preferences(current: &Value, patch: &Value) -> Value {
    let mut merged = deep_merge(current, patch);
    let (Some(pat), Some(out)) = (patch.as_object(), merged.as_object_mut()) else {
        return merged;
    };
    let has_status = pat.contains_key("status");
    let has_custom = pat.contains_key("custom_status");
    if has_status {
        // Treat `status` as an atomic composite value so clearing `expires_at`
        // or replacing status never inherits stale keys from `current["status"]`.
        let raw_status = pat["status"].clone();
        out.insert("status".to_string(), raw_status.clone());
        out.insert(
            "custom_status".to_string(),
            Value::String(legacy_custom_status_from_status(&raw_status)),
        );
    } else if has_custom {
        // Legacy client patched only `custom_status`: keep structured `status`
        // synchronized so newer clients read the updated status instead of a
        // stale `status: null` and never clobber it on subsequent prefs writes.
        let raw = pat["custom_status"].as_str().unwrap_or_default();
        match split_legacy_custom_status(raw) {
            Some((emoji, text)) => {
                let normalized = match (emoji.is_empty(), text.is_empty()) {
                    (false, false) => format!("{emoji} {text}"),
                    (false, true) => emoji.clone(),
                    _ => text.clone(),
                };
                out.insert(
                    "custom_status".to_string(),
                    Value::String(normalized.clone()),
                );
                // If an older client re-sent the exact same `custom_status` while
                // saving an unrelated preference (e.g. theme), keep an existing
                // structured `status` intact so its `expires_at` is not stripped.
                let unchanged_structured = current
                    .get("status")
                    .filter(|v| v.is_object())
                    .is_some_and(|st| legacy_custom_status_from_status(st) == normalized);
                if !unchanged_structured {
                    out.insert(
                        "status".to_string(),
                        json!({ "emoji": emoji, "text": text, "expires_at": Value::Null }),
                    );
                }
            }
            None => {
                out.insert("custom_status".to_string(), Value::String(String::new()));
                out.insert("status".to_string(), Value::Null);
            }
        }
    }
    // Keep legacy `locale` ("en" / "zh-CN") and modern `locale_mode` ("system" / "manual")
    // synchronized across alternating legacy and modern clients.
    let has_locale = pat.contains_key("locale");
    let has_locale_mode = pat.contains_key("locale_mode");
    if has_locale && !has_locale_mode {
        let next_locale = pat["locale"].as_str().map(str::trim).unwrap_or("");
        let prev_locale = current
            .get("locale")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !next_locale.is_empty()
            && !next_locale.eq_ignore_ascii_case("system")
            && !next_locale.eq_ignore_ascii_case("auto")
            && next_locale != prev_locale
        {
            out.insert(
                "locale_mode".to_string(),
                Value::String("manual".to_string()),
            );
        }
    }
    if let Some(pat_emoji) = pat.get("emoji_memory").and_then(Value::as_object) {
        let cur_emoji = current.get("emoji_memory").and_then(Value::as_object);
        out.insert(
            "emoji_memory".to_string(),
            merge_emoji_memory_objects(cur_emoji, pat_emoji),
        );
    }
    merged
}

pub async fn get(pool: &PgPool, uid: Uuid) -> ApiResult<UserPreferences> {
    let row = sqlx::query("SELECT data, updated_at FROM user_preferences WHERE user_id = $1")
        .bind(uid)
        .fetch_optional(pool)
        .await?;
    Ok(row.map_or_else(
        || UserPreferences::new(json!({}), None),
        |r| UserPreferences::new(r.get("data"), Some(r.get("updated_at"))),
    ))
}

pub fn show_online_status(data: &Value) -> bool {
    match data
        .get("privacy")
        .and_then(|p| p.as_object()?.get("show_online_status"))
    {
        Some(Value::Bool(v)) => *v,
        Some(Value::String(v)) if v.eq_ignore_ascii_case("false") => false,
        _ => true,
    }
}

/// Zero-Peek opt-in flag: defaults to `false` so member DMs and private channels
/// are strictly excluded from workspace migration exports unless explicitly set to JSON boolean `true` (#25).
pub fn export_dm_consent(data: &Value) -> bool {
    matches!(
        data.get("privacy")
            .and_then(|p| p.as_object()?.get("export_dm_consent")),
        Some(Value::Bool(true))
    )
}

pub async fn patch(pool: &PgPool, uid: Uuid, p: &Value) -> ApiResult<UserPreferences> {
    patch_returning_previous(pool, uid, p)
        .await
        .map(|(_, prefs)| prefs)
}

pub async fn patch_returning_previous(
    pool: &PgPool,
    uid: Uuid,
    p: &Value,
) -> ApiResult<(Value, UserPreferences)> {
    let mut tx = pool.begin().await?;
    let ins = "INSERT INTO user_preferences (user_id, data) VALUES ($1, '{}'::jsonb) ON CONFLICT (user_id) DO NOTHING";
    sqlx::query(ins).bind(uid).execute(&mut *tx).await?;
    let cur: Value =
        sqlx::query_scalar("SELECT data FROM user_preferences WHERE user_id = $1 FOR UPDATE")
            .bind(uid)
            .fetch_one(&mut *tx)
            .await?;
    let merged = merge_preferences(&cur, p);
    if serde_json::to_vec(&merged).map_or(usize::MAX, |b| b.len()) > MAX_STORED_PREFERENCES_BYTES {
        return Err(bad("preferences_too_large", "偏好设置总大小不能超过 64KB"));
    }
    let upd = "UPDATE user_preferences SET data = $2, updated_at = now() WHERE user_id = $1 RETURNING data, updated_at";
    let row = sqlx::query(upd)
        .bind(uid)
        .bind(&merged)
        .fetch_one(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((
        cur,
        UserPreferences::new(row.get("data"), Some(row.get("updated_at"))),
    ))
}

pub fn response(p: UserPreferences) -> Value {
    json!({ "data": p.data, "updated_at": p.updated_at.map(|dt| dt.to_rfc3339()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_merge_keeps_untouched_keys() {
        let current = json!({
            "notify_level": "mentions",
            "dnd": { "enabled": false, "start": "18:00" },
            "tags": ["a"]
        });
        let patch = json!({
            "dnd": { "enabled": true },
            "tags": ["b", "c"],
            "future_key": 1
        });
        let merged = deep_merge(&current, &patch);
        assert_eq!(
            merged,
            json!({
                "notify_level": "mentions",
                "dnd": { "enabled": true, "start": "18:00" },
                "tags": ["b", "c"],
                "future_key": 1
            })
        );
    }

    #[test]
    fn parse_patch_rejects_non_objects_and_oversize() {
        assert_eq!(
            parse_patch(br#"{"notify_level":"all"}"#).unwrap(),
            json!({ "notify_level": "all" })
        );
        assert_eq!(
            parse_patch(br#"[]"#).unwrap_err().code(),
            "invalid_preferences"
        );
        assert_eq!(
            parse_patch(br#"not json"#).unwrap_err().code(),
            "invalid_preferences"
        );
        let too_large = vec![b'a'; MAX_PREFERENCES_BYTES + 1];
        assert_eq!(
            parse_patch(&too_large).unwrap_err().code(),
            "preferences_too_large"
        );
    }

    #[test]
    fn show_online_status_handles_missing_boolean_string_and_non_object_privacy() {
        assert!(show_online_status(&json!({})));
        assert!(show_online_status(&json!({ "privacy": "invalid" })));
        assert!(show_online_status(
            &json!({ "privacy": { "show_online_status": true } })
        ));
        assert!(!show_online_status(
            &json!({ "privacy": { "show_online_status": false, "show_typing_indicator": "broken" } })
        ));
        assert!(!show_online_status(
            &json!({ "privacy": { "show_online_status": "FALSE" } })
        ));
    }

    #[test]
    fn merge_preferences_syncs_status_and_custom_status_across_alternating_clients() {
        // 1. Modern client clears status -> stores `status: null` and `custom_status: ""`
        let cleared = merge_preferences(
            &json!({
                "theme": "light",
                "status": { "emoji": "🎧", "text": "Focus", "expires_at": "2026-12-20T15:00:00Z" },
                "custom_status": "🎧 Focus"
            }),
            &json!({ "status": null, "custom_status": "" }),
        );
        assert_eq!(cleared["status"], Value::Null);
        assert_eq!(cleared["custom_status"], json!(""));

        // 2. Legacy NSH client sets status via `custom_status` only -> MUST populate structured `status`
        //    so modern clients do NOT see stale `status: null` and later wipe `custom_status`!
        let legacy_set = merge_preferences(&cleared, &json!({ "custom_status": "🎯 专注中" }));
        assert_eq!(legacy_set["custom_status"], json!("🎯 专注中"));
        assert_eq!(
            legacy_set["status"],
            json!({ "emoji": "🎯", "text": "专注中", "expires_at": null })
        );

        // 3. Modern client subsequently patches unrelated preference (theme) -> preserves both fields
        let theme_change = merge_preferences(&legacy_set, &json!({ "theme": "dark" }));
        assert_eq!(theme_change["theme"], json!("dark"));
        assert_eq!(theme_change["custom_status"], json!("🎯 专注中"));
        assert_eq!(
            theme_change["status"],
            json!({ "emoji": "🎯", "text": "专注中", "expires_at": null })
        );

        // 4. Modern / Flutter client sets timed status via `status` only -> derives `custom_status`
        let timed = merge_preferences(
            &theme_change,
            &json!({
                "status": {
                    "emoji": "🎧",
                    "text": "Deep work",
                    "expires_at": "2026-12-20T18:00:00Z"
                }
            }),
        );
        assert_eq!(timed["custom_status"], json!("🎧 Deep work"));
        assert_eq!(timed["status"]["expires_at"], json!("2026-12-20T18:00:00Z"));

        // 5. Legacy client changes theme while echoing the unchanged `custom_status` -> keeps `expires_at`
        let legacy_theme = merge_preferences(
            &timed,
            &json!({ "theme": "light", "custom_status": "🎧 Deep work" }),
        );
        assert_eq!(legacy_theme["theme"], json!("light"));
        assert_eq!(legacy_theme["custom_status"], json!("🎧 Deep work"));
        assert_eq!(
            legacy_theme["status"]["expires_at"],
            json!("2026-12-20T18:00:00Z")
        );

        // 6. Modern client replaces timed status with untimed object (no `expires_at` key) ->
        //    atomic replacement must NOT inherit stale `expires_at`!
        let untimed = merge_preferences(
            &legacy_theme,
            &json!({ "status": { "emoji": "🌴", "text": "PTO" } }),
        );
        assert_eq!(untimed["custom_status"], json!("🌴 PTO"));
        assert_eq!(untimed["status"], json!({ "emoji": "🌴", "text": "PTO" }));
        assert!(untimed["status"].get("expires_at").is_none());

        // 7. Legacy client clears status via empty `custom_status` -> clears structured `status` to null
        let legacy_cleared = merge_preferences(&untimed, &json!({ "custom_status": "   " }));
        assert_eq!(legacy_cleared["custom_status"], json!(""));
        assert_eq!(legacy_cleared["status"], Value::Null);

        // 8. Text-only and emoji-only legacy statuses sync accurately
        let text_only =
            merge_preferences(&legacy_cleared, &json!({ "custom_status": "In a meeting" }));
        assert_eq!(text_only["custom_status"], json!("In a meeting"));
        assert_eq!(
            text_only["status"],
            json!({ "emoji": "", "text": "In a meeting", "expires_at": null })
        );
        let emoji_only = merge_preferences(&text_only, &json!({ "custom_status": "☕" }));
        assert_eq!(emoji_only["custom_status"], json!("☕"));
        assert_eq!(
            emoji_only["status"],
            json!({ "emoji": "☕", "text": "", "expires_at": null })
        );

        // 9. Flutter client clears via `status: null` only -> clears legacy `custom_status` too
        let flutter_cleared = merge_preferences(&emoji_only, &json!({ "status": null }));
        assert_eq!(flutter_cleared["status"], Value::Null);
        assert_eq!(flutter_cleared["custom_status"], json!(""));
    }

    #[test]
    fn merge_preferences_keeps_locale_and_locale_mode_compatible_with_legacy_clients() {
        // 1. Modern client sets Follow System on an English OS -> writes `locale: "en"` + `locale_mode: "system"`
        let follow_sys = merge_preferences(
            &json!({}),
            &json!({ "locale": "en", "locale_mode": "system", "theme": "dark" }),
        );
        assert_eq!(follow_sys["locale"], json!("en"));
        assert_eq!(follow_sys["locale_mode"], json!("system"));

        // 2. Legacy client updates unrelated preference while echoing unchanged `locale: "en"` -> keeps `locale_mode: "system"`
        let legacy_echo =
            merge_preferences(&follow_sys, &json!({ "locale": "en", "theme": "light" }));
        assert_eq!(legacy_echo["locale"], json!("en"));
        assert_eq!(legacy_echo["locale_mode"], json!("system"));

        // 3. Legacy client explicitly changes `locale` from `"en"` to `"zh-CN"` -> switches `locale_mode` to `"manual"`
        let legacy_switch = merge_preferences(
            &legacy_echo,
            &json!({ "locale": "zh-CN", "theme": "light" }),
        );
        assert_eq!(legacy_switch["locale"], json!("zh-CN"));
        assert_eq!(legacy_switch["locale_mode"], json!("manual"));

        // 4. Modern client re-enables Follow System
        let re_enabled = merge_preferences(
            &legacy_switch,
            &json!({ "locale": "zh-CN", "locale_mode": "system" }),
        );
        assert_eq!(re_enabled["locale"], json!("zh-CN"));
        assert_eq!(re_enabled["locale_mode"], json!("system"));
    }

    #[test]
    fn merge_preferences_merges_emoji_memory_idempotently_across_devices() {
        let dev_a = merge_preferences(
            &json!({}),
            &json!({
                "emoji_memory": {
                    "v": 1,
                    "skin_tone": "\u{1F3FD}",
                    "items": [
                        { "emoji": "👌", "count": 25, "last_used_ms": 2000 },
                        { "emoji": "🥱", "count": 1, "last_used_ms": 1000 }
                    ]
                }
            }),
        );
        // Device B sends only 👌 (count 4, newer timestamp) and 🚀 (count 2).
        // Server must keep 🥱 from Device A, take max(25, 4) = 25 & max(2000, 3000) = 3000 for 👌,
        // and include 🚀 without dropping any prior items.
        let merged = merge_preferences(
            &dev_a,
            &json!({
                "emoji_memory": {
                    "v": 1,
                    "items": [
                        { "emoji": "👌", "count": 4, "last_used_ms": 3000 },
                        { "emoji": "🚀", "count": 2, "last_used_ms": 2500 }
                    ]
                }
            }),
        );
        let em = merged["emoji_memory"]
            .as_object()
            .expect("emoji_memory object");
        assert_eq!(em["skin_tone"], json!("\u{1F3FD}"));
        let items = em["items"].as_array().expect("items array");
        assert_eq!(items.len(), 3);
        assert_eq!(
            items[0],
            json!({ "emoji": "👌", "count": 25, "last_used_ms": 3000 })
        );
        assert_eq!(
            items[1],
            json!({ "emoji": "🚀", "count": 2, "last_used_ms": 2500 })
        );
        assert_eq!(
            items[2],
            json!({ "emoji": "🥱", "count": 1, "last_used_ms": 1000 })
        );
    }

    #[test]
    fn merge_emoji_memory_truncates_by_frecency_not_pure_recency() {
        let now_ms = Utc::now().timestamp_millis();
        // Favorite emoji used 500 times 1 day ago should beat 32 one-off emojis used 1 minute ago.
        let favorite = json!({
            "emoji": "🔥",
            "count": 500,
            "last_used_ms": now_ms - 86_400_000,
        });
        let mut cur_items = vec![favorite];
        for i in 0..32 {
            cur_items.push(json!({
                "emoji": format!("e{i:02}"),
                "count": 1,
                "last_used_ms": now_ms - 60_000 + i,
            }));
        }
        let merged = merge_preferences(
            &json!({ "emoji_memory": { "v": 1, "items": cur_items } }),
            &json!({ "emoji_memory": { "v": 1, "items": [] } }),
        );
        let items = merged["emoji_memory"]["items"]
            .as_array()
            .expect("items array");
        assert_eq!(items.len(), 32);
        assert_eq!(
            items[0]["emoji"],
            json!("🔥"),
            "high-frequency emoji must outrank one-off recent emojis under frecency truncation"
        );
    }

    #[test]
    fn merge_emoji_memory_reconciles_skin_tone_reset_via_updated_ms() {
        // Device A sets medium skin tone at t=1000.
        let dev_a = merge_preferences(
            &json!({}),
            &json!({
                "emoji_memory": {
                    "v": 1,
                    "skin_tone": "\u{1F3FD}",
                    "skin_tone_updated_ms": 1000,
                    "items": []
                }
            }),
        );
        assert_eq!(dev_a["emoji_memory"]["skin_tone"], json!("\u{1F3FD}"));
        assert_eq!(dev_a["emoji_memory"]["skin_tone_updated_ms"], json!(1000));

        // Device B resets skin tone to default "" at newer timestamp t=2000.
        let reset = merge_preferences(
            &dev_a,
            &json!({
                "emoji_memory": {
                    "v": 1,
                    "skin_tone": "",
                    "skin_tone_updated_ms": 2000,
                    "items": []
                }
            }),
        );
        assert_eq!(reset["emoji_memory"]["skin_tone"], json!(""));
        assert_eq!(reset["emoji_memory"]["skin_tone_updated_ms"], json!(2000));

        // Stale Device A syncs old skin_tone at t=1000 -> must NOT resurrect old skin tone.
        let stale = merge_preferences(
            &reset,
            &json!({
                "emoji_memory": {
                    "v": 1,
                    "skin_tone": "\u{1F3FD}",
                    "skin_tone_updated_ms": 1000,
                    "items": []
                }
            }),
        );
        assert_eq!(stale["emoji_memory"]["skin_tone"], json!(""));
        assert_eq!(stale["emoji_memory"]["skin_tone_updated_ms"], json!(2000));

        // Equal timestamp tie -> incoming patch wins.
        let tie = merge_preferences(
            &stale,
            &json!({
                "emoji_memory": {
                    "v": 1,
                    "skin_tone": "\u{1F3FE}",
                    "skin_tone_updated_ms": 2000,
                    "items": []
                }
            }),
        );
        assert_eq!(tie["emoji_memory"]["skin_tone"], json!("\u{1F3FE}"));
        assert_eq!(tie["emoji_memory"]["skin_tone_updated_ms"], json!(2000));
    }
}
