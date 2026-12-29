//! Wave 4 (#15): External Guests — Passwordless Magic Link, Single/Multi-Channel Isolation,
//! and Business Brand-Free Landing Experience.

use crate::auth::{SessionMetadata, create_session_for_state};
use crate::db;
use crate::ee;
use crate::email_tokens;
use crate::error::{ApiError, ApiResult};
use crate::models::{
    AuthResponse, CreateGuestRequest, CreatedGuestResponse, GuestChannelSummaryDto,
    MagicLinkPreviewDto, RedeemMagicLinkRequest, RequestMagicLinkRequest,
    UpdateGuestChannelsRequest, UserDto, WorkspaceGuestDto,
};
use crate::state::AppState;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::collections::HashSet;
use uuid::Uuid;

fn magic_token_hash(raw: &str) -> String {
    format!("{:x}", Sha256::digest(raw.trim().as_bytes()))
}

fn generate_magic_token() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("gml_{}", URL_SAFE_NO_PAD.encode(bytes))
}

fn normalize_email(raw: &str) -> ApiResult<String> {
    let email = raw.trim().to_ascii_lowercase();
    let Some((local, domain)) = email.split_once('@') else {
        return Err(ApiError::bad_request("invalid_email", "邮箱格式不正确"));
    };
    if email.len() > 254
        || local.is_empty()
        || domain.len() < 3
        || !domain.contains('.')
        || email.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(ApiError::bad_request("invalid_email", "邮箱格式不正确"));
    }
    Ok(email)
}

fn mask_email(email: &str) -> String {
    let Some((local, domain)) = email.split_once('@') else {
        return "***".into();
    };
    let head: String = local.chars().take(2).collect();
    format!("{head}***@{domain}")
}

fn dedup_channel_ids(raw: &[Uuid]) -> ApiResult<Vec<Uuid>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for &id in raw {
        if seen.insert(id) {
            out.push(id);
        }
    }
    if out.is_empty() {
        return Err(ApiError::bad_request(
            "guest_channels_required",
            "至少需要为外部访客指定一个频道",
        ));
    }
    if out.len() > 50 {
        return Err(ApiError::bad_request(
            "guest_channels_limit",
            "单次最多授权 50 个频道",
        ));
    }
    Ok(out)
}

async fn effective_guest_capabilities_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    snap: &crate::dynamic_config::RuntimeSnapshot,
) -> ApiResult<ee::EffectiveWorkspaceCapabilities> {
    if snap.plans.is_self_hosted_unrestricted(snap.billing.enabled) {
        return Ok(ee::EffectiveWorkspaceCapabilities::unrestricted_self_hosted());
    }
    let q_row: Option<(String, String, Option<serde_json::Value>)> = sqlx::query_as(
        "SELECT plan_tier, lifecycle_status, entitlements_override
         FROM workspace_quotas
         WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_optional(&mut **tx)
    .await?;
    let (raw_tier, lifecycle, ent_json) =
        q_row.unwrap_or_else(|| ("free".into(), "active".into(), None));
    let eff_tier = match lifecycle.as_str() {
        "trialing" => "team",
        "sponsored" if crate::billing::plan_tier_rank(&raw_tier) < 1 => "team",
        _ => raw_tier.as_str(),
    };
    let ent = crate::billing::entitlements_for_plan(eff_tier, ent_json.as_ref());
    if snap.billing.enabled {
        return Ok(ee::EffectiveWorkspaceCapabilities {
            single_channel_guests: ent.single_channel_guests,
            multi_channel_guests: ent.multi_channel_guests,
            guest_hide_branding: ent.multi_channel_guests,
            official_integrations: ent.managed_integrations,
            sso_scim: ent.sso_oidc_saml,
            white_label_login: false,
        });
    }
    let raw_blob = std::env::var("OARCHAT_LICENSE_FILE")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .and_then(|p| std::fs::read_to_string(p).ok())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("OARCHAT_LICENSE_KEY")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });
    let raw_blob = match raw_blob {
        Some(b) => Some(b),
        None => {
            sqlx::query_scalar::<_, String>(
                "SELECT license_blob FROM instance_license_state WHERE id = 1",
            )
            .fetch_optional(&mut **tx)
            .await?
        }
    };
    let mut lic_single = false;
    let mut lic_multi = false;
    let mut lic_integrations = false;
    let mut lic_sso = false;
    let mut lic_wl = false;
    if let Some(raw) = raw_blob.filter(|s| !s.trim().is_empty()) {
        let norm = oarchat_license::normalize_license_blob(&raw);
        let expected_inst = (!snap.push.relay_instance_id.trim().is_empty())
            .then_some(snap.push.relay_instance_id.trim());
        let pk = ee::resolve_verifying_public_key(None);
        if let Ok(verified) = oarchat_license::verify_offline(&norm, &pk, expected_inst, Utc::now())
        {
            let revoked: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM revoked_license_jtis WHERE jti = $1)",
            )
            .bind(verified.payload.jti)
            .fetch_one(&mut **tx)
            .await?;
            if !revoked {
                lic_single = verified.capabilities.magic_link_single_channel;
                lic_multi = verified.capabilities.magic_link_multi_channel;
                lic_integrations = verified.capabilities.ee_integrations;
                lic_sso = verified.capabilities.sso_scim;
                lic_wl = verified.capabilities.white_label_login;
            }
        }
    }
    Ok(ee::EffectiveWorkspaceCapabilities {
        single_channel_guests: ent.single_channel_guests || lic_single,
        multi_channel_guests: ent.multi_channel_guests || lic_multi,
        guest_hide_branding: ent.multi_channel_guests || lic_multi,
        official_integrations: ent.managed_integrations || lic_integrations,
        sso_scim: ent.sso_oidc_saml || lic_sso,
        white_label_login: lic_wl,
    })
}

async fn publish_guest_realtime_event(st: &AppState, event: serde_json::Value) {
    if let Some(mut redis) = st.redis.clone() {
        if let Err(error) = crate::realtime::publish(&mut redis, &event).await {
            tracing::warn!(?error, "redis publish failed in guests; delivering locally");
            let _ = st.hub.send(event);
        }
    } else {
        let _ = st.hub.send(event);
    }
}

async fn require_workspace_admin(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<String> {
    let role = db::workspace_role(pool, workspace_id, actor_id).await?;
    match role.as_deref() {
        Some("owner" | "admin") => Ok(role.unwrap_or_default()),
        _ => Err(ApiError::Forbidden),
    }
}

async fn validate_workspace_guest_channels_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    actor_id: Uuid,
    actor_role: &str,
    channel_ids: &[Uuid],
) -> ApiResult<Vec<GuestChannelSummaryDto>> {
    let rows = sqlx::query(
        "SELECT c.id, c.name, c.kind,
                EXISTS (
                    SELECT 1 FROM channel_members cm
                    WHERE cm.channel_id = c.id AND cm.user_id = $3
                ) AS actor_is_member
         FROM channels c
         WHERE c.workspace_id = $1 AND c.id = ANY($2) AND c.kind IN ('public', 'private')
         ORDER BY c.name ASC",
    )
    .bind(workspace_id)
    .bind(channel_ids)
    .bind(actor_id)
    .fetch_all(&mut **tx)
    .await?;
    if rows.len() != channel_ids.len() {
        return Err(ApiError::bad_request(
            "guest_channel_invalid",
            "所选频道不存在、不属于当前工作区或不支持外部访客",
        ));
    }
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let kind: String = r.get("kind");
        let actor_is_member: bool = r.get("actor_is_member");
        if actor_role != "owner" && kind == "private" && !actor_is_member {
            return Err(ApiError::Forbidden);
        }
        out.push(GuestChannelSummaryDto {
            id: r.get("id"),
            name: r.get("name"),
            kind,
        });
    }
    Ok(out)
}

