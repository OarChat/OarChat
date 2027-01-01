use crate::dynamic_config::{ConfigCrypto, PlansDomainConfig};
use crate::error::{ApiError, ApiResult};
use crate::models::{CreatedWebhookDto, IntegrationTemplateDto, WebhookDto, normalize_body_full};
use chrono::Utc;
use hmac::{Hmac, Mac};
use http::HeaderMap;
use rand::Rng;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
pub const MAX_WEBHOOK_JSON_DEPTH: usize = 32;

/// Rejects deeply nested JSON payloads in O(n) time and O(1) stack space before
/// invoking `serde_json::from_slice`, preventing recursive stack-overflow DoS.
pub fn parse_webhook_json_bounded(body: &[u8]) -> ApiResult<Value> {
    if body.is_empty() {
        return Err(bad_err(
            "invalid_webhook_payload",
            "Webhook 请求体不能为空，且必须是合法 JSON 对象",
        ));
    }
    let mut depth: usize = 0;
    let mut in_string = false;
    let mut escaped = false;
    for &b in body {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > MAX_WEBHOOK_JSON_DEPTH {
                    return Err(bad_err(
                        "webhook_payload_too_deep",
                        "Webhook JSON 嵌套层级超过安全上限",
                    ));
                }
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    let parsed: Value = serde_json::from_slice(body).map_err(|_| {
        bad_err(
            "invalid_webhook_payload",
            "Webhook 请求体不是合法的 JSON 格式",
        )
    })?;
    if !parsed.is_object() {
        return Err(bad_err(
            "invalid_webhook_payload",
            "Webhook 请求体必须是 JSON 对象",
        ));
    }
    Ok(parsed)
}

macro_rules! qb { ($q:expr $(, $b:expr)*) => { $q$(.bind($b))* }; }
macro_rules! qx { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.execute($e).await }; }
macro_rules! qo { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.fetch_optional($e).await }; }
macro_rules! qsa { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_as($s)$(.bind($b))*.fetch_optional($e).await }; }
macro_rules! qs1 { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_scalar($s)$(.bind($b))*.fetch_one($e).await }; }
macro_rules! qso { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_scalar($s)$(.bind($b))*.fetch_optional($e).await }; }
macro_rules! err_if { ($($c:expr => $e:expr);+ $(;)?) => { $(if $c { return Err($e); })+ }; }
macro_rules! from_row { ($r:expr, $t:ident { $($f:ident : $i:literal),+ $(,)? }) => { $t { $($f: $r.get($i)),+ } }; }
macro_rules! fns {
    ($($v:vis fn $n:ident($($a:ident : $t:ty),* $(,)?) $(-> $r:ty)? => $b:expr;)+) => {
        $($v fn $n($($a: $t),*) $(-> $r)? { $b })+
    };
}
macro_rules! afns {
    ($($v:vis async fn $n:ident($($a:ident : $t:ty),* $(,)?) -> $r:ty => $b:expr;)+) => {
        $($v async fn $n($($a: $t),*) -> $r { $b })+
    };
}

pub struct ResolvedWebhook {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub channel_id: Uuid,
    pub created_by: Uuid,
    pub name: String,
    pub provider: String,
    pub signing_secret_enc: Option<Vec<u8>>,
    pub signing_secret_hash: Option<String>,
}

pub fn normalize_webhook_provider(raw: Option<&str>) -> ApiResult<&'static str> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("generic") => Ok("generic"),
        Some(p) => match p.to_ascii_lowercase().as_str() {
            "generic" => Ok("generic"),
            "github" => Ok("github"),
            "gitlab" => Ok("gitlab"),
            "linear" => Ok("linear"),
            "sentry" => Ok("sentry"),
            _ => Err(bad_err(
                "invalid_webhook_provider",
                "不支持的集成来源，仅支持 generic / github / gitlab / linear / sentry",
            )),
        },
    }
}

pub fn official_integration_templates(entitled: bool) -> Vec<IntegrationTemplateDto> {
    vec![
        IntegrationTemplateDto {
            provider: "github".into(),
            name: "GitHub".into(),
            description: "Receive structured cards for push, pull requests, issues, and releases with optional HMAC-SHA256 verification.".into(),
            supports_signing_secret: true,
            signature_header: "X-Hub-Signature-256".into(),
            events: vec!["push".into(), "pull_request".into(), "issues".into(), "release".into()],
            entitled,
        },
        IntegrationTemplateDto {
            provider: "gitlab".into(),
            name: "GitLab".into(),
            description: "Receive structured cards for Push, Merge Request, Issue, and Pipeline hooks with X-Gitlab-Token verification.".into(),
            supports_signing_secret: true,
            signature_header: "X-Gitlab-Token".into(),
            events: vec!["Push Hook".into(), "Merge Request Hook".into(), "Issue Hook".into(), "Pipeline Hook".into()],
            entitled,
        },
        IntegrationTemplateDto {
            provider: "linear".into(),
            name: "Linear".into(),
            description: "Sync Linear issue lifecycle transitions and comments into channels with Linear-Signature verification.".into(),
            supports_signing_secret: true,
            signature_header: "Linear-Signature".into(),
            events: vec!["Issue".into(), "Comment".into()],
            entitled,
        },
        IntegrationTemplateDto {
            provider: "sentry".into(),
            name: "Sentry".into(),
            description: "Route Sentry error alerts and issue triggers into incident channels with level, project, and deep link.".into(),
            supports_signing_secret: true,
            signature_header: "Sentry-Hook-Signature".into(),
            events: vec!["issue".into(), "event_alert".into()],
            entitled,
        },
    ]
}

fn bad_err(c: &'static str, m: impl Into<String>) -> ApiError {
    ApiError::bad_request(c, m)
}

fn jarr<'a>(obj: &'a Map<String, Value>, k: &str, n: usize) -> impl Iterator<Item = &'a Value> {
    obj.get(k)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(n)
}

fns! {
    pub fn token_hash(token: &str) -> String => format!("{:x}", Sha256::digest(token.trim().as_bytes()));
    pub fn normalize_slack_webhook_payload(payload: &Value, default_name: &str) -> ApiResult<Value> => normalize_slack_webhook_payload_with_flags(payload, default_name, true);
    fn field_val(l: &str, v: &str) -> Value => json!({ "label": trunc(l, 80), "value": trunc(v, 300) });
}

afns! {
    pub async fn create_webhook(p: &PgPool, ws: Uuid, ch: Uuid, actor: Uuid, name: &str, base_url: &str) -> ApiResult<CreatedWebhookDto> => create_webhook_with_plans(p, ws, ch, actor, name, base_url, &PlansDomainConfig::default()).await;
    pub async fn get_webhook_channel(p: &PgPool, id: Uuid) -> ApiResult<(Uuid, Uuid)> => qsa!(p, "SELECT workspace_id, channel_id FROM incoming_webhooks WHERE id = $1 AND revoked_at IS NULL", id)?.ok_or(ApiError::NotFound);
    pub async fn revoke_webhook(p: &PgPool, id: Uuid) -> ApiResult<()> => (qx!(p, "UPDATE incoming_webhooks SET revoked_at = COALESCE(revoked_at, now()) WHERE id = $1 AND revoked_at IS NULL", id)?.rows_affected() > 0).then_some(()).ok_or(ApiError::NotFound);
    pub async fn touch_last_used(p: &PgPool, id: Uuid) -> ApiResult<()> => qx!(p, "UPDATE incoming_webhooks SET last_used_at = now() WHERE id = $1 AND revoked_at IS NULL", id).map(|_| ()).map_err(Into::into);
    pub async fn list_webhooks(p: &PgPool, ch: Uuid) -> ApiResult<Vec<WebhookDto>> => Ok(sqlx::query("SELECT id, channel_id, name, token_prefix, created_at, last_used_at, provider, (signing_secret_enc IS NOT NULL OR signing_secret_hash IS NOT NULL) AS has_secret FROM incoming_webhooks WHERE channel_id = $1 AND revoked_at IS NULL ORDER BY created_at DESC").bind(ch).fetch_all(p).await?.into_iter().map(|r| {
        let prov: String = r.get(6);
        WebhookDto {
            id: r.get(0),
            channel_id: r.get(1),
            name: r.get(2),
            token_prefix: r.get(3),
            created_at: r.get(4),
            last_used_at: r.get(5),
            provider: (prov != "generic").then_some(prov),
            has_signing_secret: r.get(7),
        }
    }).collect());
}

