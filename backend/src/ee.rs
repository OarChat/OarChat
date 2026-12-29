//! Open-Core (`ee/`) Ed25519 Offline License Runtime, Official Issuance & Relay Revocation Sync.
//!
//! Strict guarantees:
//! - 100% local offline Ed25519 verification via `oarchat-license` (zero mandatory phone-home).
//! - Expiry enters 14-day grace period, then smoothly falls back to AGPLv3 Community without
//!   ever locking or deleting channels, messages, files, or exports.
//! - Supports env loading (`OARCHAT_LICENSE_FILE` / `OARCHAT_LICENSE_KEY`, air-gapped friendly)
//!   as well as self-hosted Ops Console DB installation (`instance_license_state`).
//! - Official operator / Waffo side supports Ed25519 `.oar-license` issuance and instant JTI
//!   revocation on refund/chargeback with best-effort sync to `oarchat-push-relay`.

use crate::error::{ApiError, ApiResult};
use chrono::{DateTime, Duration, Utc};
use oarchat_license::{
    DEFAULT_GRACE_DAYS, DEFAULT_OFFICIAL_PUBLIC_KEY_B64, LicenseCapabilities, LicensePayload,
    LicenseStatus, LicenseTier, VerifiedLicense, normalize_license_blob, parse_public_key_bytes,
    parse_signing_key, public_key_b64_from_signing_key, sign_license, verify_offline,
    verify_signature_and_decode_payload,
};
use oarchat_protocol::ops::{
    OpsIssuedLicenseItem, OpsLicenseCapabilitiesDto, OpsLicensePanelResponse, OpsLicenseStatusDto,
    OpsPushRelayNoticeDto, OpsRevokedLicenseItem,
};
use ring::signature::Ed25519KeyPair;
use serde_json::json;
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::sync::Arc;
use uuid::Uuid;

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Loads the optional official Ed25519 signing keypair from `OARCHAT_LICENSE_SIGNING_KEY`
/// or `OARCHAT_LICENSE_SIGNING_KEY_FILE`.
pub fn load_signing_key_from_env() -> Option<Ed25519KeyPair> {
    let raw = env_nonempty("OARCHAT_LICENSE_SIGNING_KEY").or_else(|| {
        env_nonempty("OARCHAT_LICENSE_SIGNING_KEY_FILE")
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    })?;
    match parse_signing_key(&raw) {
        Ok(kp) => Some(kp),
        Err(err) => {
            tracing::warn!(%err, "OARCHAT_LICENSE_SIGNING_KEY is invalid; license issuance disabled");
            None
        }
    }
}

/// Resolves the 32-byte Ed25519 public key used for offline `.oar-license` verification.
/// Priority: explicit override -> `OARCHAT_LICENSE_PUBLIC_KEY` -> derived from
/// `OARCHAT_LICENSE_SIGNING_KEY` -> compiled-in `DEFAULT_OFFICIAL_PUBLIC_KEY_B64`.
pub fn resolve_verifying_public_key(override_pk: Option<[u8; 32]>) -> [u8; 32] {
    if let Some(pk) = override_pk {
        return pk;
    }
    if let Some(raw_pk) = env_nonempty("OARCHAT_LICENSE_PUBLIC_KEY") {
        match parse_public_key_bytes(&raw_pk) {
            Ok(pk) => return pk,
            Err(err) => {
                tracing::warn!(%err, "OARCHAT_LICENSE_PUBLIC_KEY invalid; falling back");
            }
        }
    }
    if let Some(raw_sk) = env_nonempty("OARCHAT_LICENSE_SIGNING_KEY")
        && let Ok(pub_b64) = public_key_b64_from_signing_key(&raw_sk)
        && let Ok(pk) = parse_public_key_bytes(&pub_b64)
    {
        return pk;
    }
    parse_public_key_bytes(DEFAULT_OFFICIAL_PUBLIC_KEY_B64)
        .expect("compiled-in default Ed25519 public key must decode to 32 bytes")
}

pub fn capabilities_to_dto(cap: &LicenseCapabilities) -> OpsLicenseCapabilitiesDto {
    OpsLicenseCapabilitiesDto {
        push_relay_monthly_limit: cap.push_relay_monthly_limit,
        magic_link_single_channel: cap.magic_link_single_channel,
        magic_link_multi_channel: cap.magic_link_multi_channel,
        ee_integrations: cap.ee_integrations,
        sso_scim: cap.sso_scim,
        offboarding_kill_switch: cap.offboarding_kill_switch,
        siem_audit_export: cap.siem_audit_export,
        white_label_login: cap.white_label_login,
        air_gapped_offline: cap.air_gapped_offline,
    }
}

fn community_status(source: &str, verify_error: Option<String>) -> OpsLicenseStatusDto {
    OpsLicenseStatusDto {
        status: LicenseStatus::Community.as_str().into(),
        effective_tier: LicenseTier::Community.as_str().into(),
        source: source.into(),
        jti: None,
        licensed_tier: None,
        instance_id: None,
        customer_name: None,
        customer_email: None,
        issued_at: None,
        expires_at: None,
        grace_ends_at: None,
        grace_days: DEFAULT_GRACE_DAYS,
        in_grace_period: false,
        air_gapped: false,
        days_until_expiry: None,
        installed_at: None,
        installed_by_email: None,
        verify_error,
        capabilities: capabilities_to_dto(&LicenseCapabilities::for_tier(
            LicenseTier::Community,
            false,
        )),
    }
}