async fn load_guest_dto(
    pool: &PgPool,
    workspace_id: Uuid,
    user_id: Uuid,
    actor_id: Uuid,
    actor_role: &str,
) -> ApiResult<WorkspaceGuestDto> {
    let row = sqlx::query(
        "SELECT u.id, u.email, u.display_name, COALESCE(m.guest_kind, 'single_channel') AS guest_kind,
                m.joined_at, (m.deactivated_at IS NOT NULL OR u.deactivated_at IS NOT NULL) AS deactivated,
                (SELECT max(gml.expires_at) FROM guest_magic_links gml
                 WHERE gml.workspace_id = m.workspace_id AND gml.user_id = m.user_id
                   AND gml.revoked_at IS NULL AND gml.consumed_at IS NULL) AS last_magic_link_expires_at
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1 AND m.user_id = $2 AND m.role = 'guest'",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    .ok_or(ApiError::NotFound)?;

    let ch_rows = sqlx::query(
        "SELECT c.id, c.name, c.kind,
                EXISTS (
                    SELECT 1 FROM channel_members actor_cm
                    WHERE actor_cm.channel_id = c.id AND actor_cm.user_id = $3
                ) AS actor_is_member
         FROM channel_members cm
         JOIN channels c ON c.id = cm.channel_id
         WHERE c.workspace_id = $1 AND cm.user_id = $2 AND c.kind IN ('public', 'private')
         ORDER BY c.name ASC",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(actor_id)
    .fetch_all(pool)
    .await?;

    Ok(WorkspaceGuestDto {
        user_id: row.get("id"),
        email: row.get("email"),
        display_name: row.get("display_name"),
        guest_kind: row.get("guest_kind"),
        channels: ch_rows
            .into_iter()
            .map(|r| {
                let kind: String = r.get("kind");
                let actor_is_member: bool = r.get("actor_is_member");
                let name = if actor_role != "owner" && kind == "private" && !actor_is_member {
                    "[private]".to_string()
                } else {
                    r.get("name")
                };
                GuestChannelSummaryDto {
                    id: r.get("id"),
                    name,
                    kind,
                }
            })
            .collect(),
        joined_at: row.get("joined_at"),
        deactivated: row.get("deactivated"),
        pending: false,
        last_magic_link_expires_at: row.get("last_magic_link_expires_at"),
    })
}

pub async fn list_workspace_guests(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<Vec<WorkspaceGuestDto>> {
    let actor_role = require_workspace_admin(pool, workspace_id, actor_id).await?;
    let rows = sqlx::query(
        "SELECT u.id, u.email, u.display_name, COALESCE(m.guest_kind, 'single_channel') AS guest_kind,
                m.joined_at, (m.deactivated_at IS NOT NULL OR u.deactivated_at IS NOT NULL) AS deactivated,
                (SELECT max(gml.expires_at) FROM guest_magic_links gml
                 WHERE gml.workspace_id = m.workspace_id
                   AND (gml.user_id = m.user_id OR lower(gml.email) = lower(u.email))
                   AND gml.revoked_at IS NULL AND gml.consumed_at IS NULL) AS last_magic_link_expires_at
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1 AND m.role = 'guest'
         ORDER BY (m.deactivated_at IS NOT NULL OR u.deactivated_at IS NOT NULL) ASC, m.joined_at DESC",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    let mut active_emails: HashSet<String> = HashSet::new();
    for row in rows {
        let uid: Uuid = row.get("id");
        let email: String = row.get("email");
        let deactivated: bool = row.get("deactivated");
        if !deactivated {
            active_emails.insert(email.to_ascii_lowercase());
        }
        let ch_rows = sqlx::query(
            "SELECT c.id, c.name, c.kind,
                    EXISTS (
                        SELECT 1 FROM channel_members actor_cm
                        WHERE actor_cm.channel_id = c.id AND actor_cm.user_id = $3
                    ) AS actor_is_member
             FROM channel_members cm
             JOIN channels c ON c.id = cm.channel_id
             WHERE c.workspace_id = $1 AND cm.user_id = $2 AND c.kind IN ('public', 'private')
             ORDER BY c.name ASC",
        )
        .bind(workspace_id)
        .bind(uid)
        .bind(actor_id)
        .fetch_all(pool)
        .await?;
        out.push(WorkspaceGuestDto {
            user_id: uid,
            email,
            display_name: row.get("display_name"),
            guest_kind: row.get("guest_kind"),
            channels: ch_rows
                .into_iter()
                .map(|r| {
                    let kind: String = r.get("kind");
                    let actor_is_member: bool = r.get("actor_is_member");
                    let name = if actor_role != "owner" && kind == "private" && !actor_is_member {
                        "[private]".to_string()
                    } else {
                        r.get("name")
                    };
                    GuestChannelSummaryDto {
                        id: r.get("id"),
                        name,
                        kind,
                    }
                })
                .collect(),
            joined_at: row.get("joined_at"),
            deactivated,
            pending: false,
            last_magic_link_expires_at: row.get("last_magic_link_expires_at"),
        });
    }

    // Also include pending (unredeemed, unrevoked, unexpired) guest invitations whose email
    // has not yet activated a guest membership in this workspace.
    let pending_rows = sqlx::query(
        "SELECT DISTINCT ON (lower(email))
                id, email, display_name, guest_kind, channel_ids, created_at, expires_at
         FROM guest_magic_links
         WHERE workspace_id = $1
           AND consumed_at IS NULL
           AND revoked_at IS NULL
           AND expires_at > now()
         ORDER BY lower(email), created_at DESC",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?;

    for prow in pending_rows {
        let email: String = prow.get("email");
        if active_emails.contains(&email.to_ascii_lowercase()) {
            continue;
        }
        let ch_ids: Vec<Uuid> = prow.get("channel_ids");
        let ch_rows = sqlx::query(
            "SELECT c.id, c.name, c.kind,
                    EXISTS (
                        SELECT 1 FROM channel_members actor_cm
                        WHERE actor_cm.channel_id = c.id AND actor_cm.user_id = $3
                    ) AS actor_is_member
             FROM channels c
             WHERE c.workspace_id = $1 AND c.id = ANY($2) AND c.kind IN ('public', 'private')
             ORDER BY c.name ASC",
        )
        .bind(workspace_id)
        .bind(&ch_ids)
        .bind(actor_id)
        .fetch_all(pool)
        .await?;
        out.push(WorkspaceGuestDto {
            user_id: prow.get("id"),
            email,
            display_name: prow.get("display_name"),
            guest_kind: prow.get("guest_kind"),
            channels: ch_rows
                .into_iter()
                .map(|r| {
                    let kind: String = r.get("kind");
                    let actor_is_member: bool = r.get("actor_is_member");
                    let name = if actor_role != "owner" && kind == "private" && !actor_is_member {
                        "[private]".to_string()
                    } else {
                        r.get("name")
                    };
                    GuestChannelSummaryDto {
                        id: r.get("id"),
                        name,
                        kind,
                    }
                })
                .collect(),
            joined_at: prow.get("created_at"),
            deactivated: false,
            pending: true,
            last_magic_link_expires_at: Some(prow.get("expires_at")),
        });
    }
    Ok(out)
}

pub async fn create_or_invite_guest(
    st: &AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
    req: &CreateGuestRequest,
    app_base_url: &str,
) -> ApiResult<(CreatedGuestResponse, Vec<Uuid>)> {
    let actor_role = require_workspace_admin(&st.db, workspace_id, actor_id).await?;
    let email = normalize_email(&req.email)?;
    let channel_ids = dedup_channel_ids(&req.channel_ids)?;
    let guest_kind = if channel_ids.len() > 1 {
        "multi_channel"
    } else {
        "single_channel"
    };

    let snap = st.runtime.load();
    let caps =
        ee::effective_workspace_capabilities_for_snap(&st.db, workspace_id, &snap, None).await?;
    if !caps.single_channel_guests {
        return Err(ApiError::forbidden(
            "guest_plan_required",
            "外部访客免密登录需要 Cloud Team / Self-Hosted Pro 或更高方案",
        ));
    }
    if channel_ids.len() > 1 && !caps.multi_channel_guests {
        return Err(ApiError::forbidden(
            "multi_channel_guest_requires_business",
            "多频道外部访客需要 Cloud Business 或 Self-Hosted Business 方案",
        ));
    }

    let default_name = email.split('@').next().unwrap_or("Guest").to_string();
    let display_name = req
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(48).collect::<String>())
        .unwrap_or(default_name);
    let ttl_hours = req.ttl_hours.unwrap_or(24).clamp(1, 168);

    let mut tx = st.db.begin().await?;
    let ws_row =
        sqlx::query("SELECT name, slug, suspended_at FROM workspaces WHERE id = $1 FOR UPDATE")
            .bind(workspace_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;
    if ws_row
        .get::<Option<DateTime<Utc>>, _>("suspended_at")
        .is_some()
    {
        return Err(ApiError::Forbidden);
    }
    let ws_name: String = ws_row.get("name");
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    let channels = validate_workspace_guest_channels_in_tx(
        &mut tx,
        workspace_id,
        actor_id,
        &actor_role,
        &channel_ids,
    )
    .await?;

    // Strict global lock order (P1-2): `workspaces -> guest_magic_links -> memberships -> users`.
    // 1. Supersede any previous unconsumed pending invites for this email in this workspace first
    //    (rolls back automatically if subsequent validation fails).
    sqlx::query(
        "UPDATE guest_magic_links
         SET revoked_at = now()
         WHERE workspace_id = $1 AND lower(email) = $2
           AND consumed_at IS NULL AND revoked_at IS NULL",
    )
    .bind(workspace_id)
    .bind(&email)
    .execute(&mut *tx)
    .await?;

    // Security (P0-2): NEVER insert an active `memberships` row or create/mutate `users`
    // before the invited recipient proves email inbox ownership by redeeming the Magic Link!
    // Doing so earlier would let any external workspace admin add `ceo@enterprise.com` as a
    // zero-click guest and cause cross-workspace SSO DoS / SCIM offboarding bypass.
    let existing_user_hint: Option<(Uuid, Option<DateTime<Utc>>)> =
        sqlx::query_as("SELECT id, deactivated_at FROM users WHERE lower(email) = $1")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;

    let mut active_existing_guest_uid: Option<Uuid> = None;
    let mut removed_channels_for_active_guest: Vec<Uuid> = Vec::new();
    let mut unlinked_analytics_sites: Vec<String> = Vec::new();
    if let Some((uid, user_deact_hint)) = existing_user_hint {
        // 2. Lock `memberships` BEFORE `users`.
        let existing_role: Option<(String, Option<DateTime<Utc>>)> = sqlx::query_as(
            "SELECT role, deactivated_at FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR UPDATE",
        )
        .bind(workspace_id)
        .bind(uid)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some((role, deact)) = &existing_role {
            if deact.is_none() && role != "guest" {
                return Err(ApiError::conflict(
                    "already_workspace_member",
                    "该用户已是工作区正式成员，不能降级为外部访客",
                ));
            }
            if deact.is_none() && role == "guest" && user_deact_hint.is_none() {
                // Already an accepted, active guest of THIS workspace: update their authorized channels
                // (strictly preserving any existing 1:1 `direct` DM channels).
                sqlx::query(
                    "UPDATE memberships SET guest_kind = $3
                     WHERE workspace_id = $1 AND user_id = $2 AND role = 'guest'",
                )
                .bind(workspace_id)
                .bind(uid)
                .bind(guest_kind)
                .execute(&mut *tx)
                .await?;
                if !channel_ids.is_empty() {
                    sqlx::query(
                        "SELECT id FROM channels
                         WHERE workspace_id = $1 AND id = ANY($2::uuid[]) AND kind IN ('public', 'private')
                         ORDER BY id ASC FOR UPDATE",
                    )
                    .bind(workspace_id)
                    .bind(&channel_ids)
                    .fetch_all(&mut *tx)
                    .await?;
                    sqlx::query(
                        "INSERT INTO channel_members (channel_id, user_id)
                         SELECT cid, $2
                         FROM (SELECT DISTINCT cid FROM unnest($1::uuid[]) AS cid) req
                         ORDER BY cid ASC
                         ON CONFLICT DO NOTHING",
                    )
                    .bind(&channel_ids)
                    .bind(uid)
                    .execute(&mut *tx)
                    .await?;
                    // Unlink Beacon & Pulse auto-alert channels if a Guest joins so alerts can never leak (Item #43 & Round-2 High #6).
                    crate::monitor::unbind_alert_channels_in_tx(
                        &mut tx,
                        workspace_id,
                        &channel_ids,
                    )
                    .await?;
                    unlinked_analytics_sites = sqlx::query_scalar(
                        "UPDATE analytics_sites
                         SET linked_channel_id = NULL, push_alerts_enabled = false, updated_at = now()
                         WHERE workspace_id = $1 AND linked_channel_id = ANY($2::uuid[]) AND deleted_at IS NULL
                         RETURNING id",
                    )
                    .bind(workspace_id)
                    .bind(&channel_ids)
                    .fetch_all(&mut *tx)
                    .await?;
                }
                removed_channels_for_active_guest = sqlx::query_scalar(
                    "DELETE FROM channel_members cm
                     USING channels c
                     WHERE cm.channel_id = c.id
                       AND c.workspace_id = $1
                       AND c.kind IN ('public', 'private')
                       AND cm.user_id = $2
                       AND NOT (cm.channel_id = ANY($3))
                     RETURNING cm.channel_id",
                )
                .bind(workspace_id)
                .bind(uid)
                .bind(&channel_ids)
                .fetch_all(&mut *tx)
                .await?;
                if !removed_channels_for_active_guest.is_empty() {
                    sqlx::query("DELETE FROM drafts WHERE user_id = $1 AND channel_id = ANY($2)")
                        .bind(uid)
                        .bind(&removed_channels_for_active_guest)
                        .execute(&mut *tx)
                        .await?;
                }
                active_existing_guest_uid = Some(uid);
            }
        }
        // 3. Lock `users` LAST and verify email + platform/global deactivation status.
        type LockedUserCheck = (String, Option<DateTime<Utc>>, Option<DateTime<Utc>>);
        let locked_user: Option<LockedUserCheck> = sqlx::query_as(
            "SELECT lower(email), deactivated_at, platform_deactivated_at FROM users WHERE id = $1 FOR UPDATE",
        )
        .bind(uid)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((locked_email, locked_deact, plat_deact)) = locked_user else {
            return Err(ApiError::conflict(
                "account_state_changed",
                "账号状态已变更，请重试",
            ));
        };
        if locked_email != email {
            return Err(ApiError::conflict(
                "account_state_changed",
                "账号邮箱已变更，请重试",
            ));
        }
        if plat_deact.is_some() {
            return Err(ApiError::forbidden(
                "account_platform_deactivated",
                "该邮箱对应账号已被平台停用",
            ));
        }
        if locked_deact.is_some() && active_existing_guest_uid.is_some() {
            return Err(ApiError::conflict(
                "account_state_changed",
                "访客账号状态已变更，请重试",
            ));
        }
    }

    let link_id = Uuid::new_v4();
    let raw_token = generate_magic_token();
    let hash = magic_token_hash(&raw_token);
    let now = Utc::now();
    let expires_at = now + Duration::hours(ttl_hours);
    sqlx::query(
        "INSERT INTO guest_magic_links
            (id, workspace_id, user_id, email, display_name, guest_kind, channel_ids, token_hash, created_by, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(link_id)
    .bind(workspace_id)
    .bind(active_existing_guest_uid)
    .bind(&email)
    .bind(&display_name)
    .bind(guest_kind)
    .bind(&channel_ids)
    .bind(&hash)
    .bind(actor_id)
    .bind(expires_at)
    .execute(&mut *tx)
    .await?;

    // Security (P0-4): Place one-time Magic Link token in `#token=` URL fragment so it is NEVER
    // transmitted in HTTP paths, reverse-proxy/CDN logs, or `Referer` headers.
    let base = app_base_url.trim_end_matches('/');
    let magic_link_url = format!("{base}/magic-link/#token={raw_token}");
    let ch_names: Vec<String> = channels.iter().map(|c| c.name.clone()).collect();
    let max_pending = st.runtime.load().mail.max_pending_jobs;
    let mail_queued = email_tokens::enqueue_guest_magic_link_mail_in_tx(
        &mut tx,
        &email,
        &ws_name,
        &ch_names,
        &magic_link_url,
        expires_at,
        caps.guest_hide_branding,
        base,
        max_pending,
    )
    .await?;

    tx.commit().await?;
    for sid in &unlinked_analytics_sites {
        st.analytics.invalidate_site_cache(sid);
    }
    // Security (F-7dbc75f5a9): Immediately broadcast `channel.revoked` events for any channels
    // removed when re-inviting an active guest so live WebSocket clients drop stale access.
    if let Some(uid) = active_existing_guest_uid {
        for cid in removed_channels_for_active_guest {
            publish_guest_realtime_event(
                st,
                serde_json::json!({
                    "type": "channel.revoked",
                    "channel_id": cid,
                    "user_id": uid,
                    "target_user_id": uid,
                }),
            )
            .await;
        }
    }
    let (guest, granted_channels) = if let Some(uid) = active_existing_guest_uid {
        (
            load_guest_dto(&st.db, workspace_id, uid, actor_id, &actor_role).await?,
            channel_ids,
        )
    } else {
        (
            WorkspaceGuestDto {
                user_id: link_id,
                email,
                display_name,
                guest_kind: guest_kind.to_string(),
                channels,
                joined_at: now,
                deactivated: false,
                pending: true,
                last_magic_link_expires_at: Some(expires_at),
            },
            Vec::new(),
        )
    };
    // Security (P0): NEVER return plaintext `token` or `magic_link_url` to the inviter API.
    // The one-time Magic Link is delivered exclusively via `mail_outbox` to the guest's inbox.
    Ok((
        CreatedGuestResponse {
            guest,
            magic_link_url: None,
            token: None,
            expires_at,
            mail_queued,
        },
        granted_channels,
    ))
}

pub async fn update_guest_channels(
    st: &AppState,
    workspace_id: Uuid,
    guest_user_id: Uuid,
    actor_id: Uuid,
    req: &UpdateGuestChannelsRequest,
) -> ApiResult<(WorkspaceGuestDto, Vec<Uuid>, Vec<Uuid>)> {
    let actor_role = require_workspace_admin(&st.db, workspace_id, actor_id).await?;
    let channel_ids = dedup_channel_ids(&req.channel_ids)?;
    let guest_kind = if channel_ids.len() > 1 {
        "multi_channel"
    } else {
        "single_channel"
    };

    let snap = st.runtime.load();
    let caps =
        ee::effective_workspace_capabilities_for_snap(&st.db, workspace_id, &snap, None).await?;
    if !caps.single_channel_guests {
        return Err(ApiError::forbidden(
            "guest_plan_required",
            "外部访客功能需要 Cloud Team / Self-Hosted Pro 或更高方案",
        ));
    }
    if channel_ids.len() > 1 && !caps.multi_channel_guests {
        return Err(ApiError::forbidden(
            "multi_channel_guest_requires_business",
            "多频道外部访客需要 Cloud Business 或 Self-Hosted Business 方案",
        ));
    }

    let mut tx = st.db.begin().await?;
    // Strict global lock order (P1-2): `workspaces -> guest_magic_links -> memberships`.
    let ws_susp: Option<Option<DateTime<Utc>>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR UPDATE")
            .bind(workspace_id)
            .fetch_optional(&mut *tx)
            .await?;
    match ws_susp {
        None => return Err(ApiError::NotFound),
        Some(Some(_)) => return Err(ApiError::Forbidden),
        Some(None) => {}
    }
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let channels = validate_workspace_guest_channels_in_tx(
        &mut tx,
        workspace_id,
        actor_id,
        &actor_role,
        &channel_ids,
    )
    .await?;

    // Check/update pending guest magic link FIRST (before locking `memberships`).
    if let Some(pending) = sqlx::query(
        "UPDATE guest_magic_links
         SET channel_ids = $3, guest_kind = $4
         WHERE id = $2 AND workspace_id = $1 AND consumed_at IS NULL AND revoked_at IS NULL
         RETURNING id, email, display_name, created_at, expires_at",
    )
    .bind(workspace_id)
    .bind(guest_user_id)
    .bind(&channel_ids)
    .bind(guest_kind)
    .fetch_optional(&mut *tx)
    .await?
    {
        tx.commit().await?;
        let dto = WorkspaceGuestDto {
            user_id: pending.get("id"),
            email: pending.get("email"),
            display_name: pending.get("display_name"),
            guest_kind: guest_kind.to_string(),
            channels,
            joined_at: pending.get("created_at"),
            deactivated: false,
            pending: true,
            last_magic_link_expires_at: Some(pending.get("expires_at")),
        };
        return Ok((dto, Vec::new(), Vec::new()));
    }

    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(guest_user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if role.as_deref() != Some("guest") {
        return Err(ApiError::NotFound);
    }

    // Strictly restrict sync to `public`/`private` channels so 1:1 `direct` DMs are preserved.
    let prev: Vec<Uuid> = sqlx::query_scalar(
        "SELECT cm.channel_id
         FROM channel_members cm
         JOIN channels c ON c.id = cm.channel_id
         WHERE c.workspace_id = $1 AND c.kind IN ('public', 'private') AND cm.user_id = $2",
    )
    .bind(workspace_id)
    .bind(guest_user_id)
    .fetch_all(&mut *tx)
    .await?;
    let prev_set: HashSet<Uuid> = prev.iter().copied().collect();
    let next_set: HashSet<Uuid> = channel_ids.iter().copied().collect();

    let removed: Vec<Uuid> = prev
        .iter()
        .copied()
        .filter(|id| !next_set.contains(id))
        .collect();
    let added: Vec<Uuid> = channel_ids
        .iter()
        .copied()
        .filter(|id| !prev_set.contains(id))
        .collect();

    let mut unlinked_analytics_sites: Vec<String> = Vec::new();
    if !added.is_empty() {
        sqlx::query(
            "SELECT id FROM channels
             WHERE workspace_id = $1 AND id = ANY($2::uuid[]) AND kind IN ('public', 'private')
             ORDER BY id ASC FOR UPDATE",
        )
        .bind(workspace_id)
        .bind(&added)
        .fetch_all(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO channel_members (channel_id, user_id)
             SELECT cid, $2
             FROM (SELECT DISTINCT cid FROM unnest($1::uuid[]) AS cid) req
             ORDER BY cid ASC
             ON CONFLICT DO NOTHING",
        )
        .bind(&added)
        .bind(guest_user_id)
        .execute(&mut *tx)
        .await?;
        crate::monitor::unbind_alert_channels_in_tx(&mut tx, workspace_id, &added).await?;
        unlinked_analytics_sites = sqlx::query_scalar(
            "UPDATE analytics_sites
             SET linked_channel_id = NULL, push_alerts_enabled = false, updated_at = now()
             WHERE workspace_id = $1 AND linked_channel_id = ANY($2::uuid[]) AND deleted_at IS NULL
             RETURNING id",
        )
        .bind(workspace_id)
        .bind(&added)
        .fetch_all(&mut *tx)
        .await?;
    }
    if !removed.is_empty() {
        sqlx::query("DELETE FROM channel_members WHERE user_id = $1 AND channel_id = ANY($2)")
            .bind(guest_user_id)
            .bind(&removed)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM drafts WHERE user_id = $1 AND channel_id = ANY($2)")
            .bind(guest_user_id)
            .bind(&removed)
            .execute(&mut *tx)
            .await?;
        crate::schedules::cancel_user_scheduled_messages_in_channels_in_tx(
            &mut tx,
            guest_user_id,
            &removed,
            "guest_channel_revoked",
        )
        .await?;
    }

    sqlx::query(
        "UPDATE memberships SET guest_kind = $3 WHERE workspace_id = $1 AND user_id = $2 AND role = 'guest'",
    )
    .bind(workspace_id)
    .bind(guest_user_id)
    .bind(guest_kind)
    .execute(&mut *tx)
    .await?;

    // Security (X-14e35be84e & X-1f659e8d71): Revoke all unconsumed magic links for this guest
    // (keyed by user_id or lower(email)) so stale links cannot restore revoked channels.
    let guest_email: Option<String> =
        sqlx::query_scalar("SELECT lower(email) FROM users WHERE id = $1")
            .bind(guest_user_id)
            .fetch_optional(&mut *tx)
            .await?;
    sqlx::query(
        "UPDATE guest_magic_links
         SET revoked_at = now()
         WHERE workspace_id = $1
           AND consumed_at IS NULL
           AND revoked_at IS NULL
           AND (user_id = $2 OR ($3::text IS NOT NULL AND lower(email) = $3))",
    )
    .bind(workspace_id)
    .bind(guest_user_id)
    .bind(guest_email.as_deref())
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    for sid in &unlinked_analytics_sites {
        st.analytics.invalidate_site_cache(sid);
    }
    let dto = load_guest_dto(&st.db, workspace_id, guest_user_id, actor_id, &actor_role).await?;
    Ok((dto, added, removed))
}

pub async fn revoke_guest(
    pool: &PgPool,
    workspace_id: Uuid,
    guest_user_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<(Option<i32>, Vec<Uuid>)> {
    require_workspace_admin(pool, workspace_id, actor_id).await?;
    let mut tx = pool.begin().await?;
    // Strict global lock order (P1-2): `workspaces -> guest_magic_links -> memberships -> users`.
    let ws_exists: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM workspaces WHERE id = $1 FOR UPDATE")
            .bind(workspace_id)
            .fetch_optional(&mut *tx)
            .await?;
    if ws_exists.is_none() {
        return Err(ApiError::NotFound);
    }

    // 1. Check/revoke pending (unredeemed) guest invite by link ID first.
    let revoked_pending = sqlx::query(
        "UPDATE guest_magic_links
         SET revoked_at = COALESCE(revoked_at, now())
         WHERE id = $2 AND workspace_id = $1 AND consumed_at IS NULL",
    )
    .bind(workspace_id)
    .bind(guest_user_id)
    .execute(&mut *tx)
    .await?;
    if revoked_pending.rows_affected() > 0 {
        tx.commit().await?;
        return Ok((None, Vec::new()));
    }

    // 2. Revoke any magic links associated with this guest BEFORE locking `memberships` & `users`
    //    (rolls back cleanly if the target turns out not to be a guest member).
    let guest_email: Option<String> =
        sqlx::query_scalar("SELECT lower(email) FROM users WHERE id = $1")
            .bind(guest_user_id)
            .fetch_optional(&mut *tx)
            .await?;
    sqlx::query(
        "UPDATE guest_magic_links SET revoked_at = COALESCE(revoked_at, now())
         WHERE workspace_id = $1
           AND (user_id = $2 OR ($3::text IS NOT NULL AND lower(email) = $3))
           AND revoked_at IS NULL",
    )
    .bind(workspace_id)
    .bind(guest_user_id)
    .bind(guest_email.as_deref())
    .execute(&mut *tx)
    .await?;

    // 3. Lock `memberships` and deactivate guest membership.
    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(guest_user_id)
    .fetch_optional(&mut *tx)
    .await?;
    if role.as_deref() != Some("guest") {
        return Err(ApiError::NotFound);
    }

    let removed_channels: Vec<Uuid> = sqlx::query_scalar(
        "DELETE FROM channel_members cm
         USING channels c
         WHERE cm.channel_id = c.id AND c.workspace_id = $1 AND cm.user_id = $2
         RETURNING cm.channel_id",
    )
    .bind(workspace_id)
    .bind(guest_user_id)
    .fetch_all(&mut *tx)
    .await?;

    sqlx::query(
        "UPDATE memberships SET deactivated_at = COALESCE(deactivated_at, now())
         WHERE workspace_id = $1 AND user_id = $2 AND role = 'guest'",
    )
    .bind(workspace_id)
    .bind(guest_user_id)
    .execute(&mut *tx)
    .await?;

    crate::schedules::cancel_user_scheduled_messages_in_workspace_in_tx(
        &mut tx,
        workspace_id,
        guest_user_id,
        "guest_revoked",
    )
    .await?;

    let has_other_active_ws: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM memberships
             WHERE user_id = $1 AND workspace_id <> $2 AND deactivated_at IS NULL
         )",
    )
    .bind(guest_user_id)
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await?;

    // Only terminate global sessions & bump `token_version` when the guest has NO other active
    // workspace memberships; otherwise revoke only this workspace's channels & membership so
    // another workspace's active sessions are not disrupted.
    let new_tv = if has_other_active_ws {
        None
    } else {
        let tv: i32 = sqlx::query_scalar(
            "UPDATE users
             SET token_version = token_version + 1,
                 deactivated_at = COALESCE(deactivated_at, now())
             WHERE id = $1
             RETURNING token_version",
        )
        .bind(guest_user_id)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND used_at IS NULL",
        )
        .bind(guest_user_id)
        .execute(&mut *tx)
        .await?;
        crate::auth::revoke_all_user_sessions_in_tx(&mut tx, guest_user_id).await?;
        Some(tv)
    };
    tx.commit().await?;
    Ok((new_tv, removed_channels))
}

pub async fn preview_magic_link(st: &AppState, raw_token: &str) -> ApiResult<MagicLinkPreviewDto> {
    let token = raw_token.trim();
    if token.is_empty() || token.len() > 256 {
        return Err(ApiError::NotFound);
    }
    let hash = magic_token_hash(token);
    let row = sqlx::query(
        "SELECT gml.workspace_id, gml.email, gml.guest_kind, gml.channel_ids,
                gml.expires_at, gml.consumed_at, gml.revoked_at,
                w.name AS workspace_name, w.slug AS workspace_slug
         FROM guest_magic_links gml
         JOIN workspaces w ON w.id = gml.workspace_id
         WHERE gml.token_hash = $1 AND w.suspended_at IS NULL",
    )
    .bind(&hash)
    .fetch_optional(&st.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let ws_id: Uuid = row.get("workspace_id");
    let email: String = row.get("email");
    let ch_ids: Vec<Uuid> = row.get("channel_ids");
    let expires_at: DateTime<Utc> = row.get("expires_at");
    let consumed_at: Option<DateTime<Utc>> = row.get("consumed_at");
    let revoked_at: Option<DateTime<Utc>> = row.get("revoked_at");

    let channel_names: Vec<String> = sqlx::query_scalar(
        "SELECT name FROM channels WHERE workspace_id = $1 AND id = ANY($2) ORDER BY name ASC",
    )
    .bind(ws_id)
    .bind(&ch_ids)
    .fetch_all(&st.db)
    .await?;

    let snap = st.runtime.load();
    let caps = ee::effective_workspace_capabilities_for_snap(&st.db, ws_id, &snap, None).await?;

    Ok(MagicLinkPreviewDto {
        workspace_name: row.get("workspace_name"),
        workspace_slug: row.get("workspace_slug"),
        email_hint: mask_email(&email),
        guest_kind: row.get("guest_kind"),
        channel_names,
        expires_at,
        expired: expires_at <= Utc::now(),
        consumed: consumed_at.is_some(),
        revoked: revoked_at.is_some(),
        hide_branding: caps.guest_hide_branding,
    })
}

pub async fn redeem_magic_link(
    st: &AppState,
    req: &RedeemMagicLinkRequest,
    meta: &SessionMetadata,
) -> ApiResult<AuthResponse> {
    let raw_token = req.token.trim();
    if raw_token.is_empty() || raw_token.len() > 256 {
        return Err(ApiError::bad_request(
            "magic_link_invalid",
            "免密登录链接无效",
        ));
    }
    let hash = magic_token_hash(raw_token);
    let mut tx = st.db.begin().await?;

    // Strict global lock order (P1-2, cf. `invites.rs`):
    // `workspaces -> guest_magic_links -> memberships -> users`.
    // 1. Read `workspace_id` without taking any lock on `guest_magic_links`.
    let pre_ws_id: Uuid =
        sqlx::query_scalar("SELECT workspace_id FROM guest_magic_links WHERE token_hash = $1")
            .bind(&hash)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| {
                ApiError::bad_request("magic_link_invalid", "免密登录链接不存在或无效")
            })?;

    // 2. Lock `workspaces` FIRST to verify active status and serialize seat quota checks.
    let ws_susp: Option<Option<DateTime<Utc>>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR UPDATE")
            .bind(pre_ws_id)
            .fetch_optional(&mut *tx)
            .await?;
    match ws_susp {
        None => return Err(ApiError::NotFound),
        Some(Some(_)) => return Err(ApiError::Forbidden),
        Some(None) => {}
    }

    // 3. Lock `guest_magic_links` SECOND and re-verify state under lock.
    let row = sqlx::query(
        "SELECT gml.id, gml.workspace_id, gml.user_id, gml.email, gml.display_name,
                gml.guest_kind, gml.channel_ids, gml.created_by, gml.created_at, gml.expires_at,
                gml.consumed_at, gml.revoked_at
         FROM guest_magic_links gml
         WHERE gml.token_hash = $1 AND gml.workspace_id = $2
         FOR UPDATE OF gml",
    )
    .bind(&hash)
    .bind(pre_ws_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::bad_request("magic_link_invalid", "免密登录链接不存在或无效"))?;

    let link_id: Uuid = row.get("id");
    let workspace_id: Uuid = row.get("workspace_id");
    let link_created_by: Option<Uuid> = row.get("created_by");
    let link_created_at: DateTime<Utc> = row.get("created_at");
    let expires_at: DateTime<Utc> = row.get("expires_at");
    if row.get::<Option<DateTime<Utc>>, _>("revoked_at").is_some() {
        return Err(ApiError::gone(
            "magic_link_revoked",
            "该免密登录链接已被管理员撤回",
        ));
    }
    if row.get::<Option<DateTime<Utc>>, _>("consumed_at").is_some() {
        return Err(ApiError::gone(
            "magic_link_already_used",
            "该免密登录链接已被使用，请重新申请",
        ));
    }
    if expires_at <= Utc::now() {
        return Err(ApiError::gone(
            "magic_link_expired",
            "该免密登录链接已过期，请重新申请",
        ));
    }

    let email: String = row.get::<String, _>("email").trim().to_ascii_lowercase();
    let invite_display_name: String = row.get("display_name");
    let guest_kind: String = row.get("guest_kind");
    let ch_ids: Vec<Uuid> = row.get("channel_ids");
    let snap = st.runtime.load();
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    // Security (F-277525629f): Recheck live guest plan capabilities inside the workspace lock.
    let caps = effective_guest_capabilities_in_tx(&mut tx, workspace_id, &snap).await?;
    if !caps.single_channel_guests {
        return Err(ApiError::forbidden(
            "guest_plan_required",
            "外部访客免密登录需要 Cloud Team / Self-Hosted Pro 或更高方案",
        ));
    }
    if (guest_kind == "multi_channel" || ch_ids.len() > 1) && !caps.multi_channel_guests {
        return Err(ApiError::forbidden(
            "multi_channel_guest_requires_business",
            "多频道外部访客需要 Cloud Business 或 Self-Hosted Business 方案",
        ));
    }
    // Security (X-2af15c5865): When issued by an admin/owner, require the issuer to STILL be an
    // active owner or admin in this workspace (reject links issued by removed/demoted admins).
    if let Some(issuer_id) = link_created_by {
        let issuer_ok: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1
                 FROM memberships m
                 JOIN users u ON u.id = m.user_id
                 WHERE m.workspace_id = $1
                   AND m.user_id = $2
                   AND m.role IN ('owner', 'admin')
                   AND m.deactivated_at IS NULL
                   AND u.deactivated_at IS NULL
                   AND u.platform_deactivated_at IS NULL
             )",
        )
        .bind(workspace_id)
        .bind(issuer_id)
        .fetch_one(&mut *tx)
        .await?;
        if !issuer_ok {
            return Err(ApiError::gone(
                "magic_link_revoked",
                "签发该免密登录链接的管理员权限已变更，链接已失效",
            ));
        }
    }
    let mut effective_plans = snap.plans.clone();
    effective_plans.self_hosted_unrestricted =
        snap.plans.is_self_hosted_unrestricted(snap.billing.enabled);

    // Materialize/activate guest user & membership ONLY NOW after proving email ownership!
    // Lookup user ID without locking `users`, lock/upsert `memberships` THIRD, then lock `users` FOURTH.
    let existing_uid: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = $1")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;

    type RedeemUserRow = (
        Uuid,
        String,
        Option<DateTime<Utc>>,
        Option<DateTime<Utc>>,
        i32,
        String,
        Option<Uuid>,
        Option<String>,
        i64,
        bool,
    );

    let (
        user_id,
        mut display_name,
        token_version,
        avatar_file_id,
        title,
        profile_version,
        has_other_active_ws,
    ) = match existing_uid {
        Some(uid) => {
            // 4. Lock `memberships` BEFORE locking `users`.
            let existing_mem: Option<(String, Option<DateTime<Utc>>)> = sqlx::query_as(
                "SELECT role, deactivated_at FROM memberships
                 WHERE workspace_id = $1 AND user_id = $2 FOR UPDATE",
            )
            .bind(workspace_id)
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await?;
            // Security (X-52b6d6204c & X-ba3f3ff5a9): Check `workspace_member_removals` so
            // pre-removal or self-service magic links cannot recreate a removed membership.
            let removed_at: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT removed_at FROM workspace_member_removals
                 WHERE workspace_id = $1 AND user_id = $2
                 FOR UPDATE",
            )
            .bind(workspace_id)
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(removed_at) = removed_at
                && (link_created_by.is_none() || link_created_at <= removed_at)
            {
                return Err(ApiError::forbidden(
                    "guest_access_revoked",
                    "该成员已被移出此工作区，原有免密登录链接已失效",
                ));
            }
            let needs_new_seat = match existing_mem {
                None => {
                    if link_created_by.is_none() {
                        return Err(ApiError::forbidden(
                            "guest_access_revoked",
                            "该外部访客访问权限已被撤回",
                        ));
                    }
                    true
                }
                Some((ref role, deact)) => {
                    if deact.is_none() && role != "guest" {
                        return Err(ApiError::conflict(
                            "already_workspace_member",
                            "该用户已是工作区正式成员，请直接使用正式账号登录",
                        ));
                    }
                    if let Some(deact_at) = deact
                        && (role != "guest"
                            || link_created_by.is_none()
                            || deact_at >= link_created_at)
                    {
                        return Err(ApiError::forbidden(
                            "guest_access_revoked",
                            "该外部访客访问权限已被撤回",
                        ));
                    }
                    deact.is_some()
                }
            };
            if needs_new_seat {
                crate::db::enforce_workspace_seat_quota_in_tx(
                    &mut tx,
                    workspace_id,
                    &effective_plans,
                )
                .await?;
            }
            let has_other_ws: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1 FROM memberships
                     WHERE user_id = $1 AND workspace_id <> $2 AND deactivated_at IS NULL
                 )",
            )
            .bind(uid)
            .bind(workspace_id)
            .fetch_one(&mut *tx)
            .await?;
            // Security (X-14e35be84e & X-1f659e8d71): Self-service login links (`created_by IS NULL`)
            // must NEVER mutate `guest_kind` or re-grant revoked channels; verify all link channels
            // are still currently authorized before accepting the link.
            if link_created_by.is_none() {
                let current_channels: Vec<Uuid> = sqlx::query_scalar(
                    "SELECT cm.channel_id
                     FROM channel_members cm
                     JOIN channels c ON c.id = cm.channel_id
                     WHERE c.workspace_id = $1 AND c.kind IN ('public', 'private') AND cm.user_id = $2",
                )
                .bind(workspace_id)
                .bind(uid)
                .fetch_all(&mut *tx)
                .await?;
                let cur_set: HashSet<Uuid> = current_channels.into_iter().collect();
                if cur_set.is_empty()
                    || ch_ids.is_empty()
                    || !ch_ids.iter().all(|cid| cur_set.contains(cid))
                {
                    return Err(ApiError::gone(
                        "magic_link_revoked",
                        "该访客的频道访问权限已变更，请重新申请免密登录链接",
                    ));
                }
            } else {
                sqlx::query(
                    "INSERT INTO memberships (workspace_id, user_id, role, guest_kind, deactivated_at)
                     VALUES ($1, $2, 'guest', $3, NULL)
                     ON CONFLICT (workspace_id, user_id)
                     DO UPDATE SET role = 'guest', guest_kind = EXCLUDED.guest_kind, deactivated_at = NULL",
                )
                .bind(workspace_id)
                .bind(uid)
                .bind(&guest_kind)
                .execute(&mut *tx)
                .await?;
                if removed_at.is_some() {
                    sqlx::query(
                        "DELETE FROM workspace_member_removals
                         WHERE workspace_id = $1 AND user_id = $2",
                    )
                    .bind(workspace_id)
                    .bind(uid)
                    .execute(&mut *tx)
                    .await?;
                }
            }

            // 5. Lock `users` LAST and verify email + platform/global deactivation + SSO/recovery lock status (any Err rolls back tx).
            let locked_user: Option<RedeemUserRow> = sqlx::query_as(
                "SELECT u.id, lower(u.email), u.deactivated_at, u.platform_deactivated_at, u.token_version,
                        u.display_name, u.avatar_file_id, u.title, u.profile_version,
                        (u.email_reset_blocked OR (
                            u.email_version = 1
                            AND u.password_hash = '!oauth'
                            AND EXISTS (SELECT 1 FROM oauth_identities oi WHERE oi.user_id = u.id AND oi.provider = 'github')
                            AND NOT EXISTS (SELECT 1 FROM oauth_identities oi WHERE oi.user_id = u.id AND oi.provider = 'google')
                        )) AS effective_email_reset_blocked
                 FROM users u WHERE u.id = $1 FOR UPDATE",
            )
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((
                _,
                locked_email,
                user_deact,
                plat_deact,
                tv,
                dname,
                av,
                t,
                pv,
                effective_email_reset_blocked,
            )) = locked_user
            else {
                return Err(ApiError::forbidden(
                    "guest_access_revoked",
                    "该外部访客访问权限已被撤回",
                ));
            };
            if locked_email != email {
                return Err(ApiError::conflict(
                    "guest_email_changed",
                    "账号邮箱已变更，请重新申请免密登录链接",
                ));
            }
            if plat_deact.is_some() {
                return Err(ApiError::forbidden(
                    "guest_access_revoked",
                    "该外部访客访问权限已被撤回",
                ));
            }
            crate::sso::ensure_user_not_sso_enforced_in_tx(&mut tx, uid, &locked_email).await?;
            if effective_email_reset_blocked {
                return Err(ApiError::bad_request(
                    "recovery_email_required",
                    "该账号处于安全恢复锁定状态，请先完成恢复邮箱验证并重置密码",
                ));
            }
            if user_deact.is_some() {
                let own_prior_guest = matches!(existing_mem.as_ref(), Some((r, _)) if r == "guest");
                if has_other_ws || !own_prior_guest {
                    return Err(ApiError::forbidden(
                        "guest_access_revoked",
                        "该外部访客访问权限已被撤回",
                    ));
                }
                sqlx::query(
                    "UPDATE users SET deactivated_at = NULL
                     WHERE id = $1 AND platform_deactivated_at IS NULL",
                )
                .bind(uid)
                .execute(&mut *tx)
                .await?;
            }
            (uid, dname, tv, av, t, pv, has_other_ws)
        }
        None => {
            if link_created_by.is_none() {
                return Err(ApiError::forbidden(
                    "guest_access_revoked",
                    "该外部访客访问权限已被撤回",
                ));
            }
            crate::db::enforce_workspace_seat_quota_in_tx(&mut tx, workspace_id, &effective_plans)
                .await?;
            let uid = Uuid::new_v4();
            let initial_name = req
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(48).collect::<String>())
                .unwrap_or_else(|| {
                    if invite_display_name.trim().is_empty() {
                        email.split('@').next().unwrap_or("Guest").to_string()
                    } else {
                        invite_display_name.clone()
                    }
                });
            sqlx::query(
                "INSERT INTO users (id, email, password_hash, display_name, email_verified)
                 VALUES ($1, $2, '!oauth', $3, TRUE)",
            )
            .bind(uid)
            .bind(&email)
            .bind(&initial_name)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO memberships (workspace_id, user_id, role, guest_kind)
                 VALUES ($1, $2, 'guest', $3)",
            )
            .bind(workspace_id)
            .bind(uid)
            .bind(&guest_kind)
            .execute(&mut *tx)
            .await?;
            (uid, initial_name, 0, None, None, 0, false)
        }
    };

    sqlx::query("UPDATE guest_magic_links SET user_id = $2, consumed_at = now() WHERE id = $1")
        .bind(link_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    if !has_other_active_ws
        && let Some(override_name) = req
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        display_name = override_name.chars().take(48).collect();
        sqlx::query("UPDATE users SET email_verified = TRUE, display_name = $2 WHERE id = $1")
            .bind(user_id)
            .bind(&display_name)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query("UPDATE users SET email_verified = TRUE WHERE id = $1 AND NOT email_verified")
            .bind(user_id)
            .execute(&mut *tx)
            .await?;
    }

    // Sync guest channel memberships ONLY for admin-issued links (`created_by IS NOT NULL`);
    // self-service login links never modify channel grants (already revalidated above).
    let mut unlinked_analytics_sites: Vec<String> = Vec::new();
    if link_created_by.is_some() {
        if !ch_ids.is_empty() {
            // Lock target channels `FOR UPDATE` BEFORE `channel_members` / `analytics_sites` so
            // reactivating a deactivated guest with existing `channel_members` rows serializes
            // cleanly with concurrent Pulse `update_site` (Round-3 High #2).
            sqlx::query(
                "SELECT id FROM channels
                 WHERE workspace_id = $1 AND id = ANY($2::uuid[]) AND kind IN ('public', 'private')
                 ORDER BY id ASC FOR UPDATE",
            )
            .bind(workspace_id)
            .bind(&ch_ids)
            .fetch_all(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO channel_members (channel_id, user_id)
                 SELECT c.id, $2
                 FROM channels c
                 JOIN (SELECT DISTINCT cid FROM unnest($1::uuid[]) AS cid) req ON req.cid = c.id
                 WHERE c.workspace_id = $3 AND c.kind IN ('public', 'private')
                 ORDER BY c.id ASC
                 ON CONFLICT DO NOTHING",
            )
            .bind(&ch_ids)
            .bind(user_id)
            .bind(workspace_id)
            .execute(&mut *tx)
            .await?;
            crate::monitor::unbind_alert_channels_in_tx(&mut tx, workspace_id, &ch_ids).await?;
            unlinked_analytics_sites = sqlx::query_scalar(
                "UPDATE analytics_sites
                 SET linked_channel_id = NULL, push_alerts_enabled = false, updated_at = now()
                 WHERE workspace_id = $1 AND linked_channel_id = ANY($2::uuid[]) AND deleted_at IS NULL
                 RETURNING id",
            )
            .bind(workspace_id)
            .bind(&ch_ids)
            .fetch_all(&mut *tx)
            .await?;
        }
        sqlx::query(
            "DELETE FROM channel_members cm
             USING channels c
             WHERE cm.channel_id = c.id
               AND c.workspace_id = $1
               AND c.kind IN ('public', 'private')
               AND cm.user_id = $2
               AND NOT (cm.channel_id = ANY($3))",
        )
        .bind(workspace_id)
        .bind(user_id)
        .bind(&ch_ids)
        .execute(&mut *tx)
        .await?;
    }

    let user = UserDto {
        id: user_id,
        email,
        display_name,
        email_verified: true,
        avatar_file_id,
        title,
        profile_version,
    };
    tx.commit().await?;
    for sid in &unlinked_analytics_sites {
        st.analytics.invalidate_site_cache(sid);
    }

    let issued = create_session_for_state(st, user.id, token_version, meta).await?;
    let workspaces = db::workspaces_for_user(&st.db, user.id).await?;
    Ok(AuthResponse {
        token: issued.token,
        refresh_token: issued.refresh_token,
        session_id: issued.session_id,
        expires_at: issued.expires_at,
        refresh_expires_at: issued.refresh_expires_at,
        user,
        workspaces,
    })
}