pub async fn create_webhook_with_plans(
    p: &PgPool,
    ws: Uuid,
    ch: Uuid,
    actor: Uuid,
    name: &str,
    base_url: &str,
    plans: &PlansDomainConfig,
) -> ApiResult<CreatedWebhookDto> {
    create_webhook_with_options(
        p, ws, ch, actor, name, None, None, None, base_url, plans, false, None,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn create_webhook_with_options(
    p: &PgPool,
    ws: Uuid,
    ch: Uuid,
    actor: Uuid,
    name: &str,
    provider_raw: Option<&str>,
    signing_secret: Option<&str>,
    crypto: Option<&ConfigCrypto>,
    base_url: &str,
    plans: &PlansDomainConfig,
    billing_enabled: bool,
    instance_id: Option<&str>,
) -> ApiResult<CreatedWebhookDto> {
    let trimmed = name.trim();
    err_if!(trimmed.is_empty() || trimmed.chars().count() > 60 => bad_err("webhook_name_length", "Webhook 名称需在 1–60 个字符之间"));
    let provider = normalize_webhook_provider(provider_raw)?;
    let self_hosted_unrestricted = plans.is_self_hosted_unrestricted(billing_enabled);
    if provider != "generic" && !self_hosted_unrestricted {
        let allowed = if billing_enabled {
            crate::billing::workspace_entitlements(p, ws)
                .await?
                .managed_integrations
        } else {
            crate::ee::effective_workspace_capabilities(p, ws, instance_id, None)
                .await?
                .official_integrations
        };
        if !allowed {
            return Err(ApiError::forbidden(
                "integration_plan_required",
                "官方一键集成模板（GitHub / GitLab / Linear / Sentry）需要 Cloud Team 或更高方案",
            ));
        }
    }
    let mut effective_plans = plans.clone();
    effective_plans.self_hosted_unrestricted = self_hosted_unrestricted;
    let clean_secret = signing_secret.map(str::trim).filter(|s| !s.is_empty());
    if let Some(sec) = clean_secret {
        err_if!(sec.len() > 256 => bad_err("webhook_secret_too_long", "Webhook 签名密钥不能超过 256 字符"));
    }
    let (secret_enc, secret_hash) = match clean_secret {
        Some(sec) => {
            let mut m = Map::new();
            m.insert("secret".into(), Value::String(sec.to_string()));
            let enc = crypto
                .map(|c| c.encrypt_json("webhook_secret", &m))
                .transpose()
                .map_err(ApiError::Internal)?;
            (enc, Some(token_hash(sec)))
        }
        None => (None, None),
    };
    let mut tx = p.begin().await?;
    let susp: Option<bool> = qso!(
        &mut *tx,
        "SELECT suspended_at IS NOT NULL FROM workspaces WHERE id = $1 FOR UPDATE",
        ws
    )?;
    err_if!(susp.is_none() => ApiError::NotFound; susp == Some(true) => ApiError::Forbidden);
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
    qso!(
        &mut *tx,
        "SELECT id FROM channels WHERE id = $1 AND workspace_id = $2 FOR NO KEY UPDATE",
        ch,
        ws
    )?
    .map(|_: Uuid| ())
    .ok_or(ApiError::NotFound)?;
    let max_ws = effective_workspace_webhook_limit_in_tx(&mut tx, ws, &effective_plans).await?;
    let q_wc = "SELECT count(*) FROM incoming_webhooks WHERE workspace_id = $1 AND revoked_at IS NULL AND quota_suspended_at IS NULL";
    // X-4116e30a6e: Include non-revoked quota-suspended webhooks in the per-channel 25 cap
    // so downgrade -> create -> upgrade cycles cannot exceed 25 webhooks in a single channel.
    let q_cc =
        "SELECT count(*) FROM incoming_webhooks WHERE channel_id = $1 AND revoked_at IS NULL";
    err_if! {
        qs1!(&mut *tx, q_wc, ws).map(|n: i64| n >= i64::from(max_ws))? => bad_err("webhook_limit", format!("当前工作区有效 Webhook 数量已达套餐配额上限（{max_ws} 个）"));
        qs1!(&mut *tx, q_cc, ch).map(|n: i64| n >= 25)? => bad_err("webhook_limit", "每个频道最多创建 25 个有效 Webhook");
    }
    let sfx: String = {
        let mut rng = rand::thread_rng();
        (0..36)
            .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
            .collect()
    };
    let (id, token, now) = (Uuid::new_v4(), format!("omh_{sfx}"), Utc::now());
    let (prefix, th): (String, String) = (token.chars().take(10).collect(), token_hash(&token));
    let q_ins = "INSERT INTO incoming_webhooks (id, workspace_id, channel_id, created_by, name, token_hash, token_prefix, created_at, provider, signing_secret_enc, signing_secret_hash) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)";
    let q = qb!(sqlx::query(q_ins), id, ws, ch, actor);
    qb!(
        q,
        trimmed,
        th,
        &prefix,
        now,
        provider,
        secret_enc.as_deref(),
        secret_hash.as_deref()
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let url = format!("{}/hooks/{token}", base_url.trim_end_matches('/'));
    let webhook = WebhookDto {
        id,
        channel_id: ch,
        name: trimmed.into(),
        token_prefix: prefix,
        created_at: now,
        last_used_at: None,
        provider: (provider != "generic").then(|| provider.to_string()),
        has_signing_secret: clean_secret.is_some(),
    };
    Ok(CreatedWebhookDto {
        url,
        token,
        webhook,
    })
}

pub(crate) async fn effective_workspace_webhook_limit_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    plans: &PlansDomainConfig,
) -> ApiResult<i32> {
    let qr: Option<(String, Option<i32>, String)> = qsa!(
        &mut **tx,
        "SELECT plan_tier, webhook_limit, lifecycle_status FROM workspace_quotas WHERE workspace_id = $1",
        workspace_id
    )?;
    let eff = match qr {
        Some((t, l, ls)) => crate::billing::effective_workspace_quota_limits(
            &t,
            &ls,
            plans,
            None,
            None,
            None,
            l,
            0,
            100,
            i64::MAX,
        ),
        None => crate::billing::effective_workspace_quota_limits(
            "free",
            "active",
            plans,
            None,
            None,
            None,
            None,
            0,
            100,
            i64::MAX,
        ),
    };
    Ok(eff.webhook_limit.max(0))
}

async fn workspace_official_integrations_entitled_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    plans: &PlansDomainConfig,
) -> ApiResult<bool> {
    let billing_val: Option<Value> = qso!(
        &mut **tx,
        "SELECT config_public FROM platform_settings WHERE domain = 'billing'"
    )?;
    let billing_enabled = billing_val
        .and_then(|v| v.get("enabled").and_then(Value::as_bool))
        .unwrap_or(false);
    if plans.is_self_hosted_unrestricted(billing_enabled) {
        return Ok(true);
    }
    let q_row = qo!(
        &mut **tx,
        "SELECT plan_tier, lifecycle_status, entitlements_override FROM workspace_quotas WHERE workspace_id = $1",
        workspace_id
    )?;
    let (raw_tier, ls, ent_ov) = match q_row {
        Some(r) => (
            r.get::<String, _>("plan_tier"),
            r.get::<String, _>("lifecycle_status"),
            r.get::<Option<Value>, _>("entitlements_override"),
        ),
        None => ("free".into(), "active".into(), None),
    };
    let eff_tier = match ls.as_str() {
        "trialing" => "team",
        "sponsored" if oarchat_protocol::billing::plan_tier_rank(&raw_tier) < 1 => "team",
        _ => raw_tier.as_str(),
    };
    let ent = oarchat_protocol::billing::entitlements_for_plan(eff_tier, ent_ov.as_ref());
    if ent.managed_integrations {
        return Ok(true);
    }
    if billing_enabled {
        return Ok(false);
    }
    crate::ee::instance_license_allows_official_integrations_in_tx(tx).await
}

async fn workspace_official_integrations_entitled(
    pool: &PgPool,
    workspace_id: Uuid,
    plans: &PlansDomainConfig,
) -> ApiResult<bool> {
    let billing_val: Option<Value> = qso!(
        pool,
        "SELECT config_public FROM platform_settings WHERE domain = 'billing'"
    )?;
    let billing_enabled = billing_val
        .and_then(|v| v.get("enabled").and_then(Value::as_bool))
        .unwrap_or(false);
    if plans.is_self_hosted_unrestricted(billing_enabled) {
        return Ok(true);
    }
    let ent = crate::billing::workspace_entitlements(pool, workspace_id).await?;
    if ent.managed_integrations {
        return Ok(true);
    }
    if billing_enabled {
        return Ok(false);
    }
    let push_val: Option<Value> = qso!(
        pool,
        "SELECT config_public FROM platform_settings WHERE domain = 'push'"
    )?;
    let inst_id = push_val
        .and_then(|v| {
            v.get("relay_instance_id")
                .and_then(Value::as_str)
                .map(|s| s.trim().to_string())
        })
        .filter(|s| !s.is_empty());
    let lic =
        crate::ee::load_effective_license_at(pool, inst_id.as_deref(), None, Utc::now()).await?;
    Ok(lic.capabilities.ee_integrations)
}

pub async fn enforce_workspace_webhook_limit_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    plans: &PlansDomainConfig,
) -> ApiResult<u64> {
    let max_ws = effective_workspace_webhook_limit_in_tx(tx, workspace_id, plans).await?;
    let official_entitled =
        workspace_official_integrations_entitled_in_tx(tx, workspace_id, plans).await?;
    // Acquire deterministic row locks before running window-function ranking CTEs
    // (PostgreSQL disallows `FOR UPDATE` directly alongside `ROW_NUMBER()`).
    sqlx::query(
        "SELECT id FROM incoming_webhooks WHERE workspace_id = $1 AND revoked_at IS NULL ORDER BY id FOR UPDATE",
    )
    .bind(workspace_id)
    .execute(&mut **tx)
    .await?;

    let suspended = if max_ws <= 0 {
        // Reversibly suspend all non-revoked webhooks when quota is 0; never set `revoked_at`
        // so re-upgrading the workspace restores existing webhook URLs automatically.
        sqlx::query(
            "UPDATE incoming_webhooks
             SET quota_suspended_at = COALESCE(quota_suspended_at, now())
             WHERE workspace_id = $1 AND revoked_at IS NULL AND quota_suspended_at IS NULL",
        )
        .bind(workspace_id)
        .execute(&mut **tx)
        .await?
        .rows_affected()
    } else {
        // 1. Restore the top `max_ws` eligible non-revoked webhooks while strictly enforcing
        //    both the per-channel 25-webhook cap (X-4116e30a6e) and official-provider
        //    entitlements (X-6525ddc3a1).
        sqlx::query(
            "WITH per_channel AS (
                 SELECT id, created_at,
                        ROW_NUMBER() OVER (
                            PARTITION BY channel_id
                            ORDER BY created_at DESC, id DESC
                        ) AS ch_rn
                 FROM incoming_webhooks
                 WHERE workspace_id = $1
                   AND revoked_at IS NULL
                   AND ($3::bool OR provider = 'generic')
             ),
             allowed AS (
                 SELECT id
                 FROM per_channel
                 WHERE ch_rn <= 25
                 ORDER BY created_at DESC, id DESC
                 LIMIT $2
             )
             UPDATE incoming_webhooks w
             SET quota_suspended_at = NULL
             FROM allowed a
             WHERE w.id = a.id AND w.quota_suspended_at IS NOT NULL",
        )
        .bind(workspace_id)
        .bind(i64::from(max_ws))
        .bind(official_entitled)
        .execute(&mut **tx)
        .await?;

        // 2. Reversibly suspend any non-revoked webhooks beyond the workspace quota, beyond
        //    the per-channel 25-webhook cap, or requiring official integration entitlement.
        sqlx::query(
            "WITH per_channel AS (
                 SELECT id, created_at,
                        ROW_NUMBER() OVER (
                            PARTITION BY channel_id
                            ORDER BY created_at DESC, id DESC
                        ) AS ch_rn
                 FROM incoming_webhooks
                 WHERE workspace_id = $1
                   AND revoked_at IS NULL
                   AND ($3::bool OR provider = 'generic')
             ),
             allowed AS (
                 SELECT id
                 FROM per_channel
                 WHERE ch_rn <= 25
                 ORDER BY created_at DESC, id DESC
                 LIMIT $2
             )
             UPDATE incoming_webhooks w
             SET quota_suspended_at = COALESCE(w.quota_suspended_at, now())
             WHERE w.workspace_id = $1
               AND w.revoked_at IS NULL
               AND w.quota_suspended_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM allowed a WHERE a.id = w.id)",
        )
        .bind(workspace_id)
        .bind(i64::from(max_ws))
        .bind(official_entitled)
        .execute(&mut **tx)
        .await?
        .rows_affected()
    };
    Ok(suspended)
}