fn verified_to_dto(
    verified: &VerifiedLicense,
    source: &str,
    installed_at: Option<DateTime<Utc>>,
    installed_by_email: Option<String>,
) -> OpsLicenseStatusDto {
    OpsLicenseStatusDto {
        status: verified.status.as_str().into(),
        effective_tier: verified.effective_tier.as_str().into(),
        source: source.into(),
        jti: Some(verified.payload.jti.to_string()),
        licensed_tier: Some(verified.payload.tier.as_str().into()),
        instance_id: Some(verified.payload.instance_id.clone()),
        customer_name: Some(verified.payload.customer_name.clone()),
        customer_email: Some(verified.payload.customer_email.clone()),
        issued_at: Some(verified.payload.issued_at.to_rfc3339()),
        expires_at: Some(verified.payload.expires_at.to_rfc3339()),
        grace_ends_at: Some(verified.grace_ends_at.to_rfc3339()),
        grace_days: verified.payload.grace_days,
        in_grace_period: verified.in_grace_period,
        air_gapped: verified.payload.air_gapped,
        days_until_expiry: Some(verified.days_until_expiry),
        installed_at: installed_at.map(|t| t.to_rfc3339()),
        installed_by_email,
        verify_error: None,
        capabilities: capabilities_to_dto(&verified.capabilities),
    }
}

/// Extracts the declared `instance_id` from a raw `.oar-license` payload without failing if
/// expired, used to preserve legacy commercial license `instance_id` bindings during push-relay
/// identity auto-migration.
pub fn parse_license_instance_id_hint(raw_blob: &str) -> Option<String> {
    let pk = resolve_verifying_public_key(None);
    let payload = verify_signature_and_decode_payload(raw_blob, &pk).ok()?;
    let id = payload.instance_id.trim();
    if id.is_empty() || id == "*" {
        None
    } else {
        Some(id.to_string())
    }
}

/// Loads the currently active raw `.oar-license` blob (if any) from env or DB.
/// Used by the push relay dispatcher so self-hosted Pro/Business instances automatically
/// present their signed `.oar-license` without any extra operator step.
pub async fn load_active_raw_license_blob(
    pool: &PgPool,
) -> ApiResult<Option<(String, &'static str, Option<DateTime<Utc>>, Option<String>)>> {
    if let Some(path) = env_nonempty("OARCHAT_LICENSE_FILE") {
        match std::fs::read_to_string(&path) {
            Ok(raw) if !raw.trim().is_empty() => {
                return Ok(Some((normalize_license_blob(&raw), "env_file", None, None)));
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(%path, %err, "failed to read OARCHAT_LICENSE_FILE; falling back");
            }
        }
    }
    if let Some(raw) = env_nonempty("OARCHAT_LICENSE_KEY") {
        return Ok(Some((normalize_license_blob(&raw), "env_key", None, None)));
    }
    let row = sqlx::query(
        "SELECT license_blob, installed_at, installed_by_email
         FROM instance_license_state
         WHERE id = 1",
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| {
        (
            normalize_license_blob(&r.get::<String, _>("license_blob")),
            "db",
            Some(r.get::<DateTime<Utc>, _>("installed_at")),
            r.get::<Option<String>, _>("installed_by_email"),
        )
    }))
}

/// Checks whether `jti` has been revoked in `revoked_license_jtis`.
async fn is_license_jti_revoked(pool: &PgPool, jti: Uuid) -> ApiResult<bool> {
    let revoked: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM revoked_license_jtis WHERE jti = $1)")
            .bind(jti)
            .fetch_one(pool)
            .await?;
    Ok(revoked)
}

/// Checks inside an existing transaction whether the active instance `.oar-license` (env or DB)
/// is cryptographically valid, unrevoked, and grants `ee_integrations` (official integrations).
pub(crate) async fn instance_license_allows_official_integrations_in_tx(
    tx: &mut Transaction<'_, Postgres>,
) -> ApiResult<bool> {
    let raw_blob = if let Some(path) = env_nonempty("OARCHAT_LICENSE_FILE") {
        std::fs::read_to_string(&path)
            .ok()
            .map(|raw| normalize_license_blob(&raw))
            .filter(|s| !s.is_empty())
    } else {
        None
    }
    .or_else(|| env_nonempty("OARCHAT_LICENSE_KEY").map(|raw| normalize_license_blob(&raw)))
    .or(
        match sqlx::query_scalar::<_, String>(
            "SELECT license_blob FROM instance_license_state WHERE id = 1",
        )
        .fetch_optional(&mut **tx)
        .await?
        {
            Some(raw) => {
                let norm = normalize_license_blob(&raw);
                (!norm.is_empty()).then_some(norm)
            }
            None => None,
        },
    );
    let Some(blob) = raw_blob else {
        return Ok(false);
    };
    let expected_inst: Option<String> = sqlx::query_scalar::<_, Option<String>>(
        "SELECT config_public->>'relay_instance_id' FROM platform_settings WHERE domain = 'push'",
    )
    .fetch_optional(&mut **tx)
    .await?
    .flatten()
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
    let pk = resolve_verifying_public_key(None);
    let Ok(verified) = verify_offline(&blob, &pk, expected_inst.as_deref(), Utc::now()) else {
        return Ok(false);
    };
    let revoked: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM revoked_license_jtis WHERE jti = $1)")
            .bind(verified.payload.jti)
            .fetch_one(&mut **tx)
            .await?;
    Ok(!revoked && verified.capabilities.ee_integrations)
}