/// Allows an existing external guest to request a fresh 15-minute Magic Link.
/// Security (F-21e8e4e940, X-dedf16fe57, F-277525629f):
/// - Returns uniform accepted (`Ok(false)`) without revealing guest existence, workspace state, or
///   plan capabilities to unauthenticated callers.
/// - Re-verifies membership, global deactivation, removal tombstones, authorized channels, and live
///   guest capabilities (`single_channel_guests` / `multi_channel_guests`) AFTER acquiring the
///   workspace `FOR UPDATE` lock.
pub async fn request_guest_magic_link(
    st: &AppState,
    req: &RequestMagicLinkRequest,
    app_base_url: &str,
) -> ApiResult<bool> {
    let email = normalize_email(&req.email)?;
    let slug = req
        .workspace_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let pre_row = sqlx::query(
        "SELECT m.workspace_id, m.user_id
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         JOIN workspaces w ON w.id = m.workspace_id
         WHERE lower(u.email) = $1
           AND m.role = 'guest'
           AND m.deactivated_at IS NULL
           AND u.deactivated_at IS NULL
           AND u.platform_deactivated_at IS NULL
           AND w.suspended_at IS NULL
           AND ($2::text IS NULL OR w.slug = $2)
         ORDER BY m.joined_at DESC
         LIMIT 1",
    )
    .bind(&email)
    .bind(slug)
    .fetch_optional(&st.db)
    .await?;

    let Some(pre_row) = pre_row else {
        return Ok(false);
    };
    let workspace_id: Uuid = pre_row.get("workspace_id");
    let user_id: Uuid = pre_row.get("user_id");
    let snap = st.runtime.load();

    let mut tx = st.db.begin().await?;
    // Strict global lock order: `workspaces -> guest_magic_links / memberships -> users`.
    let ws_row = sqlx::query("SELECT name, suspended_at FROM workspaces WHERE id = $1 FOR UPDATE")
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(ws_row) = ws_row else {
        return Ok(false);
    };
    if ws_row
        .get::<Option<DateTime<Utc>>, _>("suspended_at")
        .is_some()
    {
        return Ok(false);
    }
    let ws_name: String = ws_row.get("name");
    if crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id)
        .await
        .is_err()
    {
        return Ok(false);
    }

    // Security (X-dedf16fe57): Re-select membership and user AFTER acquiring the workspace lock
    // and require active guest membership + active global user + no removal tombstone.
    let locked_guest = sqlx::query(
        "SELECT COALESCE(m.guest_kind, 'single_channel') AS guest_kind, u.display_name
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1
           AND m.user_id = $2
           AND m.role = 'guest'
           AND m.deactivated_at IS NULL
           AND u.deactivated_at IS NULL
           AND u.platform_deactivated_at IS NULL
           AND lower(u.email) = $3
         FOR SHARE OF m",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(&email)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(locked_guest) = locked_guest else {
        return Ok(false);
    };
    let removed_tombstone: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM workspace_member_removals
             WHERE workspace_id = $1 AND user_id = $2
         )",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    if removed_tombstone {
        return Ok(false);
    }
    let guest_kind: String = locked_guest.get("guest_kind");
    let display_name: String = locked_guest.get("display_name");

    let ch_rows = sqlx::query(
        "SELECT c.id, c.name FROM channel_members cm JOIN channels c ON c.id = cm.channel_id
         WHERE c.workspace_id = $1 AND cm.user_id = $2 AND c.kind IN ('public', 'private')
         ORDER BY c.name ASC",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_all(&mut *tx)
    .await?;
    if ch_rows.is_empty() {
        return Ok(false);
    }
    let ch_ids: Vec<Uuid> = ch_rows.iter().map(|r| r.get("id")).collect();
    let ch_names: Vec<String> = ch_rows.iter().map(|r| r.get("name")).collect();

    // Security (F-277525629f): Recheck live guest capabilities under the workspace lock,
    // including `multi_channel_guests` for multi-channel guests.
    let caps = effective_guest_capabilities_in_tx(&mut tx, workspace_id, &snap).await?;
    if !caps.single_channel_guests
        || ((guest_kind == "multi_channel" || ch_ids.len() > 1) && !caps.multi_channel_guests)
    {
        return Ok(false);
    }

    // Supersede any previously unconsumed magic links for this guest in this workspace
    // before issuing a fresh link.
    sqlx::query(
        "UPDATE guest_magic_links
         SET revoked_at = now()
         WHERE workspace_id = $1 AND lower(email) = $2
           AND consumed_at IS NULL AND revoked_at IS NULL",
    )
    .bind(workspace_id)
    .bind(&email)
    .execute(&mut *tx)
    .await?;

    let raw_token = generate_magic_token();
    let hash = magic_token_hash(&raw_token);
    let expires_at = Utc::now() + Duration::minutes(15);
    sqlx::query(
        "INSERT INTO guest_magic_links
            (id, workspace_id, user_id, email, display_name, guest_kind, channel_ids, token_hash, created_by, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, NULL, $9)",
    )
    .bind(Uuid::new_v4())
    .bind(workspace_id)
    .bind(user_id)
    .bind(&email)
    .bind(&display_name)
    .bind(&guest_kind)
    .bind(&ch_ids)
    .bind(&hash)
    .bind(expires_at)
    .execute(&mut *tx)
    .await?;

    let base = app_base_url.trim_end_matches('/');
    let magic_link_url = format!("{base}/magic-link/#token={raw_token}");
    let max_pending = st.runtime.load().mail.max_pending_jobs;
    let queued = email_tokens::enqueue_guest_magic_link_mail_in_tx(
        &mut tx,
        &email,
        &ws_name,
        &ch_names,
        &magic_link_url,
        expires_at,
        caps.guest_hide_branding,
        base,
        max_pending,
    )
    .await?;
    if !queued {
        return Err(ApiError::bad_request(
            "mail_queue_full",
            "邮件投递队列暂时已满，请稍后重试",
        ));
    }
    tx.commit().await?;
    Ok(true)
}