pub(crate) async fn lock_and_verify_webhook_for_delivery_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    webhook_id: Uuid,
    plans: &PlansDomainConfig,
) -> ApiResult<()> {
    // Acquire row locks in canonical order (`workspaces -> memberships -> users ->
    // incoming_webhooks -> channel_members`) so concurrent workspace suspension, quota
    // enforcement, or creator deactivation serializes without AB-BA deadlocks (X-8017eda6e4).
    let pre: Option<(Uuid, Uuid)> = qsa!(
        &mut **tx,
        "SELECT workspace_id, created_by FROM incoming_webhooks WHERE id = $1",
        webhook_id
    )?;
    let Some((ws_id, created_by)) = pre else {
        return Err(ApiError::NotFound);
    };
    let ws_suspended: Option<bool> = qso!(
        &mut **tx,
        "SELECT suspended_at IS NOT NULL FROM workspaces WHERE id = $1 FOR SHARE",
        ws_id
    )?;
    if ws_suspended != Some(false) {
        return Err(ApiError::NotFound);
    }
    let mem_row: Option<(String, bool)> = qsa!(
        &mut **tx,
        "SELECT role, deactivated_at IS NOT NULL
         FROM memberships
         WHERE workspace_id = $1 AND user_id = $2
         FOR SHARE",
        ws_id,
        created_by
    )?;
    let Some((role, mem_deactivated)) = mem_row else {
        return Err(ApiError::NotFound);
    };
    if mem_deactivated {
        return Err(ApiError::NotFound);
    }
    let user_active: Option<bool> = qso!(
        &mut **tx,
        "SELECT (deactivated_at IS NULL AND platform_deactivated_at IS NULL)
         FROM users
         WHERE id = $1
         FOR SHARE",
        created_by
    )?;
    if user_active != Some(true) {
        return Err(ApiError::NotFound);
    }
    let wh_row = qo!(
        &mut **tx,
        "SELECT w.workspace_id, w.channel_id, w.created_by, w.provider,
                (w.revoked_at IS NULL AND w.quota_suspended_at IS NULL) AS active
         FROM incoming_webhooks w
         WHERE w.id = $1
         FOR SHARE",
        webhook_id
    )?;
    let Some(wh_row) = wh_row else {
        return Err(ApiError::NotFound);
    };
    let locked_ws_id: Uuid = wh_row.get("workspace_id");
    let channel_id: Uuid = wh_row.get("channel_id");
    let locked_created_by: Uuid = wh_row.get("created_by");
    let provider: String = wh_row.get("provider");
    let active: bool = wh_row.get("active");
    if !active || locked_ws_id != ws_id || locked_created_by != created_by {
        return Err(ApiError::NotFound);
    }
    let ch_exists: Option<i32> = qso!(
        &mut **tx,
        "SELECT 1 FROM channels WHERE id = $1 AND workspace_id = $2",
        channel_id,
        ws_id
    )?;
    if ch_exists.is_none() {
        return Err(ApiError::NotFound);
    }
    if !matches!(role.as_str(), "owner" | "admin") {
        let cm_locked: Option<i32> = qso!(
            &mut **tx,
            "SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2 FOR SHARE",
            channel_id,
            created_by
        )?;
        if cm_locked.is_none() {
            return Err(ApiError::NotFound);
        }
    }
    crate::billing::ensure_workspace_writable_in_tx(tx, ws_id).await?;
    if provider != "generic"
        && !workspace_official_integrations_entitled_in_tx(tx, ws_id, plans).await?
    {
        return Err(ApiError::forbidden(
            "integration_plan_required",
            "官方一键集成需要有效商业方案授权",
        ));
    }
    let max_ws = effective_workspace_webhook_limit_in_tx(tx, ws_id, plans).await?;
    if max_ws <= 0 {
        return Err(ApiError::NotFound);
    }
    let within_limit: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1
             FROM (
                 SELECT id
                 FROM incoming_webhooks
                 WHERE workspace_id = $1 AND revoked_at IS NULL AND quota_suspended_at IS NULL
                 ORDER BY created_at DESC, id DESC
                 LIMIT $2
             ) allowed
             WHERE allowed.id = $3
         )",
    )
    .bind(ws_id)
    .bind(i64::from(max_ws))
    .bind(webhook_id)
    .fetch_one(&mut **tx)
    .await?;
    if !within_limit {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub async fn resolve(p: &PgPool, raw_token: &str) -> ApiResult<ResolvedWebhook> {
    resolve_with_plans(p, raw_token, &PlansDomainConfig::default()).await
}

pub async fn resolve_with_plans(
    p: &PgPool,
    raw_token: &str,
    plans: &PlansDomainConfig,
) -> ApiResult<ResolvedWebhook> {
    err_if!(raw_token.trim().is_empty() || raw_token.len() > 128 => ApiError::NotFound);
    let sql = "SELECT w.id, w.workspace_id, w.channel_id, w.created_by, w.name, w.provider, w.signing_secret_enc, w.signing_secret_hash FROM incoming_webhooks w JOIN workspaces ws ON ws.id = w.workspace_id JOIN channels c ON c.id = w.channel_id AND c.workspace_id = w.workspace_id JOIN users u ON u.id = w.created_by JOIN memberships m ON m.workspace_id = w.workspace_id AND m.user_id = w.created_by WHERE w.token_hash = $1 AND w.revoked_at IS NULL AND w.quota_suspended_at IS NULL AND ws.suspended_at IS NULL AND u.deactivated_at IS NULL AND u.platform_deactivated_at IS NULL AND m.deactivated_at IS NULL AND (m.role IN ('owner', 'admin') OR EXISTS (SELECT 1 FROM channel_members cm WHERE cm.channel_id = w.channel_id AND cm.user_id = w.created_by))";
    let r = qo!(p, sql, token_hash(raw_token))?.ok_or(ApiError::NotFound)?;
    let resolved = from_row!(
        r,
        ResolvedWebhook {
            id: 0,
            workspace_id: 1,
            channel_id: 2,
            created_by: 3,
            name: 4,
            provider: 5,
            signing_secret_enc: 6,
            signing_secret_hash: 7
        }
    );
    if resolved.provider != "generic"
        && !workspace_official_integrations_entitled(p, resolved.workspace_id, plans).await?
    {
        return Err(ApiError::forbidden(
            "integration_plan_required",
            "官方一键集成需要有效商业方案授权",
        ));
    }
    let qr: Option<(String, Option<i32>, String)> = qsa!(
        p,
        "SELECT plan_tier, webhook_limit, lifecycle_status FROM workspace_quotas WHERE workspace_id = $1",
        resolved.workspace_id
    )?;
    let (raw_tier, wh_ov, ls) = qr.unwrap_or_else(|| ("free".into(), None, "active".into()));
    let eff = crate::billing::effective_workspace_quota_limits(
        &raw_tier,
        &ls,
        plans,
        None,
        None,
        None,
        wh_ov,
        0,
        100,
        i64::MAX,
    );
    let max_ws = eff.webhook_limit.max(0);
    if max_ws <= 0 {
        return Err(ApiError::NotFound);
    }
    let within_limit: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1
             FROM (
                 SELECT id
                 FROM incoming_webhooks
                 WHERE workspace_id = $1 AND revoked_at IS NULL AND quota_suspended_at IS NULL
                 ORDER BY created_at DESC, id DESC
                 LIMIT $2
             ) allowed
             WHERE allowed.id = $3
         )",
    )
    .bind(resolved.workspace_id)
    .bind(i64::from(max_ws))
    .bind(resolved.id)
    .fetch_one(p)
    .await?;
    if !within_limit {
        return Err(ApiError::NotFound);
    }
    Ok(resolved)
}

pub fn slack_mrkdwn_to_markdown(input: &str) -> String {
    let (mut out, mut rest) = (String::with_capacity(input.len()), input);
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else {
            return out + &rest[open..];
        };
        let s = &after[..close];
        if ["http://", "https://", "mailto:"]
            .iter()
            .any(|p| s.starts_with(p))
        {
            match s.split_once('|') {
                Some((u, l)) if !l.trim().is_empty() => {
                    out.push_str(&format!("[{}]({})", l.trim(), u.trim()))
                }
                Some((u, _)) => out.push_str(u.trim()),
                None => out.push_str(s.trim()),
            }
        } else {
            out.push_str(&format!("<{s}>"));
        }
        rest = &after[close + 1..];
    }
    out + rest
}

fn trunc(v: &str, max: usize) -> String {
    let mut cs = v.chars();
    let head: String = cs.by_ref().take(max.saturating_sub(1)).collect();
    match cs.next() {
        Some(c) if cs.next().is_none() => format!("{head}{c}"),
        Some(_) => format!("{head}…"),
        None => head,
    }
}

fn slack_txt(v: &Value) -> Option<String> {
    let raw = v
        .as_str()
        .or_else(|| v.as_object()?.get("text")?.as_str())?;
    let s = slack_mrkdwn_to_markdown(raw.trim());
    (!s.is_empty()).then_some(s)
}