/// Loads and verifies the active `.oar-license` 100% locally offline at `now`.
/// Never errors or blocks operations on expiry or invalid env blobs; falls back to Community.
pub async fn load_effective_license_at(
    pool: &PgPool,
    expected_instance_id: Option<&str>,
    pk_override: Option<[u8; 32]>,
    now: DateTime<Utc>,
) -> ApiResult<OpsLicenseStatusDto> {
    let Some((blob, source, installed_at, installed_by_email)) =
        load_active_raw_license_blob(pool).await?
    else {
        return Ok(community_status("none", None));
    };
    let pk = resolve_verifying_public_key(pk_override);
    match verify_offline(&blob, &pk, expected_instance_id, now) {
        Ok(verified) => {
            if is_license_jti_revoked(pool, verified.payload.jti).await? {
                return Ok(community_status(source, Some("license_revoked".into())));
            }
            Ok(verified_to_dto(
                &verified,
                source,
                installed_at,
                installed_by_email,
            ))
        }
        Err(err) => Ok(community_status(source, Some(err.to_string()))),
    }
}

/// Validates an operator-supplied `.oar-license` blob offline and installs it into
/// `instance_license_state` (`id = 1`).
pub async fn install_license_in_db(
    pool: &PgPool,
    raw_blob: &str,
    expected_instance_id: Option<&str>,
    pk_override: Option<[u8; 32]>,
    installed_by_email: Option<&str>,
    now: DateTime<Utc>,
) -> ApiResult<OpsLicenseStatusDto> {
    let cleaned = normalize_license_blob(raw_blob);
    if cleaned.is_empty() {
        return Err(ApiError::bad_request(
            "invalid_license_key",
            "请粘贴有效的 .oar-license 商业授权内容",
        ));
    }
    let pk = resolve_verifying_public_key(pk_override);
    let verified = verify_offline(&cleaned, &pk, expected_instance_id, now).map_err(|err| {
        ApiError::bad_request("invalid_license_key", format!("授权文件验签失败：{err}"))
    })?;
    if is_license_jti_revoked(pool, verified.payload.jti).await? {
        return Err(ApiError::bad_request(
            "license_revoked",
            "该商业授权已被吊销，无法安装",
        ));
    }
    sqlx::query(
        "INSERT INTO instance_license_state (id, license_blob, installed_by_email, installed_at, updated_at)
         VALUES (1, $1, $2, now(), now())
         ON CONFLICT (id) DO UPDATE SET
             license_blob = EXCLUDED.license_blob,
             installed_by_email = EXCLUDED.installed_by_email,
             installed_at = now(),
             updated_at = now()",
    )
    .bind(&cleaned)
    .bind(installed_by_email)
    .execute(pool)
    .await?;
    Ok(verified_to_dto(
        &verified,
        "db",
        Some(now),
        installed_by_email.map(str::to_string),
    ))
}

/// Removes the DB-installed `.oar-license`, cleanly reverting the instance to Community (unless
/// an env var license is configured). Never affects workspace data or messages.
pub async fn remove_license_in_db(pool: &PgPool) -> ApiResult<bool> {
    let res = sqlx::query("DELETE FROM instance_license_state WHERE id = 1")
        .execute(pool)
        .await?;
    Ok(res.rows_affected() > 0)
}

#[derive(Debug, Clone)]
pub struct IssueLicenseParams {
    pub tier: LicenseTier,
    pub instance_id: String,
    pub customer_name: String,
    pub customer_email: String,
    pub duration_days: i64,
    pub grace_days: u32,
    pub air_gapped: bool,
    pub order_id: Option<String>,
    pub workspace_id: Option<Uuid>,
    pub issued_by_operator_id: Option<Uuid>,
    pub force_rotate_order: bool,
}