/// Returns true iff `viewer_id` is allowed to see workspace-level metadata (presence / profile)
/// about `subject_id` in `workspace_id`. Non-guests see all workspace members; guests ONLY see
/// themselves and users who share at least one authorized channel with them.
pub async fn guest_shares_channel_with(
    pool: &PgPool,
    workspace_id: Uuid,
    viewer_id: Uuid,
    subject_id: Uuid,
) -> ApiResult<bool> {
    if viewer_id == subject_id {
        return Ok(true);
    }
    let role = db::workspace_role(pool, workspace_id, viewer_id).await?;
    match role.as_deref() {
        None => Ok(false),
        Some("guest") => {
            let shared: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1
                     FROM channel_members cm_v
                     JOIN channel_members cm_s ON cm_s.channel_id = cm_v.channel_id
                     JOIN channels c ON c.id = cm_v.channel_id
                     WHERE c.workspace_id = $1 AND cm_v.user_id = $2 AND cm_s.user_id = $3
                 )",
            )
            .bind(workspace_id)
            .bind(viewer_id)
            .bind(subject_id)
            .fetch_one(pool)
            .await?;
            Ok(shared)
        }
        Some(_) => Ok(true),
    }
}

/// Purges expired, consumed, or revoked guest magic links older than 7 days.
pub async fn purge_expired_magic_links(pool: &PgPool) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        "DELETE FROM guest_magic_links
         WHERE expires_at <= now() - interval '7 days'
            OR (consumed_at IS NOT NULL AND consumed_at <= now() - interval '7 days')
            OR (revoked_at IS NOT NULL AND revoked_at <= now() - interval '7 days')",
    )
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