fn normalize_slack_icon_emoji(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || trimmed.chars().any(char::is_control) {
        return None;
    }
    let mapped = match trimmed.to_ascii_lowercase().as_str() {
        ":rotating_light:" | ":siren:" | ":alert:" => "🚨",
        ":white_check_mark:" | ":heavy_check_mark:" | ":check:" => "✅",
        ":warning:" | ":warn:" => "⚠️",
        ":x:" | ":red_circle:" | ":error:" => "❌",
        ":rocket:" | ":deploy:" => "🚀",
        ":chart_with_upwards_trend:" | ":bar_chart:" => "📈",
        ":bell:" | ":notifications:" => "🔔",
        ":robot_face:" | ":bot:" => "🤖",
        ":bug:" => "🐛",
        ":fire:" => "🔥",
        ":sparkles:" => "✨",
        ":tada:" => "🎉",
        ":package:" | ":ship:" => "📦",
        ":shield:" | ":lock:" => "🛡️",
        ":memo:" | ":pencil:" => "📝",
        ":email:" | ":envelope:" | ":mailbox:" => "✉️",
        ":clock1:" | ":alarm_clock:" => "⏰",
        ":wrench:" | ":hammer_and_wrench:" => "🔧",
        ":information_source:" | ":info:" => "ℹ️",
        ":green_circle:" | ":large_green_circle:" => "🟢",
        ":yellow_circle:" | ":large_yellow_circle:" => "🟡",
        _ => {
            if trimmed.starts_with(':') && trimmed.ends_with(':') {
                return None;
            }
            return Some(trimmed.chars().take(8).collect());
        }
    };
    Some(mapped.to_string())
}

fn extract_rich_text(elements: &[Value]) -> String {
    let mut out = String::new();
    for elem in elements.iter().take(32) {
        let Some(obj) = elem.as_object() else {
            continue;
        };
        match obj.get("type").and_then(Value::as_str).unwrap_or("") {
            "rich_text_section" | "rich_text_quote" => {
                if let Some(children) = obj.get("elements").and_then(Value::as_array) {
                    let s = extract_rich_text(children);
                    if !s.is_empty() {
                        if !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str(&s);
                    }
                }
            }
            "rich_text_list" => {
                if let Some(children) = obj.get("elements").and_then(Value::as_array) {
                    for child in children.iter().take(16) {
                        if let Some(sub) = child.get("elements").and_then(Value::as_array) {
                            let s = extract_rich_text(sub);
                            if !s.is_empty() {
                                if !out.is_empty() {
                                    out.push('\n');
                                }
                                out.push_str("• ");
                                out.push_str(&s);
                            }
                        }
                    }
                }
            }
            "rich_text_preformatted" => {
                if let Some(children) = obj.get("elements").and_then(Value::as_array) {
                    let s = extract_rich_text(children);
                    if !s.is_empty() {
                        if !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str("```\n");
                        out.push_str(&s);
                        out.push_str("\n```");
                    }
                }
            }
            "text" => {
                if let Some(t) = obj.get("text").and_then(Value::as_str) {
                    out.push_str(t);
                }
            }
            "link" => {
                if let Some(u) = obj
                    .get("url")
                    .and_then(Value::as_str)
                    .filter(|u| u.starts_with("http://") || u.starts_with("https://"))
                {
                    let label = obj
                        .get("text")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                    if let Some(l) = label {
                        out.push_str(&format!("[{l}]({u})"));
                    } else {
                        out.push_str(u);
                    }
                }
            }
            "emoji" => {
                if let Some(name) = obj.get("name").and_then(Value::as_str) {
                    let sc = format!(":{name}:");
                    if let Some(e) = normalize_slack_icon_emoji(&sc) {
                        out.push_str(&e);
                    }
                }
            }
            _ => {}
        }
    }
    out.trim().to_string()
}

fn convert_block(raw: &Value) -> Option<Value> {
    let obj = raw.as_object()?;
    let sec = |t: String| json!({ "type": "section", "text": t });
    match obj.get("type")?.as_str()?.trim() {
        "divider" => Some(json!({ "type": "divider" })),
        "header" => Some(sec(format!(
            "**{}**",
            trunc(&slack_txt(obj.get("text")?)?, 300)
        ))),
        "context" => {
            let ps: Vec<String> = obj
                .get("elements")?
                .as_array()?
                .iter()
                .filter_map(slack_txt)
                .collect();
            (!ps.is_empty()).then(|| sec(trunc(&ps.join(" · "), 600)))
        }
        "actions" => {
            let mut items = Vec::new();
            for el in jarr(obj, "elements", 6).filter_map(Value::as_object) {
                let label = el.get("text").and_then(slack_txt);
                let url = el
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
                match (label, url) {
                    (Some(l), Some(u)) => items.push(format!("[{l}]({u})")),
                    (Some(l), None) => items.push(l),
                    (None, Some(u)) => items.push(u.to_string()),
                    (None, None) => {}
                }
            }
            (!items.is_empty()).then(|| sec(trunc(&items.join(" · "), 600)))
        }
        "image" => {
            let url = obj
                .get("image_url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| u.starts_with("http://") || u.starts_with("https://"));
            let label = obj
                .get("title")
                .and_then(slack_txt)
                .or_else(|| obj.get("alt_text").and_then(slack_txt));
            match (label, url) {
                (Some(l), Some(u)) => Some(sec(trunc(&format!("[{l}]({u})"), 600))),
                (None, Some(u)) => Some(sec(trunc(u, 600))),
                (Some(l), None) => Some(sec(trunc(&l, 600))),
                (None, None) => None,
            }
        }
        "rich_text" => {
            let elems = obj.get("elements")?.as_array()?;
            let s = extract_rich_text(elems);
            (!s.is_empty()).then(|| sec(trunc(&s, 2000)))
        }
        "section" => {
            let text = obj.get("text").and_then(slack_txt);
            let mut fields = Vec::new();
            for it in jarr(obj, "fields", 12) {
                if let Some(m) = it.as_object()
                    && m.contains_key("label")
                    && m.contains_key("value")
                {
                    if let (Some(l), Some(v)) = (
                        m.get("label").and_then(Value::as_str),
                        m.get("value").and_then(Value::as_str),
                    ) {
                        fields.push(field_val(l.trim(), &slack_mrkdwn_to_markdown(v.trim())));
                    }
                } else if let Some(r) = slack_txt(it) {
                    let (l, v) = r.split_once('\n').map_or(("", r.as_str()), |(a, b)| {
                        (a.trim_matches('*').trim(), b.trim())
                    });
                    fields.push(field_val(l, v));
                }
            }
            match (text, fields.is_empty()) {
                (Some(t), true) => Some(sec(trunc(&t, 2000))),
                (Some(t), false) => {
                    Some(json!({ "type": "card", "text": trunc(&t, 1200), "fields": fields }))
                }
                (None, false) => Some(json!({ "type": "fields", "fields": fields })),
                (None, true) => None,
            }
        }
        "callout" | "fields" | "card" | "agent_task" | "approval" | "ai_summary" => {
            Some(raw.clone())
        }
        _ => obj
            .get("text")
            .and_then(slack_txt)
            .or_else(|| obj.get("title").and_then(slack_txt))
            .map(|f| sec(trunc(&f, 1000))),
    }
}

fn convert_slack_attachment(att: &Value) -> Option<Value> {
    let obj = att.as_object()?;
    let gs = |k: &str| {
        obj.get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    };
    let gm = |s: Option<&str>| s.map(slack_mrkdwn_to_markdown).filter(|v| !v.is_empty());
    let title = gs("title");
    let link = gs("title_link").filter(|s| s.starts_with("http://") || s.starts_with("https://"));
    let mut parts: Vec<String> = [
        gm(gs("pretext")),
        title.zip(link).map(|(t, l)| format!("[{t}]({l})")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let Some(t) = gm(gs("text").or_else(|| gs("fallback"))) {
        parts.push(t);
    }
    let combined = parts.join("\n");
    let mut fields = Vec::new();
    for f in jarr(obj, "fields", 12).filter_map(Value::as_object) {
        let l = f.get("title").and_then(Value::as_str).unwrap_or("").trim();
        let v = f.get("value").and_then(Value::as_str).unwrap_or("").trim();
        if !l.is_empty() || !v.is_empty() {
            fields.push(field_val(l, &slack_mrkdwn_to_markdown(v)));
        }
    }
    let tone = gs("color").and_then(parse_slack_color_tone);
    if title.is_none() && combined.is_empty() && fields.is_empty() {
        return None;
    }
    if fields.is_empty()
        && let Some(t) = tone
    {
        let txt = (!combined.is_empty()).then(|| trunc(&combined, 1200));
        return Some(
            json!({ "type": "callout", "tone": t, "title": title.map(|v| trunc(v, 160)), "text": txt }),
        );
    }
    let mut card = Map::from_iter([("type".into(), "card".into())]);
    for (k, v) in [
        ("title", title.map(|v| trunc(v, 160))),
        ("status", tone.map(str::to_uppercase)),
        (
            "text",
            (!combined.is_empty()).then(|| trunc(&combined, 1200)),
        ),
    ] {
        if let Some(val) = v {
            card.insert(k.into(), val.into());
        }
    }
    if !fields.is_empty() {
        card.insert("fields".into(), Value::Array(fields));
    }
    Some(Value::Object(card))
}

fn parse_slack_color_tone(raw: &str) -> Option<&'static str> {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "good" | "success" | "ok" | "green" | "#2eb886" | "#36a64f" | "#16a34a" | "#22c55e"
        | "#10b981" => return Some("success"),
        "warning" | "warn" | "amber" | "yellow" | "#daa038" | "#ecb22e" | "#d97706" | "#f59e0b"
        | "#eab308" => return Some("warning"),
        "danger" | "error" | "critical" | "red" | "#a30200" | "#e01e5a" | "#dc2626" | "#ef4444"
        | "#b91c1c" | "#e11d48" => return Some("danger"),
        "accent" | "info" | "blue" | "#2563eb" | "#3b82f6" | "#1d4ed8" | "#0ea5e9" => {
            return Some("accent");
        }
        _ => {}
    }
    let hex_str = lower.strip_prefix('#')?;
    if !hex_str.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let (r, g, b): (u8, u8, u8) = match hex_str.len() {
        6 => (
            u8::from_str_radix(&hex_str[0..2], 16).ok()?,
            u8::from_str_radix(&hex_str[2..4], 16).ok()?,
            u8::from_str_radix(&hex_str[4..6], 16).ok()?,
        ),
        3 => {
            let expand = |s: &str| u8::from_str_radix(s, 16).ok().map(|v| v * 17);
            (
                expand(&hex_str[0..1])?,
                expand(&hex_str[1..2])?,
                expand(&hex_str[2..3])?,
            )
        }
        _ => return None,
    };
    let max_c = r.max(g).max(b);
    let min_c = r.min(g).min(b);
    if max_c.saturating_sub(min_c) < 28 {
        return Some("neutral");
    }
    if r >= 160 && g <= 115 && b <= 130 {
        Some("danger")
    } else if r >= 170 && g >= 115 && b <= 95 {
        Some("warning")
    } else if g >= 120 && g > r && g >= b {
        Some("success")
    } else if b >= 140 && b > r {
        Some("accent")
    } else {
        Some("neutral")
    }
}

/// Synthesizes a valid `StructuredCardDto` (`kv_summary`) from converted Slack `blocks`/`attachments`
/// when no explicit `card` was supplied, so Slack alerts render cleanly in the client stream.
fn synthesize_card_from_blocks(
    blocks: &[Value],
    fallback_title: &str,
) -> Option<oarchat_protocol::StructuredCardDto> {
    let mut title = String::new();
    let mut subtitle = None::<String>;
    let mut badge = None::<String>;
    let mut tone = None::<String>;
    let mut url = None::<String>;
    let mut fields = Vec::new();
    let mut extra_text = Vec::new();

    for b in blocks {
        let Some(obj) = b.as_object() else {
            continue;
        };
        let btype = obj.get("type").and_then(Value::as_str).unwrap_or("");
        if let Some(t) = obj
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && title.is_empty()
        {
            title = trunc(t, 120);
        }
        if let Some(st) = obj
            .get("status")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && badge.is_none()
        {
            badge = Some(trunc(st, 32));
            if tone.is_none() {
                tone = parse_slack_color_tone(st).map(str::to_string);
            }
        }
        if let Some(tn) = obj
            .get("tone")
            .and_then(Value::as_str)
            .and_then(parse_slack_color_tone)
            && tone.is_none()
        {
            tone = Some(tn.to_string());
        }
        if let Some(u) = obj
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            && url.is_none()
        {
            url = Some(trunc(u, 1024));
        }
        if let Some(arr) = obj.get("fields").and_then(Value::as_array) {
            for f in arr {
                if fields.len() >= 8 {
                    break;
                }
                let lbl = f
                    .get("label")
                    .or_else(|| f.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let val = f.get("value").and_then(Value::as_str).unwrap_or("").trim();
                if !lbl.is_empty() || !val.is_empty() {
                    fields.push(oarchat_protocol::CardFieldDto {
                        label: trunc(if lbl.is_empty() { "Info" } else { lbl }, 64),
                        value: trunc(if val.is_empty() { "-" } else { val }, 240),
                    });
                }
            }
        }
        if let Some(txt) = obj
            .get("text")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if btype == "card" || btype == "callout" {
                if subtitle.is_none() {
                    subtitle = Some(trunc(txt, 240));
                } else {
                    extra_text.push(trunc(txt, 160));
                }
            } else {
                extra_text.push(trunc(txt, 160));
            }
        }
    }

    if title.is_empty() {
        if let Some(first_extra) = extra_text.first() {
            title = trunc(first_extra, 120);
            extra_text.remove(0);
        } else if !fallback_title.trim().is_empty() {
            title = trunc(fallback_title.trim(), 120);
        } else {
            return None;
        }
    }
    if subtitle.is_none() && !extra_text.is_empty() {
        subtitle = Some(trunc(&extra_text.join(" · "), 240));
    }
    if fields.is_empty() && subtitle.is_none() && badge.is_none() {
        return None;
    }

    let card = oarchat_protocol::StructuredCardDto {
        template: oarchat_protocol::CARD_TEMPLATE_KV_SUMMARY.to_string(),
        tone: tone.or_else(|| Some("neutral".to_string())),
        title,
        subtitle,
        badge,
        url,
        fields,
        ..Default::default()
    };
    card.validate().ok()?;
    Some(card)
}

fn infer_integration_tone(badge: &str, sender_name: &str) -> &'static str {
    let b = badge.to_ascii_uppercase();
    if b.contains("ERROR")
        || b.contains("FAIL")
        || b.contains("CRITICAL")
        || b.contains("ALERT")
        || b.contains("CRASH")
        || sender_name.eq_ignore_ascii_case("Sentry")
    {
        "danger"
    } else if b.contains("MERGED")
        || b.contains("SUCCESS")
        || b.contains("RELEASE")
        || b.contains("PASSED")
        || b.contains("DONE")
    {
        "success"
    } else if b.contains("WARN") || b.contains("PENDING") || b.contains("REVIEW") {
        "warning"
    } else {
        "accent"
    }
}