/// Signs a new `.oar-license` with `signing_key` and records it in `issued_licenses`.
/// If `order_id` already has a non-revoked license row and `force_rotate_order` is false (and the
/// requested expiry is not materially later), returns the existing row (idempotent). On subscription
/// renewal/recovery, supersedes the prior row cleanly before issuing a fresh `.oar-license`.
pub async fn issue_license_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    signing_key: &Ed25519KeyPair,
    params: IssueLicenseParams,
    now: DateTime<Utc>,
) -> ApiResult<OpsIssuedLicenseItem> {
    if !params.tier.is_commercial() {
        return Err(ApiError::bad_request(
            "invalid_license_tier",
            "商业授权级别仅支持 push_relay_addon、self_hosted_pro 或 self_hosted_business",
        ));
    }
    let duration_days = params.duration_days.clamp(1, 3650);
    let expires_at = now + Duration::days(duration_days);
    if let Some(ref oid) = params.order_id
        && !oid.trim().is_empty()
    {
        let clean_oid = oid.trim();
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtext('oarchat_license_order'), hashtext($1))",
        )
        .bind(clean_oid)
        .execute(&mut **tx)
        .await?;
        let hard_revoked: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM issued_licenses
                 WHERE order_id = $1
                   AND revoked_at IS NOT NULL
                   AND COALESCE(revoked_reason, '') <> 'superseded_by_renewal'
             ) OR EXISTS (
                 SELECT 1 FROM revoked_license_jtis
                 WHERE order_id = $1
                   AND COALESCE(reason, '') <> 'superseded_by_renewal'
             )",
        )
        .bind(clean_oid)
        .fetch_one(&mut **tx)
        .await?;
        if hard_revoked {
            return Err(ApiError::conflict(
                "license_order_revoked",
                "该订单的商业授权已被永久吊销，无法重新签发",
            ));
        }
        if let Some(existing) = sqlx::query(
            "SELECT jti, tier, instance_id, customer_name, customer_email, order_id,
                    issued_at, expires_at, grace_days, air_gapped, license_blob,
                    revoked_at, revoked_reason, created_at
             FROM issued_licenses
             WHERE order_id = $1 AND revoked_at IS NULL
             ORDER BY created_at DESC LIMIT 1
             FOR UPDATE",
        )
        .bind(clean_oid)
        .fetch_optional(&mut **tx)
        .await?
        {
            let existing_exp: DateTime<Utc> = existing.get("expires_at");
            let existing_tier: String = existing.get("tier");
            let needs_rotation = params.force_rotate_order
                || expires_at > existing_exp + Duration::days(1)
                || existing_tier != params.tier.as_str();
            if !needs_rotation {
                if let Some(ws_id) = params.workspace_id {
                    let existing_jti: Uuid = existing.get("jti");
                    let _ = sqlx::query(
                        "UPDATE issued_licenses SET workspace_id = COALESCE(workspace_id, $2) WHERE jti = $1",
                    )
                    .bind(existing_jti)
                    .bind(ws_id)
                    .execute(&mut **tx)
                    .await;
                }
                return Ok(row_to_issued_license_item(&existing));
            }
            // Supersede previous active row for this order so the partial unique index
            // `idx_issued_licenses_active_order_id_unique` allows inserting the renewed certificate.
            let old_jti: Uuid = existing.get("jti");
            sqlx::query(
                "UPDATE issued_licenses
                 SET revoked_at = now(),
                     revoked_reason = 'superseded_by_renewal'
                 WHERE jti = $1 AND revoked_at IS NULL",
            )
            .bind(old_jti)
            .execute(&mut **tx)
            .await?;
        }
    }

    let jti = Uuid::new_v4();
    let instance_id = {
        let t = params.instance_id.trim();
        if t.is_empty() {
            "*".to_string()
        } else {
            t.chars().take(128).collect()
        }
    };
    let grace_days = params.grace_days.min(90);
    let payload = LicensePayload {
        jti,
        tier: params.tier,
        instance_id: instance_id.clone(),
        customer_name: params.customer_name.trim().chars().take(160).collect(),
        customer_email: params.customer_email.trim().chars().take(254).collect(),
        issued_at: now,
        expires_at,
        grace_days,
        air_gapped: params.air_gapped,
        order_id: params
            .order_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
    };
    let blob = sign_license(&payload, signing_key)
        .map_err(|err| ApiError::Internal(anyhow::anyhow!("failed to sign .oar-license: {err}")))?;

    let row = sqlx::query(
        "INSERT INTO issued_licenses (
             jti, workspace_id, tier, instance_id, customer_name, customer_email, order_id,
             issued_at, expires_at, grace_days, air_gapped, license_blob, issued_by_operator_id
         )
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
         RETURNING jti, tier, instance_id, customer_name, customer_email, order_id,
                   issued_at, expires_at, grace_days, air_gapped, license_blob,
                   revoked_at, revoked_reason, created_at",
    )
    .bind(jti)
    .bind(params.workspace_id)
    .bind(params.tier.as_str())
    .bind(&payload.instance_id)
    .bind(&payload.customer_name)
    .bind(&payload.customer_email)
    .bind(&payload.order_id)
    .bind(payload.issued_at)
    .bind(payload.expires_at)
    .bind(i32::try_from(grace_days).unwrap_or(14))
    .bind(payload.air_gapped)
    .bind(&blob)
    .bind(params.issued_by_operator_id)
    .fetch_one(&mut **tx)
    .await?;

    Ok(row_to_issued_license_item(&row))
}