#[cfg(test)]
mod tests {
    #[test]
    fn guest_magic_link_security_invariants_are_enforced() {
        let src = include_str!("guests.rs");
        let prod = src.split("#[cfg(test)]").next().unwrap();

        // 1. redeem_magic_link must enforce SSO and recovery-email lock inside its transaction.
        let redeem_body = prod
            .split("pub async fn redeem_magic_link(")
            .nth(1)
            .and_then(|s| s.split("pub async fn request_guest_magic_link(").next())
            .expect("redeem_magic_link body");
        assert!(
            redeem_body.contains("ensure_user_not_sso_enforced_in_tx"),
            "redeem_magic_link must check enforce_sso inside its transaction"
        );
        assert!(
            redeem_body.contains("effective_email_reset_blocked")
                && redeem_body.contains("\"recovery_email_required\""),
            "redeem_magic_link must enforce effective_email_reset_blocked -> recovery_email_required"
        );

        // 2. request_guest_magic_link must verify workspace writability and revoke prior unconsumed links before inserting.
        let req_body = prod
            .split("pub async fn request_guest_magic_link(")
            .nth(1)
            .and_then(|s| s.split("pub async fn guest_shares_channel_with(").next())
            .expect("request_guest_magic_link body");
        let pos_writable = req_body
            .find("ensure_workspace_writable_in_tx")
            .expect("request_guest_magic_link must call ensure_workspace_writable_in_tx");
        let pos_revoke = req_body
            .find("SET revoked_at = now()")
            .expect("request_guest_magic_link must revoke prior unconsumed magic links");
        let pos_insert = req_body
            .find("INSERT INTO guest_magic_links")
            .expect("request_guest_magic_link must insert new magic link");
        assert!(pos_writable < pos_revoke);
        assert!(pos_revoke < pos_insert);
    }
}