/// Loads and decrypts an incoming webhook's HMAC signing secret if configured.
pub async fn load_webhook_signing_secret(
    pool: &PgPool,
    crypto: &ConfigCrypto,
    workspace_id: Uuid,
    webhook_id: Uuid,
) -> ApiResult<Option<String>> {
    let enc: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT signing_secret_enc FROM incoming_webhooks
         WHERE id = $1 AND workspace_id = $2 AND signing_secret_enc IS NOT NULL",
    )
    .bind(webhook_id)
    .bind(workspace_id)
    .fetch_optional(pool)
    .await?
    .flatten();
    let Some(bytes) = enc else {
        return Ok(None);
    };
    let map = crypto
        .decrypt_json("webhook_secret", &bytes)
        .map_err(ApiError::Internal)?;
    Ok(map
        .get("secret")
        .and_then(Value::as_str)
        .map(str::to_string))
}

pub fn normalize_slack_webhook_payload_with_flags(
    payload: &Value,
    def_name: &str,
    allow_blocks: bool,
) -> ApiResult<Value> {
    normalize_slack_webhook_payload_with_opts(payload, def_name, allow_blocks, false)
}

pub fn normalize_slack_webhook_payload_with_opts(
    payload: &Value,
    def_name: &str,
    allow_blocks: bool,
    allow_http_local: bool,
) -> ApiResult<Value> {
    normalize_slack_webhook_payload_with_limit(
        payload,
        def_name,
        allow_blocks,
        allow_http_local,
        crate::models::DEFAULT_MAX_MESSAGE_CHARS,
    )
}

pub fn normalize_slack_webhook_payload_with_limit(
    payload: &Value,
    def_name: &str,
    allow_blocks: bool,
    allow_http_local: bool,
    max_message_chars: usize,
) -> ApiResult<Value> {
    let max_chars = max_message_chars.clamp(1, 100_000);
    let Some(obj) = payload.as_object() else {
        return Err(bad_err(
            "webhook_payload_invalid",
            "Webhook 请求体必须是 JSON 对象",
        ));
    };
    let text = obj
        .get("text")
        .or_else(|| obj.get("content"))
        .and_then(Value::as_str)
        .map(|s| trunc(&slack_mrkdwn_to_markdown(s.trim()), max_chars))
        .unwrap_or_default();
    let mut blocks: Vec<Value> = jarr(obj, "blocks", 16).filter_map(convert_block).collect();
    blocks.extend(
        jarr(obj, "attachments", 20usize.saturating_sub(blocks.len()))
            .filter_map(convert_slack_attachment),
    );
    let structured_card: Option<oarchat_protocol::StructuredCardDto> =
        if let Some(raw_card) = obj.get("card").filter(|v| !v.is_null()) {
            let parsed: oarchat_protocol::StructuredCardDto =
                serde_json::from_value(raw_card.clone()).map_err(|_| {
                    bad_err(
                        "invalid_structured_card",
                        "结构化卡片格式不符合 4 种模板规范",
                    )
                })?;
            parsed
                .validate_with_local_http(allow_http_local)
                .map_err(|(code, msg)| bad_err(code, msg))?;
            Some(parsed)
        } else {
            None
        };
    err_if! {
        !blocks.is_empty() && !allow_blocks => bad_err("feature_disabled", "声明式卡片功能当前已关闭");
        text.is_empty() && blocks.is_empty() && structured_card.is_none() => bad_err("webhook_payload_empty", "Webhook 消息内容不能为空");
    }
    let sender = trunc(
        obj.get("username")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(def_name),
        50,
    );
    let icon_emoji = obj
        .get("icon_emoji")
        .and_then(Value::as_str)
        .and_then(normalize_slack_icon_emoji);
    let effective_card = structured_card.or_else(|| {
        if blocks.is_empty() {
            None
        } else {
            synthesize_card_from_blocks(&blocks, &sender)
        }
    });
    let mut body = crate::models::normalize_body_full_with_limits_and_card(
        &text,
        &[],
        Some(&blocks),
        effective_card.is_some(),
        max_chars,
        10,
    )?;
    if let Some(ref card) = effective_card {
        crate::models::attach_structured_card_with_opts(&mut body, card, allow_http_local)?;
    }
    if !sender.is_empty() {
        body["sender_name"] = Value::String(sender);
    }
    if let Some(emoji) = icon_emoji {
        body["icon_emoji"] = Value::String(emoji);
    }
    Ok(body)
}

pub async fn resolve_by_id_for_test(p: &PgPool, webhook_id: Uuid) -> ApiResult<ResolvedWebhook> {
    let sql = "SELECT w.id, w.workspace_id, w.channel_id, w.created_by, w.name, w.provider, w.signing_secret_enc, w.signing_secret_hash
               FROM incoming_webhooks w
               WHERE w.id = $1 AND w.revoked_at IS NULL AND w.quota_suspended_at IS NULL";
    let r = qo!(p, sql, webhook_id)?.ok_or(ApiError::NotFound)?;
    Ok(from_row!(
        r,
        ResolvedWebhook {
            id: 0,
            workspace_id: 1,
            channel_id: 2,
            created_by: 3,
            name: 4,
            provider: 5,
            signing_secret_enc: 6,
            signing_secret_hash: 7
        }
    ))
}