/// Auto-issues or renews an Ed25519 `.oar-license` inside a Waffo webhook transaction when a
/// `push_relay_addon`, `self_hosted_pro`, or `self_hosted_business` order activates/renews and
/// `OARCHAT_LICENSE_SIGNING_KEY` is configured on this official server.
#[allow(clippy::too_many_arguments)]
pub async fn maybe_auto_issue_for_waffo_order_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    plan_tier: &str,
    billing_period: &str,
    order_id: &str,
    workspace_id: Option<Uuid>,
    customer_email: Option<&str>,
    customer_name: Option<&str>,
    period_end: Option<DateTime<Utc>>,
    force_rotate: bool,
    now: DateTime<Utc>,
) -> ApiResult<Option<OpsIssuedLicenseItem>> {
    let Some(tier) = LicenseTier::parse(plan_tier).filter(|t| t.is_commercial()) else {
        return Ok(None);
    };
    let Some(kp) = load_signing_key_from_env() else {
        tracing::info!(
            order_id,
            tier = tier.as_str(),
            "self-hosted license order activated, but OARCHAT_LICENSE_SIGNING_KEY is not configured; skipping auto-issuance"
        );
        return Ok(None);
    };
    let default_days = if billing_period.eq_ignore_ascii_case("yearly") {
        365
    } else {
        31
    };
    let duration_days = period_end
        .map(|pe| (pe - now).num_days().max(1))
        .filter(|&d| d >= default_days - 2)
        .unwrap_or(default_days);
    match issue_license_in_tx(
        tx,
        &kp,
        IssueLicenseParams {
            tier,
            instance_id: "*".into(),
            customer_name: customer_name.unwrap_or("Self-Hosted Customer").into(),
            customer_email: customer_email.unwrap_or("").into(),
            duration_days,
            grace_days: DEFAULT_GRACE_DAYS,
            air_gapped: tier == LicenseTier::SelfHostedBusiness,
            order_id: Some(order_id.to_string()),
            workspace_id,
            issued_by_operator_id: None,
            force_rotate_order: force_rotate,
        },
        now,
    )
    .await
    {
        Ok(item) => Ok(Some(item)),
        Err(ApiError::Conflict {
            code: "license_order_revoked",
            ..
        }) => {
            tracing::warn!(
                order_id,
                tier = tier.as_str(),
                "refusing to auto-reissue .oar-license for hard-revoked Waffo order"
            );
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

/// Revokes a specific `jti` inside a DB transaction (recording into both `issued_licenses` and
/// `revoked_license_jtis`).
pub async fn revoke_license_jti_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    jti: Uuid,
    order_id: Option<&str>,
    reason: &str,
    revoked_by_operator_id: Option<Uuid>,
) -> ApiResult<bool> {
    let clean_reason = reason.trim();
    let final_reason = if clean_reason.is_empty() {
        "revoked"
    } else {
        clean_reason
    };
    let resolved_order_id: Option<String> = match order_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    {
        Some(oid) => Some(oid),
        None => sqlx::query_scalar("SELECT order_id FROM issued_licenses WHERE jti = $1")
            .bind(jti)
            .fetch_optional(&mut **tx)
            .await?
            .flatten()
            .map(|s: String| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    };
    if let Some(ref oid) = resolved_order_id {
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtext('oarchat_license_order'), hashtext($1))",
        )
        .bind(oid)
        .execute(&mut **tx)
        .await?;
    }
    sqlx::query(
        "UPDATE issued_licenses
         SET revoked_at = COALESCE(revoked_at, now()),
             revoked_reason = COALESCE(NULLIF($2, ''), revoked_reason)
         WHERE jti = $1",
    )
    .bind(jti)
    .bind(final_reason)
    .execute(&mut **tx)
    .await?;

    let inserted = sqlx::query(
        "INSERT INTO revoked_license_jtis (jti, order_id, reason, revoked_by_operator_id, revoked_at)
         VALUES ($1, $2, $3, $4, now())
         ON CONFLICT (jti) DO UPDATE SET
             reason = EXCLUDED.reason,
             order_id = COALESCE(revoked_license_jtis.order_id, EXCLUDED.order_id)",
    )
    .bind(jti)
    .bind(resolved_order_id.as_deref())
    .bind(final_reason)
    .bind(revoked_by_operator_id)
    .execute(&mut **tx)
    .await?;
    Ok(inserted.rows_affected() > 0)
}

/// Revokes every issued license linked to `order_id` (used on full refund or chargeback webhooks),
/// including any older JTI previously rotated via `superseded_by_renewal` that may still be within
/// its 379-day validity window.
/// Returns all revoked `jti` values so the caller can sync them to `oarchat-push-relay` post-commit.
pub async fn revoke_licenses_for_order_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    order_id: &str,
    reason: &str,
) -> ApiResult<Vec<Uuid>> {
    let clean_oid = order_id.trim();
    if !clean_oid.is_empty() {
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtext('oarchat_license_order'), hashtext($1))",
        )
        .bind(clean_oid)
        .execute(&mut **tx)
        .await?;
    }
    let jtis: Vec<Uuid> = sqlx::query_scalar(
        "SELECT jti FROM issued_licenses
         WHERE order_id = $1
           AND (revoked_at IS NULL OR revoked_reason = 'superseded_by_renewal')",
    )
    .bind(clean_oid)
    .fetch_all(&mut **tx)
    .await?;
    for &jti in &jtis {
        revoke_license_jti_in_tx(tx, jti, Some(clean_oid), reason, None).await?;
    }
    Ok(jtis)
}

const MAX_RELAY_REVOCATION_REASON_BYTES: usize = 512;

fn truncate_utf8_bytes(raw: &str, max_bytes: usize) -> &str {
    let trimmed = raw.trim();
    if trimmed.len() <= max_bytes {
        return trimmed;
    }
    let mut end = max_bytes;
    while end > 0 && !trimmed.is_char_boundary(end) {
        end -= 1;
    }
    &trimmed[..end]
}

fn is_non_retryable_relay_client_error(status: reqwest::StatusCode) -> bool {
    status.is_client_error()
        && !matches!(
            status,
            reqwest::StatusCode::UNAUTHORIZED
                | reqwest::StatusCode::FORBIDDEN
                | reqwest::StatusCode::REQUEST_TIMEOUT
                | reqwest::StatusCode::TOO_MANY_REQUESTS
        )
}

enum RelayRevocationSyncOutcome {
    Synced,
    Unconfigured,
    NonRetryableClientError {
        status: reqwest::StatusCode,
        body: String,
    },
}