fn ct_eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn verify_hmac_sha256_hex(secret: &str, raw_body: &[u8], provided_hex: &str) -> bool {
    let provided = provided_hex.trim().to_ascii_lowercase();
    let Ok(provided_bytes) = hex::decode(provided) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(raw_body);
    let expected = mac.finalize().into_bytes();
    ct_eq_bytes(&expected, &provided_bytes)
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn safe_https_url(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim();
    if s.is_empty() || s.len() > 1024 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let u = reqwest::Url::parse(s).ok()?;
    (u.scheme() == "https" && u.host_str().is_some()).then(|| u.to_string())
}

fn jstr<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for &k in path {
        cur = cur.get(k)?;
    }
    cur.as_str().map(str::trim).filter(|s| !s.is_empty())
}

fn ji64(v: &Value, path: &[&str]) -> Option<i64> {
    let mut cur = v;
    for &k in path {
        cur = cur.get(k)?;
    }
    cur.as_i64()
}

pub fn verify_provider_webhook_signature(
    hook: &ResolvedWebhook,
    headers: &HeaderMap,
    raw_body: &[u8],
    crypto: &ConfigCrypto,
) -> ApiResult<()> {
    if hook.signing_secret_enc.is_none() && hook.signing_secret_hash.is_none() {
        return Ok(());
    }
    let secret = if let Some(ref enc) = hook.signing_secret_enc {
        let map = crypto
            .decrypt_json("webhook_secret", enc)
            .map_err(ApiError::Internal)?;
        map.get("secret")
            .and_then(Value::as_str)
            .map(str::to_string)
    } else {
        None
    };

    let ok = match hook.provider.as_str() {
        "github" => {
            let sig =
                header_str(headers, "x-hub-signature-256").and_then(|s| s.strip_prefix("sha256="));
            match (secret.as_deref(), sig) {
                (Some(sec), Some(hex_sig)) => verify_hmac_sha256_hex(sec, raw_body, hex_sig),
                _ => false,
            }
        }
        "gitlab" => {
            let tok = header_str(headers, "x-gitlab-token");
            match (tok, hook.signing_secret_hash.as_deref(), secret.as_deref()) {
                (Some(t), Some(expected_hash), _) => {
                    ct_eq_bytes(token_hash(t).as_bytes(), expected_hash.as_bytes())
                }
                (Some(t), None, Some(sec)) => ct_eq_bytes(t.as_bytes(), sec.as_bytes()),
                _ => false,
            }
        }
        "linear" => {
            let sig = header_str(headers, "linear-signature");
            match (secret.as_deref(), sig) {
                (Some(sec), Some(hex_sig)) => verify_hmac_sha256_hex(sec, raw_body, hex_sig),
                _ => false,
            }
        }
        "sentry" => {
            let sig = header_str(headers, "sentry-hook-signature");
            match (secret.as_deref(), sig) {
                (Some(sec), Some(hex_sig)) => verify_hmac_sha256_hex(sec, raw_body, hex_sig),
                _ => false,
            }
        }
        "generic" => {
            let sig = header_str(headers, "x-oarchat-signature-256")
                .or_else(|| header_str(headers, "x-hub-signature-256"))
                .map(|s| s.strip_prefix("sha256=").unwrap_or(s));
            match (secret.as_deref(), sig) {
                (Some(sec), Some(hex_sig)) => verify_hmac_sha256_hex(sec, raw_body, hex_sig),
                _ => false,
            }
        }
        _ => false,
    };
    if !ok {
        return Err(ApiError::unauthorized(
            "invalid_webhook_signature",
            "Webhook 签名校验失败",
        ));
    }
    Ok(())
}

fn build_integration_card(
    sender_name: &str,
    badge: &str,
    title: &str,
    summary: Option<&str>,
    url: Option<String>,
    fields: Vec<Value>,
) -> ApiResult<Value> {
    let safe_title = trunc(title, 180);
    let mut text_lines = vec![format!("[{badge}] {safe_title}")];
    if let Some(s) = summary.filter(|s| !s.is_empty()) {
        text_lines.push(trunc(s, 400));
    }
    if let Some(ref u) = url {
        text_lines.push(format!("[Open in {sender_name}]({u})"));
    }
    let mut card = Map::new();
    card.insert("type".into(), "card".into());
    card.insert("title".into(), safe_title.clone().into());
    card.insert("status".into(), trunc(badge, 40).into());
    if let Some(s) = summary.filter(|s| !s.is_empty()) {
        card.insert("text".into(), trunc(s, 800).into());
    }
    if let Some(ref u) = url {
        card.insert("url".into(), u.clone().into());
    }
    if !fields.is_empty() {
        card.insert("fields".into(), Value::Array(fields.clone()));
    }
    let blocks = vec![Value::Object(card)];
    let mut body = normalize_body_full(&text_lines.join("\n"), &[], Some(&blocks))?;
    let dto_fields: Vec<oarchat_protocol::CardFieldDto> = fields
        .iter()
        .take(8)
        .filter_map(|f| {
            let lbl = f.get("label").and_then(Value::as_str)?.trim();
            let val = f.get("value").and_then(Value::as_str)?.trim();
            if lbl.is_empty() && val.is_empty() {
                return None;
            }
            Some(oarchat_protocol::CardFieldDto {
                label: trunc(if lbl.is_empty() { "Info" } else { lbl }, 64),
                value: trunc(if val.is_empty() { "-" } else { val }, 240),
            })
        })
        .collect();
    let structured = oarchat_protocol::StructuredCardDto {
        template: oarchat_protocol::CARD_TEMPLATE_KV_SUMMARY.to_string(),
        tone: Some(infer_integration_tone(badge, sender_name).to_string()),
        title: trunc(&safe_title, 120),
        subtitle: summary
            .filter(|s| !s.trim().is_empty())
            .map(|s| trunc(s.trim(), 240)),
        badge: Some(trunc(badge, 32)),
        url,
        fields: dto_fields,
        ..Default::default()
    };
    let _ = crate::models::attach_structured_card(&mut body, &structured);
    body["sender_name"] = Value::String(trunc(sender_name, 50));
    Ok(body)
}

fn format_github_webhook(headers: &HeaderMap, p: &Value, default_name: &str) -> ApiResult<Value> {
    let event = header_str(headers, "x-github-event").unwrap_or("event");
    let repo = jstr(p, &["repository", "full_name"]).unwrap_or("repository");
    let sender = jstr(p, &["sender", "login"]).unwrap_or("github");
    match event {
        "push" => {
            let branch = jstr(p, &["ref"])
                .unwrap_or("main")
                .trim_start_matches("refs/heads/");
            let commits = p
                .get("commits")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            let head_msg = jstr(p, &["head_commit", "message"])
                .and_then(|m| m.lines().next())
                .unwrap_or("New commits pushed");
            let url =
                safe_https_url(jstr(p, &["compare"]).or_else(|| jstr(p, &["head_commit", "url"])));
            build_integration_card(
                if default_name.is_empty() {
                    "GitHub"
                } else {
                    default_name
                },
                "GITHUB PUSH",
                &format!("{repo} · {commits} commit(s) to {branch}"),
                Some(head_msg),
                url,
                vec![
                    field_val("Repository", repo),
                    field_val("Branch", branch),
                    field_val("Author", sender),
                    field_val("Commits", &commits.to_string()),
                ],
            )
        }
        "pull_request" => {
            let action = jstr(p, &["action"]).unwrap_or("updated");
            let num = ji64(p, &["pull_request", "number"])
                .or_else(|| ji64(p, &["number"]))
                .unwrap_or(0);
            let title = jstr(p, &["pull_request", "title"]).unwrap_or("Pull Request");
            let head = jstr(p, &["pull_request", "head", "ref"]).unwrap_or("head");
            let base = jstr(p, &["pull_request", "base", "ref"]).unwrap_or("main");
            let url = safe_https_url(jstr(p, &["pull_request", "html_url"]));
            build_integration_card(
                if default_name.is_empty() {
                    "GitHub"
                } else {
                    default_name
                },
                &format!("PR {}", action.to_ascii_uppercase()),
                &format!("#{num} {title}"),
                jstr(p, &["pull_request", "body"])
                    .map(|b| trunc(b, 220))
                    .as_deref(),
                url,
                vec![
                    field_val("Repository", repo),
                    field_val("Branch", &format!("{head} → {base}")),
                    field_val("Author", sender),
                    field_val("Action", action),
                ],
            )
        }
        "issues" => {
            let action = jstr(p, &["action"]).unwrap_or("updated");
            let num = ji64(p, &["issue", "number"]).unwrap_or(0);
            let title = jstr(p, &["issue", "title"]).unwrap_or("Issue");
            let url = safe_https_url(jstr(p, &["issue", "html_url"]));
            build_integration_card(
                if default_name.is_empty() {
                    "GitHub"
                } else {
                    default_name
                },
                &format!("ISSUE {}", action.to_ascii_uppercase()),
                &format!("#{num} {title}"),
                jstr(p, &["issue", "body"])
                    .map(|b| trunc(b, 220))
                    .as_deref(),
                url,
                vec![
                    field_val("Repository", repo),
                    field_val("Author", sender),
                    field_val("Action", action),
                ],
            )
        }
        "release" => {
            let action = jstr(p, &["action"]).unwrap_or("published");
            let tag = jstr(p, &["release", "tag_name"]).unwrap_or("v0.0.0");
            let name = jstr(p, &["release", "name"]).unwrap_or(tag);
            let url = safe_https_url(jstr(p, &["release", "html_url"]));
            build_integration_card(
                if default_name.is_empty() {
                    "GitHub"
                } else {
                    default_name
                },
                &format!("RELEASE {}", action.to_ascii_uppercase()),
                &format!("{repo} · {name} ({tag})"),
                jstr(p, &["release", "body"])
                    .map(|b| trunc(b, 220))
                    .as_deref(),
                url,
                vec![
                    field_val("Repository", repo),
                    field_val("Tag", tag),
                    field_val("Publisher", sender),
                ],
            )
        }
        other => build_integration_card(
            if default_name.is_empty() {
                "GitHub"
            } else {
                default_name
            },
            &format!("GITHUB {}", other.to_ascii_uppercase()),
            &format!("{repo} · {other}"),
            jstr(p, &["zen"]),
            safe_https_url(jstr(p, &["repository", "html_url"])),
            vec![field_val("Sender", sender)],
        ),
    }
}

fn format_gitlab_webhook(headers: &HeaderMap, p: &Value, default_name: &str) -> ApiResult<Value> {
    let event = header_str(headers, "x-gitlab-event")
        .or_else(|| jstr(p, &["object_kind"]))
        .unwrap_or("event");
    let project = jstr(p, &["project", "path_with_namespace"])
        .or_else(|| jstr(p, &["project", "name"]))
        .unwrap_or("gitlab-project");
    let actor = jstr(p, &["user", "username"])
        .or_else(|| jstr(p, &["user_username"]))
        .or_else(|| jstr(p, &["user_name"]))
        .unwrap_or("gitlab");
    match event {
        "Push Hook" | "push" => {
            let branch = jstr(p, &["ref"])
                .unwrap_or("main")
                .trim_start_matches("refs/heads/");
            let total = ji64(p, &["total_commits_count"]).unwrap_or(0);
            let msg = p
                .get("commits")
                .and_then(Value::as_array)
                .and_then(|c| c.last())
                .and_then(|c| jstr(c, &["title"]).or_else(|| jstr(c, &["message"])))
                .unwrap_or("Commits pushed");
            build_integration_card(
                if default_name.is_empty() {
                    "GitLab"
                } else {
                    default_name
                },
                "GITLAB PUSH",
                &format!("{project} · {total} commit(s) to {branch}"),
                Some(msg),
                safe_https_url(jstr(p, &["project", "web_url"])),
                vec![
                    field_val("Project", project),
                    field_val("Branch", branch),
                    field_val("Author", actor),
                ],
            )
        }
        "Merge Request Hook" | "merge_request" => {
            let iid = ji64(p, &["object_attributes", "iid"]).unwrap_or(0);
            let title = jstr(p, &["object_attributes", "title"]).unwrap_or("Merge Request");
            let state = jstr(p, &["object_attributes", "action"])
                .or_else(|| jstr(p, &["object_attributes", "state"]))
                .unwrap_or("updated");
            let src = jstr(p, &["object_attributes", "source_branch"]).unwrap_or("src");
            let dst = jstr(p, &["object_attributes", "target_branch"]).unwrap_or("main");
            build_integration_card(
                if default_name.is_empty() {
                    "GitLab"
                } else {
                    default_name
                },
                &format!("MR {}", state.to_ascii_uppercase()),
                &format!("!{iid} {title}"),
                jstr(p, &["object_attributes", "description"])
                    .map(|s| trunc(s, 220))
                    .as_deref(),
                safe_https_url(jstr(p, &["object_attributes", "url"])),
                vec![
                    field_val("Project", project),
                    field_val("Branch", &format!("{src} → {dst}")),
                    field_val("Author", actor),
                ],
            )
        }
        "Issue Hook" | "issue" => {
            let iid = ji64(p, &["object_attributes", "iid"]).unwrap_or(0);
            let title = jstr(p, &["object_attributes", "title"]).unwrap_or("Issue");
            let action = jstr(p, &["object_attributes", "action"]).unwrap_or("updated");
            build_integration_card(
                if default_name.is_empty() {
                    "GitLab"
                } else {
                    default_name
                },
                &format!("ISSUE {}", action.to_ascii_uppercase()),
                &format!("#{iid} {title}"),
                jstr(p, &["object_attributes", "description"])
                    .map(|s| trunc(s, 220))
                    .as_deref(),
                safe_https_url(jstr(p, &["object_attributes", "url"])),
                vec![field_val("Project", project), field_val("Author", actor)],
            )
        }
        "Pipeline Hook" | "pipeline" => {
            let pid = ji64(p, &["object_attributes", "id"]).unwrap_or(0);
            let status = jstr(p, &["object_attributes", "status"]).unwrap_or("running");
            let ref_name = jstr(p, &["object_attributes", "ref"]).unwrap_or("main");
            let url = safe_https_url(jstr(p, &["project", "web_url"]))
                .map(|u| format!("{}/-/pipelines/{pid}", u.trim_end_matches('/')));
            build_integration_card(
                if default_name.is_empty() {
                    "GitLab"
                } else {
                    default_name
                },
                &format!("PIPELINE {}", status.to_ascii_uppercase()),
                &format!("{project} · Pipeline #{pid} ({status})"),
                None,
                url,
                vec![
                    field_val("Project", project),
                    field_val("Ref", ref_name),
                    field_val("Status", status),
                    field_val("Triggered by", actor),
                ],
            )
        }
        other => build_integration_card(
            if default_name.is_empty() {
                "GitLab"
            } else {
                default_name
            },
            &format!("GITLAB {}", other.to_ascii_uppercase()),
            &format!("{project} · {other}"),
            None,
            safe_https_url(jstr(p, &["project", "web_url"])),
            vec![field_val("Actor", actor)],
        ),
    }
}

fn format_linear_webhook(p: &Value, default_name: &str) -> ApiResult<Value> {
    let kind = jstr(p, &["type"]).unwrap_or("Issue");
    let action = jstr(p, &["action"]).unwrap_or("update");
    let url = safe_https_url(jstr(p, &["url"]).or_else(|| jstr(p, &["data", "url"])));
    if kind.eq_ignore_ascii_case("Comment") {
        let ident = jstr(p, &["data", "issue", "identifier"]).unwrap_or("Issue");
        let issue_title = jstr(p, &["data", "issue", "title"]).unwrap_or("");
        let body = jstr(p, &["data", "body"]).unwrap_or("New comment");
        let author = jstr(p, &["data", "user", "name"]).unwrap_or("Linear");
        return build_integration_card(
            if default_name.is_empty() {
                "Linear"
            } else {
                default_name
            },
            &format!("LINEAR COMMENT {}", action.to_ascii_uppercase()),
            format!("{ident} {issue_title}").trim(),
            Some(body),
            url,
            vec![field_val("Issue", ident), field_val("Author", author)],
        );
    }
    let ident = jstr(p, &["data", "identifier"]).unwrap_or("LIN");
    let title = jstr(p, &["data", "title"]).unwrap_or("Linear Issue");
    let state = jstr(p, &["data", "state", "name"]).unwrap_or("Open");
    let team = jstr(p, &["data", "team", "name"]).unwrap_or("Engineering");
    let assignee = jstr(p, &["data", "assignee", "name"]).unwrap_or("Unassigned");
    build_integration_card(
        if default_name.is_empty() {
            "Linear"
        } else {
            default_name
        },
        &format!("LINEAR {}", action.to_ascii_uppercase()),
        &format!("{ident} · {title}"),
        jstr(p, &["data", "description"])
            .map(|s| trunc(s, 220))
            .as_deref(),
        url,
        vec![
            field_val("Team", team),
            field_val("State", state),
            field_val("Assignee", assignee),
            field_val("Action", action),
        ],
    )
}

fn format_sentry_webhook(p: &Value, default_name: &str) -> ApiResult<Value> {
    let action = jstr(p, &["action"]).unwrap_or("triggered");
    let title = jstr(p, &["data", "issue", "title"])
        .or_else(|| jstr(p, &["data", "event", "title"]))
        .or_else(|| jstr(p, &["event", "title"]))
        .or_else(|| jstr(p, &["message"]))
        .unwrap_or("Sentry Alert");
    let level = jstr(p, &["data", "issue", "level"])
        .or_else(|| jstr(p, &["data", "event", "level"]))
        .or_else(|| jstr(p, &["level"]))
        .unwrap_or("error");
    let project = jstr(p, &["data", "issue", "project", "slug"])
        .or_else(|| jstr(p, &["project_slug"]))
        .or_else(|| jstr(p, &["project"]))
        .unwrap_or("sentry");
    let culprit = jstr(p, &["data", "issue", "culprit"])
        .or_else(|| jstr(p, &["culprit"]))
        .unwrap_or("");
    let short_id = jstr(p, &["data", "issue", "shortId"]).unwrap_or("ALERT");
    let url = safe_https_url(
        jstr(p, &["data", "issue", "permalink"])
            .or_else(|| jstr(p, &["data", "event", "web_url"]))
            .or_else(|| jstr(p, &["url"])),
    );
    let mut fields = vec![
        field_val("Project", project),
        field_val("Level", &level.to_ascii_uppercase()),
        field_val("Issue", short_id),
        field_val("Action", action),
    ];
    if !culprit.is_empty() {
        fields.push(field_val("Culprit", culprit));
    }
    build_integration_card(
        if default_name.is_empty() {
            "Sentry"
        } else {
            default_name
        },
        &format!("SENTRY {}", level.to_ascii_uppercase()),
        title,
        (!culprit.is_empty()).then_some(culprit),
        url,
        fields,
    )
}

pub fn normalize_provider_webhook_payload(
    hook: &ResolvedWebhook,
    headers: &HeaderMap,
    payload: &Value,
    allow_blocks: bool,
) -> ApiResult<Value> {
    normalize_provider_webhook_payload_with_opts(hook, headers, payload, allow_blocks, false)
}

pub fn normalize_provider_webhook_payload_with_opts(
    hook: &ResolvedWebhook,
    headers: &HeaderMap,
    payload: &Value,
    allow_blocks: bool,
    allow_http_local: bool,
) -> ApiResult<Value> {
    normalize_provider_webhook_payload_with_limit(
        hook,
        headers,
        payload,
        allow_blocks,
        allow_http_local,
        crate::models::DEFAULT_MAX_MESSAGE_CHARS,
    )
}