async fn sync_revocation_to_relay_detailed(
    http: &reqwest::Client,
    pool: &PgPool,
    relay_url: &str,
    internal_secret: &str,
    jti: Uuid,
    reason: &str,
    app_env: &str,
) -> anyhow::Result<RelayRevocationSyncOutcome> {
    let base = relay_url.trim().trim_end_matches('/');
    if base.is_empty() || internal_secret.trim().is_empty() {
        return Ok(RelayRevocationSyncOutcome::Unconfigured);
    }
    let url = format!("{base}/internal/v1/revocations");
    let parsed = reqwest::Url::parse(&url)?;
    let allow_loopback = !crate::config::is_deployed_env(app_env);
    crate::net_guard::ensure_ssrf_safe_url(&parsed, allow_loopback)
        .map_err(|msg| anyhow::anyhow!("push relay revocation URL rejected: {msg}"))?;
    let bounded_reason = truncate_utf8_bytes(reason, MAX_RELAY_REVOCATION_REASON_BYTES);
    let resp = http
        .post(parsed)
        .bearer_auth(internal_secret.trim())
        .json(&json!({ "jti": jti, "reason": bounded_reason }))
        .send()
        .await?;
    if !resp.status().is_success() {
        let st = resp.status();
        let body = crate::net_guard::read_bounded_response_text(resp, 16 * 1024)
            .await
            .unwrap_or_default();
        if is_non_retryable_relay_client_error(st) {
            return Ok(RelayRevocationSyncOutcome::NonRetryableClientError {
                status: st,
                body: body.trim().to_string(),
            });
        }
        anyhow::bail!("push relay revocation returned {st}: {}", body.trim());
    }
    sqlx::query("UPDATE revoked_license_jtis SET synced_to_relay_at = now() WHERE jti = $1")
        .bind(jti)
        .execute(pool)
        .await?;
    Ok(RelayRevocationSyncOutcome::Synced)
}

pub async fn sync_revocation_to_relay_for_env(
    http: &reqwest::Client,
    pool: &PgPool,
    relay_url: &str,
    internal_secret: &str,
    jti: Uuid,
    reason: &str,
    app_env: &str,
) -> anyhow::Result<bool> {
    match sync_revocation_to_relay_detailed(
        http,
        pool,
        relay_url,
        internal_secret,
        jti,
        reason,
        app_env,
    )
    .await?
    {
        RelayRevocationSyncOutcome::Synced => Ok(true),
        RelayRevocationSyncOutcome::Unconfigured => Ok(false),
        RelayRevocationSyncOutcome::NonRetryableClientError { status, body } => {
            anyhow::bail!("push relay revocation returned {status}: {body}")
        }
    }
}

/// Pushes a JTI revocation notification to the configured official `oarchat-push-relay`
/// (`POST /internal/v1/revocations`) and stamps `synced_to_relay_at` on success.
pub async fn sync_revocation_to_relay(
    http: &reqwest::Client,
    pool: &PgPool,
    relay_url: &str,
    internal_secret: &str,
    jti: Uuid,
    reason: &str,
) -> anyhow::Result<bool> {
    let app_env = crate::config::current_app_env_fail_closed();
    sync_revocation_to_relay_for_env(
        http,
        pool,
        relay_url,
        internal_secret,
        jti,
        reason,
        &app_env,
    )
    .await
}

/// Periodically retries unsynced license JTI revocations (`revoked_license_jtis.synced_to_relay_at IS NULL`)
/// against the configured push relay so transient relay outages or crashes never drop revocations.
pub async fn sync_pending_relay_revocations(
    state: &crate::state::AppState,
) -> anyhow::Result<usize> {
    let Some(relay_url) = env_nonempty("PUSH_RELAY_URL") else {
        return Ok(0);
    };
    let Some(secret) = env_nonempty("PUSH_RELAY_INTERNAL_SECRET") else {
        return Ok(0);
    };
    let rows: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT jti, reason
         FROM revoked_license_jtis
         WHERE synced_to_relay_at IS NULL
         ORDER BY revoked_at ASC
         LIMIT 64",
    )
    .fetch_all(&state.db)
    .await?;
    if rows.is_empty() {
        return Ok(0);
    }
    let safe_http = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .dns_resolver(Arc::new(crate::net_guard::SsrfSafeDnsResolver::for_env(
            &state.app_env,
        )))
        .build()?;
    let mut synced = 0usize;
    let mut consecutive_failures = 0usize;
    for (jti, reason) in rows {
        match sync_revocation_to_relay_detailed(
            &safe_http,
            &state.db,
            &relay_url,
            &secret,
            jti,
            &reason,
            &state.app_env,
        )
        .await
        {
            Ok(RelayRevocationSyncOutcome::Synced) => {
                synced += 1;
                consecutive_failures = 0;
            }
            Ok(RelayRevocationSyncOutcome::Unconfigured) => break,
            Ok(RelayRevocationSyncOutcome::NonRetryableClientError { status, body }) => {
                // Non-retryable payload/client 4xx (e.g., 400/413/422) must not trip the
                // relay-outage circuit breaker and head-of-line block newer unsynced revocations.
                tracing::warn!(
                    %jti,
                    %status,
                    %body,
                    "push relay rejected revocation payload with non-retryable 4xx; skipping row without tripping outage breaker"
                );
            }
            Err(err) => {
                tracing::warn!(%jti, %err, "periodic retry failed to sync revoked license JTI to push relay");
                consecutive_failures += 1;
                if consecutive_failures >= 3 {
                    break;
                }
            }
        }
    }
    Ok(synced)
}