pub fn normalize_provider_webhook_payload_with_limit(
    hook: &ResolvedWebhook,
    headers: &HeaderMap,
    payload: &Value,
    allow_blocks: bool,
    allow_http_local: bool,
    max_message_chars: usize,
) -> ApiResult<Value> {
    match hook.provider.as_str() {
        "github" => format_github_webhook(headers, payload, &hook.name),
        "gitlab" => format_gitlab_webhook(headers, payload, &hook.name),
        "linear" => format_linear_webhook(payload, &hook.name),
        "sentry" => format_sentry_webhook(payload, &hook.name),
        _ => normalize_slack_webhook_payload_with_limit(
            payload,
            &hook.name,
            allow_blocks,
            allow_http_local,
            max_message_chars,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_slack_mrkdwn_links_and_classic_attachments() {
        let payload = json!({
            "username": "GitHub Actions",
            "text": "Build failed on <https://github.com/acme/oarchat/actions/runs/99|Run #99>",
            "attachments": [
                {
                    "color": "danger",
                    "title": "CI / rust-test",
                    "text": "1 test failed in backend",
                    "fields": [
                        { "title": "Branch", "value": "main", "short": true },
                        { "title": "Commit", "value": "<https://github.com/acme/oarchat/commit/abc|abc1234>", "short": true }
                    ]
                }
            ]
        });

        let body = normalize_slack_webhook_payload(&payload, "CI Hook").unwrap();
        assert_eq!(body["sender_name"], "GitHub Actions");
        assert!(
            body["text"]
                .as_str()
                .unwrap()
                .contains("[Run #99](https://github.com/acme/oarchat/actions/runs/99)")
        );
        let blocks = body["blocks"].as_array().unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0]["type"], "card");
        assert_eq!(blocks[0]["title"], "CI / rust-test");
        assert!(
            body["search_text"]
                .as_str()
                .unwrap()
                .contains("CI / rust-test")
        );
    }

    #[test]
    fn converts_slack_block_kit_payload_without_top_level_text() {
        let payload = json!({
            "blocks": [
                {
                    "type": "header",
                    "text": { "type": "plain_text", "text": "Production Deploy Succeeded" }
                },
                {
                    "type": "section",
                    "fields": [
                        { "type": "mrkdwn", "text": "*Environment*\nus-east-1" },
                        { "type": "mrkdwn", "text": "*Version*\nv1.0.0" }
                    ]
                },
                { "type": "divider" }
            ]
        });

        let body = normalize_slack_webhook_payload(&payload, "Deploy Bot").unwrap();
        assert_eq!(body["sender_name"], "Deploy Bot");
        let blocks = body["blocks"].as_array().unwrap();
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[0]["type"], "section");
        assert_eq!(blocks[1]["type"], "fields");
        assert_eq!(blocks[2]["type"], "divider");
        assert!(
            body["search_text"]
                .as_str()
                .unwrap()
                .contains("Production Deploy Succeeded")
        );
    }

    #[test]
    fn blocks_v2_disabled_rejects_webhook_cards_while_allowing_plain_text() {
        let with_blocks = json!({
            "text": "Deploy",
            "blocks": [
                { "type": "header", "text": { "type": "plain_text", "text": "Release v2" } }
            ]
        });
        let err = normalize_slack_webhook_payload_with_flags(&with_blocks, "CI", false)
            .expect_err("blocks payload must be rejected when Blocks v2 flag is disabled");
        assert!(matches!(
            err,
            ApiError::BadRequest {
                code: "feature_disabled",
                ..
            }
        ));

        let with_attachments = json!({
            "attachments": [
                { "color": "good", "title": "Green build", "text": "All passed" }
            ]
        });
        let att_err = normalize_slack_webhook_payload_with_flags(&with_attachments, "CI", false)
            .expect_err("attachment cards must be rejected when Blocks v2 flag is disabled");
        assert!(matches!(
            att_err,
            ApiError::BadRequest {
                code: "feature_disabled",
                ..
            }
        ));

        let plain = json!({ "text": "Plain webhook update" });
        let ok = normalize_slack_webhook_payload_with_flags(&plain, "CI", false)
            .expect("plain-text incoming webhooks must still succeed when Blocks v2 is off");
        assert_eq!(ok["text"], "Plain webhook update");
        assert!(ok.get("blocks").is_none());
    }

    #[test]
    fn parse_webhook_json_bounded_rejects_deeply_nested_dos_payload_safely() {
        let mut deep = Vec::new();
        for _ in 0..200 {
            deep.extend_from_slice(br#"{"a":"#);
        }
        deep.extend_from_slice(b"1");
        deep.extend(std::iter::repeat_n(b'}', 200));
        let err = parse_webhook_json_bounded(&deep).expect_err("deeply nested JSON must fail");
        assert_eq!(err.code(), "webhook_payload_too_deep");

        // Braces inside string literals must not count toward nesting depth.
        let string_braces = br#"{"text":"{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{{}}"}"#;
        let parsed = parse_webhook_json_bounded(string_braces).expect("string braces are safe");
        assert!(parsed.is_object());
    }

    #[test]
    fn converts_icon_emoji_rich_text_actions_image_and_structured_card() {
        let payload = json!({
            "username": "Sentry Alerts",
            "icon_emoji": ":rotating_light:",
            "blocks": [
                {
                    "type": "rich_text",
                    "elements": [
                        {
                            "type": "rich_text_section",
                            "elements": [
                                { "type": "text", "text": "Spike detected in " },
                                { "type": "link", "url": "https://sentry.io/issues/1", "text": "api-eu-west" }
                            ]
                        }
                    ]
                },
                {
                    "type": "actions",
                    "elements": [
                        {
                            "type": "button",
                            "text": { "type": "plain_text", "text": "Inspect" },
                            "url": "https://sentry.io/issues/1"
                        }
                    ]
                },
                {
                    "type": "image",
                    "title": { "type": "plain_text", "text": "Latency Graph" },
                    "image_url": "https://cdn.example.com/graph.png"
                }
            ]
        });
        let body = normalize_slack_webhook_payload(&payload, "Fallback").unwrap();
        assert_eq!(body["icon_emoji"], "🚨");
        assert_eq!(body["sender_name"], "Sentry Alerts");
        let blocks = body["blocks"].as_array().unwrap();
        assert_eq!(blocks.len(), 3);
        assert!(
            blocks[0]["text"]
                .as_str()
                .unwrap()
                .contains("[api-eu-west](https://sentry.io/issues/1)")
        );
        assert!(
            blocks[1]["text"]
                .as_str()
                .unwrap()
                .contains("[Inspect](https://sentry.io/issues/1)")
        );
        assert!(
            blocks[2]["text"]
                .as_str()
                .unwrap()
                .contains("[Latency Graph](https://cdn.example.com/graph.png)")
        );

        let card_payload = json!({
            "username": "KPI Bot",
            "icon_emoji": "📊",
            "card": {
                "template": "kpi_metric",
                "title": "Daily Traffic",
                "kpis": [{ "label": "UV", "value": "18,420", "delta": "+14%", "delta_tone": "positive" }]
            }
        });
        let card_body = normalize_slack_webhook_payload(&card_payload, "KPI").unwrap();
        assert_eq!(card_body["icon_emoji"], "📊");
        assert_eq!(card_body["card"]["template"], "kpi_metric");
        assert!(
            card_body["search_text"]
                .as_str()
                .unwrap()
                .contains("Daily Traffic")
        );

        // Slack attachment with modern Tailwind hex `#DC2626` must synthesize a danger kv_summary card
        let hex_alert = json!({
            "username": "Alertmanager",
            "attachments": [{
                "color": "#DC2626",
                "title": "EU DB Primary CPU > 95%",
                "text": "Sustained for 5m",
                "fields": [{ "title": "Cluster", "value": "eu-west-1" }]
            }]
        });
        let alert_body = normalize_slack_webhook_payload(&hex_alert, "Alerts").unwrap();
        assert_eq!(alert_body["card"]["template"], "kv_summary");
        assert_eq!(alert_body["card"]["tone"], "danger");
        assert_eq!(alert_body["card"]["title"], "EU DB Primary CPU > 95%");
        assert_eq!(alert_body["card"]["fields"][0]["value"], "eu-west-1");

        // Official GitHub formatter must populate `body.card` alongside `body.blocks`
        let mut gh_hdrs = HeaderMap::new();
        gh_hdrs.insert("x-github-event", "pull_request".parse().unwrap());
        let gh_payload = json!({
            "action": "merged",
            "repository": { "full_name": "OarChat/OarChat" },
            "sender": { "login": "alice" },
            "pull_request": {
                "number": 210,
                "title": "Fix action card TOCTOU",
                "head": { "ref": "fix/card" },
                "base": { "ref": "main" },
                "html_url": "https://github.com/OarChat/OarChat/pull/210"
            }
        });
        let gh_body = format_github_webhook(&gh_hdrs, &gh_payload, "GitHub").unwrap();
        assert_eq!(gh_body["card"]["template"], "kv_summary");
        assert_eq!(gh_body["card"]["tone"], "success");
        assert_eq!(gh_body["card"]["badge"], "PR MERGED");
        assert_eq!(gh_body["card"]["fields"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn slack_non_ascii_color_never_panics_and_null_card_is_ignored() {
        // Non-ASCII hex color must not panic on UTF-8 char boundary (#13)
        let payload = json!({
            "text": "Alert body",
            "card": null,
            "attachments": [{
                "color": "#中文颜色",
                "title": "Unicode Color Test",
                "text": "Safe fallback"
            }]
        });
        let body = normalize_slack_webhook_payload(&payload, "Hook").unwrap();
        assert_eq!(body["card"]["title"], "Unicode Color Test");
        assert_eq!(body["card"]["tone"], "neutral");
    }

    #[test]
    fn incoming_webhook_preserves_long_messages_up_to_configured_40k_limit() {
        let long_text = "w".repeat(18_500);
        let payload = json!({ "text": long_text });
        let body = normalize_slack_webhook_payload_with_limit(
            &payload,
            "Deploy Bot",
            true,
            false,
            crate::models::DEFAULT_MAX_MESSAGE_CHARS,
        )
        .expect("18.5k webhook message must pass 40k limit");
        assert_eq!(body["text"].as_str().unwrap().chars().count(), 18_500);
        assert_eq!(
            body["search_text"].as_str().unwrap().chars().count(),
            crate::models::MAX_SEARCH_TEXT_INDEX_CHARS
        );
    }
}