/// Resolves relay URL + internal revocation secret strictly from env (`PUSH_RELAY_URL` /
/// `PUSH_RELAY_INTERNAL_SECRET`) and pushes the given revoked JTIs best-effort over an SSRF-safe
/// HTTP client. Never sends `PUSH_RELAY_INTERNAL_SECRET` to arbitrary Ops-configured URLs.
pub async fn notify_relay_revocations_best_effort(
    _http: &reqwest::Client,
    pool: &PgPool,
    _fallback_relay_url: &str,
    jtis: &[Uuid],
    reason: &str,
) {
    if jtis.is_empty() {
        return;
    }
    let Some(relay_url) = env_nonempty("PUSH_RELAY_URL") else {
        return;
    };
    let Some(secret) = env_nonempty("PUSH_RELAY_INTERNAL_SECRET") else {
        return;
    };
    let app_env = crate::config::current_app_env_fail_closed();
    let Ok(safe_http) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .dns_resolver(Arc::new(crate::net_guard::SsrfSafeDnsResolver::for_env(
            &app_env,
        )))
        .build()
    else {
        return;
    };
    for &jti in jtis {
        if let Err(err) = sync_revocation_to_relay_for_env(
            &safe_http, pool, &relay_url, &secret, jti, reason, &app_env,
        )
        .await
        {
            tracing::warn!(%jti, %err, "failed to sync revoked license JTI to push relay");
        }
    }
}

pub async fn build_ops_license_panel(
    pool: &PgPool,
    push_cfg: &crate::dynamic_config::PushDomainConfig,
    pk_override: Option<[u8; 32]>,
    now: DateTime<Utc>,
    redact_issued_blobs: bool,
) -> ApiResult<OpsLicensePanelResponse> {
    let expected_inst = (!push_cfg.relay_instance_id.trim().is_empty())
        .then_some(push_cfg.relay_instance_id.trim());
    let active = load_effective_license_at(pool, expected_inst, pk_override, now).await?;

    let issued_rows = sqlx::query(
        "SELECT jti, tier, instance_id, customer_name, customer_email, order_id,
                issued_at, expires_at, grace_days, air_gapped, license_blob,
                revoked_at, revoked_reason, created_at
         FROM issued_licenses
         ORDER BY created_at DESC
         LIMIT 50",
    )
    .fetch_all(pool)
    .await?;
    let issued_licenses = issued_rows
        .iter()
        .map(|r| {
            let mut item = row_to_issued_license_item(r);
            if redact_issued_blobs {
                let prefix: String = item.license_blob.chars().take(16).collect();
                item.license_blob = format!("{prefix}…[REDACTED: owner role required]");
            }
            item
        })
        .collect();

    let revoked_rows = sqlx::query(
        "SELECT jti, order_id, reason, revoked_at, synced_to_relay_at
         FROM revoked_license_jtis
         ORDER BY revoked_at DESC
         LIMIT 50",
    )
    .fetch_all(pool)
    .await?;
    let revoked_jtis = revoked_rows
        .iter()
        .map(|r| OpsRevokedLicenseItem {
            jti: r.get::<Uuid, _>("jti").to_string(),
            order_id: r.get("order_id"),
            reason: r.get("reason"),
            revoked_at: r.get::<DateTime<Utc>, _>("revoked_at").to_rfc3339(),
            synced_to_relay_at: r
                .get::<Option<DateTime<Utc>>, _>("synced_to_relay_at")
                .map(|t| t.to_rfc3339()),
        })
        .collect();

    let latest_relay_notice = sqlx::query(
        "SELECT year_month, instance_id, used_count, limit_count, reset_at, notified_at
         FROM push_relay_monthly_notices
         ORDER BY notified_at DESC
         LIMIT 1",
    )
    .fetch_optional(pool)
    .await?
    .map(|r| OpsPushRelayNoticeDto {
        year_month: r.get("year_month"),
        instance_id: r.get("instance_id"),
        used_count: r.get("used_count"),
        limit_count: r.get("limit_count"),
        reset_at: r
            .get::<Option<DateTime<Utc>>, _>("reset_at")
            .map(|t| t.to_rfc3339()),
        notified_at: r.get::<DateTime<Utc>, _>("notified_at").to_rfc3339(),
    });

    Ok(OpsLicensePanelResponse {
        active,
        can_issue: load_signing_key_from_env().is_some(),
        push_delivery_mode: push_cfg.delivery_mode.clone(),
        push_relay_url: push_cfg.relay_url.clone(),
        push_relay_instance_id: push_cfg.relay_instance_id.clone(),
        latest_relay_notice,
        issued_licenses,
        revoked_jtis,
    })
}

/// Effective workspace capabilities combining Official Cloud plan entitlements,
/// AGPLv3 unrestricted self-hosting (`OARCHAT_SELF_HOSTED=true`), and optional `.oar-license`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EffectiveWorkspaceCapabilities {
    pub single_channel_guests: bool,
    pub multi_channel_guests: bool,
    pub guest_hide_branding: bool,
    pub official_integrations: bool,
    pub sso_scim: bool,
    pub white_label_login: bool,
}

impl EffectiveWorkspaceCapabilities {
    pub const fn unrestricted_self_hosted() -> Self {
        Self {
            single_channel_guests: true,
            multi_channel_guests: true,
            guest_hide_branding: true,
            official_integrations: true,
            sso_scim: true,
            white_label_login: true,
        }
    }
}

pub async fn effective_workspace_capabilities_for_snap(
    pool: &PgPool,
    workspace_id: Uuid,
    snap: &crate::dynamic_config::RuntimeSnapshot,
    override_pk: Option<[u8; 32]>,
) -> ApiResult<EffectiveWorkspaceCapabilities> {
    if snap.plans.is_self_hosted_unrestricted(snap.billing.enabled) {
        return Ok(EffectiveWorkspaceCapabilities::unrestricted_self_hosted());
    }
    // Security (P1): On official multi-tenant Cloud (`billing.enabled = true`), NEVER merge
    // global `instance_license_state` capabilities into individual customer workspaces!
    if snap.billing.enabled {
        let ent = crate::billing::workspace_entitlements(pool, workspace_id).await?;
        return Ok(EffectiveWorkspaceCapabilities {
            single_channel_guests: ent.single_channel_guests,
            multi_channel_guests: ent.multi_channel_guests,
            guest_hide_branding: ent.multi_channel_guests,
            official_integrations: ent.managed_integrations,
            sso_scim: ent.sso_oidc_saml,
            white_label_login: false,
        });
    }
    let inst_id = (!snap.push.relay_instance_id.trim().is_empty())
        .then_some(snap.push.relay_instance_id.trim());
    effective_workspace_capabilities(pool, workspace_id, inst_id, override_pk).await
}

pub async fn effective_workspace_capabilities(
    pool: &PgPool,
    workspace_id: Uuid,
    instance_id: Option<&str>,
    override_pk: Option<[u8; 32]>,
) -> ApiResult<EffectiveWorkspaceCapabilities> {
    let ent = crate::billing::workspace_entitlements(pool, workspace_id).await?;
    let lic = load_effective_license_at(pool, instance_id, override_pk, Utc::now()).await?;
    Ok(EffectiveWorkspaceCapabilities {
        single_channel_guests: ent.single_channel_guests
            || lic.capabilities.magic_link_single_channel,
        multi_channel_guests: ent.multi_channel_guests || lic.capabilities.magic_link_multi_channel,
        guest_hide_branding: ent.multi_channel_guests || lic.capabilities.magic_link_multi_channel,
        official_integrations: ent.managed_integrations || lic.capabilities.ee_integrations,
        sso_scim: ent.sso_oidc_saml || lic.capabilities.sso_scim,
        white_label_login: lic.capabilities.white_label_login,
    })
}

fn row_to_issued_license_item(r: &sqlx::postgres::PgRow) -> OpsIssuedLicenseItem {
    OpsIssuedLicenseItem {
        jti: r.get::<Uuid, _>("jti").to_string(),
        tier: r.get("tier"),
        instance_id: r.get("instance_id"),
        customer_name: r.get("customer_name"),
        customer_email: r.get("customer_email"),
        order_id: r.get("order_id"),
        issued_at: r.get::<DateTime<Utc>, _>("issued_at").to_rfc3339(),
        expires_at: r.get::<DateTime<Utc>, _>("expires_at").to_rfc3339(),
        grace_days: r.get("grace_days"),
        air_gapped: r.get("air_gapped"),
        license_blob: r.get("license_blob"),
        revoked_at: r
            .get::<Option<DateTime<Utc>>, _>("revoked_at")
            .map(|t| t.to_rfc3339()),
        revoked_reason: r.get("revoked_reason"),
        created_at: r.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncate_utf8_bytes_bounds_cjk_and_emoji_reasons_on_char_boundary() {
        // 200 3-byte CJK characters = 600 UTF-8 bytes (> 512).
        let cjk = "吊".repeat(200);
        assert_eq!(cjk.len(), 600);
        let truncated = truncate_utf8_bytes(&cjk, MAX_RELAY_REVOCATION_REASON_BYTES);
        assert!(truncated.len() <= MAX_RELAY_REVOCATION_REASON_BYTES);
        assert_eq!(truncated.len(), 510);
        assert_eq!(truncated.chars().count(), 170);
        assert!(cjk.starts_with(truncated));

        // 4-byte emoji crossing the 512-byte boundary must not split mid-codepoint.
        let emoji_boundary = format!("{}🔥tail", "a".repeat(510));
        let truncated_emoji =
            truncate_utf8_bytes(&emoji_boundary, MAX_RELAY_REVOCATION_REASON_BYTES);
        assert_eq!(truncated_emoji.len(), 510);
        assert_eq!(truncated_emoji, "a".repeat(510));

        // Short strings are trimmed and returned unchanged.
        assert_eq!(
            truncate_utf8_bytes("  chargeback  ", MAX_RELAY_REVOCATION_REASON_BYTES),
            "chargeback"
        );
    }

    #[test]
    fn relay_client_error_classification_distinguishes_malformed_4xx_from_retryable() {
        assert!(is_non_retryable_relay_client_error(
            reqwest::StatusCode::BAD_REQUEST
        ));
        assert!(is_non_retryable_relay_client_error(
            reqwest::StatusCode::PAYLOAD_TOO_LARGE
        ));
        assert!(is_non_retryable_relay_client_error(
            reqwest::StatusCode::UNPROCESSABLE_ENTITY
        ));
        assert!(!is_non_retryable_relay_client_error(
            reqwest::StatusCode::UNAUTHORIZED
        ));
        assert!(!is_non_retryable_relay_client_error(
            reqwest::StatusCode::FORBIDDEN
        ));
        assert!(!is_non_retryable_relay_client_error(
            reqwest::StatusCode::REQUEST_TIMEOUT
        ));
        assert!(!is_non_retryable_relay_client_error(
            reqwest::StatusCode::TOO_MANY_REQUESTS
        ));
        assert!(!is_non_retryable_relay_client_error(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR
        ));
        assert!(!is_non_retryable_relay_client_error(
            reqwest::StatusCode::SERVICE_UNAVAILABLE
        ));
    }
}
