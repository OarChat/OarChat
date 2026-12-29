//! Wave 4 (#18): Enterprise OIDC + SAML 2.0 Single Sign-On & Self-Hosted Business White-Label Login.
//!
//! Security Guarantees:
//! - OIDC: PKCE (S256), CSRF `state`, `nonce`, real RS256/ES256 ID Token signature verification
//!   via JWKS (`jsonwebtoken::DecodingKey`), strict `iss`/`aud`/`exp`/`nonce`/`email_verified` checks,
//!   and tenant `email_domains` enforcement.
//! - SAML 2.0: Strict anti-XXE rejection (`<!DOCTYPE`/`<!ENTITY`), real X.509 PEM SPKI parsing
//!   (RSA-SHA256 & ECDSA-P256-SHA256 via `ring`), real Exclusive C14N + SHA-256 DigestValue +
//!   SignatureValue verification, anti-XSW unique-ID & verified-subtree extraction, `InResponseTo`
//!   binding, `Conditions`/`Audience` validation, and `saml_consumed_assertions` replay protection.

use crate::auth::{SessionMetadata, create_session_for_state, token_sha256};
use crate::db;
use crate::ee;
use crate::error::{ApiError, ApiResult};
use crate::models::{
    AuthResponse, SsoDiscoverQuery, SsoDiscoverResponse, SsoDomainVerifyResponse,
    SsoExchangeRequest, UpdateWorkspaceSsoConfigRequest, UserDto, WorkspaceSsoConfigDto,
};
use crate::state::AppState;
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD as B64_STD, URL_SAFE_NO_PAD},
};
use chrono::{DateTime, Duration, Utc};
use flate2::{Compression, write::DeflateEncoder};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use rand::RngCore;
use ring::signature::{
    ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA256_FIXED, RSA_PKCS1_2048_8192_SHA256,
    RSA_PKCS1_2048_8192_SHA384, RSA_PKCS1_2048_8192_SHA512, UnparsedPublicKey,
};
use serde::Deserialize;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use sqlx::Row;
use std::collections::{BTreeMap, HashSet};
use std::io::Write;
use uuid::Uuid;

fn rand_urlsafe(bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len];
    rand::thread_rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn validate_sso_url(raw: &str, field: &str, allow_loopback: bool) -> ApiResult<String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    if s.len() > 1024 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ApiError::bad_request(
            "invalid_sso_url",
            format!("{field} 链接格式无效"),
        ));
    }
    let parsed = reqwest::Url::parse(s)
        .map_err(|_| ApiError::bad_request("invalid_sso_url", format!("{field} 必须是合法 URL")))?;
    crate::net_guard::ensure_ssrf_safe_url(&parsed, allow_loopback).map_err(|reason| {
        ApiError::bad_request(
            "invalid_sso_url",
            format!("{field} 目标地址被 SSRF 安全策略拦截: {reason}"),
        )
    })?;
    let scheme = parsed.scheme();
    let host = parsed.host_str().unwrap_or_default().to_ascii_lowercase();
    let is_loopback = host == "localhost"
        || host.ends_with(".localhost")
        || host == "127.0.0.1"
        || host == "::1"
        || host == "[::1]";
    if scheme == "https" && !host.is_empty() {
        return Ok(parsed.to_string());
    }
    if allow_loopback && scheme == "http" && is_loopback {
        return Ok(parsed.to_string());
    }
    Err(ApiError::bad_request(
        "invalid_sso_url",
        format!("{field} 必须使用 https:// 协议"),
    ))
}

fn valid_s256_challenge(v: &str) -> bool {
    v.len() == 43
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn valid_pkce_verifier(v: &str) -> bool {
    (43..=128).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

fn s256_b64(v: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(v.as_bytes()))
}

fn generate_domain_verification_token() -> String {
    let mut buf = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut buf);
    format!("oarchat-verify={}", hex::encode(buf))
}

#[derive(Debug)]
pub enum SsoCallbackOutcome {
    Handoff {
        attempt_id: Uuid,
        handoff_code: String,
        client_kind: String,
        workspace_slug: String,
        return_origin: Option<String>,
    },
    DirectAuth(AuthResponse),
    MissingHandoffChallenge,
}

pub(crate) fn is_public_consumer_email_domain(domain: &str) -> bool {
    matches!(
        domain,
        "gmail.com"
            | "googlemail.com"
            | "outlook.com"
            | "hotmail.com"
            | "live.com"
            | "icloud.com"
            | "me.com"
            | "yahoo.com"
            | "qq.com"
            | "163.com"
            | "126.com"
            | "foxmail.com"
            | "proton.me"
            | "protonmail.com"
    )
}

fn normalize_email_domains(raw: &[String]) -> ApiResult<Vec<String>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in raw {
        let d = item.trim().trim_start_matches('@').to_ascii_lowercase();
        if d.is_empty() {
            continue;
        }
        if d.len() > 253
            || !d.contains('.')
            || !d
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        {
            return Err(ApiError::bad_request(
                "invalid_sso_domain",
                format!("无效的企业邮箱域名: {d}"),
            ));
        }
        if seen.insert(d.clone()) {
            out.push(d);
        }
    }
    Ok(out)
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

const MAX_XML_ENTITY_LEN: usize = 16;
const MAX_SAML_XML_BYTES: usize = 300 * 1024;
const MAX_SAML_XML_AMPERSANDS: usize = 4096;
const MAX_SAML_XML_ELEMENTS: usize = 2048;

fn xml_unescape(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            // Security (F-f3efd60adf): Bound entity lookahead to MAX_XML_ENTITY_LEN bytes
            // so adversarial `&`-heavy inputs run in strictly linear O(n) time.
            let search_end = (i + 1 + MAX_XML_ENTITY_LEN).min(bytes.len());
            if let Some(semi_rel) = bytes[i + 1..search_end].iter().position(|&b| b == b';') {
                let ent = &s[i + 1..i + 1 + semi_rel];
                let decoded = match ent {
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "amp" => Some('&'),
                    _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                        u32::from_str_radix(&ent[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                    }
                    _ if ent.starts_with('#') => {
                        ent[1..].parse::<u32>().ok().and_then(char::from_u32)
                    }
                    _ => None,
                };
                if let Some(ch) = decoded {
                    out.push(ch);
                    i += semi_rel + 2;
                    continue;
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Workspace-aware DNS TXT domain ownership verification policy (`S1-1`).
///
/// - Multi-tenant Cloud (`billing_enabled`): EVERY workspace requires DNS TXT verification.
/// - Local dev / CI (`!deployed && !billing_enabled`): all workspaces exempt so local multi-workspace
///   tests work without public DNS TXT records.
/// - Deployed self-hosted (`deployed && !billing_enabled`):
///   - Unrestricted or commercial `.oar-license`: ONLY the earliest-created non-suspended primary
///     workspace is exempt; every secondary workspace requires DNS TXT verification.
///   - Community tier: every workspace requires DNS TXT verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsVerificationPolicy {
    ExemptAll,
    ExemptPrimaryOnly(Option<Uuid>),
    RequireAll,
}

impl DnsVerificationPolicy {
    pub fn evaluate(
        deployed: bool,
        billing_enabled: bool,
        self_hosted_entitled: bool,
        primary_workspace_id: Option<Uuid>,
    ) -> Self {
        if billing_enabled {
            Self::RequireAll
        } else if !deployed {
            Self::ExemptAll
        } else if self_hosted_entitled {
            Self::ExemptPrimaryOnly(primary_workspace_id)
        } else {
            Self::RequireAll
        }
    }

    pub fn requires_dns_for_workspace(self, workspace_id: Uuid) -> bool {
        match self {
            Self::ExemptAll => false,
            Self::ExemptPrimaryOnly(primary_id) => primary_id != Some(workspace_id),
            Self::RequireAll => true,
        }
    }
}

async fn dns_verification_policy(st: &AppState) -> DnsVerificationPolicy {
    let snap = st.runtime.load();
    let billing_enabled = snap.billing.enabled;
    let deployed = st.is_deployed_env();
    if billing_enabled {
        return DnsVerificationPolicy::RequireAll;
    }
    if !deployed {
        return DnsVerificationPolicy::ExemptAll;
    }
    let self_hosted_entitled = if snap.plans.is_self_hosted_unrestricted(false) {
        true
    } else {
        let inst_id = (!snap.push.relay_instance_id.trim().is_empty())
            .then_some(snap.push.relay_instance_id.trim());
        ee::load_effective_license_at(&st.db, inst_id, None, Utc::now())
            .await
            .is_ok_and(|lic| lic.effective_tier != "community")
    };
    if !self_hosted_entitled {
        return DnsVerificationPolicy::RequireAll;
    }
    let primary_ws_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM workspaces WHERE suspended_at IS NULL ORDER BY created_at ASC, id ASC LIMIT 1",
    )
    .fetch_optional(&st.db)
    .await
    .unwrap_or(None);
    DnsVerificationPolicy::evaluate(deployed, billing_enabled, true, primary_ws_id)
}

/// Returns `true` when DNS TXT domain ownership verification is mandatory for `workspace_id`.
pub async fn requires_dns_domain_verification_for_workspace(
    st: &AppState,
    workspace_id: Uuid,
) -> bool {
    dns_verification_policy(st)
        .await
        .requires_dns_for_workspace(workspace_id)
}

/// Returns `true` when DNS TXT domain ownership verification is mandatory instance-wide
/// (i.e. not exempt in local dev/CI). Prefer [`requires_dns_domain_verification_for_workspace`]
/// whenever a target `workspace_id` is known.
#[allow(dead_code)]
pub async fn requires_dns_domain_verification(st: &AppState) -> bool {
    !matches!(
        dns_verification_policy(st).await,
        DnsVerificationPolicy::ExemptAll
    )
}

fn api_base_for_state(st: &AppState) -> String {
    let snap = st.runtime.load();
    let raw = if !snap.release.public_api_base_url.trim().is_empty() {
        snap.release.public_api_base_url.trim()
    } else {
        st.public_api_base_url.trim()
    };
    raw.trim_end_matches('/').to_string()
}

pub async fn get_workspace_sso_config(
    st: &AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<WorkspaceSsoConfigDto> {
    let role = db::workspace_role(&st.db, workspace_id, actor_id).await?;
    if !matches!(role.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    let slug: String = sqlx::query_scalar("SELECT slug FROM workspaces WHERE id = $1")
        .bind(workspace_id)
        .fetch_optional(&st.db)
        .await?
        .ok_or(ApiError::NotFound)?;

    let snap = st.runtime.load();
    let caps =
        ee::effective_workspace_capabilities_for_snap(&st.db, workspace_id, &snap, None).await?;

    let api_base = api_base_for_state(st);
    let default_meta = format!("{api_base}/v1/auth/sso/{slug}/saml/metadata.xml");
    let default_acs = format!("{api_base}/v1/auth/sso/{slug}/saml/acs");

    let row = sqlx::query(
        "SELECT protocol, enabled, enforce_sso, email_domains, verified_email_domains,
                domain_verification_token,
                oidc_issuer, oidc_client_id, (oidc_client_secret_enc IS NOT NULL) AS has_secret,
                oidc_authorize_url, oidc_token_url, oidc_userinfo_url, oidc_jwks_uri, oidc_jwks_json,
                saml_idp_entity_id, saml_idp_sso_url, saml_idp_cert_pem, saml_sp_entity_id,
                white_label_title, white_label_subtitle, white_label_logo_url, white_label_hide_oarchat_brand
         FROM workspace_sso_configs
         WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_optional(&st.db)
    .await?;

    let Some(r) = row else {
        let verification_token = generate_domain_verification_token();
        sqlx::query(
            "INSERT INTO workspace_sso_configs (workspace_id, domain_verification_token)
             VALUES ($1, $2)
             ON CONFLICT (workspace_id) DO NOTHING",
        )
        .bind(workspace_id)
        .bind(&verification_token)
        .execute(&st.db)
        .await?;
        let stored_token: String = sqlx::query_scalar(
            "SELECT domain_verification_token FROM workspace_sso_configs WHERE workspace_id = $1",
        )
        .bind(workspace_id)
        .fetch_optional(&st.db)
        .await?
        .filter(|s: &String| !s.trim().is_empty())
        .unwrap_or(verification_token);
        return Ok(WorkspaceSsoConfigDto {
            workspace_id,
            protocol: "oidc".into(),
            enabled: false,
            enforce_sso: false,
            email_domains: Vec::new(),
            verified_email_domains: Vec::new(),
            domain_verification_token: stored_token,
            oidc_issuer: String::new(),
            oidc_client_id: String::new(),
            oidc_has_client_secret: false,
            oidc_authorize_url: String::new(),
            oidc_token_url: String::new(),
            oidc_userinfo_url: String::new(),
            oidc_jwks_uri: String::new(),
            oidc_jwks_json: String::new(),
            saml_idp_entity_id: String::new(),
            saml_idp_sso_url: String::new(),
            saml_idp_cert_pem: String::new(),
            saml_sp_entity_id: default_meta.clone(),
            saml_metadata_url: default_meta,
            saml_acs_url: default_acs,
            white_label_title: String::new(),
            white_label_subtitle: String::new(),
            white_label_logo_url: String::new(),
            white_label_hide_oarchat_brand: false,
            entitled_sso: caps.sso_scim,
            entitled_white_label: caps.white_label_login,
        });
    };

    let mut domain_verification_token: String = r.get("domain_verification_token");
    if domain_verification_token.trim().is_empty() {
        domain_verification_token = generate_domain_verification_token();
        let _ = sqlx::query(
            "UPDATE workspace_sso_configs
             SET domain_verification_token = $2
             WHERE workspace_id = $1 AND domain_verification_token = ''",
        )
        .bind(workspace_id)
        .bind(&domain_verification_token)
        .execute(&st.db)
        .await;
    }

    let saved_sp_id: String = r.get("saml_sp_entity_id");
    Ok(WorkspaceSsoConfigDto {
        workspace_id,
        protocol: r.get("protocol"),
        enabled: r.get("enabled"),
        enforce_sso: r.get("enforce_sso"),
        email_domains: r.get("email_domains"),
        verified_email_domains: r.get("verified_email_domains"),
        domain_verification_token,
        oidc_issuer: r.get("oidc_issuer"),
        oidc_client_id: r.get("oidc_client_id"),
        oidc_has_client_secret: r.get("has_secret"),
        oidc_authorize_url: r.get("oidc_authorize_url"),
        oidc_token_url: r.get("oidc_token_url"),
        oidc_userinfo_url: r.get("oidc_userinfo_url"),
        oidc_jwks_uri: r.get("oidc_jwks_uri"),
        oidc_jwks_json: r.get("oidc_jwks_json"),
        saml_idp_entity_id: r.get("saml_idp_entity_id"),
        saml_idp_sso_url: r.get("saml_idp_sso_url"),
        saml_idp_cert_pem: r.get("saml_idp_cert_pem"),
        saml_sp_entity_id: if saved_sp_id.trim().is_empty() {
            default_meta.clone()
        } else {
            saved_sp_id
        },
        saml_metadata_url: default_meta,
        saml_acs_url: default_acs,
        white_label_title: r.get("white_label_title"),
        white_label_subtitle: r.get("white_label_subtitle"),
        white_label_logo_url: r.get("white_label_logo_url"),
        white_label_hide_oarchat_brand: r.get("white_label_hide_oarchat_brand"),
        entitled_sso: caps.sso_scim,
        entitled_white_label: caps.white_label_login,
    })
}

pub async fn update_workspace_sso_config(
    st: &AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
    req: &UpdateWorkspaceSsoConfigRequest,
) -> ApiResult<WorkspaceSsoConfigDto> {
    // Security (F-cf06f5260c): Only workspace owners may mutate SSO IdP trust configuration.
    let role = db::workspace_role(&st.db, workspace_id, actor_id).await?;
    if role.as_deref() != Some("owner") {
        return Err(ApiError::Forbidden);
    }
    let snap = st.runtime.load();
    let caps =
        ee::effective_workspace_capabilities_for_snap(&st.db, workspace_id, &snap, None).await?;
    if !caps.sso_scim {
        return Err(ApiError::forbidden(
            "sso_plan_required",
            "企业 SAML 2.0 / OIDC 单点登录需要 Cloud Business 或 Self-Hosted Business 方案",
        ));
    }

    let has_white_label = !req.white_label_title.trim().is_empty()
        || !req.white_label_subtitle.trim().is_empty()
        || !req.white_label_logo_url.trim().is_empty()
        || req.white_label_hide_oarchat_brand;
    if has_white_label && !caps.white_label_login {
        return Err(ApiError::forbidden(
            "white_label_requires_self_hosted_business",
            "自定义白标登录页仅对 Self-Hosted Business 商业授权开放",
        ));
    }

    let protocol = req.protocol.trim().to_ascii_lowercase();
    if !matches!(protocol.as_str(), "oidc" | "saml") {
        return Err(ApiError::bad_request(
            "invalid_sso_protocol",
            "SSO 协议仅支持 oidc 或 saml",
        ));
    }

    let allow_loopback = st.runtime.load().allow_loopback_endpoints;
    let email_domains = normalize_email_domains(&req.email_domains)?;
    if let Some(pub_dom) = email_domains
        .iter()
        .find(|d| is_public_consumer_email_domain(d))
    {
        return Err(ApiError::bad_request(
            "sso_public_domain_forbidden",
            format!("不允许将公共消费邮箱域名（{pub_dom}）绑定为企业 SSO 域名"),
        ));
    }
    if req.enabled && email_domains.is_empty() {
        return Err(ApiError::bad_request(
            "sso_email_domains_required",
            "启用企业 SSO 时必须配置至少一个专属企业邮箱域名",
        ));
    }
    let oidc_authorize_url = validate_sso_url(
        &req.oidc_authorize_url,
        "oidc_authorize_url",
        allow_loopback,
    )?;
    let oidc_token_url = validate_sso_url(&req.oidc_token_url, "oidc_token_url", allow_loopback)?;
    let oidc_userinfo_url =
        validate_sso_url(&req.oidc_userinfo_url, "oidc_userinfo_url", allow_loopback)?;
    let oidc_jwks_uri = validate_sso_url(&req.oidc_jwks_uri, "oidc_jwks_uri", allow_loopback)?;
    let saml_idp_sso_url =
        validate_sso_url(&req.saml_idp_sso_url, "saml_idp_sso_url", allow_loopback)?;
    let white_label_logo_url = validate_sso_url(
        &req.white_label_logo_url,
        "white_label_logo_url",
        allow_loopback,
    )?;

    let saml_cert = req.saml_idp_cert_pem.trim().to_string();
    if !saml_cert.is_empty() {
        parse_x509_spki_from_pem(&saml_cert).map_err(|msg| {
            ApiError::bad_request(
                "invalid_saml_certificate",
                format!("IdP X.509 证书无效: {msg}"),
            )
        })?;
    }
    let jwks_json = req.oidc_jwks_json.trim().to_string();
    if !jwks_json.is_empty() {
        let _: JwksDocument = serde_json::from_str(&jwks_json)
            .map_err(|_| ApiError::bad_request("invalid_oidc_jwks", "OIDC JWKS JSON 格式不正确"))?;
    }

    if req.enabled {
        if protocol == "oidc" {
            if req.oidc_issuer.trim().is_empty()
                || req.oidc_client_id.trim().is_empty()
                || oidc_authorize_url.is_empty()
                || oidc_token_url.is_empty()
                || (oidc_jwks_uri.is_empty() && jwks_json.is_empty())
            {
                return Err(ApiError::bad_request(
                    "incomplete_oidc_config",
                    "启用 OIDC SSO 需填写 Issuer、Client ID、Authorize/Token URL 及 JWKS",
                ));
            }
        } else if req.saml_idp_entity_id.trim().is_empty()
            || saml_idp_sso_url.is_empty()
            || saml_cert.is_empty()
        {
            return Err(ApiError::bad_request(
                "incomplete_saml_config",
                "启用 SAML 2.0 SSO 需填写 IdP EntityID、IdP SSO URL 与 IdP X.509 签名证书",
            ));
        }
    }

    let mut tx = st.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    if req.enabled && !email_domains.is_empty() {
        let mut lock_domains = email_domains.clone();
        lock_domains.sort();
        for dom in &lock_domains {
            let key = format!("sso_domain:{dom}");
            sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
                .bind(&key)
                .execute(&mut *tx)
                .await?;
        }
        let claimed: Option<Uuid> = sqlx::query_scalar(
            "SELECT workspace_id
             FROM workspace_sso_configs
             WHERE workspace_id <> $1
               AND enabled = TRUE
               AND email_domains && $2
             LIMIT 1",
        )
        .bind(workspace_id)
        .bind(&email_domains)
        .fetch_optional(&mut *tx)
        .await?;
        if claimed.is_some() {
            return Err(ApiError::conflict(
                "sso_domain_already_claimed",
                "所填企业邮箱域名已被其他已启用 SSO 的工作区占用",
            ));
        }
    }

    let existing_row = sqlx::query(
        "SELECT oidc_issuer, oidc_client_id, oidc_token_url,
                oidc_client_secret_enc, verified_email_domains, domain_verification_token
         FROM workspace_sso_configs
         WHERE workspace_id = $1 FOR UPDATE",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?;

    let existing_secret: Option<Vec<u8>> = existing_row
        .as_ref()
        .and_then(|r| r.get::<Option<Vec<u8>>, _>("oidc_client_secret_enc"));
    // Security (F-5150005173): Never forward an existing stored OIDC client_secret to a newly
    // changed token endpoint, issuer, or client_id without explicitly re-entering the secret.
    let oidc_secret_binding_changed = existing_row.as_ref().is_some_and(|r| {
        let prev_issuer: String = r.get("oidc_issuer");
        let prev_client_id: String = r.get("oidc_client_id");
        let prev_token_url: String = r.get("oidc_token_url");
        prev_issuer.trim() != req.oidc_issuer.trim()
            || prev_client_id.trim() != req.oidc_client_id.trim()
            || prev_token_url.trim() != oidc_token_url.trim()
    });
    let existing_verified: Vec<String> = existing_row
        .as_ref()
        .map(|r| r.get::<Vec<String>, _>("verified_email_domains"))
        .unwrap_or_default();
    let verification_token: String = existing_row
        .as_ref()
        .map(|r| r.get::<String, _>("domain_verification_token"))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(generate_domain_verification_token);

    let verified_domains: Vec<String> = existing_verified
        .into_iter()
        .filter(|d| email_domains.iter().any(|ed| ed == d))
        .collect();

    // Multi-tenant Cloud & secondary self-hosted workspaces: require DNS TXT domain ownership
    // verification before enabling SSO so a rogue tenant cannot claim another company's domain
    // or poison `/v1/auth/sso/discover`.
    let require_dns_verification =
        requires_dns_domain_verification_for_workspace(st, workspace_id).await;
    if req.enabled && require_dns_verification {
        let unverified: Vec<&str> = email_domains
            .iter()
            .map(String::as_str)
            .filter(|d| !verified_domains.iter().any(|v| v == d))
            .collect();
        if !unverified.is_empty() {
            return Err(ApiError::forbidden(
                "sso_domain_not_verified",
                format!(
                    "请先通过 DNS TXT 记录验证企业域名所有权（_oarchat-verification.{} -> {}）后再启用 SSO",
                    unverified.join(", "),
                    verification_token
                ),
            ));
        }
    }

    // Prevent multi-workspace owner self-lockout: `enforce_sso` applies to owners, while
    // `finalize_sso_login` blocks accounts that belong to other active workspaces. Refuse to
    // enable `enforce_sso` when any active workspace owner whose email domain is covered would
    // be rejected by cross-workspace SSO protection.
    if req.enabled && req.enforce_sso {
        let active_owners: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT u.id, lower(u.email)
             FROM memberships m
             JOIN users u ON u.id = m.user_id
             WHERE m.workspace_id = $1
               AND m.role = 'owner'
               AND m.deactivated_at IS NULL
               AND u.deactivated_at IS NULL",
        )
        .bind(workspace_id)
        .fetch_all(&mut *tx)
        .await?;
        for (owner_id, owner_email_lower) in active_owners {
            let Some((_, owner_domain)) = owner_email_lower.split_once('@') else {
                continue;
            };
            let covered = email_domains.iter().any(|d| d == owner_domain)
                && (!require_dns_verification
                    || verified_domains.iter().any(|v| v == owner_domain));
            if !covered {
                continue;
            }
            let owner_domain_verified = verified_domains.iter().any(|v| v == owner_domain);
            let has_other_non_guest_ws: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1 FROM memberships
                     WHERE user_id = $1 AND workspace_id <> $2
                       AND deactivated_at IS NULL AND role <> 'guest'
                 )",
            )
            .bind(owner_id)
            .bind(workspace_id)
            .fetch_one(&mut *tx)
            .await?;
            let has_other_pending_invite: bool = if !has_other_non_guest_ws {
                sqlx::query_scalar(
                    "SELECT EXISTS (
                         SELECT 1
                         FROM pending_invite_acceptances pia
                         JOIN workspace_invites wi ON wi.id = pia.invite_id
                         WHERE pia.user_id = $1
                           AND wi.workspace_id <> $2
                           AND wi.revoked_at IS NULL
                           AND (wi.expires_at IS NULL OR wi.expires_at > now())
                     )",
                )
                .bind(owner_id)
                .bind(workspace_id)
                .fetch_one(&mut *tx)
                .await?
            } else {
                false
            };
            let has_other_guest_ws: bool =
                if !has_other_non_guest_ws && !has_other_pending_invite && !owner_domain_verified {
                    sqlx::query_scalar(
                        "SELECT EXISTS (
                             SELECT 1 FROM memberships
                             WHERE user_id = $1 AND workspace_id <> $2
                               AND deactivated_at IS NULL AND role = 'guest'
                         )",
                    )
                    .bind(owner_id)
                    .bind(workspace_id)
                    .fetch_one(&mut *tx)
                    .await?
                } else {
                    false
                };
            if has_other_non_guest_ws || has_other_pending_invite || has_other_guest_ws {
                return Err(ApiError::conflict(
                    "sso_enforce_owner_lockout",
                    "无法开启强制 SSO：工作区所有者账号同时关联了其他活跃工作区，开启强制 SSO 后将同时拦截本地密码登录与跨工作区 SSO 登录导致账号自锁。请先退出或转移其他工作区，或保持关闭强制 SSO。",
                ));
            }
        }
    }

    let next_secret_enc = match req.oidc_client_secret.as_deref() {
        Some(raw) if !raw.trim().is_empty() => {
            let mut m = Map::new();
            m.insert(
                "client_secret".into(),
                Value::String(raw.trim().to_string()),
            );
            Some(
                st.config_crypto
                    .encrypt_json("sso_oidc", &m)
                    .map_err(ApiError::Internal)?,
            )
        }
        _ if oidc_secret_binding_changed => None,
        _ => existing_secret,
    };

    sqlx::query(
        "INSERT INTO workspace_sso_configs (
            workspace_id, protocol, enabled, enforce_sso, email_domains,
            verified_email_domains, domain_verification_token,
            oidc_issuer, oidc_client_id, oidc_client_secret_enc,
            oidc_authorize_url, oidc_token_url, oidc_userinfo_url, oidc_jwks_uri, oidc_jwks_json,
            saml_idp_entity_id, saml_idp_sso_url, saml_idp_cert_pem, saml_sp_entity_id,
            white_label_title, white_label_subtitle, white_label_logo_url, white_label_hide_oarchat_brand,
            updated_by, updated_at
         )
         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,now())
         ON CONFLICT (workspace_id) DO UPDATE SET
            protocol = EXCLUDED.protocol,
            enabled = EXCLUDED.enabled,
            enforce_sso = EXCLUDED.enforce_sso,
            email_domains = EXCLUDED.email_domains,
            verified_email_domains = EXCLUDED.verified_email_domains,
            domain_verification_token = EXCLUDED.domain_verification_token,
            oidc_issuer = EXCLUDED.oidc_issuer,
            oidc_client_id = EXCLUDED.oidc_client_id,
            oidc_client_secret_enc = EXCLUDED.oidc_client_secret_enc,
            oidc_authorize_url = EXCLUDED.oidc_authorize_url,
            oidc_token_url = EXCLUDED.oidc_token_url,
            oidc_userinfo_url = EXCLUDED.oidc_userinfo_url,
            oidc_jwks_uri = EXCLUDED.oidc_jwks_uri,
            oidc_jwks_json = EXCLUDED.oidc_jwks_json,
            saml_idp_entity_id = EXCLUDED.saml_idp_entity_id,
            saml_idp_sso_url = EXCLUDED.saml_idp_sso_url,
            saml_idp_cert_pem = EXCLUDED.saml_idp_cert_pem,
            saml_sp_entity_id = EXCLUDED.saml_sp_entity_id,
            white_label_title = EXCLUDED.white_label_title,
            white_label_subtitle = EXCLUDED.white_label_subtitle,
            white_label_logo_url = EXCLUDED.white_label_logo_url,
            white_label_hide_oarchat_brand = EXCLUDED.white_label_hide_oarchat_brand,
            updated_by = EXCLUDED.updated_by,
            updated_at = now()",
    )
    .bind(workspace_id)
    .bind(&protocol)
    .bind(req.enabled)
    .bind(req.enforce_sso)
    .bind(&email_domains)
    .bind(&verified_domains)
    .bind(&verification_token)
    .bind(req.oidc_issuer.trim())
    .bind(req.oidc_client_id.trim())
    .bind(next_secret_enc.as_deref())
    .bind(&oidc_authorize_url)
    .bind(&oidc_token_url)
    .bind(&oidc_userinfo_url)
    .bind(&oidc_jwks_uri)
    .bind(&jwks_json)
    .bind(req.saml_idp_entity_id.trim())
    .bind(&saml_idp_sso_url)
    .bind(&saml_cert)
    .bind(req.saml_sp_entity_id.trim())
    .bind(req.white_label_title.trim().chars().take(120).collect::<String>())
    .bind(req.white_label_subtitle.trim().chars().take(240).collect::<String>())
    .bind(&white_label_logo_url)
    .bind(req.white_label_hide_oarchat_brand)
    .bind(actor_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    get_workspace_sso_config(st, workspace_id, actor_id).await
}

/// Verifies DNS TXT ownership (`_oarchat-verification.<domain> = oarchat-verify=<token>`) for all
/// configured enterprise email domains on this workspace.
pub async fn verify_workspace_sso_domains(
    st: &AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<SsoDomainVerifyResponse> {
    // Security (REG-sso-owner-lockout & F-cf06f5260c): Restrict DNS domain verification to
    // workspace owners only (matching `update_workspace_sso_config`), so a non-owner admin
    // cannot flip a domain to verified and activate `enforce_sso` against a multi-workspace owner.
    let role = db::workspace_role(&st.db, workspace_id, actor_id).await?;
    if role.as_deref() != Some("owner") {
        return Err(ApiError::Forbidden);
    }
    let cfg = get_workspace_sso_config(st, workspace_id, actor_id).await?;
    if !cfg.entitled_sso {
        return Err(ApiError::forbidden(
            "sso_plan_required",
            "企业 SAML 2.0 / OIDC 单点登录需要 Cloud Business 或 Self-Hosted Business 方案",
        ));
    }
    if cfg.email_domains.is_empty() {
        return Err(ApiError::bad_request(
            "sso_email_domains_required",
            "请先保存需要验证的企业邮箱域名",
        ));
    }
    let expected = cfg.domain_verification_token.trim().to_string();
    let mut verified: Vec<String> = Vec::new();
    let mut pending: Vec<String> = Vec::new();

    for domain in &cfg.email_domains {
        let fqdn = format!("_oarchat-verification.{domain}");
        let matched = match crate::net_guard::lookup_dns_txt_records(&fqdn).await {
            Ok(txts) => txts.iter().any(|t| t.trim() == expected),
            Err(_) => false,
        };
        if matched {
            verified.push(domain.clone());
        } else {
            pending.push(domain.clone());
        }
    }

    let mut tx = st.db.begin().await?;
    let actor_still_owner: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM memberships
             WHERE workspace_id = $1 AND user_id = $2
               AND role = 'owner' AND deactivated_at IS NULL
         )",
    )
    .bind(workspace_id)
    .bind(actor_id)
    .fetch_one(&mut *tx)
    .await?;
    if !actor_still_owner {
        return Err(ApiError::Forbidden);
    }
    let locked_row = sqlx::query(
        "SELECT enabled, enforce_sso, email_domains, domain_verification_token
         FROM workspace_sso_configs
         WHERE workspace_id = $1
         FOR UPDATE",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ApiError::bad_request(
            "sso_email_domains_required",
            "请先保存需要验证的企业邮箱域名",
        )
    })?;
    let cur_token: String = locked_row.get("domain_verification_token");
    if cur_token.trim() != expected {
        return Err(ApiError::conflict(
            "sso_config_changed",
            "SSO 域名校验令牌已发生并发变更，请重新验证",
        ));
    }
    let cur_domains: Vec<String> = locked_row.get("email_domains");
    let verified: Vec<String> = verified
        .into_iter()
        .filter(|d| cur_domains.iter().any(|cd| cd == d))
        .collect();
    let pending: Vec<String> = cur_domains
        .iter()
        .filter(|d| !verified.iter().any(|v| v == *d))
        .cloned()
        .collect();
    let enabled: bool = locked_row.get("enabled");
    let enforce_sso: bool = locked_row.get("enforce_sso");
    if enabled && enforce_sso && !verified.is_empty() {
        let owner_rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT m.user_id, lower(u.email)
             FROM memberships m
             JOIN users u ON u.id = m.user_id
             WHERE m.workspace_id = $1 AND m.role = 'owner' AND m.deactivated_at IS NULL
             ORDER BY m.user_id ASC",
        )
        .bind(workspace_id)
        .fetch_all(&mut *tx)
        .await?;
        for (owner_id, owner_email) in owner_rows {
            let Some((_, owner_domain)) = owner_email.split_once('@') else {
                continue;
            };
            if !verified.iter().any(|v| v == owner_domain) {
                continue;
            }
            let has_other_non_guest_ws: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1 FROM memberships
                     WHERE user_id = $1 AND workspace_id <> $2
                       AND deactivated_at IS NULL AND role <> 'guest'
                 )",
            )
            .bind(owner_id)
            .bind(workspace_id)
            .fetch_one(&mut *tx)
            .await?;
            let has_other_pending_invite: bool = if !has_other_non_guest_ws {
                sqlx::query_scalar(
                    "SELECT EXISTS (
                         SELECT 1
                         FROM pending_invite_acceptances pia
                         JOIN workspace_invites wi ON wi.id = pia.invite_id
                         WHERE pia.user_id = $1
                           AND wi.workspace_id <> $2
                           AND wi.revoked_at IS NULL
                           AND (wi.expires_at IS NULL OR wi.expires_at > now())
                     )",
                )
                .bind(owner_id)
                .bind(workspace_id)
                .fetch_one(&mut *tx)
                .await?
            } else {
                false
            };
            if has_other_non_guest_ws || has_other_pending_invite {
                return Err(ApiError::conflict(
                    "sso_enforce_owner_lockout",
                    "无法完成域名验证：当前已开启强制 SSO 且工作区所有者账号仍关联其他活跃工作区，验证通过将立即导致账号自锁。请先关闭强制 SSO 或退出其他工作区。",
                ));
            }
        }
    }

    sqlx::query(
        "UPDATE workspace_sso_configs
         SET verified_email_domains = $2, updated_at = now()
         WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .bind(&verified)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(SsoDomainVerifyResponse {
        verified_email_domains: verified,
        pending_email_domains: pending,
        verification_token: expected,
    })
}

pub async fn discover_sso(st: &AppState, q: &SsoDiscoverQuery) -> ApiResult<SsoDiscoverResponse> {
    let empty = SsoDiscoverResponse {
        sso_enabled: false,
        protocol: None,
        workspace_slug: None,
        workspace_name: None,
        authorize_url: None,
        enforce_sso: false,
        white_label_title: None,
        white_label_subtitle: None,
        white_label_logo_url: None,
        white_label_hide_oarchat_brand: false,
    };

    let slug = q
        .workspace_slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let domain = q
        .email
        .as_deref()
        .and_then(|e| {
            e.trim()
                .split_once('@')
                .map(|(_, d)| d.to_ascii_lowercase())
        })
        .filter(|d| !d.is_empty());

    let row =
        if let Some(slug) = slug {
            sqlx::query(
                "SELECT c.workspace_id, w.slug, w.name, c.protocol, c.enabled, c.enforce_sso,
                    c.white_label_title, c.white_label_subtitle, c.white_label_logo_url,
                    c.white_label_hide_oarchat_brand
             FROM workspaces w
             LEFT JOIN workspace_sso_configs c ON c.workspace_id = w.id
             WHERE w.slug = $1 AND w.suspended_at IS NULL
             LIMIT 1",
            )
            .bind(slug)
            .fetch_optional(&st.db)
            .await?
        } else if let Some(domain) = domain {
            match dns_verification_policy(st).await {
                DnsVerificationPolicy::ExemptAll => sqlx::query(
                    "SELECT c.workspace_id, w.slug, w.name, c.protocol, c.enabled, c.enforce_sso,
                            c.white_label_title, c.white_label_subtitle, c.white_label_logo_url,
                            c.white_label_hide_oarchat_brand
                     FROM workspace_sso_configs c
                     JOIN workspaces w ON w.id = c.workspace_id
                     WHERE w.suspended_at IS NULL AND c.enabled = TRUE AND $1 = ANY(c.email_domains)
                     ORDER BY c.updated_at DESC
                     LIMIT 1",
                )
                .bind(&domain)
                .fetch_optional(&st.db)
                .await?,
                DnsVerificationPolicy::ExemptPrimaryOnly(Some(primary_ws_id)) => sqlx::query(
                    "SELECT c.workspace_id, w.slug, w.name, c.protocol, c.enabled, c.enforce_sso,
                            c.white_label_title, c.white_label_subtitle, c.white_label_logo_url,
                            c.white_label_hide_oarchat_brand
                     FROM workspace_sso_configs c
                     JOIN workspaces w ON w.id = c.workspace_id
                     WHERE w.suspended_at IS NULL AND c.enabled = TRUE
                       AND $1 = ANY(c.email_domains)
                       AND ($1 = ANY(c.verified_email_domains) OR c.workspace_id = $2)
                     ORDER BY c.updated_at DESC
                     LIMIT 1",
                )
                .bind(&domain)
                .bind(primary_ws_id)
                .fetch_optional(&st.db)
                .await?,
                DnsVerificationPolicy::RequireAll
                | DnsVerificationPolicy::ExemptPrimaryOnly(None) => sqlx::query(
                    "SELECT c.workspace_id, w.slug, w.name, c.protocol, c.enabled, c.enforce_sso,
                            c.white_label_title, c.white_label_subtitle, c.white_label_logo_url,
                            c.white_label_hide_oarchat_brand
                     FROM workspace_sso_configs c
                     JOIN workspaces w ON w.id = c.workspace_id
                     WHERE w.suspended_at IS NULL AND c.enabled = TRUE
                       AND $1 = ANY(c.email_domains)
                       AND $1 = ANY(c.verified_email_domains)
                     ORDER BY c.updated_at DESC
                     LIMIT 1",
                )
                .bind(&domain)
                .fetch_optional(&st.db)
                .await?,
            }
        } else {
            return Ok(empty);
        };

    let Some(r) = row else {
        return Ok(empty);
    };
    let Some(ws_id): Option<Uuid> = r.get("workspace_id") else {
        return Ok(empty);
    };

    let snap = st.runtime.load();
    let caps = ee::effective_workspace_capabilities_for_snap(&st.db, ws_id, &snap, None).await?;
    let enabled: bool = r.get::<Option<bool>, _>("enabled").unwrap_or(false) && caps.sso_scim;
    let protocol: String = r
        .get::<Option<String>, _>("protocol")
        .unwrap_or_else(|| "oidc".into());
    let ws_slug: String = r.get("slug");
    let ws_name: String = r.get("name");
    let api_base = api_base_for_state(st);

    let authorize_url = enabled.then(|| {
        if protocol == "saml" {
            format!("{api_base}/v1/auth/sso/{ws_slug}/saml/login")
        } else {
            format!("{api_base}/v1/auth/sso/{ws_slug}/oidc/authorize")
        }
    });

    // Only Self-Hosted Business (`caps.white_label_login`) exposes white-label login branding!
    let (wl_title, wl_sub, wl_logo, wl_hide) = if caps.white_label_login {
        let t: String = r
            .get::<Option<String>, _>("white_label_title")
            .unwrap_or_default();
        let s: String = r
            .get::<Option<String>, _>("white_label_subtitle")
            .unwrap_or_default();
        let l: String = r
            .get::<Option<String>, _>("white_label_logo_url")
            .unwrap_or_default();
        let h: bool = r
            .get::<Option<bool>, _>("white_label_hide_oarchat_brand")
            .unwrap_or(false);
        (
            (!t.trim().is_empty()).then_some(t),
            (!s.trim().is_empty()).then_some(s),
            (!l.trim().is_empty()).then_some(l),
            h,
        )
    } else {
        (None, None, None, false)
    };

    Ok(SsoDiscoverResponse {
        sso_enabled: enabled,
        protocol: enabled.then_some(protocol),
        workspace_slug: Some(ws_slug),
        workspace_name: Some(ws_name),
        authorize_url,
        enforce_sso: enabled && r.get::<Option<bool>, _>("enforce_sso").unwrap_or(false),
        white_label_title: wl_title,
        white_label_subtitle: wl_sub,
        white_label_logo_url: wl_logo,
        white_label_hide_oarchat_brand: wl_hide,
    })
}

struct LoadedSsoWorkspace {
    workspace_id: Uuid,
    slug: String,
    email_domains: Vec<String>,
    verified_email_domains: Vec<String>,
    oidc_issuer: String,
    oidc_client_id: String,
    oidc_client_secret_enc: Option<Vec<u8>>,
    oidc_authorize_url: String,
    oidc_token_url: String,
    oidc_jwks_uri: String,
    oidc_jwks_json: String,
    saml_idp_entity_id: String,
    saml_idp_sso_url: String,
    saml_idp_cert_pem: String,
    saml_sp_entity_id: String,
}

async fn load_enabled_sso_workspace(
    st: &AppState,
    ws_slug: &str,
    expected_protocol: &str,
) -> ApiResult<LoadedSsoWorkspace> {
    let row = sqlx::query(
        "SELECT w.id, w.slug, c.protocol, c.enabled, c.email_domains, c.verified_email_domains,
                c.oidc_issuer, c.oidc_client_id, c.oidc_client_secret_enc,
                c.oidc_authorize_url, c.oidc_token_url, c.oidc_jwks_uri, c.oidc_jwks_json,
                c.saml_idp_entity_id, c.saml_idp_sso_url, c.saml_idp_cert_pem, c.saml_sp_entity_id
         FROM workspaces w
         JOIN workspace_sso_configs c ON c.workspace_id = w.id
         WHERE w.slug = $1 AND w.suspended_at IS NULL",
    )
    .bind(ws_slug.trim())
    .fetch_optional(&st.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let workspace_id: Uuid = row.get("id");
    let enabled: bool = row.get("enabled");
    let protocol: String = row.get("protocol");
    if !enabled || protocol != expected_protocol {
        return Err(ApiError::forbidden(
            "sso_not_enabled",
            "该工作区未启用对应企业 SSO 协议",
        ));
    }
    let snap = st.runtime.load();
    let caps =
        ee::effective_workspace_capabilities_for_snap(&st.db, workspace_id, &snap, None).await?;
    if !caps.sso_scim {
        return Err(ApiError::forbidden(
            "sso_plan_required",
            "企业 SSO 授权未激活或已过期",
        ));
    }

    Ok(LoadedSsoWorkspace {
        workspace_id,
        slug: row.get("slug"),
        email_domains: row.get("email_domains"),
        verified_email_domains: row.get("verified_email_domains"),
        oidc_issuer: row.get("oidc_issuer"),
        oidc_client_id: row.get("oidc_client_id"),
        oidc_client_secret_enc: row.get("oidc_client_secret_enc"),
        oidc_authorize_url: row.get("oidc_authorize_url"),
        oidc_token_url: row.get("oidc_token_url"),
        oidc_jwks_uri: row.get("oidc_jwks_uri"),
        oidc_jwks_json: row.get("oidc_jwks_json"),
        saml_idp_entity_id: row.get("saml_idp_entity_id"),
        saml_idp_sso_url: row.get("saml_idp_sso_url"),
        saml_idp_cert_pem: row.get("saml_idp_cert_pem"),
        saml_sp_entity_id: row.get("saml_sp_entity_id"),
    })
}

const DEFAULT_MAX_PENDING_SSO_ATTEMPTS_PER_IP: i64 = 128;
const MAX_PENDING_SSO_ATTEMPTS_UNKNOWN_IP: i64 = 4;
const MAX_PENDING_SSO_ATTEMPTS_PER_CHALLENGE: i64 = 4;
const SSO_SOURCE_LOCK_NAMESPACE: i32 = 0x5353_4F41;

fn compute_sso_attempt_ip_cap(source_ip: &str, soft_cap: i64, env_override: Option<i64>) -> i64 {
    if source_ip == "unknown" {
        MAX_PENDING_SSO_ATTEMPTS_UNKNOWN_IP
    } else {
        let max_per_ip =
            env_override.map_or(DEFAULT_MAX_PENDING_SSO_ATTEMPTS_PER_IP, |n| n.clamp(4, 512));
        (soft_cap / 16).clamp(4, max_per_ip)
    }
}

fn max_pending_sso_attempts_per_ip_env() -> Option<i64> {
    std::env::var("SSO_MAX_PENDING_PER_IP")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
}

async fn admit_sso_auth_attempt_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    soft_cap: i64,
    client_ip: Option<&str>,
    challenge: Option<&str>,
) -> ApiResult<String> {
    let source_ip = client_ip
        .map(str::trim)
        .filter(|ip| !ip.is_empty())
        .unwrap_or("unknown");
    let soft_cap = soft_cap.max(64);
    let ip_cap =
        compute_sso_attempt_ip_cap(source_ip, soft_cap, max_pending_sso_attempts_per_ip_env());

    // Serialize per-source admission in deterministic lock order (`ip:` then `ch:`)
    // matching `oauth_login_attempts` so concurrent bursts cannot race past quotas.
    let ip_lock_key = format!("ip:{source_ip}");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), $2)")
        .bind(&ip_lock_key)
        .bind(SSO_SOURCE_LOCK_NAMESPACE)
        .execute(&mut **tx)
        .await?;
    if let Some(ch) = challenge {
        let ch_lock_key = format!("ch:{ch}");
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1), $2)")
            .bind(&ch_lock_key)
            .bind(SSO_SOURCE_LOCK_NAMESPACE)
            .execute(&mut **tx)
            .await?;
    }

    // Purge expired rows in bounded batches so stale attempts never pin quotas or bloat the table.
    sqlx::query(
        "DELETE FROM sso_auth_attempts
         WHERE id IN (SELECT id FROM sso_auth_attempts WHERE expires_at <= now() LIMIT 256)",
    )
    .execute(&mut **tx)
    .await?;

    // Independent per-source-IP active quota: reject ONLY the over-quota IP.
    let ip_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sso_auth_attempts
         WHERE client_ip = $1 AND expires_at > now() AND consumed_at IS NULL",
    )
    .bind(source_ip)
    .fetch_one(&mut **tx)
    .await?;
    if ip_cnt >= ip_cap {
        return Err(ApiError::rate_limited(60));
    }

    // Independent per-challenge active quota when PKCE challenge is provided.
    if let Some(ch) = challenge {
        let ch_cnt: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sso_auth_attempts
             WHERE client_challenge = $1 AND expires_at > now() AND consumed_at IS NULL",
        )
        .bind(ch)
        .fetch_one(&mut **tx)
        .await?;
        if ch_cnt >= MAX_PENDING_SSO_ATTEMPTS_PER_CHALLENGE {
            return Err(ApiError::rate_limited(60));
        }
    }

    // Fair-share capacity control: evict the oldest unconsumed attempts without an issued handoff
    // from the heaviest other source IP(s) first so one attacker cannot starve fresh IPs.
    let global_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sso_auth_attempts
         WHERE expires_at > now() AND consumed_at IS NULL",
    )
    .fetch_one(&mut **tx)
    .await?;
    if global_cnt >= soft_cap {
        let excess = (global_cnt - soft_cap + 1).min(32);
        sqlx::query(
            "WITH ip_load AS (
                SELECT COALESCE(client_ip, 'unknown') AS ip, count(*)::bigint AS cnt
                FROM sso_auth_attempts
                WHERE expires_at > now() AND consumed_at IS NULL AND handoff_hash IS NULL
                GROUP BY COALESCE(client_ip, 'unknown')
            ), victims AS (
                SELECT a.id
                FROM sso_auth_attempts a
                JOIN ip_load l ON l.ip = COALESCE(a.client_ip, 'unknown')
                WHERE a.expires_at > now()
                  AND a.consumed_at IS NULL
                  AND a.handoff_hash IS NULL
                  AND COALESCE(a.client_ip, 'unknown') <> $1
                ORDER BY l.cnt DESC, a.expires_at ASC
                LIMIT $2
                FOR UPDATE OF a SKIP LOCKED
            )
            DELETE FROM sso_auth_attempts
            WHERE id IN (SELECT id FROM victims)",
        )
        .bind(source_ip)
        .bind(excess)
        .execute(&mut **tx)
        .await?;
    }

    Ok(source_ip.to_string())
}

fn normalize_handoff_params<'a>(
    handoff_challenge: Option<&'a str>,
    client_kind: Option<&'a str>,
) -> ApiResult<(Option<&'a str>, &'static str)> {
    let challenge = handoff_challenge.map(str::trim).filter(|s| !s.is_empty());
    if let Some(ch) = challenge
        && !valid_s256_challenge(ch)
    {
        return Err(ApiError::bad_request(
            "sso_state_invalid",
            "SSO PKCE handoff_challenge 格式无效",
        ));
    }
    let kind = match (
        challenge.is_some(),
        client_kind.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (true, Some("web")) => "web",
        (true, Some("native")) => "native",
        (true, Some("mobile")) => "mobile",
        (true, None | Some("manual")) => "manual",
        (false, None | Some("api")) => "api",
        (false, Some("native")) => "native",
        (false, Some("web" | "mobile" | "manual")) => {
            return Err(ApiError::bad_request(
                "sso_handoff_challenge_required",
                "浏览器或移动端发起企业 SSO 登录必须提供 PKCE handoff_challenge",
            ));
        }
        _ => {
            return Err(ApiError::bad_request(
                "sso_state_invalid",
                "无效的 SSO client_kind 参数",
            ));
        }
    };
    Ok((challenge, kind))
}

#[allow(dead_code)]
pub async fn start_oidc_authorize(
    st: &AppState,
    ws_slug: &str,
    handoff_challenge: Option<&str>,
    client_kind: Option<&str>,
) -> ApiResult<(String, Uuid, String, String)> {
    start_oidc_authorize_for_request(st, ws_slug, handoff_challenge, client_kind, None, None).await
}

#[allow(dead_code)]
pub async fn start_oidc_authorize_with_origin(
    st: &AppState,
    ws_slug: &str,
    handoff_challenge: Option<&str>,
    client_kind: Option<&str>,
    return_origin: Option<&str>,
) -> ApiResult<(String, Uuid, String, String)> {
    start_oidc_authorize_for_request(
        st,
        ws_slug,
        handoff_challenge,
        client_kind,
        None,
        return_origin,
    )
    .await
}

pub async fn start_oidc_authorize_for_request(
    st: &AppState,
    ws_slug: &str,
    handoff_challenge: Option<&str>,
    client_kind: Option<&str>,
    client_ip: Option<&str>,
    return_origin: Option<&str>,
) -> ApiResult<(String, Uuid, String, String)> {
    let (challenge, kind) = normalize_handoff_params(handoff_challenge, client_kind)?;
    let stored_return_origin = (kind == "web")
        .then_some(return_origin)
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let cfg = load_enabled_sso_workspace(st, ws_slug, "oidc").await?;
    let attempt_id = Uuid::new_v4();
    let state_token = rand_urlsafe(24);
    let nonce = rand_urlsafe(20);
    let pkce_verifier = rand_urlsafe(32);
    let pkce_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(pkce_verifier.as_bytes()));
    let api_base = api_base_for_state(st);
    let callback_url = format!("{api_base}/v1/auth/sso/{}/oidc/callback", cfg.slug);
    let soft_cap = st.runtime.load().oauth.max_pending_attempts;

    let mut tx = st.db.begin().await?;
    let source_ip = admit_sso_auth_attempt_in_tx(&mut tx, soft_cap, client_ip, challenge).await?;
    sqlx::query(
        "INSERT INTO sso_auth_attempts
            (id, workspace_id, protocol, state_token, nonce, pkce_verifier, redirect_uri,
             client_challenge, client_kind, client_ip, return_origin, expires_at)
         VALUES ($1, $2, 'oidc', $3, $4, $5, $6, $7, $8, $9, $10, now() + interval '10 minutes')",
    )
    .bind(attempt_id)
    .bind(cfg.workspace_id)
    .bind(&state_token)
    .bind(&nonce)
    .bind(&pkce_verifier)
    .bind(&callback_url)
    .bind(challenge)
    .bind(kind)
    .bind(&source_ip)
    .bind(stored_return_origin)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let mut url = reqwest::Url::parse(&cfg.oidc_authorize_url)
        .map_err(|_| ApiError::bad_request("invalid_sso_url", "OIDC authorize_url 无效"))?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &cfg.oidc_client_id)
        .append_pair("redirect_uri", &callback_url)
        .append_pair("scope", "openid email profile")
        .append_pair("state", &state_token)
        .append_pair("nonce", &nonce)
        .append_pair("code_challenge", &pkce_challenge)
        .append_pair("code_challenge_method", "S256");

    Ok((url.to_string(), attempt_id, state_token, nonce))
}

/// Atomically consumes an active unconsumed OIDC attempt when the IdP returns an `error` callback,
/// returning `(attempt_id, client_kind, return_origin)` so Web/Mobile clients can be redirected back cleanly.
pub async fn cancel_oidc_attempt(
    st: &AppState,
    ws_slug: &str,
    state_token: &str,
) -> ApiResult<Option<(Uuid, String, Option<String>)>> {
    let state_token = state_token.trim();
    if state_token.is_empty() {
        return Ok(None);
    }
    let row: Option<(Uuid, String, Option<String>)> = sqlx::query_as(
        "UPDATE sso_auth_attempts a
         SET consumed_at = now()
         FROM workspaces w
         WHERE a.workspace_id = w.id
           AND w.slug = $1
           AND w.suspended_at IS NULL
           AND a.protocol = 'oidc'
           AND a.state_token = $2
           AND a.consumed_at IS NULL
           AND a.expires_at > now()
         RETURNING a.id, a.client_kind, a.return_origin",
    )
    .bind(ws_slug.trim())
    .bind(state_token)
    .fetch_optional(&st.db)
    .await?;
    Ok(row)
}

#[derive(Debug, Deserialize)]
struct JwksDocument {
    keys: Vec<JwkKey>,
}

#[derive(Debug, Deserialize)]
struct JwkKey {
    kty: String,
    #[serde(default)]
    kid: Option<String>,
    #[serde(rename = "use", default)]
    key_use: Option<String>,
    #[serde(default)]
    alg: Option<String>,
    #[serde(default)]
    n: Option<String>,
    #[serde(default)]
    e: Option<String>,
    #[serde(default)]
    x: Option<String>,
    #[serde(default)]
    y: Option<String>,
    #[serde(default)]
    crv: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OidcIdTokenClaims {
    #[serde(default)]
    nonce: Option<String>,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    email_verified: Option<bool>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    preferred_username: Option<String>,
}

pub async fn complete_oidc_callback(
    st: &AppState,
    ws_slug: &str,
    code: &str,
    state_token: &str,
    meta: &SessionMetadata,
    allow_direct_auth: bool,
) -> ApiResult<SsoCallbackOutcome> {
    if code.trim().is_empty() || state_token.trim().is_empty() {
        return Err(ApiError::bad_request(
            "oidc_callback_invalid",
            "缺少 OIDC code 或 state 参数",
        ));
    }
    let cfg = load_enabled_sso_workspace(st, ws_slug, "oidc").await?;
    let mut tx = st.db.begin().await?;
    let attempt = sqlx::query(
        "SELECT id, nonce, pkce_verifier, redirect_uri, client_challenge, client_kind,
                return_origin, expires_at, consumed_at, created_at
         FROM sso_auth_attempts
         WHERE workspace_id = $1 AND protocol = 'oidc' AND state_token = $2
         FOR UPDATE",
    )
    .bind(cfg.workspace_id)
    .bind(state_token.trim())
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| ApiError::unauthorized("oidc_state_invalid", "OIDC state 无效或不存在"))?;

    if attempt
        .get::<Option<DateTime<Utc>>, _>("consumed_at")
        .is_some()
        || attempt.get::<DateTime<Utc>, _>("expires_at") <= Utc::now()
    {
        return Err(ApiError::unauthorized(
            "oidc_state_expired",
            "OIDC 登录状态已过期或已使用，请重试",
        ));
    }
    let attempt_id: Uuid = attempt.get("id");
    let expected_nonce: String = attempt.get("nonce");
    let pkce_verifier: String = attempt.get("pkce_verifier");
    let redirect_uri: String = attempt.get("redirect_uri");
    let client_challenge: Option<String> = attempt.get("client_challenge");
    let client_kind: String = attempt.get("client_kind");
    let return_origin: Option<String> = attempt.get("return_origin");
    let attempt_created_at: DateTime<Utc> = attempt.get("created_at");

    sqlx::query("UPDATE sso_auth_attempts SET consumed_at = now() WHERE id = $1")
        .bind(attempt_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    // Reject browser HTML callbacks lacking a PKCE handoff challenge BEFORE exchanging tokens
    // or provisioning an orphan user/session.
    if client_challenge.is_none() && !allow_direct_auth {
        return Ok(SsoCallbackOutcome::MissingHandoffChallenge);
    }

    let client_secret = match cfg.oidc_client_secret_enc.as_deref() {
        Some(enc) => {
            let map = st
                .config_crypto
                .decrypt_json("sso_oidc", enc)
                .map_err(ApiError::Internal)?;
            map.get("client_secret")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        }
        None => String::new(),
    };

    let mut form = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code.trim().to_string()),
        ("redirect_uri", redirect_uri),
        ("client_id", cfg.oidc_client_id.clone()),
        ("code_verifier", pkce_verifier),
    ];
    if !client_secret.is_empty() {
        form.push(("client_secret", client_secret));
    }

    let snap = st.runtime.load();
    let allow_loopback = snap.allow_loopback_endpoints;
    let token_url = reqwest::Url::parse(&cfg.oidc_token_url).map_err(|_| {
        ApiError::unauthorized("oidc_token_exchange_failed", "OIDC token_url 格式无效")
    })?;
    crate::net_guard::ensure_ssrf_safe_url(&token_url, allow_loopback).map_err(|reason| {
        ApiError::unauthorized(
            "oidc_token_exchange_failed",
            format!("OIDC token_url 被 SSRF 策略拦截: {reason}"),
        )
    })?;
    let http = &snap.push_http;
    let tok_resp = http.post(token_url).form(&form).send().await.map_err(|e| {
        ApiError::unauthorized(
            "oidc_token_exchange_failed",
            format!("OIDC 换取令牌失败: {e}"),
        )
    })?;
    if !tok_resp.status().is_success() {
        return Err(ApiError::unauthorized(
            "oidc_token_exchange_failed",
            format!("OIDC IdP 返回错误状态 {}", tok_resp.status()),
        ));
    }
    let tok_bytes = crate::net_guard::read_bounded_response_bytes(tok_resp, 256 * 1024)
        .await
        .map_err(|_| {
            ApiError::unauthorized(
                "oidc_token_exchange_failed",
                "OIDC 令牌响应体积超限或读取失败",
            )
        })?;
    let tok_json: Value = serde_json::from_slice(&tok_bytes).map_err(|_| {
        ApiError::unauthorized("oidc_token_exchange_failed", "OIDC 令牌响应不是合法 JSON")
    })?;
    let id_token = tok_json
        .get("id_token")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::unauthorized("oidc_id_token_missing", "OIDC 响应中缺少 id_token")
        })?;

    // Load JWKS (inline JSON or remote JWKS URI with strict 512 KiB ceiling)
    let jwks: JwksDocument = if !cfg.oidc_jwks_json.trim().is_empty() {
        serde_json::from_str(&cfg.oidc_jwks_json)
            .map_err(|_| ApiError::unauthorized("oidc_jwks_invalid", "本地 OIDC JWKS 配置无效"))?
    } else {
        let jwks_url = reqwest::Url::parse(&cfg.oidc_jwks_uri)
            .map_err(|_| ApiError::unauthorized("oidc_jwks_invalid", "OIDC jwks_uri 格式无效"))?;
        crate::net_guard::ensure_ssrf_safe_url(&jwks_url, allow_loopback).map_err(|reason| {
            ApiError::unauthorized(
                "oidc_jwks_fetch_failed",
                format!("OIDC jwks_uri 被 SSRF 策略拦截: {reason}"),
            )
        })?;
        let r = http.get(jwks_url).send().await.map_err(|e| {
            ApiError::unauthorized(
                "oidc_jwks_fetch_failed",
                format!("获取 OIDC JWKS 失败: {e}"),
            )
        })?;
        if !r.status().is_success() {
            return Err(ApiError::unauthorized(
                "oidc_jwks_fetch_failed",
                format!("获取 OIDC JWKS 返回状态 {}", r.status()),
            ));
        }
        let jwks_bytes = crate::net_guard::read_bounded_response_bytes(r, 512 * 1024)
            .await
            .map_err(|_| {
                ApiError::unauthorized("oidc_jwks_invalid", "OIDC JWKS 响应体积超限或读取失败")
            })?;
        serde_json::from_slice(&jwks_bytes)
            .map_err(|_| ApiError::unauthorized("oidc_jwks_invalid", "OIDC JWKS 响应格式无效"))?
    };

    let header = decode_header(id_token).map_err(|_| {
        ApiError::unauthorized("oidc_id_token_invalid", "无法解析 OIDC ID Token 头")
    })?;
    if !matches!(header.alg, Algorithm::RS256 | Algorithm::ES256) {
        return Err(ApiError::unauthorized(
            "oidc_alg_unsupported",
            "OIDC ID Token 仅允许 RS256 或 ES256 非对称签名算法",
        ));
    }
    let claims = verify_oidc_id_token_with_jwks(
        id_token,
        &header,
        &jwks,
        cfg.oidc_issuer.trim(),
        cfg.oidc_client_id.trim(),
    )?;

    if claims.nonce.as_deref() != Some(expected_nonce.as_str()) {
        return Err(ApiError::unauthorized(
            "oidc_nonce_mismatch",
            "OIDC ID Token nonce 不匹配",
        ));
    }
    if claims.email_verified != Some(true) {
        return Err(ApiError::forbidden(
            "oidc_email_unverified",
            "企业 IdP 必须显式返回 email_verified=true，拒绝未验证邮箱登录以防账号接管",
        ));
    }
    let email = claims
        .email
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.contains('@'))
        .ok_or_else(|| ApiError::unauthorized("oidc_email_missing", "ID Token 缺少有效 email"))?;
    let display_name = claims
        .name
        .or(claims.preferred_username)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    if client_challenge.is_some() {
        return issue_sso_handoff(
            st,
            &cfg,
            attempt_id,
            &client_kind,
            return_origin,
            &email,
            display_name.as_deref(),
        )
        .await;
    }

    let auth = finalize_sso_login(
        st,
        cfg.workspace_id,
        &cfg.email_domains,
        &cfg.verified_email_domains,
        &email,
        display_name.as_deref(),
        meta,
        Some(attempt_created_at),
    )
    .await?;
    Ok(SsoCallbackOutcome::DirectAuth(auth))
}

fn verify_oidc_id_token_with_jwks(
    id_token: &str,
    header: &jsonwebtoken::Header,
    jwks: &JwksDocument,
    expected_issuer: &str,
    expected_audience: &str,
) -> ApiResult<OidcIdTokenClaims> {
    let (expected_kty, expected_alg_str) = match header.alg {
        Algorithm::RS256 => ("RSA", "RS256"),
        Algorithm::ES256 => ("EC", "ES256"),
        _ => {
            return Err(ApiError::unauthorized(
                "oidc_alg_unsupported",
                "OIDC ID Token 仅允许 RS256 或 ES256 非对称签名算法",
            ));
        }
    };
    let candidates: Vec<&JwkKey> = jwks
        .keys
        .iter()
        .filter(|k| {
            k.kty == expected_kty
                && k.key_use
                    .as_deref()
                    .is_none_or(|u| u.eq_ignore_ascii_case("sig"))
                && k.alg
                    .as_deref()
                    .is_none_or(|a| a.eq_ignore_ascii_case(expected_alg_str))
                && match (&header.kid, &k.kid) {
                    (Some(hk), Some(kk)) => hk == kk,
                    (None, _) => true,
                    (Some(_), None) => false,
                }
        })
        .take(8)
        .collect();
    if candidates.is_empty() {
        return Err(ApiError::unauthorized(
            "oidc_jwk_not_found",
            "JWKS 中未找到匹配签名的公钥",
        ));
    }

    let mut validation = Validation::new(header.alg);
    validation.validate_exp = true;
    validation.set_issuer(&[expected_issuer]);
    validation.set_audience(&[expected_audience]);
    validation.leeway = 60;

    let mut last_err: Option<ApiError> = None;
    for jwk in candidates {
        let decoding_key = match header.alg {
            Algorithm::RS256 => {
                let (Some(n), Some(e)) = (jwk.n.as_deref(), jwk.e.as_deref()) else {
                    last_err = Some(ApiError::unauthorized(
                        "oidc_jwk_invalid",
                        "RSA JWK 缺少 n/e",
                    ));
                    continue;
                };
                match DecodingKey::from_rsa_components(n, e) {
                    Ok(k) => k,
                    Err(_) => {
                        last_err = Some(ApiError::unauthorized(
                            "oidc_jwk_invalid",
                            "RSA JWK 公钥无效",
                        ));
                        continue;
                    }
                }
            }
            Algorithm::ES256 => {
                if let Some(crv) = jwk.crv.as_deref()
                    && crv != "P-256"
                {
                    last_err = Some(ApiError::unauthorized(
                        "oidc_jwk_invalid",
                        "EC JWK 仅支持 P-256",
                    ));
                    continue;
                }
                let (Some(x), Some(y)) = (jwk.x.as_deref(), jwk.y.as_deref()) else {
                    last_err = Some(ApiError::unauthorized(
                        "oidc_jwk_invalid",
                        "EC JWK 缺少 x/y",
                    ));
                    continue;
                };
                match DecodingKey::from_ec_components(x, y) {
                    Ok(k) => k,
                    Err(_) => {
                        last_err = Some(ApiError::unauthorized(
                            "oidc_jwk_invalid",
                            "EC JWK 公钥无效",
                        ));
                        continue;
                    }
                }
            }
            _ => unreachable!(),
        };

        match decode::<OidcIdTokenClaims>(id_token, &decoding_key, &validation) {
            Ok(token_data) => return Ok(token_data.claims),
            Err(err) => {
                last_err = Some(ApiError::unauthorized(
                    "oidc_signature_invalid",
                    format!("OIDC ID Token 验签或声明校验失败: {err}"),
                ));
            }
        }
    }

    Err(last_err.unwrap_or_else(|| {
        ApiError::unauthorized("oidc_jwk_not_found", "JWKS 中未找到匹配签名的公钥")
    }))
}

pub async fn saml_sp_metadata_xml(st: &AppState, ws_slug: &str) -> ApiResult<String> {
    let row = sqlx::query(
        "SELECT w.id, w.slug, COALESCE(c.saml_sp_entity_id, '') AS sp_id
         FROM workspaces w
         LEFT JOIN workspace_sso_configs c ON c.workspace_id = w.id
         WHERE w.slug = $1 AND w.suspended_at IS NULL",
    )
    .bind(ws_slug.trim())
    .fetch_optional(&st.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let slug: String = row.get("slug");
    let saved_sp_id: String = row.get("sp_id");
    let api_base = api_base_for_state(st);
    let metadata_url = format!("{api_base}/v1/auth/sso/{slug}/saml/metadata.xml");
    let acs_url = format!("{api_base}/v1/auth/sso/{slug}/saml/acs");
    let entity_id = if saved_sp_id.trim().is_empty() {
        &metadata_url
    } else {
        saved_sp_id.trim()
    };

    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <md:EntityDescriptor xmlns:md=\"urn:oasis:names:tc:SAML:2.0:metadata\" entityID=\"{}\">\n\
           <md:SPSSODescriptor AuthnRequestsSigned=\"false\" WantAssertionsSigned=\"true\" protocolSupportEnumeration=\"urn:oasis:names:tc:SAML:2.0:protocol\">\n\
             <md:NameIDFormat>urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress</md:NameIDFormat>\n\
             <md:AssertionConsumerService Binding=\"urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST\" Location=\"{}\" index=\"0\" isDefault=\"true\"/>\n\
           </md:SPSSODescriptor>\n\
         </md:EntityDescriptor>\n",
        xml_escape(entity_id),
        xml_escape(&acs_url),
    ))
}

#[allow(dead_code)]
pub async fn start_saml_login(
    st: &AppState,
    ws_slug: &str,
    handoff_challenge: Option<&str>,
    client_kind: Option<&str>,
) -> ApiResult<(String, Uuid, String, String)> {
    start_saml_login_for_request(st, ws_slug, handoff_challenge, client_kind, None, None).await
}

#[allow(dead_code)]
pub async fn start_saml_login_with_origin(
    st: &AppState,
    ws_slug: &str,
    handoff_challenge: Option<&str>,
    client_kind: Option<&str>,
    return_origin: Option<&str>,
) -> ApiResult<(String, Uuid, String, String)> {
    start_saml_login_for_request(
        st,
        ws_slug,
        handoff_challenge,
        client_kind,
        None,
        return_origin,
    )
    .await
}

pub async fn start_saml_login_for_request(
    st: &AppState,
    ws_slug: &str,
    handoff_challenge: Option<&str>,
    client_kind: Option<&str>,
    client_ip: Option<&str>,
    return_origin: Option<&str>,
) -> ApiResult<(String, Uuid, String, String)> {
    let (challenge, kind) = normalize_handoff_params(handoff_challenge, client_kind)?;
    let stored_return_origin = (kind == "web")
        .then_some(return_origin)
        .flatten()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let cfg = load_enabled_sso_workspace(st, ws_slug, "saml").await?;
    let attempt_id = Uuid::new_v4();
    let request_id = format!("_oar_{}", Uuid::new_v4().simple());
    let state_token = rand_urlsafe(24);
    let api_base = api_base_for_state(st);
    let acs_url = format!("{api_base}/v1/auth/sso/{}/saml/acs", cfg.slug);
    let sp_entity_id = if cfg.saml_sp_entity_id.trim().is_empty() {
        format!("{api_base}/v1/auth/sso/{}/saml/metadata.xml", cfg.slug)
    } else {
        cfg.saml_sp_entity_id.trim().to_string()
    };
    let soft_cap = st.runtime.load().oauth.max_pending_attempts;

    let mut tx = st.db.begin().await?;
    let source_ip = admit_sso_auth_attempt_in_tx(&mut tx, soft_cap, client_ip, challenge).await?;
    sqlx::query(
        "INSERT INTO sso_auth_attempts
            (id, workspace_id, protocol, state_token, saml_request_id, redirect_uri,
             client_challenge, client_kind, client_ip, return_origin, expires_at)
         VALUES ($1, $2, 'saml', $3, $4, $5, $6, $7, $8, $9, now() + interval '10 minutes')",
    )
    .bind(attempt_id)
    .bind(cfg.workspace_id)
    .bind(&state_token)
    .bind(&request_id)
    .bind(&acs_url)
    .bind(challenge)
    .bind(kind)
    .bind(&source_ip)
    .bind(stored_return_origin)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let issue_instant = Utc::now().format("%Y-%m-%dT%H:%M:%SZ");
    let authn_xml = format!(
        "<samlp:AuthnRequest xmlns:samlp=\"urn:oasis:names:tc:SAML:2.0:protocol\" \
         xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" \
         ID=\"{}\" Version=\"2.0\" IssueInstant=\"{}\" Destination=\"{}\" \
         AssertionConsumerServiceURL=\"{}\" ProtocolBinding=\"urn:oasis:names:tc:SAML:2.0:bindings:HTTP-POST\">\
         <saml:Issuer>{}</saml:Issuer>\
         </samlp:AuthnRequest>",
        xml_escape(&request_id),
        issue_instant,
        xml_escape(&cfg.saml_idp_sso_url),
        xml_escape(&acs_url),
        xml_escape(&sp_entity_id),
    );

    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(authn_xml.as_bytes())
        .map_err(|e| ApiError::Internal(e.into()))?;
    let deflated = encoder.finish().map_err(|e| ApiError::Internal(e.into()))?;
    let saml_req_b64 = B64_STD.encode(deflated);

    let mut url = reqwest::Url::parse(&cfg.saml_idp_sso_url)
        .map_err(|_| ApiError::bad_request("invalid_sso_url", "SAML IdP SSO URL 无效"))?;
    url.query_pairs_mut()
        .append_pair("SAMLRequest", &saml_req_b64)
        .append_pair("RelayState", &state_token);

    Ok((url.to_string(), attempt_id, request_id, state_token))
}

pub async fn complete_saml_acs(
    st: &AppState,
    ws_slug: &str,
    saml_response_b64: &str,
    relay_state: Option<&str>,
    meta: &SessionMetadata,
    allow_direct_auth: bool,
) -> ApiResult<SsoCallbackOutcome> {
    let cfg = load_enabled_sso_workspace(st, ws_slug, "saml").await?;
    let cleaned_b64: String = saml_response_b64
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if cleaned_b64.is_empty() || cleaned_b64.len() > 384 * 1024 {
        return Err(ApiError::bad_request(
            "saml_response_invalid",
            "SAMLResponse 缺失或超出大小限制",
        ));
    }
    let raw_xml_bytes = B64_STD.decode(&cleaned_b64).map_err(|_| {
        ApiError::bad_request("saml_response_invalid", "SAMLResponse Base64 解码失败")
    })?;
    let xml = String::from_utf8(raw_xml_bytes).map_err(|_| {
        ApiError::bad_request("saml_response_invalid", "SAMLResponse 不是合法 UTF-8 XML")
    })?;

    let api_base = api_base_for_state(st);
    let expected_acs = format!("{api_base}/v1/auth/sso/{}/saml/acs", cfg.slug);
    let expected_sp_entity = if cfg.saml_sp_entity_id.trim().is_empty() {
        format!("{api_base}/v1/auth/sso/{}/saml/metadata.xml", cfg.slug)
    } else {
        cfg.saml_sp_entity_id.trim().to_string()
    };

    let verified = verify_saml_response_xml(
        &xml,
        &cfg.saml_idp_cert_pem,
        &cfg.saml_idp_entity_id,
        &expected_sp_entity,
        &expected_acs,
        Utc::now(),
    )?;

    // Verify InResponseTo binds to an active unconsumed AuthnRequest & validate RelayState
    let mut tx = st.db.begin().await?;
    let in_resp = verified.in_response_to.as_deref().ok_or_else(|| {
        ApiError::unauthorized(
            "saml_in_response_to_missing",
            "SAML Assertion 缺少 InResponseTo",
        )
    })?;
    let attempt = sqlx::query(
        "SELECT id, state_token, client_challenge, client_kind, return_origin, expires_at, consumed_at, created_at
         FROM sso_auth_attempts
         WHERE workspace_id = $1 AND protocol = 'saml' AND saml_request_id = $2
         FOR UPDATE",
    )
    .bind(cfg.workspace_id)
    .bind(in_resp)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ApiError::unauthorized(
            "saml_in_response_to_invalid",
            "SAML InResponseTo 未匹配任何有效请求",
        )
    })?;
    if attempt
        .get::<Option<DateTime<Utc>>, _>("consumed_at")
        .is_some()
        || attempt.get::<DateTime<Utc>, _>("expires_at") <= Utc::now()
    {
        return Err(ApiError::unauthorized(
            "saml_request_replayed",
            "该 SAML 登录请求已过期或已使用（防重放拦截）",
        ));
    }
    let attempt_id: Uuid = attempt.get("id");
    let expected_state: String = attempt.get("state_token");
    let client_challenge: Option<String> = attempt.get("client_challenge");
    let client_kind: String = attempt.get("client_kind");
    let return_origin: Option<String> = attempt.get("return_origin");
    let attempt_created_at: DateTime<Utc> = attempt.get("created_at");

    // Verify RelayState against the originating AuthnRequest's CSRF state_token.
    // Mandatory whenever browser PKCE handoff is active, in deployed env, or whenever RelayState is supplied.
    let provided_relay = relay_state.map(str::trim).filter(|s| !s.is_empty());
    let require_relay =
        client_challenge.is_some() || st.is_deployed_env() || provided_relay.is_some();
    if require_relay {
        let Some(rs) = provided_relay else {
            return Err(ApiError::unauthorized(
                "saml_relay_state_missing",
                "SAML ACS 缺少必填的 RelayState 防 CSRF 令牌",
            ));
        };
        if !ct_eq(rs.as_bytes(), expected_state.as_bytes()) {
            return Err(ApiError::unauthorized(
                "saml_relay_state_mismatch",
                "SAML RelayState 与发起登录的请求状态不匹配",
            ));
        }
    }

    sqlx::query("UPDATE sso_auth_attempts SET consumed_at = now() WHERE id = $1")
        .bind(attempt_id)
        .execute(&mut *tx)
        .await?;

    let inserted_assertion: Option<String> = sqlx::query_scalar(
        "INSERT INTO saml_consumed_assertions (workspace_id, assertion_id, expires_at)
         VALUES ($1, $2, $3)
         ON CONFLICT (workspace_id, assertion_id) DO NOTHING
         RETURNING assertion_id",
    )
    .bind(cfg.workspace_id)
    .bind(&verified.assertion_id)
    .bind(
        verified
            .not_on_or_after
            .unwrap_or_else(|| Utc::now() + Duration::hours(1)),
    )
    .fetch_optional(&mut *tx)
    .await?;
    if inserted_assertion.is_none() {
        return Err(ApiError::unauthorized(
            "saml_assertion_replayed",
            "检测到 SAML Assertion 重放攻击，已拒绝登录",
        ));
    }
    tx.commit().await?;

    if client_challenge.is_some() {
        return issue_sso_handoff(
            st,
            &cfg,
            attempt_id,
            &client_kind,
            return_origin,
            &verified.email,
            verified.display_name.as_deref(),
        )
        .await;
    }

    // Reject browser HTML callbacks lacking a PKCE handoff challenge BEFORE provisioning
    // an orphan user, membership, or session via `finalize_sso_login`.
    if !allow_direct_auth {
        return Ok(SsoCallbackOutcome::MissingHandoffChallenge);
    }

    let auth = finalize_sso_login(
        st,
        cfg.workspace_id,
        &cfg.email_domains,
        &cfg.verified_email_domains,
        &verified.email,
        verified.display_name.as_deref(),
        meta,
        Some(attempt_created_at),
    )
    .await?;
    Ok(SsoCallbackOutcome::DirectAuth(auth))
}

async fn issue_sso_handoff(
    st: &AppState,
    cfg: &LoadedSsoWorkspace,
    attempt_id: Uuid,
    client_kind: &str,
    return_origin: Option<String>,
    email_raw: &str,
    display_name_opt: Option<&str>,
) -> ApiResult<SsoCallbackOutcome> {
    let email = email_raw.trim().to_ascii_lowercase();
    let Some((_, domain)) = email.split_once('@') else {
        return Err(ApiError::unauthorized(
            "sso_email_invalid",
            "IdP 返回邮箱格式无效",
        ));
    };
    if cfg.email_domains.is_empty() || !cfg.email_domains.iter().any(|d| d == domain) {
        return Err(ApiError::forbidden(
            "sso_domain_not_allowed",
            "该邮箱域名不在工作区授权 SSO 域名白名单内",
        ));
    }
    let handoff_code = Uuid::new_v4().simple().to_string();
    let handoff_hash = token_sha256(&handoff_code);
    sqlx::query(
        "UPDATE sso_auth_attempts
         SET handoff_hash = $2,
             verified_email = $3,
             verified_display_name = $4,
             expires_at = now() + interval '5 minutes'
         WHERE id = $1",
    )
    .bind(attempt_id)
    .bind(&handoff_hash)
    .bind(&email)
    .bind(display_name_opt)
    .execute(&st.db)
    .await?;

    Ok(SsoCallbackOutcome::Handoff {
        attempt_id,
        handoff_code,
        client_kind: client_kind.to_string(),
        workspace_slug: cfg.slug.clone(),
        return_origin,
    })
}

/// Redeems a one-time PKCE-bound SSO handoff code into a real OarChat session (`AuthResponse`).
pub async fn exchange_sso_handoff(
    st: &AppState,
    req: &SsoExchangeRequest,
    meta: &SessionMetadata,
) -> ApiResult<AuthResponse> {
    let code = req.code.trim();
    if code.len() != 32
        || !code.bytes().all(|b| b.is_ascii_hexdigit())
        || !valid_pkce_verifier(&req.verifier)
    {
        return Err(ApiError::bad_request(
            "sso_state_invalid",
            "SSO 登录确认码或 PKCE 校验参数无效",
        ));
    }
    let expected_hash = token_sha256(&code.to_ascii_lowercase());
    let expected_challenge = s256_b64(&req.verifier);

    let mut tx = st.db.begin().await?;
    let row = sqlx::query(
        "SELECT workspace_id, client_challenge, handoff_hash, verified_email,
                verified_display_name, failed_attempts, created_at
         FROM sso_auth_attempts
         WHERE id = $1 AND expires_at > now() AND handoff_hash IS NOT NULL
         FOR UPDATE",
    )
    .bind(req.state)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ApiError::bad_request("sso_state_invalid", "SSO 登录状态无效或已过期，请重新登录")
    })?;

    let workspace_id: Uuid = row.get("workspace_id");
    let stored_challenge: String = row
        .get::<Option<String>, _>("client_challenge")
        .unwrap_or_default();
    let stored_hash: String = row
        .get::<Option<String>, _>("handoff_hash")
        .unwrap_or_default();
    let verified_email: String = row
        .get::<Option<String>, _>("verified_email")
        .unwrap_or_default();
    let verified_display_name: Option<String> = row.get("verified_display_name");
    let failed_attempts: i32 = row.get("failed_attempts");
    let attempt_created_at: DateTime<Utc> = row.get("created_at");

    if !ct_eq(stored_hash.as_bytes(), expected_hash.as_bytes())
        || !ct_eq(stored_challenge.as_bytes(), expected_challenge.as_bytes())
        || verified_email.is_empty()
    {
        if failed_attempts + 1 >= 5 {
            sqlx::query("DELETE FROM sso_auth_attempts WHERE id = $1")
                .bind(req.state)
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query(
                "UPDATE sso_auth_attempts SET failed_attempts = failed_attempts + 1 WHERE id = $1",
            )
            .bind(req.state)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        return Err(ApiError::bad_request(
            "sso_state_invalid",
            "SSO 登录确认码校验失败，请核对后重试",
        ));
    }

    sqlx::query("DELETE FROM sso_auth_attempts WHERE id = $1")
        .bind(req.state)
        .execute(&mut *tx)
        .await?;

    let cfg_row = sqlx::query(
        "SELECT c.email_domains, c.verified_email_domains, c.enabled, w.suspended_at
         FROM workspace_sso_configs c
         JOIN workspaces w ON w.id = c.workspace_id
         WHERE c.workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    if cfg_row
        .get::<Option<DateTime<Utc>>, _>("suspended_at")
        .is_some()
    {
        return Err(ApiError::Forbidden);
    }
    if !cfg_row.get::<bool, _>("enabled") {
        return Err(ApiError::forbidden(
            "sso_not_enabled",
            "该工作区 SSO 已关闭",
        ));
    }
    let snap = st.runtime.load();
    let email_domains: Vec<String> = cfg_row.get("email_domains");
    let verified_domains: Vec<String> = cfg_row.get("verified_email_domains");
    tx.commit().await?;

    let caps =
        ee::effective_workspace_capabilities_for_snap(&st.db, workspace_id, &snap, None).await?;
    if !caps.sso_scim {
        return Err(ApiError::forbidden(
            "sso_plan_required",
            "该工作区当前方案未开启企业单点登录（SSO）能力",
        ));
    }

    finalize_sso_login(
        st,
        workspace_id,
        &email_domains,
        &verified_domains,
        &verified_email,
        verified_display_name.as_deref(),
        meta,
        Some(attempt_created_at),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn finalize_sso_login(
    st: &AppState,
    workspace_id: Uuid,
    allowed_domains: &[String],
    verified_domains: &[String],
    email_raw: &str,
    display_name_opt: Option<&str>,
    meta: &SessionMetadata,
    attempt_created_at: Option<DateTime<Utc>>,
) -> ApiResult<AuthResponse> {
    let email = email_raw.trim().to_ascii_lowercase();
    let Some((_, domain)) = email.split_once('@') else {
        return Err(ApiError::unauthorized(
            "sso_email_invalid",
            "IdP 返回邮箱格式无效",
        ));
    };
    if allowed_domains.is_empty() {
        return Err(ApiError::forbidden(
            "sso_email_domains_required",
            "工作区未配置有效的企业 SSO 邮箱域名白名单",
        ));
    }
    if !allowed_domains.iter().any(|d| d == domain) {
        return Err(ApiError::forbidden(
            "sso_domain_not_allowed",
            "该邮箱域名不在工作区授权 SSO 域名白名单内",
        ));
    }
    let domain_is_dns_verified = verified_domains.iter().any(|d| d == domain);
    let require_dns = requires_dns_domain_verification_for_workspace(st, workspace_id).await;
    if require_dns && !domain_is_dns_verified {
        return Err(ApiError::forbidden(
            "sso_domain_not_verified",
            "该企业邮箱域名尚未完成 DNS TXT 所有权验证",
        ));
    }
    let snap = st.runtime.load();

    let default_name = display_name_opt
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(48).collect::<String>())
        .unwrap_or_else(|| email.split('@').next().unwrap_or("Member").to_string());

    let mut tx = st.db.begin().await?;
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
    // Strict global lock order (P1-1): `workspaces -> memberships -> users`.
    // Lookup existing user ID without locking `users`, lock/insert `memberships` first,
    // then lock/verify/update `users` last so concurrent transactions never invert lock order.
    let existing_uid: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = $1")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await?;

    type SsoUserRow = (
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
        Option<DateTime<Utc>>,
    );

    let (user, token_version) = match existing_uid {
        Some(uid) => {
            let mem: Option<(String, Option<DateTime<Utc>>)> = sqlx::query_as(
                "SELECT role, deactivated_at FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR UPDATE",
            )
            .bind(workspace_id)
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await?;
            // Security (F-cf06f5260c): Always enforce cross-workspace membership checks even
            // for DNS-verified domains, and never allow a non-owner-configured IdP to mint
            // sessions for a workspace owner.
            if matches!(mem.as_ref(), Some((r, None)) if r == "owner") {
                let cfg_updated_by: Option<Uuid> = sqlx::query_scalar(
                    "SELECT updated_by FROM workspace_sso_configs WHERE workspace_id = $1",
                )
                .bind(workspace_id)
                .fetch_optional(&mut *tx)
                .await?
                .flatten();
                let Some(updater_id) = cfg_updated_by else {
                    return Err(ApiError::forbidden(
                        "sso_owner_config_required",
                        "工作区所有者账号仅允许通过由所有者本人配置的 SSO IdP 登录",
                    ));
                };
                let updater_is_owner: bool = sqlx::query_scalar(
                    "SELECT EXISTS (
                         SELECT 1 FROM memberships
                         WHERE workspace_id = $1 AND user_id = $2
                           AND role = 'owner' AND deactivated_at IS NULL
                     )",
                )
                .bind(workspace_id)
                .bind(updater_id)
                .fetch_one(&mut *tx)
                .await?;
                if !updater_is_owner {
                    return Err(ApiError::forbidden(
                        "sso_owner_config_required",
                        "工作区所有者账号仅允许通过由所有者本人配置的 SSO IdP 登录",
                    ));
                }
            }
            {
                // Security (P0 & F-cf06f5260c): Prevent cross-tenant account takeover via self-configured IdP.
                // 1. Refuse if the email belongs to ANY other active non-guest workspace.
                let has_other_active_non_guest_ws: bool = sqlx::query_scalar(
                    "SELECT EXISTS (
                         SELECT 1 FROM memberships
                         WHERE user_id = $1 AND workspace_id <> $2
                           AND deactivated_at IS NULL AND role <> 'guest'
                     )",
                )
                .bind(uid)
                .bind(workspace_id)
                .fetch_one(&mut *tx)
                .await?;
                if has_other_active_non_guest_ws {
                    return Err(ApiError::forbidden(
                        "sso_cross_workspace_account_blocked",
                        "该邮箱已关联其他活跃工作区，为防止跨租户账号接管已拒绝此工作区 SSO 登录",
                    ));
                }
                // 2. Refuse if the user holds an unredeemed email invite to another workspace.
                let has_other_pending_invite: bool = sqlx::query_scalar(
                    "SELECT EXISTS (
                         SELECT 1
                         FROM pending_invite_acceptances pia
                         JOIN workspace_invites wi ON wi.id = pia.invite_id
                         WHERE pia.user_id = $1
                           AND wi.workspace_id <> $2
                           AND wi.revoked_at IS NULL
                           AND (wi.expires_at IS NULL OR wi.expires_at > now())
                     )",
                )
                .bind(uid)
                .bind(workspace_id)
                .fetch_one(&mut *tx)
                .await?;
                if has_other_pending_invite {
                    return Err(ApiError::forbidden(
                        "sso_cross_workspace_account_blocked",
                        "该邮箱存在其他工作区的待验证邀请，已拒绝通过此工作区 SSO 接管账号",
                    ));
                }
                // 3. When domain is not DNS-verified, also refuse if user has an active guest
                //    membership in another workspace (prevents unverified tenant IdP takeover).
                if !domain_is_dns_verified {
                    let has_other_active_guest_ws: bool = sqlx::query_scalar(
                        "SELECT EXISTS (
                             SELECT 1 FROM memberships
                             WHERE user_id = $1 AND workspace_id <> $2
                               AND deactivated_at IS NULL AND role = 'guest'
                         )",
                    )
                    .bind(uid)
                    .bind(workspace_id)
                    .fetch_one(&mut *tx)
                    .await?;
                    if has_other_active_guest_ws {
                        return Err(ApiError::forbidden(
                            "sso_cross_workspace_account_blocked",
                            "该邮箱已关联其他工作区访客访问，请先完成企业域名 DNS 验证后再启用 SSO 接管",
                        ));
                    }
                }
            }
            match mem {
                Some((_, Some(_))) => {
                    return Err(ApiError::forbidden(
                        "account_deactivated",
                        "该成员在当前工作区已被停用",
                    ));
                }
                Some(_) => {}
                None => {
                    // Security (X-9f83aea9f7): Block SSO auto-provisioning when a removal
                    // tombstone exists; explicit re-adds go through `add_workspace_member`.
                    let removed_at: Option<DateTime<Utc>> = sqlx::query_scalar(
                        "SELECT removed_at FROM workspace_member_removals
                         WHERE workspace_id = $1 AND user_id = $2
                         FOR UPDATE",
                    )
                    .bind(workspace_id)
                    .bind(uid)
                    .fetch_optional(&mut *tx)
                    .await?;
                    if removed_at.is_some() {
                        return Err(ApiError::forbidden(
                            "member_removed",
                            "该成员已被移出此工作区，无法通过企业 SSO 自动重新加入，请联系管理员重新添加",
                        ));
                    }
                    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
                    let mut effective_plans = snap.plans.clone();
                    effective_plans.self_hosted_unrestricted =
                        snap.plans.is_self_hosted_unrestricted(snap.billing.enabled);
                    crate::db::enforce_workspace_seat_quota_in_tx(
                        &mut tx,
                        workspace_id,
                        &effective_plans,
                    )
                    .await?;
                    sqlx::query(
                        "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')",
                    )
                    .bind(workspace_id)
                    .bind(uid)
                    .execute(&mut *tx)
                    .await?;
                    add_user_to_default_channels_in_tx(&mut tx, workspace_id, uid).await?;
                }
            }

            // Lock `users` LAST and re-verify `lower(email)`, deactivation, recovery-lock, and
            // `auth_revoked_at` (any Err rolls back tx).
            let locked_user: Option<SsoUserRow> = sqlx::query_as(
                "SELECT u.id, lower(u.email), u.deactivated_at, u.platform_deactivated_at, u.token_version,
                        u.display_name, u.avatar_file_id, u.title, u.profile_version,
                        (u.email_reset_blocked OR (
                            u.email_version = 1
                            AND u.password_hash = '!oauth'
                            AND EXISTS (
                                SELECT 1 FROM oauth_identities oi
                                WHERE oi.user_id = u.id AND oi.provider = 'github'
                            )
                            AND NOT EXISTS (
                                SELECT 1 FROM oauth_identities oi
                                WHERE oi.user_id = u.id AND oi.provider = 'google'
                            )
                        )) AS effective_email_reset_blocked,
                        u.auth_revoked_at
                 FROM users u WHERE u.id = $1 FOR UPDATE",
            )
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((
                _,
                locked_email,
                deact,
                pdeact,
                tv,
                dname,
                av,
                title,
                pv,
                effective_email_reset_blocked,
                auth_revoked_at,
            )) = locked_user
            else {
                return Err(ApiError::unauthorized(
                    "sso_email_invalid",
                    "账号状态已变更，请重试",
                ));
            };
            if locked_email != email {
                return Err(ApiError::conflict(
                    "sso_email_changed",
                    "账号邮箱已变更，请重新登录",
                ));
            }
            if pdeact.is_some() || deact.is_some() {
                return Err(ApiError::forbidden("account_deactivated", "该账号已被停用"));
            }
            if let (Some(att_at), Some(rev_at)) = (attempt_created_at, auth_revoked_at)
                && att_at <= rev_at
            {
                return Err(ApiError::unauthorized(
                    "sso_state_expired",
                    "SSO 登录状态已因账号安全变更失效，请重新登录",
                ));
            }
            if effective_email_reset_blocked {
                return Err(ApiError::bad_request(
                    "recovery_email_required",
                    "该账号处于安全恢复锁定状态，请先完成恢复邮箱验证并重置密码",
                ));
            }
            sqlx::query(
                "UPDATE users SET email_verified = TRUE WHERE id = $1 AND NOT email_verified",
            )
            .bind(uid)
            .execute(&mut *tx)
            .await?;
            (
                UserDto {
                    id: uid,
                    email: email.clone(),
                    display_name: dname,
                    email_verified: true,
                    avatar_file_id: av,
                    title,
                    profile_version: pv,
                },
                tv,
            )
        }
        None => {
            crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
            let mut effective_plans = snap.plans.clone();
            effective_plans.self_hosted_unrestricted =
                snap.plans.is_self_hosted_unrestricted(snap.billing.enabled);
            crate::db::enforce_workspace_seat_quota_in_tx(&mut tx, workspace_id, &effective_plans)
                .await?;
            let uid = Uuid::new_v4();
            sqlx::query(
                "INSERT INTO users (id, email, password_hash, display_name, email_verified)
                 VALUES ($1, $2, '!oauth', $3, TRUE)",
            )
            .bind(uid)
            .bind(&email)
            .bind(&default_name)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member')",
            )
            .bind(workspace_id)
            .bind(uid)
            .execute(&mut *tx)
            .await?;
            add_user_to_default_channels_in_tx(&mut tx, workspace_id, uid).await?;
            (
                UserDto {
                    id: uid,
                    email: email.clone(),
                    display_name: default_name,
                    email_verified: true,
                    avatar_file_id: None,
                    title: None,
                    profile_version: 0,
                },
                0,
            )
        }
    };
    tx.commit().await?;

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

async fn load_verified_self_hosted_license_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
) -> ApiResult<Option<oarchat_license::VerifiedLicense>> {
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
    let Some(raw) = raw_blob.filter(|s| !s.trim().is_empty()) else {
        return Ok(None);
    };
    let norm = oarchat_license::normalize_license_blob(&raw);
    let expected_inst: Option<String> = sqlx::query_scalar(
        "SELECT config_public->>'relay_instance_id' FROM platform_settings WHERE domain = 'push'",
    )
    .fetch_optional(&mut **tx)
    .await?
    .flatten()
    .map(|s: String| s.trim().to_string())
    .filter(|s| !s.is_empty());
    let pk = crate::ee::resolve_verifying_public_key(None);
    let Ok(verified) =
        oarchat_license::verify_offline(&norm, &pk, expected_inst.as_deref(), Utc::now())
    else {
        return Ok(None);
    };
    let revoked: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM revoked_license_jtis WHERE jti = $1)")
            .bind(verified.payload.jti)
            .fetch_one(&mut **tx)
            .await?;
    if revoked {
        return Ok(None);
    }
    Ok(Some(verified))
}

async fn dns_verification_policy_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
) -> ApiResult<DnsVerificationPolicy> {
    let billing_val: Option<Value> =
        sqlx::query_scalar("SELECT config_public FROM platform_settings WHERE domain = 'billing'")
            .fetch_optional(&mut **tx)
            .await?;
    let billing_enabled = billing_val
        .and_then(|v| v.get("enabled").and_then(Value::as_bool))
        .unwrap_or(false);
    if billing_enabled {
        return Ok(DnsVerificationPolicy::RequireAll);
    }
    let deployed = crate::config::is_deployed_env_from_process_env();
    if !deployed {
        return Ok(DnsVerificationPolicy::ExemptAll);
    }
    let plans_val: Option<Value> =
        sqlx::query_scalar("SELECT config_public FROM platform_settings WHERE domain = 'plans'")
            .fetch_optional(&mut **tx)
            .await?;
    let plans = plans_val
        .as_ref()
        .and_then(|v| {
            crate::dynamic_config::PlansDomainConfig::from_json_with_env_overrides(v).ok()
        })
        .unwrap_or_else(crate::dynamic_config::PlansDomainConfig::default_with_env_overrides);
    let self_hosted_entitled = plans.is_self_hosted_unrestricted(false)
        || load_verified_self_hosted_license_in_tx(tx)
            .await?
            .is_some_and(|v| v.effective_tier != oarchat_license::LicenseTier::Community);
    if !self_hosted_entitled {
        return Ok(DnsVerificationPolicy::RequireAll);
    }
    let primary_ws_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM workspaces WHERE suspended_at IS NULL ORDER BY created_at ASC, id ASC LIMIT 1",
    )
    .fetch_optional(&mut **tx)
    .await?;
    Ok(DnsVerificationPolicy::evaluate(
        deployed,
        billing_enabled,
        true,
        primary_ws_id,
    ))
}

/// Transaction-scoped counterpart to [`requires_dns_domain_verification_for_workspace`].
pub async fn requires_dns_domain_verification_for_workspace_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
) -> ApiResult<bool> {
    Ok(dns_verification_policy_in_tx(tx)
        .await?
        .requires_dns_for_workspace(workspace_id))
}

/// Transaction-scoped counterpart to `requires_dns_domain_verification` (P0-3).
#[allow(dead_code)]
pub async fn requires_dns_domain_verification_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
) -> ApiResult<bool> {
    Ok(!matches!(
        dns_verification_policy_in_tx(tx).await?,
        DnsVerificationPolicy::ExemptAll
    ))
}

/// Checks inside a transaction whether a workspace currently holds live `sso_scim` capability
/// (preventing downgraded Cloud plans or expired `.oar-license` instances from locking out members).
pub async fn workspace_has_live_sso_scim_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
) -> ApiResult<bool> {
    let billing_val: Option<Value> =
        sqlx::query_scalar("SELECT config_public FROM platform_settings WHERE domain = 'billing'")
            .fetch_optional(&mut **tx)
            .await?;
    let billing_enabled = billing_val
        .and_then(|v| v.get("enabled").and_then(Value::as_bool))
        .unwrap_or(false);
    let plans_val: Option<Value> =
        sqlx::query_scalar("SELECT config_public FROM platform_settings WHERE domain = 'plans'")
            .fetch_optional(&mut **tx)
            .await?;
    let plans = plans_val
        .as_ref()
        .and_then(|v| {
            crate::dynamic_config::PlansDomainConfig::from_json_with_env_overrides(v).ok()
        })
        .unwrap_or_else(crate::dynamic_config::PlansDomainConfig::default_with_env_overrides);
    if plans.is_self_hosted_unrestricted(billing_enabled) {
        return Ok(true);
    }
    let q_row: Option<(String, String, Option<Value>)> = sqlx::query_as(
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
    if crate::billing::entitlements_for_plan(eff_tier, ent_json.as_ref()).sso_oidc_saml {
        return Ok(true);
    }
    if !billing_enabled
        && load_verified_self_hosted_license_in_tx(tx)
            .await?
            .is_some_and(|v| v.capabilities.sso_scim)
    {
        return Ok(true);
    }
    Ok(false)
}

/// Rejects non-SSO authentication (third-party OAuth, Guest Magic Link) inside a transaction
/// whenever the user belongs to an active workspace enforcing SSO on their email domain AND
/// that workspace holds live `sso_scim` capability (plus DNS verification in multi-tenant Cloud).
pub async fn ensure_user_not_sso_enforced_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
    email_lower: &str,
) -> ApiResult<()> {
    let Some((_, domain)) = email_lower.split_once('@') else {
        return Ok(());
    };
    let enforced_ws_ids: Vec<Uuid> = match dns_verification_policy_in_tx(tx).await? {
        DnsVerificationPolicy::ExemptAll => {
            sqlx::query_scalar(
                "SELECT m.workspace_id
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND (
                       m.role <> 'owner'
                       OR EXISTS (
                           SELECT 1 FROM memberships mo
                           WHERE mo.workspace_id = c.workspace_id
                             AND mo.user_id = c.updated_by
                             AND mo.role = 'owner'
                             AND mo.deactivated_at IS NULL
                       )
                   )
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND c.enforce_sso = TRUE
                   AND $2 = ANY(c.email_domains)",
            )
            .bind(user_id)
            .bind(domain)
            .fetch_all(&mut **tx)
            .await?
        }
        DnsVerificationPolicy::ExemptPrimaryOnly(Some(primary_ws_id)) => {
            sqlx::query_scalar(
                "SELECT m.workspace_id
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND (
                       m.role <> 'owner'
                       OR EXISTS (
                           SELECT 1 FROM memberships mo
                           WHERE mo.workspace_id = c.workspace_id
                             AND mo.user_id = c.updated_by
                             AND mo.role = 'owner'
                             AND mo.deactivated_at IS NULL
                       )
                   )
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND c.enforce_sso = TRUE
                   AND $2 = ANY(c.email_domains)
                   AND ($2 = ANY(c.verified_email_domains) OR c.workspace_id = $3)",
            )
            .bind(user_id)
            .bind(domain)
            .bind(primary_ws_id)
            .fetch_all(&mut **tx)
            .await?
        }
        DnsVerificationPolicy::RequireAll | DnsVerificationPolicy::ExemptPrimaryOnly(None) => {
            sqlx::query_scalar(
                "SELECT m.workspace_id
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND (
                       m.role <> 'owner'
                       OR EXISTS (
                           SELECT 1 FROM memberships mo
                           WHERE mo.workspace_id = c.workspace_id
                             AND mo.user_id = c.updated_by
                             AND mo.role = 'owner'
                             AND mo.deactivated_at IS NULL
                       )
                   )
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND c.enforce_sso = TRUE
                   AND $2 = ANY(c.email_domains)
                   AND $2 = ANY(c.verified_email_domains)",
            )
            .bind(user_id)
            .bind(domain)
            .fetch_all(&mut **tx)
            .await?
        }
    };
    for ws_id in enforced_ws_ids {
        if workspace_has_live_sso_scim_in_tx(tx, ws_id).await? {
            return Err(ApiError::forbidden(
                "sso_enforced",
                "您的企业工作区已开启强制企业单点登录（SSO），请使用企业 SSO 登录",
            ));
        }
    }
    Ok(())
}

/// Rejects forcibly adding an `enforce_sso`-bound user (including a workspace Owner) into a
/// DIFFERENT workspace, preventing an external workspace admin from breaking the victim's
/// single-workspace SSO login invariant (`sso_cross_workspace_account_blocked`).
pub async fn ensure_user_not_sso_enforced_outside_workspace_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
    email_lower: &str,
    target_workspace_id: Uuid,
) -> ApiResult<()> {
    let Some((_, domain)) = email_lower.trim().split_once('@') else {
        return Ok(());
    };
    let enforced_ws_ids: Vec<Uuid> = match dns_verification_policy_in_tx(tx).await? {
        DnsVerificationPolicy::ExemptAll => {
            sqlx::query_scalar(
                "SELECT m.workspace_id
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.workspace_id <> $3
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND c.enforce_sso = TRUE
                   AND $2 = ANY(c.email_domains)",
            )
            .bind(user_id)
            .bind(domain)
            .bind(target_workspace_id)
            .fetch_all(&mut **tx)
            .await?
        }
        DnsVerificationPolicy::ExemptPrimaryOnly(Some(primary_ws_id)) => {
            sqlx::query_scalar(
                "SELECT m.workspace_id
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.workspace_id <> $3
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND c.enforce_sso = TRUE
                   AND $2 = ANY(c.email_domains)
                   AND ($2 = ANY(c.verified_email_domains) OR c.workspace_id = $4)",
            )
            .bind(user_id)
            .bind(domain)
            .bind(target_workspace_id)
            .bind(primary_ws_id)
            .fetch_all(&mut **tx)
            .await?
        }
        DnsVerificationPolicy::RequireAll | DnsVerificationPolicy::ExemptPrimaryOnly(None) => {
            sqlx::query_scalar(
                "SELECT m.workspace_id
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.workspace_id <> $3
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND c.enforce_sso = TRUE
                   AND $2 = ANY(c.email_domains)
                   AND $2 = ANY(c.verified_email_domains)",
            )
            .bind(user_id)
            .bind(domain)
            .bind(target_workspace_id)
            .fetch_all(&mut **tx)
            .await?
        }
    };
    for ws_id in enforced_ws_ids {
        if workspace_has_live_sso_scim_in_tx(tx, ws_id).await? {
            return Err(ApiError::forbidden(
                "sso_enforced",
                "目标用户已受其他企业工作区的强制 SSO 策略约束，禁止跨工作区强制加入",
            ));
        }
    }
    Ok(())
}

/// Returns `Some((workspace_slug, protocol))` if `user_id` is bound by an active workspace's
/// `enforce_sso = TRUE` policy AND that workspace still has live `sso_scim` capability.
pub async fn workspace_enforcing_sso_for_user(
    st: &AppState,
    user_id: Uuid,
    email: &str,
) -> ApiResult<Option<(String, String)>> {
    let email_lower = email.trim().to_ascii_lowercase();
    let Some((_, domain)) = email_lower.split_once('@') else {
        return Ok(None);
    };
    let rows = match dns_verification_policy(st).await {
        DnsVerificationPolicy::ExemptAll => {
            sqlx::query(
                "SELECT w.id, w.slug, c.protocol
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND (
                       m.role <> 'owner'
                       OR EXISTS (
                           SELECT 1 FROM memberships mo
                           WHERE mo.workspace_id = c.workspace_id
                             AND mo.user_id = c.updated_by
                             AND mo.role = 'owner'
                             AND mo.deactivated_at IS NULL
                       )
                   )
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND c.enforce_sso = TRUE
                   AND $2 = ANY(c.email_domains)",
            )
            .bind(user_id)
            .bind(domain)
            .fetch_all(&st.db)
            .await?
        }
        DnsVerificationPolicy::ExemptPrimaryOnly(Some(primary_ws_id)) => {
            sqlx::query(
                "SELECT w.id, w.slug, c.protocol
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND (
                       m.role <> 'owner'
                       OR EXISTS (
                           SELECT 1 FROM memberships mo
                           WHERE mo.workspace_id = c.workspace_id
                             AND mo.user_id = c.updated_by
                             AND mo.role = 'owner'
                             AND mo.deactivated_at IS NULL
                       )
                   )
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND c.enforce_sso = TRUE
                   AND $2 = ANY(c.email_domains)
                   AND ($2 = ANY(c.verified_email_domains) OR c.workspace_id = $3)",
            )
            .bind(user_id)
            .bind(domain)
            .bind(primary_ws_id)
            .fetch_all(&st.db)
            .await?
        }
        DnsVerificationPolicy::RequireAll | DnsVerificationPolicy::ExemptPrimaryOnly(None) => {
            sqlx::query(
                "SELECT w.id, w.slug, c.protocol
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND (
                       m.role <> 'owner'
                       OR EXISTS (
                           SELECT 1 FROM memberships mo
                           WHERE mo.workspace_id = c.workspace_id
                             AND mo.user_id = c.updated_by
                             AND mo.role = 'owner'
                             AND mo.deactivated_at IS NULL
                       )
                   )
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND c.enforce_sso = TRUE
                   AND $2 = ANY(c.email_domains)
                   AND $2 = ANY(c.verified_email_domains)",
            )
            .bind(user_id)
            .bind(domain)
            .fetch_all(&st.db)
            .await?
        }
    };
    let snap = st.runtime.load();
    for r in rows {
        let ws_id: Uuid = r.get("id");
        let caps =
            ee::effective_workspace_capabilities_for_snap(&st.db, ws_id, &snap, None).await?;
        if caps.sso_scim {
            return Ok(Some((r.get("slug"), r.get("protocol"))));
        }
    }
    Ok(None)
}

/// Transaction-scoped check: blocks local password creation/reset when the user is subject to
/// `enforce_sso = TRUE` (or is a passwordless `!oauth` enterprise SSO account) in a workspace
/// that currently holds live `sso_scim` capability.
pub async fn is_local_password_blocked_for_user_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
    email_lower: &str,
    password_hash: &str,
) -> ApiResult<bool> {
    let Some((_, domain)) = email_lower.trim().split_once('@') else {
        return Ok(false);
    };
    let ws_ids: Vec<Uuid> = match dns_verification_policy_in_tx(tx).await? {
        DnsVerificationPolicy::ExemptAll => {
            sqlx::query_scalar(
                "SELECT m.workspace_id
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND (
                       m.role <> 'owner'
                       OR EXISTS (
                           SELECT 1 FROM memberships mo
                           WHERE mo.workspace_id = c.workspace_id
                             AND mo.user_id = c.updated_by
                             AND mo.role = 'owner'
                             AND mo.deactivated_at IS NULL
                       )
                   )
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND $2 = ANY(c.email_domains)
                   AND (c.enforce_sso = TRUE OR $3 IN ('!oauth', '!recovery'))",
            )
            .bind(user_id)
            .bind(domain)
            .bind(password_hash)
            .fetch_all(&mut **tx)
            .await?
        }
        DnsVerificationPolicy::ExemptPrimaryOnly(Some(primary_ws_id)) => {
            sqlx::query_scalar(
                "SELECT m.workspace_id
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND (
                       m.role <> 'owner'
                       OR EXISTS (
                           SELECT 1 FROM memberships mo
                           WHERE mo.workspace_id = c.workspace_id
                             AND mo.user_id = c.updated_by
                             AND mo.role = 'owner'
                             AND mo.deactivated_at IS NULL
                       )
                   )
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND $2 = ANY(c.email_domains)
                   AND ($2 = ANY(c.verified_email_domains) OR c.workspace_id = $4)
                   AND (c.enforce_sso = TRUE OR $3 IN ('!oauth', '!recovery'))",
            )
            .bind(user_id)
            .bind(domain)
            .bind(password_hash)
            .bind(primary_ws_id)
            .fetch_all(&mut **tx)
            .await?
        }
        DnsVerificationPolicy::RequireAll | DnsVerificationPolicy::ExemptPrimaryOnly(None) => {
            sqlx::query_scalar(
                "SELECT m.workspace_id
                 FROM memberships m
                 JOIN workspaces w ON w.id = m.workspace_id
                 JOIN workspace_sso_configs c ON c.workspace_id = m.workspace_id
                 WHERE m.user_id = $1
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND (
                       m.role <> 'owner'
                       OR EXISTS (
                           SELECT 1 FROM memberships mo
                           WHERE mo.workspace_id = c.workspace_id
                             AND mo.user_id = c.updated_by
                             AND mo.role = 'owner'
                             AND mo.deactivated_at IS NULL
                       )
                   )
                   AND w.suspended_at IS NULL
                   AND c.enabled = TRUE
                   AND $2 = ANY(c.email_domains)
                   AND $2 = ANY(c.verified_email_domains)
                   AND (c.enforce_sso = TRUE OR $3 IN ('!oauth', '!recovery'))",
            )
            .bind(user_id)
            .bind(domain)
            .bind(password_hash)
            .fetch_all(&mut **tx)
            .await?
        }
    };
    for ws_id in ws_ids {
        if workspace_has_live_sso_scim_in_tx(tx, ws_id).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Purges expired SSO login attempts and expired SAML replay-guard assertion IDs.
pub async fn purge_expired_sso_artifacts(pool: &sqlx::PgPool) -> Result<u64, sqlx::Error> {
    let a = sqlx::query(
        "DELETE FROM sso_auth_attempts
         WHERE expires_at <= now() - interval '1 hour'",
    )
    .execute(pool)
    .await?
    .rows_affected();
    let b = sqlx::query(
        "DELETE FROM saml_consumed_assertions
         WHERE expires_at <= now() - interval '1 hour'",
    )
    .execute(pool)
    .await?
    .rows_affected();
    Ok(a + b)
}

async fn add_user_to_default_channels_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    user_id: Uuid,
) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO channel_members (channel_id, user_id)
         SELECT id, $2 FROM channels
         WHERE workspace_id = $1 AND kind = 'public'
         ORDER BY created_at ASC
         LIMIT 1
         ON CONFLICT DO NOTHING",
    )
    .bind(workspace_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ============================================================================
// Pure-Rust RFC 5280 X.509 PEM SPKI Parser + Real XMLDSIG SAML 2.0 Verifier
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum X509PublicKey {
    RsaPkcs1(Vec<u8>),
    EcP256Uncompressed(Vec<u8>),
}

fn der_read_tlv(input: &[u8]) -> Result<(u8, &[u8], &[u8]), &'static str> {
    if input.len() < 2 {
        return Err("truncated DER TLV");
    }
    let tag = input[0];
    let first_len = input[1];
    let (len, header_len) = if first_len & 0x80 == 0 {
        (usize::from(first_len), 2usize)
    } else {
        let count = usize::from(first_len & 0x7f);
        if count == 0 || count > 4 || input.len() < 2 + count {
            return Err("invalid DER length encoding");
        }
        let mut l = 0usize;
        for &b in &input[2..2 + count] {
            l = (l << 8) | usize::from(b);
        }
        (l, 2 + count)
    };
    let end = header_len.checked_add(len).ok_or("DER length overflow")?;
    if end > input.len() {
        return Err("DER value exceeds buffer");
    }
    Ok((tag, &input[header_len..end], &input[end..]))
}

/// Parses an X.509 PEM certificate (or raw SPKI PEM) and extracts the RSA or EC P-256 public key bytes.
pub fn parse_x509_spki_from_pem(pem: &str) -> Result<X509PublicKey, &'static str> {
    // Strip standard PEM armor markers (`-----BEGIN ...-----` / `-----END ...-----`) even when
    // pasted into single-line or whitespace-collapsed inputs, then discard all ASCII whitespace.
    let mut stripped = String::with_capacity(pem.len());
    let mut rest = pem;
    while let Some(start) = rest.find("-----") {
        stripped.push_str(&rest[..start]);
        let after_start = &rest[start + 5..];
        if let Some(end_rel) = after_start.find("-----") {
            rest = &after_start[end_rel + 5..];
        } else {
            // Unterminated armor line: skip until newline if present, else stop.
            if let Some(nl) = after_start.find('\n') {
                rest = &after_start[nl + 1..];
            } else {
                rest = "";
            }
        }
    }
    stripped.push_str(rest);
    let body: String = stripped
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if body.is_empty() {
        return Err("empty PEM certificate body");
    }
    let der = B64_STD
        .decode(&body)
        .map_err(|_| "invalid base64 in PEM certificate")?;

    // OID constants (DER content bytes without tag/len)
    const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x01, 0x01];
    const OID_EC: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
    const OID_P256: &[u8] = &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07];

    let extract_spki = |spki_val: &[u8]| -> Result<X509PublicKey, &'static str> {
        let (alg_tag, alg_val, rest) = der_read_tlv(spki_val)?;
        if alg_tag != 0x30 {
            return Err("expected AlgorithmIdentifier SEQUENCE");
        }
        let (oid_tag, oid_val, alg_params) = der_read_tlv(alg_val)?;
        if oid_tag != 0x06 {
            return Err("expected algorithm OID");
        }
        let (bs_tag, bs_val, _) = der_read_tlv(rest)?;
        if bs_tag != 0x03 || bs_val.is_empty() || bs_val[0] != 0x00 {
            return Err("expected subjectPublicKey BIT STRING with 0 unused bits");
        }
        let key_bytes = &bs_val[1..];
        if oid_val == OID_RSA {
            Ok(X509PublicKey::RsaPkcs1(key_bytes.to_vec()))
        } else if oid_val == OID_EC {
            let (crv_tag, crv_val, _) = der_read_tlv(alg_params)?;
            if crv_tag != 0x06 || crv_val != OID_P256 {
                return Err("only EC P-256 (prime256v1) certificates are supported");
            }
            Ok(X509PublicKey::EcP256Uncompressed(key_bytes.to_vec()))
        } else {
            Err("unsupported X.509 public key algorithm (expected RSA or EC P-256)")
        }
    };

    // Certificate ::= SEQUENCE { tbsCertificate SEQUENCE { ... }, signatureAlgorithm, signatureValue }
    let (cert_tag, cert_val, _) = der_read_tlv(&der)?;
    if cert_tag != 0x30 {
        return Err("expected X.509 Certificate SEQUENCE");
    }
    let (tbs_tag, mut cursor, _) = der_read_tlv(cert_val)?;
    if tbs_tag != 0x30 {
        return Err("expected tbsCertificate SEQUENCE");
    }
    // Optional [0] EXPLICIT version
    if !cursor.is_empty() && cursor[0] == 0xa0 {
        let (_, _, next) = der_read_tlv(cursor)?;
        cursor = next;
    }
    // Skip: serialNumber, signature, issuer, validity, subject (5 TLVs)
    for _ in 0..5 {
        let (_, _, next) = der_read_tlv(cursor)?;
        cursor = next;
    }
    // Next TLV is subjectPublicKeyInfo SEQUENCE
    let (spki_tag, spki_val, _) = der_read_tlv(cursor)?;
    if spki_tag != 0x30 {
        return Err("expected subjectPublicKeyInfo SEQUENCE in tbsCertificate");
    }
    extract_spki(spki_val)
}

#[derive(Debug, Clone)]
pub struct VerifiedSamlAssertion {
    pub assertion_id: String,
    pub email: String,
    pub display_name: Option<String>,
    pub in_response_to: Option<String>,
    pub not_on_or_after: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
struct XmlElem {
    qname: String,
    local: String,
    attrs: Vec<(String, String)>,
    children: Vec<XmlNode>,
}

#[derive(Debug, Clone)]
enum XmlNode {
    Elem(XmlElem),
    Text(String),
}

impl XmlElem {
    fn attr(&self, name: &str) -> Option<&str> {
        // Strict unprefixed exact attribute lookup: prevents arbitrary namespace-prefixed
        // attributes (e.g. `evil:NotOnOrAfter`) from shadowing signed SAML attributes.
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn text_content(&self) -> String {
        let mut out = String::new();
        for c in &self.children {
            match c {
                XmlNode::Text(t) => out.push_str(t),
                XmlNode::Elem(e) => out.push_str(&e.text_content()),
            }
        }
        out
    }

    fn child_by_local(&self, local: &str) -> Option<&XmlElem> {
        self.children.iter().find_map(|n| match n {
            XmlNode::Elem(e) if e.local == local => Some(e),
            _ => None,
        })
    }

    fn find_descendant_by_local(&self, local: &str) -> Option<&XmlElem> {
        for c in &self.children {
            if let XmlNode::Elem(e) = c {
                if e.local == local {
                    return Some(e);
                }
                if let Some(found) = e.find_descendant_by_local(local) {
                    return Some(found);
                }
            }
        }
        None
    }

    fn collect_by_id<'a>(&'a self, target_id: &str, out: &mut Vec<&'a XmlElem>) {
        if self.attr("ID") == Some(target_id) {
            out.push(self);
        }
        for c in &self.children {
            if let XmlNode::Elem(e) = c {
                e.collect_by_id(target_id, out);
            }
        }
    }

    fn strip_direct_signature(&self) -> XmlElem {
        let mut clone = self.clone();
        clone.children.retain(|n| match n {
            XmlNode::Elem(e) => e.local != "Signature",
            _ => true,
        });
        clone
    }
}

fn parse_xml_strict(xml: &str) -> Result<XmlElem, ApiError> {
    // Security (F-f3efd60adf): Bound XML size and entity density before normalization or DOM parsing.
    if xml.len() > MAX_SAML_XML_BYTES {
        return Err(ApiError::bad_request(
            "saml_response_invalid",
            "SAML XML 体积超出安全限制",
        ));
    }
    if xml.as_bytes().iter().filter(|&&b| b == b'&').count() > MAX_SAML_XML_AMPERSANDS {
        return Err(ApiError::bad_request(
            "saml_xml_invalid",
            "SAML XML 包含过多实体字符",
        ));
    }
    // XML 1.0 §2.11 end-of-line normalization: normalize raw CRLF and CR to LF before parsing
    // while leaving character references (`&#13;` / `&#xD;`) untouched for ADFS/.NET compatibility.
    let normalized_xml = xml.replace("\r\n", "\n").replace('\r', "\n");
    let xml = normalized_xml.as_str();
    let upper = xml.to_ascii_uppercase();
    if upper.contains("<!DOCTYPE")
        || upper.contains("<!ENTITY")
        || upper.contains("<!ELEMENT")
        || upper.contains("<!ATTLIST")
    {
        return Err(ApiError::bad_request(
            "saml_xxe_rejected",
            "检测到非法 XML DTD/Entity 声明（防 XXE 拦截）",
        ));
    }

    const MAX_SAML_XML_ATTRS_PER_ELEM: usize = 64;
    const MAX_SAML_XML_TOTAL_ATTRS: usize = 2048;
    const MAX_SAML_XML_NS_DECLS: usize = 64;
    const MAX_SAML_XML_NS_URI_BYTES: usize = 512;
    const MAX_SAML_XML_NAME_BYTES: usize = 256;

    struct Parser<'a> {
        src: &'a [u8],
        pos: usize,
        depth: usize,
        elem_count: usize,
        total_attrs: usize,
        total_ns_decls: usize,
    }
    impl<'a> Parser<'a> {
        fn peek(&self) -> Option<u8> {
            self.src.get(self.pos).copied()
        }
        fn starts_with(&self, s: &str) -> bool {
            self.src[self.pos..].starts_with(s.as_bytes())
        }
        fn skip_ws(&mut self) {
            while let Some(b) = self.peek() {
                if b.is_ascii_whitespace() {
                    self.pos += 1;
                } else {
                    break;
                }
            }
        }
        fn skip_prolog_and_comments(&mut self) -> Result<(), ApiError> {
            loop {
                self.skip_ws();
                if self.starts_with("<?") {
                    let end = self.find_str("?>")?;
                    self.pos = end + 2;
                } else if self.starts_with("<!--") {
                    let end = self.find_str("-->")?;
                    self.pos = end + 3;
                } else {
                    break;
                }
            }
            Ok(())
        }
        fn find_str(&self, needle: &str) -> Result<usize, ApiError> {
            // Security (F-f3efd60adf): `self.src` is already validated UTF-8 and `needle` is ASCII;
            // scan only up to the delimiter instead of re-validating the entire remaining suffix.
            let nb = needle.as_bytes();
            if nb.is_empty() {
                return Ok(self.pos);
            }
            self.src[self.pos..]
                .windows(nb.len())
                .position(|w| w == nb)
                .map(|rel| self.pos + rel)
                .ok_or_else(|| ApiError::bad_request("saml_xml_invalid", "XML 标签未闭合"))
        }
        fn read_name(&mut self) -> Result<String, ApiError> {
            let start = self.pos;
            while let Some(b) = self.peek() {
                if b.is_ascii_alphanumeric() || matches!(b, b':' | b'_' | b'-' | b'.') {
                    self.pos += 1;
                } else {
                    break;
                }
            }
            if self.pos == start {
                return Err(ApiError::bad_request(
                    "saml_xml_invalid",
                    "XML 缺少有效名称",
                ));
            }
            if self.pos - start > MAX_SAML_XML_NAME_BYTES {
                return Err(ApiError::bad_request(
                    "saml_xml_invalid",
                    "XML 名称长度超限",
                ));
            }
            String::from_utf8(self.src[start..self.pos].to_vec())
                .map_err(|_| ApiError::bad_request("saml_xml_invalid", "XML 名称非法"))
        }
        fn parse_elem(
            &mut self,
            scope_ns: &mut BTreeMap<String, String>,
        ) -> Result<XmlElem, ApiError> {
            self.depth += 1;
            self.elem_count += 1;
            if self.depth > 64 || self.elem_count > MAX_SAML_XML_ELEMENTS {
                return Err(ApiError::bad_request(
                    "saml_xml_invalid",
                    "XML 嵌套深度或元素数量超限",
                ));
            }
            if self.peek() != Some(b'<') {
                return Err(ApiError::bad_request(
                    "saml_xml_invalid",
                    "期望 XML 开始标签",
                ));
            }
            self.pos += 1;
            let qname = self.read_name()?;
            let local = qname
                .split_once(':')
                .map_or_else(|| qname.clone(), |(_, l)| l.to_string());
            let mut attrs = Vec::new();
            let mut seen_raw_attrs: HashSet<String> = HashSet::new();
            let mut self_closing = false;
            loop {
                self.skip_ws();
                if self.starts_with("/>") {
                    self.pos += 2;
                    self_closing = true;
                    break;
                }
                if self.peek() == Some(b'>') {
                    self.pos += 1;
                    break;
                }
                if attrs.len() >= MAX_SAML_XML_ATTRS_PER_ELEM
                    || self.total_attrs >= MAX_SAML_XML_TOTAL_ATTRS
                {
                    return Err(ApiError::bad_request(
                        "saml_xml_invalid",
                        "XML 属性数量超限",
                    ));
                }
                let attr_name = self.read_name()?;
                if !seen_raw_attrs.insert(attr_name.clone()) {
                    return Err(ApiError::bad_request(
                        "saml_xml_invalid",
                        "XML 元素包含重复属性名",
                    ));
                }
                self.skip_ws();
                if self.peek() != Some(b'=') {
                    return Err(ApiError::bad_request("saml_xml_invalid", "XML 属性缺少 ="));
                }
                self.pos += 1;
                self.skip_ws();
                let quote = match self.peek() {
                    Some(q @ (b'"' | b'\'')) => {
                        self.pos += 1;
                        q
                    }
                    _ => {
                        return Err(ApiError::bad_request(
                            "saml_xml_invalid",
                            "XML 属性缺少引号",
                        ));
                    }
                };
                let val_start = self.pos;
                while let Some(b) = self.peek() {
                    if b == quote {
                        break;
                    }
                    self.pos += 1;
                }
                if self.peek() != Some(quote) {
                    return Err(ApiError::bad_request(
                        "saml_xml_invalid",
                        "XML 属性引号未闭合",
                    ));
                }
                let raw_val = std::str::from_utf8(&self.src[val_start..self.pos])
                    .map_err(|_| ApiError::bad_request("saml_xml_invalid", "XML 属性编码非法"))?;
                self.pos += 1;
                self.total_attrs += 1;
                attrs.push((attr_name, xml_unescape(raw_val)));
            }

            // Enforce XML Namespaces 1.0 uniqueness on expanded `(namespace_uri, local_name)`
            // using in-place scoped mutation + undo log (zero `BTreeMap` cloning per element)
            // and a strict total `xmlns` declaration cap to prevent quadratic memory/CPU DoS.
            let mut ns_undo: Vec<(String, Option<String>)> = Vec::new();
            for (k, v) in &attrs {
                let ns_key = if k == "xmlns" {
                    Some(String::new())
                } else if let Some(pfx) = k.strip_prefix("xmlns:") {
                    if pfx.is_empty() || pfx.contains(':') {
                        return Err(ApiError::bad_request(
                            "saml_xml_invalid",
                            "XML 命名空间前缀非法",
                        ));
                    }
                    Some(pfx.to_string())
                } else {
                    None
                };
                if let Some(key) = ns_key {
                    if v.len() > MAX_SAML_XML_NS_URI_BYTES {
                        return Err(ApiError::bad_request(
                            "saml_xml_invalid",
                            "XML 命名空间 URI 长度超限",
                        ));
                    }
                    self.total_ns_decls += 1;
                    if self.total_ns_decls > MAX_SAML_XML_NS_DECLS {
                        return Err(ApiError::bad_request(
                            "saml_xml_invalid",
                            "XML 命名空间声明数量超限",
                        ));
                    }
                    let prev = scope_ns.insert(key.clone(), v.clone());
                    ns_undo.push((key, prev));
                }
            }
            {
                let mut seen_expanded: HashSet<(&str, &str)> = HashSet::new();
                for (k, _) in &attrs {
                    if k == "xmlns" || k.starts_with("xmlns:") {
                        continue;
                    }
                    let key = if let Some((pfx, loc)) = k.split_once(':') {
                        let uri = scope_ns.get(pfx).ok_or_else(|| {
                            ApiError::bad_request(
                                "saml_xml_invalid",
                                "XML 属性引用了未声明的命名空间前缀",
                            )
                        })?;
                        (uri.as_str(), loc)
                    } else {
                        ("", k.as_str())
                    };
                    if !seen_expanded.insert(key) {
                        return Err(ApiError::bad_request(
                            "saml_xml_invalid",
                            "XML 元素包含命名空间展开后冲突的重复属性",
                        ));
                    }
                }
            }

            let mut children = Vec::new();
            if !self_closing {
                loop {
                    if self.pos >= self.src.len() {
                        return Err(ApiError::bad_request("saml_xml_invalid", "XML 元素未闭合"));
                    }
                    if self.starts_with("</") {
                        self.pos += 2;
                        let close_name = self.read_name()?;
                        self.skip_ws();
                        if self.peek() != Some(b'>') || close_name != qname {
                            return Err(ApiError::bad_request(
                                "saml_xml_invalid",
                                "XML 结束标签不匹配",
                            ));
                        }
                        self.pos += 1;
                        break;
                    } else if self.starts_with("<!--") {
                        let end = self.find_str("-->")?;
                        self.pos = end + 3;
                    } else if self.starts_with("<![CDATA[") {
                        self.pos += 9;
                        let end = self.find_str("]]>")?;
                        let txt = std::str::from_utf8(&self.src[self.pos..end])
                            .map_err(|_| ApiError::bad_request("saml_xml_invalid", "CDATA 非法"))?;
                        children.push(XmlNode::Text(txt.to_string()));
                        self.pos = end + 3;
                    } else if self.peek() == Some(b'<') {
                        children.push(XmlNode::Elem(self.parse_elem(scope_ns)?));
                    } else {
                        let start = self.pos;
                        while let Some(b) = self.peek() {
                            if b == b'<' {
                                break;
                            }
                            self.pos += 1;
                        }
                        let raw =
                            std::str::from_utf8(&self.src[start..self.pos]).map_err(|_| {
                                ApiError::bad_request("saml_xml_invalid", "XML 文本非法")
                            })?;
                        children.push(XmlNode::Text(xml_unescape(raw)));
                    }
                }
            }
            for (k, prev) in ns_undo.into_iter().rev() {
                if let Some(old) = prev {
                    scope_ns.insert(k, old);
                } else {
                    scope_ns.remove(&k);
                }
            }
            self.depth -= 1;
            Ok(XmlElem {
                qname,
                local,
                attrs,
                children,
            })
        }
    }

    let mut p = Parser {
        src: xml.as_bytes(),
        pos: 0,
        depth: 0,
        elem_count: 0,
        total_attrs: 0,
        total_ns_decls: 0,
    };
    p.skip_prolog_and_comments()?;
    let mut scope_ns: BTreeMap<String, String> = BTreeMap::new();
    scope_ns.insert(
        "xml".to_string(),
        "http://www.w3.org/XML/1998/namespace".to_string(),
    );
    let root = p.parse_elem(&mut scope_ns)?;
    p.skip_prolog_and_comments()?;
    if p.pos != p.src.len() {
        return Err(ApiError::bad_request(
            "saml_xml_invalid",
            "XML 根元素后包含非法尾随内容",
        ));
    }
    Ok(root)
}

const MAX_SAML_C14N_OUTPUT_BYTES: usize = 512 * 1024;
const MAX_SAML_INCLUSIVE_PREFIXES: usize = 64;
const MAX_SAML_INCLUSIVE_PREFIX_BYTES: usize = 256;
const MAX_SAML_INCLUSIVE_PREFIX_LIST_BYTES: usize = 4096;
const MAX_SAML_SIGNED_INFO_ELEMENTS: usize = 128;

fn count_xml_elements(elem: &XmlElem, cap: usize) -> usize {
    let mut total = 1usize;
    for child in &elem.children {
        if let XmlNode::Elem(e) = child {
            total += count_xml_elements(e, cap.saturating_sub(total));
            if total > cap {
                return total;
            }
        }
    }
    total
}

fn c14n_push_str(out: &mut String, s: &str) -> ApiResult<()> {
    if out.len().saturating_add(s.len()) > MAX_SAML_C14N_OUTPUT_BYTES {
        return Err(ApiError::bad_request(
            "saml_xml_invalid",
            "SAML XML 规范化输出超过安全上限",
        ));
    }
    out.push_str(s);
    Ok(())
}

fn c14n_push_char(out: &mut String, c: char) -> ApiResult<()> {
    if out.len().saturating_add(c.len_utf8()) > MAX_SAML_C14N_OUTPUT_BYTES {
        return Err(ApiError::bad_request(
            "saml_xml_invalid",
            "SAML XML 规范化输出超过安全上限",
        ));
    }
    out.push(c);
    Ok(())
}

fn c14n_push_escaped_attr(out: &mut String, s: &str) -> ApiResult<()> {
    for c in s.chars() {
        match c {
            '&' => c14n_push_str(out, "&amp;")?,
            '<' => c14n_push_str(out, "&lt;")?,
            '"' => c14n_push_str(out, "&quot;")?,
            '\t' => c14n_push_str(out, "&#x9;")?,
            '\n' => c14n_push_str(out, "&#xA;")?,
            '\r' => c14n_push_str(out, "&#xD;")?,
            _ => c14n_push_char(out, c)?,
        }
    }
    Ok(())
}

fn c14n_push_escaped_text(out: &mut String, s: &str) -> ApiResult<()> {
    for c in s.chars() {
        match c {
            '&' => c14n_push_str(out, "&amp;")?,
            '<' => c14n_push_str(out, "&lt;")?,
            '>' => c14n_push_str(out, "&gt;")?,
            '\r' => c14n_push_str(out, "&#xD;")?,
            _ => c14n_push_char(out, c)?,
        }
    }
    Ok(())
}

/// Exclusive XML Canonicalization (W3C exc-c14n) serializer for XMLDSIG DigestValue and SignedInfo.
/// Strictly bounds serialized output to `MAX_SAML_C14N_OUTPUT_BYTES` to prevent pre-auth
/// namespace/entity amplification DoS (F-f3efd60adf).
fn canonicalize_xml_element(
    elem: &XmlElem,
    inherited_ns: &BTreeMap<String, String>,
    rendered_ns: &BTreeMap<String, String>,
) -> ApiResult<String> {
    canonicalize_xml_element_with_inclusive(elem, inherited_ns, rendered_ns, &HashSet::new())
}

fn canonicalize_xml_element_with_inclusive(
    elem: &XmlElem,
    inherited_ns: &BTreeMap<String, String>,
    rendered_ns: &BTreeMap<String, String>,
    inclusive_prefixes: &HashSet<String>,
) -> ApiResult<String> {
    fn write_elem(
        elem: &XmlElem,
        scope_ns: &mut BTreeMap<String, String>,
        rendered_ns: &mut BTreeMap<String, String>,
        inclusive_prefixes: &HashSet<String>,
        out: &mut String,
    ) -> ApiResult<()> {
        let mut scope_undo: Vec<(String, Option<String>)> = Vec::new();
        for (k, v) in &elem.attrs {
            let key = if k == "xmlns" {
                Some(String::new())
            } else {
                k.strip_prefix("xmlns:").map(str::to_string)
            };
            if let Some(key) = key {
                let prev = scope_ns.insert(key.clone(), v.clone());
                scope_undo.push((key, prev));
            }
        }

        // Determine visibly utilized namespace prefixes on this element + exc-c14n InclusiveNamespaces
        // without allocating/cloning prefix strings on non-matching lookups (F-f3efd60adf).
        let mut used_prefixes: HashSet<&str> = HashSet::new();
        let elem_prefix = elem.qname.split_once(':').map_or("", |(p, _)| p);
        used_prefixes.insert(elem_prefix);
        for ipfx in inclusive_prefixes {
            let key = if ipfx == "#default" {
                ""
            } else {
                ipfx.as_str()
            };
            if scope_ns.contains_key(key) {
                used_prefixes.insert(key);
            }
        }

        // W3C C14N §2.2 attribute ordering:
        // 1) Unprefixed attributes sorted lexicographically by local name.
        // 2) Prefixed attributes sorted lexicographically by `(namespace_uri, local_name)`.
        let mut unprefixed_attrs: BTreeMap<&str, &str> = BTreeMap::new();
        let sorted_prefixed_attrs: Vec<(&str, &str)> = {
            let mut prefixed_attrs: BTreeMap<(&str, &str), (&str, &str)> = BTreeMap::new();
            for (k, v) in &elem.attrs {
                if k == "xmlns" || k.starts_with("xmlns:") {
                    continue;
                }
                if let Some((apfx, alocal)) = k.split_once(':') {
                    used_prefixes.insert(apfx);
                    let ns_uri = scope_ns.get(apfx).map_or("", String::as_str);
                    prefixed_attrs.insert((ns_uri, alocal), (k.as_str(), v.as_str()));
                } else {
                    unprefixed_attrs.insert(k.as_str(), v.as_str());
                }
            }
            prefixed_attrs.into_values().collect()
        };

        let mut ns_to_emit: BTreeMap<String, String> = BTreeMap::new();
        for pfx in used_prefixes {
            if let Some(uri) = scope_ns.get(pfx)
                && rendered_ns.get(pfx) != Some(uri)
            {
                ns_to_emit.insert(pfx.to_string(), uri.clone());
            }
        }
        let mut rendered_undo: Vec<(String, Option<String>)> = Vec::with_capacity(ns_to_emit.len());

        let write_result: ApiResult<()> = (|| {
            c14n_push_char(out, '<')?;
            c14n_push_str(out, &elem.qname)?;
            for (pfx, uri) in ns_to_emit {
                if pfx.is_empty() {
                    c14n_push_str(out, " xmlns=\"")?;
                } else {
                    c14n_push_str(out, " xmlns:")?;
                    c14n_push_str(out, &pfx)?;
                    c14n_push_str(out, "=\"")?;
                }
                c14n_push_escaped_attr(out, &uri)?;
                c14n_push_char(out, '"')?;
                let prev = rendered_ns.insert(pfx.clone(), uri);
                rendered_undo.push((pfx, prev));
            }
            for (k, v) in unprefixed_attrs {
                c14n_push_char(out, ' ')?;
                c14n_push_str(out, k)?;
                c14n_push_str(out, "=\"")?;
                c14n_push_escaped_attr(out, v)?;
                c14n_push_char(out, '"')?;
            }
            for (k, v) in sorted_prefixed_attrs {
                c14n_push_char(out, ' ')?;
                c14n_push_str(out, k)?;
                c14n_push_str(out, "=\"")?;
                c14n_push_escaped_attr(out, v)?;
                c14n_push_char(out, '"')?;
            }
            c14n_push_char(out, '>')?;
            for child in &elem.children {
                match child {
                    XmlNode::Text(t) => c14n_push_escaped_text(out, t)?,
                    XmlNode::Elem(e) => {
                        write_elem(e, scope_ns, rendered_ns, inclusive_prefixes, out)?;
                    }
                }
            }
            c14n_push_str(out, "</")?;
            c14n_push_str(out, &elem.qname)?;
            c14n_push_char(out, '>')?;
            Ok(())
        })();

        for (k, prev) in rendered_undo.into_iter().rev() {
            if let Some(old) = prev {
                rendered_ns.insert(k, old);
            } else {
                rendered_ns.remove(&k);
            }
        }
        for (k, prev) in scope_undo.into_iter().rev() {
            if let Some(old) = prev {
                scope_ns.insert(k, old);
            } else {
                scope_ns.remove(&k);
            }
        }
        write_result
    }

    let mut scope_ns = inherited_ns.clone();
    let mut rendered_ns = rendered_ns.clone();
    let mut out = String::new();
    write_elem(
        elem,
        &mut scope_ns,
        &mut rendered_ns,
        inclusive_prefixes,
        &mut out,
    )?;
    Ok(out)
}

fn merge_elem_ns(elem: &XmlElem, acc: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut next = acc.clone();
    for (k, v) in &elem.attrs {
        if k == "xmlns" {
            next.insert(String::new(), v.clone());
        } else if let Some(pfx) = k.strip_prefix("xmlns:") {
            next.insert(pfx.to_string(), v.clone());
        }
    }
    next
}

fn extract_inclusive_prefixes(elem: &XmlElem) -> ApiResult<HashSet<String>> {
    let Some(raw) = elem
        .child_by_local("InclusiveNamespaces")
        .and_then(|e| e.attr("PrefixList"))
    else {
        return Ok(HashSet::new());
    };
    if raw.len() > MAX_SAML_INCLUSIVE_PREFIX_LIST_BYTES {
        return Err(ApiError::bad_request(
            "saml_xml_invalid",
            "SAML InclusiveNamespaces PrefixList 长度超限",
        ));
    }
    let mut out = HashSet::new();
    for token in raw.split_whitespace().filter(|s| !s.is_empty()) {
        if token.len() > MAX_SAML_INCLUSIVE_PREFIX_BYTES {
            return Err(ApiError::bad_request(
                "saml_xml_invalid",
                "SAML InclusiveNamespaces 前缀长度超限",
            ));
        }
        out.insert(token.to_string());
        if out.len() > MAX_SAML_INCLUSIVE_PREFIXES {
            return Err(ApiError::bad_request(
                "saml_xml_invalid",
                "SAML InclusiveNamespaces 前缀数量超限",
            ));
        }
    }
    Ok(out)
}

fn is_allowed_exc_c14n_alg(alg: &str) -> bool {
    matches!(
        alg,
        "http://www.w3.org/2001/10/xml-exc-c14n#"
            | "http://www.w3.org/2001/10/xml-exc-c14n#WithComments"
    )
}

/// Cryptographically verifies a SAML 2.0 XML Response against the configured IdP X.509 PEM certificate.
pub fn verify_saml_response_xml(
    xml: &str,
    idp_cert_pem: &str,
    expected_idp_entity_id: &str,
    expected_sp_entity_id: &str,
    expected_acs_url: &str,
    now: DateTime<Utc>,
) -> ApiResult<VerifiedSamlAssertion> {
    let root = parse_xml_strict(xml)?;
    if root.local != "Response" {
        return Err(ApiError::bad_request(
            "saml_response_invalid",
            "SAML XML 根节点必须是 Response",
        ));
    }

    // Security (SAML 2.0 Core §3.2.2): Validate Response StatusCode == Success and Destination == ACS.
    let status_val = root
        .child_by_local("Status")
        .and_then(|s| s.child_by_local("StatusCode"))
        .and_then(|sc| sc.attr("Value"))
        .map(str::trim)
        .unwrap_or_default();
    if status_val != "urn:oasis:names:tc:SAML:2.0:status:Success" {
        return Err(ApiError::unauthorized(
            "saml_status_not_success",
            "SAMLResponse StatusCode 必须为 Success",
        ));
    }
    if let Some(dest) = root
        .attr("Destination")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !expected_acs_url.trim().is_empty()
        && dest != expected_acs_url.trim()
    {
        return Err(ApiError::unauthorized(
            "saml_destination_mismatch",
            "SAMLResponse Destination 与当前 ACS 回调地址不匹配",
        ));
    }

    let pub_key = parse_x509_spki_from_pem(idp_cert_pem).map_err(|msg| {
        ApiError::unauthorized(
            "saml_cert_invalid",
            format!("IdP X.509 证书配置无效: {msg}"),
        )
    })?;

    // Strict Anti-XSW DOM binding: <Signature> MUST be a direct child of <Response> OR a direct
    // child of a direct-child <Assertion> of <Response> (never an arbitrary nested decoy).
    // Resolve the first valid candidate directly in O(1) without cloning `root_ns` per decoy Assertion.
    let root_ns = merge_elem_ns(&root, &BTreeMap::new());
    let (sig_parent, sig_elem, parent_inherited_ns, sig_inherited_ns) =
        if let Some(sig) = root.child_by_local("Signature") {
            let sig_ns = merge_elem_ns(sig, &root_ns);
            (&root, sig, BTreeMap::new(), sig_ns)
        } else if let Some((a, sig)) = root.children.iter().find_map(|child| match child {
            XmlNode::Elem(a) if a.local == "Assertion" => {
                a.child_by_local("Signature").map(|sig| (a, sig))
            }
            _ => None,
        }) {
            let a_ns = merge_elem_ns(a, &root_ns);
            let sig_ns = merge_elem_ns(sig, &a_ns);
            (a, sig, root_ns, sig_ns)
        } else {
            return Err(ApiError::unauthorized(
                "saml_signature_missing",
                "SAMLResponse 缺少直接附着在 Response 或 Assertion 上的 XML Signature 签名",
            ));
        };

    let signed_info = sig_elem.child_by_local("SignedInfo").ok_or_else(|| {
        ApiError::unauthorized("saml_signature_invalid", "Signature 缺少 SignedInfo")
    })?;
    if count_xml_elements(signed_info, MAX_SAML_SIGNED_INFO_ELEMENTS)
        > MAX_SAML_SIGNED_INFO_ELEMENTS
    {
        return Err(ApiError::bad_request(
            "saml_xml_invalid",
            "SAML SignedInfo 子元素数量超限",
        ));
    }
    // Validate CanonicalizationMethod whitelist + optional InclusiveNamespaces PrefixList
    let c14n_elem = signed_info
        .child_by_local("CanonicalizationMethod")
        .ok_or_else(|| {
            ApiError::unauthorized(
                "saml_signature_invalid",
                "SignedInfo 缺少 CanonicalizationMethod",
            )
        })?;
    let c14n_alg = c14n_elem.attr("Algorithm").unwrap_or_default();
    if !is_allowed_exc_c14n_alg(c14n_alg) {
        return Err(ApiError::unauthorized(
            "saml_c14n_alg_unsupported",
            "仅支持 W3C Exclusive C14N 规范化算法",
        ));
    }
    let si_inclusive = extract_inclusive_prefixes(c14n_elem)?;

    let sig_method = signed_info
        .child_by_local("SignatureMethod")
        .and_then(|e| e.attr("Algorithm"))
        .ok_or_else(|| {
            ApiError::unauthorized("saml_signature_invalid", "SignedInfo 缺少 SignatureMethod")
        })?;
    let reference = signed_info.child_by_local("Reference").ok_or_else(|| {
        ApiError::unauthorized("saml_signature_invalid", "SignedInfo 缺少 Reference")
    })?;
    let ref_uri = reference.attr("URI").unwrap_or_default();
    let Some(target_id) = ref_uri.strip_prefix('#').filter(|s| !s.is_empty()) else {
        return Err(ApiError::unauthorized(
            "saml_reference_invalid",
            "SAML Signature Reference URI 必须精确锚定元素 #ID",
        ));
    };
    // Validate <Transforms> whitelist (enveloped-signature + exc-c14n) and extract InclusiveNamespaces
    let mut ref_inclusive = HashSet::new();
    if let Some(transforms) = reference.child_by_local("Transforms") {
        let mut saw_enveloped = false;
        for tc in &transforms.children {
            if let XmlNode::Elem(t) = tc
                && t.local == "Transform"
            {
                let alg = t.attr("Algorithm").unwrap_or_default();
                if alg == "http://www.w3.org/2000/09/xmldsig#enveloped-signature" {
                    saw_enveloped = true;
                } else if is_allowed_exc_c14n_alg(alg) {
                    ref_inclusive.extend(extract_inclusive_prefixes(t)?);
                    if ref_inclusive.len() > MAX_SAML_INCLUSIVE_PREFIXES {
                        return Err(ApiError::bad_request(
                            "saml_xml_invalid",
                            "SAML InclusiveNamespaces 前缀数量超限",
                        ));
                    }
                } else {
                    return Err(ApiError::unauthorized(
                        "saml_transform_unsupported",
                        "SAML Signature 包含不受支持的 Transform 算法",
                    ));
                }
            }
        }
        if !saw_enveloped {
            return Err(ApiError::unauthorized(
                "saml_transform_unsupported",
                "SAML Signature 必须包含 enveloped-signature Transform",
            ));
        }
    }

    let digest_alg = reference
        .child_by_local("DigestMethod")
        .and_then(|e| e.attr("Algorithm"))
        .unwrap_or_default();
    if digest_alg != "http://www.w3.org/2001/04/xmlenc#sha256" {
        return Err(ApiError::unauthorized(
            "saml_digest_alg_unsupported",
            "仅支持 SHA-256 XML DigestMethod",
        ));
    }
    let expected_digest_b64: String = reference
        .child_by_local("DigestValue")
        .map(|e| {
            e.text_content()
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect()
        })
        .unwrap_or_default();
    let expected_digest = B64_STD
        .decode(&expected_digest_b64)
        .map_err(|_| ApiError::unauthorized("saml_signature_invalid", "DigestValue Base64 无效"))?;

    let sig_val_b64: String = sig_elem
        .child_by_local("SignatureValue")
        .map(|e| {
            e.text_content()
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect()
        })
        .unwrap_or_default();
    let sig_bytes = B64_STD.decode(&sig_val_b64).map_err(|_| {
        ApiError::unauthorized("saml_signature_invalid", "SignatureValue Base64 无效")
    })?;

    // Step 1: Cryptographically verify SignatureValue over exc-c14n(<SignedInfo>)
    let canonical_signed_info = canonicalize_xml_element_with_inclusive(
        signed_info,
        &sig_inherited_ns,
        &BTreeMap::new(),
        &si_inclusive,
    )?;
    verify_xml_signature_bytes(
        &pub_key,
        sig_method,
        canonical_signed_info.as_bytes(),
        &sig_bytes,
    )?;

    // Step 2: Anti-XSW — ensure the referenced ID exists EXACTLY ONCE in the document AND
    // matches `sig_parent` (so <Signature> is strictly a direct child of `referenced_elem`).
    let mut matched_elems = Vec::new();
    root.collect_by_id(target_id, &mut matched_elems);
    if matched_elems.len() != 1 {
        return Err(ApiError::unauthorized(
            "saml_xsw_duplicate_id",
            "SAML Signature Reference ID 必须唯一匹配单个元素（防 XSW 拦截）",
        ));
    }
    let referenced_elem = matched_elems[0];
    if !std::ptr::eq(referenced_elem, sig_parent) {
        return Err(ApiError::unauthorized(
            "saml_xsw_signature_detached",
            "SAML XML Signature 必须是被签署元素的直接子节点（防 XSW 拦截）",
        ));
    }

    // Verify DigestValue over exc-c14n(referenced_elem without enveloped <Signature>)
    let stripped_ref = referenced_elem.strip_direct_signature();
    let canonical_ref = canonicalize_xml_element_with_inclusive(
        &stripped_ref,
        &parent_inherited_ns,
        &BTreeMap::new(),
        &ref_inclusive,
    )?;
    let actual_digest = Sha256::digest(canonical_ref.as_bytes());
    if !ct_eq(actual_digest.as_slice(), &expected_digest) {
        return Err(ApiError::unauthorized(
            "saml_digest_mismatch",
            "SAML XML 摘要校验不匹配（内容已被篡改）",
        ));
    }

    // Step 3: Anti-XSW — extract Assertion EXCLUSIVELY from the verified subtree!
    let assertion = if referenced_elem.local == "Assertion" {
        referenced_elem
    } else if referenced_elem.local == "Response" {
        let assertions: Vec<&XmlElem> = referenced_elem
            .children
            .iter()
            .filter_map(|n| match n {
                XmlNode::Elem(e) if e.local == "Assertion" => Some(e),
                _ => None,
            })
            .collect();
        if assertions.len() != 1 {
            return Err(ApiError::unauthorized(
                "saml_assertion_invalid",
                "已验签的 SAMLResponse 必须包含且仅包含一个 Assertion",
            ));
        }
        assertions[0]
    } else {
        return Err(ApiError::unauthorized(
            "saml_reference_invalid",
            "SAML Signature 必须签署 Response 或 Assertion",
        ));
    };

    let assertion_id = assertion
        .attr("ID")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::unauthorized("saml_assertion_invalid", "SAML Assertion 缺少 ID 属性")
        })?
        .to_string();

    if !expected_idp_entity_id.trim().is_empty() {
        let issuer = assertion
            .child_by_local("Issuer")
            .or_else(|| {
                (referenced_elem.local == "Response")
                    .then(|| root.child_by_local("Issuer"))
                    .flatten()
            })
            .map(|e| e.text_content().trim().to_string())
            .unwrap_or_default();
        if issuer != expected_idp_entity_id.trim() {
            return Err(ApiError::unauthorized(
                "saml_issuer_mismatch",
                "SAML Issuer 与已配置的 IdP EntityID 不匹配",
            ));
        }
    }

    // Validate mandatory <Conditions> (RFC3339 NotOnOrAfter + matching <Audience>)
    let conds = assertion.child_by_local("Conditions").ok_or_else(|| {
        ApiError::unauthorized(
            "saml_conditions_missing",
            "SAML Assertion 缺少必填的 Conditions 元素",
        )
    })?;
    if let Some(nb) = conds.attr("NotBefore") {
        let dt = DateTime::parse_from_rfc3339(nb).map_err(|_| {
            ApiError::unauthorized(
                "saml_conditions_invalid",
                "SAML Conditions NotBefore 时间格式无效",
            )
        })?;
        if now + Duration::seconds(60) < dt.with_timezone(&Utc) {
            return Err(ApiError::unauthorized(
                "saml_assertion_not_yet_valid",
                "SAML Assertion 尚未生效",
            ));
        }
    }
    let noa_raw = conds.attr("NotOnOrAfter").ok_or_else(|| {
        ApiError::unauthorized(
            "saml_not_on_or_after_missing",
            "SAML Conditions 缺少必填的 NotOnOrAfter 属性",
        )
    })?;
    let utc_noa = DateTime::parse_from_rfc3339(noa_raw)
        .map_err(|_| {
            ApiError::unauthorized(
                "saml_conditions_invalid",
                "SAML Conditions NotOnOrAfter 必须是合法 RFC3339 时间",
            )
        })?
        .with_timezone(&Utc);
    if now - Duration::seconds(60) >= utc_noa {
        return Err(ApiError::unauthorized(
            "saml_assertion_expired",
            "SAML Assertion 已过期",
        ));
    }
    let not_on_or_after = Some(utc_noa);

    let mut audiences = Vec::new();
    for child in &conds.children {
        if let XmlNode::Elem(ar) = child
            && ar.local == "AudienceRestriction"
        {
            for ac in &ar.children {
                if let XmlNode::Elem(ae) = ac
                    && ae.local == "Audience"
                {
                    let t = ae.text_content().trim().to_string();
                    if !t.is_empty() {
                        audiences.push(t);
                    }
                }
            }
        }
    }
    if audiences.is_empty() {
        return Err(ApiError::unauthorized(
            "saml_audience_missing",
            "SAML Conditions 缺少必填的 Audience 元素",
        ));
    }
    if !expected_sp_entity_id.trim().is_empty()
        && !audiences.iter().any(|a| a == expected_sp_entity_id.trim())
    {
        return Err(ApiError::unauthorized(
            "saml_audience_mismatch",
            "SAML Audience 与当前 SP EntityID 不匹配",
        ));
    }

    // Validate Subject -> NameID and mandatory signed SubjectConfirmationData (Recipient + InResponseTo)
    let subject = assertion.child_by_local("Subject").ok_or_else(|| {
        ApiError::unauthorized("saml_subject_missing", "SAML Assertion 缺少 Subject")
    })?;
    let email = subject
        .child_by_local("NameID")
        .map(|e| e.text_content().trim().to_ascii_lowercase())
        .filter(|e| e.contains('@'))
        .ok_or_else(|| {
            ApiError::unauthorized(
                "saml_nameid_invalid",
                "SAML Subject NameID 必须是有效邮箱地址",
            )
        })?;

    let scd = subject
        .find_descendant_by_local("SubjectConfirmationData")
        .ok_or_else(|| {
            ApiError::unauthorized(
                "saml_subject_confirmation_missing",
                "已验签的 SAML Assertion 缺少必填的 SubjectConfirmationData",
            )
        })?;
    let recipient = scd
        .attr("Recipient")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ApiError::unauthorized(
                "saml_recipient_missing",
                "SAML SubjectConfirmationData 缺少必填的 Recipient 属性",
            )
        })?;
    if !expected_acs_url.trim().is_empty() && recipient != expected_acs_url.trim() {
        return Err(ApiError::unauthorized(
            "saml_recipient_mismatch",
            "SAML SubjectConfirmationData Recipient 与 ACS URL 不匹配",
        ));
    }
    if let Some(noa) = scd.attr("NotOnOrAfter") {
        let dt = DateTime::parse_from_rfc3339(noa).map_err(|_| {
            ApiError::unauthorized(
                "saml_conditions_invalid",
                "SAML SubjectConfirmationData NotOnOrAfter 时间格式无效",
            )
        })?;
        if now - Duration::seconds(60) >= dt.with_timezone(&Utc) {
            return Err(ApiError::unauthorized(
                "saml_assertion_expired",
                "SAML SubjectConfirmationData 已过期",
            ));
        }
    }

    // Only trust outer Response/@InResponseTo when the XML Signature directly covers <Response>;
    // when only <Assertion> is signed, require InResponseTo inside signed <SubjectConfirmationData>.
    let scd_irt = scd
        .attr("InResponseTo")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let in_response_to = match scd_irt {
        Some(irt) => Some(irt),
        None if referenced_elem.local == "Response" => root
            .attr("InResponseTo")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        None => None,
    };
    if in_response_to.is_none() {
        return Err(ApiError::unauthorized(
            "saml_in_response_to_missing",
            "已验签的 SAML Assertion 缺少必填的 InResponseTo",
        ));
    }

    // Extract optional displayName attribute
    let mut display_name: Option<String> = None;
    if let Some(attr_stmt) = assertion.child_by_local("AttributeStatement") {
        for child in &attr_stmt.children {
            if let XmlNode::Elem(attr) = child
                && attr.local == "Attribute"
                && let Some(name) = attr.attr("Name")
                && matches!(
                    name.to_ascii_lowercase().as_str(),
                    "displayname"
                        | "name"
                        | "cn"
                        | "http://schemas.xmlsoap.org/ws/2005/05/identity/claims/name"
                )
                && let Some(val) = attr.child_by_local("AttributeValue")
            {
                let v = val.text_content().trim().to_string();
                if !v.is_empty() {
                    display_name = Some(v);
                    break;
                }
            }
        }
    }

    Ok(VerifiedSamlAssertion {
        assertion_id,
        email,
        display_name,
        in_response_to,
        not_on_or_after,
    })
}

fn verify_xml_signature_bytes(
    pub_key: &X509PublicKey,
    sig_method: &str,
    signed_data: &[u8],
    signature: &[u8],
) -> ApiResult<()> {
    match (pub_key, sig_method) {
        (X509PublicKey::RsaPkcs1(k), "http://www.w3.org/2001/04/xmldsig-more#rsa-sha256") => {
            UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, k)
                .verify(signed_data, signature)
                .map_err(|_| {
                    ApiError::unauthorized("saml_signature_invalid", "SAML RSA-SHA256 验签失败")
                })
        }
        (X509PublicKey::RsaPkcs1(k), "http://www.w3.org/2001/04/xmldsig-more#rsa-sha384") => {
            UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA384, k)
                .verify(signed_data, signature)
                .map_err(|_| {
                    ApiError::unauthorized("saml_signature_invalid", "SAML RSA-SHA384 验签失败")
                })
        }
        (X509PublicKey::RsaPkcs1(k), "http://www.w3.org/2001/04/xmldsig-more#rsa-sha512") => {
            UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA512, k)
                .verify(signed_data, signature)
                .map_err(|_| {
                    ApiError::unauthorized("saml_signature_invalid", "SAML RSA-SHA512 验签失败")
                })
        }
        (
            X509PublicKey::EcP256Uncompressed(k),
            "http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256",
        ) => {
            // XMLDSIG ECDSA-SHA256 uses fixed 64-byte (r || s); accept ASN.1 DER as fallback for compatibility.
            UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, k)
                .verify(signed_data, signature)
                .or_else(|_| {
                    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, k)
                        .verify(signed_data, signature)
                })
                .map_err(|_| {
                    ApiError::unauthorized(
                        "saml_signature_invalid",
                        "SAML ECDSA-P256-SHA256 验签失败",
                    )
                })
        }
        _ => Err(ApiError::unauthorized(
            "saml_sig_alg_unsupported",
            "不支持的 SAML SignatureMethod 或与证书密钥类型不匹配（仅支持 RSA-SHA256+ 与 ECDSA-P256-SHA256）",
        )),
    }
}

/// Builds a minimal valid self-signed X.509 v3 PEM certificate wrapping a P-256 uncompressed public key
/// (useful for deterministic cryptographic SAML 2.0 tests without external OpenSSL binaries).
pub fn build_test_ec_p256_x509_pem(uncompressed_pub_65: &[u8]) -> String {
    fn tlv(tag: u8, val: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        let l = val.len();
        if l < 128 {
            out.push(l as u8);
        } else if l < 256 {
            out.push(0x81);
            out.push(l as u8);
        } else {
            out.push(0x82);
            out.push((l >> 8) as u8);
            out.push((l & 0xff) as u8);
        }
        out.extend_from_slice(val);
        out
    }
    let version = tlv(0xa0, &tlv(0x02, &[0x02]));
    let serial = tlv(0x02, &[0x01]);
    let alg_ecdsa_sha256 = tlv(
        0x30,
        &tlv(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]),
    );
    let cn_name = tlv(
        0x30,
        &tlv(
            0x31,
            &tlv(
                0x30,
                &[
                    tlv(0x06, &[0x55, 0x04, 0x03]),
                    tlv(0x0c, b"OarChat Test IdP"),
                ]
                .concat(),
            ),
        ),
    );
    let validity = tlv(
        0x30,
        &[tlv(0x17, b"250101000000Z"), tlv(0x17, b"350101000000Z")].concat(),
    );
    let spki_alg = tlv(
        0x30,
        &[
            tlv(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01]),
            tlv(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07]),
        ]
        .concat(),
    );
    let mut bit_str = Vec::with_capacity(1 + uncompressed_pub_65.len());
    bit_str.push(0x00);
    bit_str.extend_from_slice(uncompressed_pub_65);
    let spki = tlv(0x30, &[spki_alg, tlv(0x03, &bit_str)].concat());
    let tbs = tlv(
        0x30,
        &[
            version,
            serial,
            alg_ecdsa_sha256.clone(),
            cn_name.clone(),
            validity,
            cn_name,
            spki,
        ]
        .concat(),
    );
    let dummy_sig = tlv(
        0x03,
        &[0x00, 0x30, 0x06, 0x02, 0x01, 0x01, 0x02, 0x01, 0x01],
    );
    let cert_der = tlv(0x30, &[tbs, alg_ecdsa_sha256, dummy_sig].concat());
    format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        B64_STD.encode(cert_der)
    )
}

/// Signs a SAML 2.0 Response XML with a real ECDSA-P256-SHA256 XMLDSIG enveloped signature on the Assertion.
#[allow(clippy::too_many_arguments)]
pub fn sign_test_saml_response_ec_p256(
    pkcs8_bytes: &[u8],
    assertion_id: &str,
    idp_entity_id: &str,
    sp_entity_id: &str,
    acs_url: &str,
    in_response_to: &str,
    email: &str,
    display_name: &str,
    now: DateTime<Utc>,
) -> String {
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};

    let rng = SystemRandom::new();
    let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8_bytes, &rng)
        .expect("valid P-256 PKCS8 key");
    let issue_instant = now.format("%Y-%m-%dT%H:%M:%SZ");
    let not_before = (now - Duration::minutes(1)).format("%Y-%m-%dT%H:%M:%SZ");
    let not_on_or_after = (now + Duration::minutes(10)).format("%Y-%m-%dT%H:%M:%SZ");

    let unsigned_assertion = format!(
        "<saml:Assertion xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" ID=\"{aid}\" Version=\"2.0\" IssueInstant=\"{ii}\">\
         <saml:Issuer>{idp}</saml:Issuer>\
         <saml:Subject>\
           <saml:NameID Format=\"urn:oasis:names:tc:SAML:1.1:nameid-format:emailAddress\">{em}</saml:NameID>\
           <saml:SubjectConfirmation Method=\"urn:oasis:names:tc:SAML:2.0:cm:bearer\">\
             <saml:SubjectConfirmationData InResponseTo=\"{irt}\" NotOnOrAfter=\"{noa}\" Recipient=\"{acs}\"/>\
           </saml:SubjectConfirmation>\
         </saml:Subject>\
         <saml:Conditions NotBefore=\"{nb}\" NotOnOrAfter=\"{noa}\">\
           <saml:AudienceRestriction><saml:Audience>{sp}</saml:Audience></saml:AudienceRestriction>\
         </saml:Conditions>\
         <saml:AttributeStatement>\
           <saml:Attribute Name=\"displayName\"><saml:AttributeValue>{dn}</saml:AttributeValue></saml:Attribute>\
         </saml:AttributeStatement>\
         </saml:Assertion>",
        aid = xml_escape(assertion_id),
        ii = issue_instant,
        idp = xml_escape(idp_entity_id),
        em = xml_escape(email),
        irt = xml_escape(in_response_to),
        noa = not_on_or_after,
        acs = xml_escape(acs_url),
        nb = not_before,
        sp = xml_escape(sp_entity_id),
        dn = xml_escape(display_name),
    );

    let parsed_assertion = parse_xml_strict(&unsigned_assertion).expect("valid assertion xml");
    let c14n_assertion =
        canonicalize_xml_element(&parsed_assertion, &BTreeMap::new(), &BTreeMap::new())
            .expect("valid c14n assertion");
    let digest_b64 = B64_STD.encode(Sha256::digest(c14n_assertion.as_bytes()));

    let signed_info_xml = format!(
        "<ds:SignedInfo xmlns:ds=\"http://www.w3.org/2000/09/xmldsig#\">\
         <ds:CanonicalizationMethod Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#\"/>\
         <ds:SignatureMethod Algorithm=\"http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256\"/>\
         <ds:Reference URI=\"#{aid}\">\
           <ds:Transforms>\
             <ds:Transform Algorithm=\"http://www.w3.org/2000/09/xmldsig#enveloped-signature\"/>\
             <ds:Transform Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#\"/>\
           </ds:Transforms>\
           <ds:DigestMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#sha256\"/>\
           <ds:DigestValue>{digest_b64}</ds:DigestValue>\
         </ds:Reference>\
         </ds:SignedInfo>",
        aid = xml_escape(assertion_id),
    );
    let parsed_si = parse_xml_strict(&signed_info_xml).expect("valid signed info xml");
    let c14n_si = canonicalize_xml_element(&parsed_si, &BTreeMap::new(), &BTreeMap::new())
        .expect("valid c14n signed info");
    let sig = kp.sign(&rng, c14n_si.as_bytes()).expect("ecdsa sign");
    let sig_b64 = B64_STD.encode(sig.as_ref());

    let signature_xml = format!(
        "<ds:Signature xmlns:ds=\"http://www.w3.org/2000/09/xmldsig#\">{signed_info_xml}<ds:SignatureValue>{sig_b64}</ds:SignatureValue></ds:Signature>"
    );
    let signed_assertion = unsigned_assertion.replacen(
        "</saml:Issuer>",
        &format!("</saml:Issuer>{signature_xml}"),
        1,
    );

    format!(
        "<samlp:Response xmlns:samlp=\"urn:oasis:names:tc:SAML:2.0:protocol\" xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" ID=\"_resp_{rid}\" Version=\"2.0\" IssueInstant=\"{ii}\" Destination=\"{acs}\" InResponseTo=\"{irt}\">\
         <saml:Issuer>{idp}</saml:Issuer>\
         <samlp:Status><samlp:StatusCode Value=\"urn:oasis:names:tc:SAML:2.0:status:Success\"/></samlp:Status>\
         {signed_assertion}\
         </samlp:Response>",
        rid = Uuid::new_v4().simple(),
        ii = issue_instant,
        acs = xml_escape(acs_url),
        irt = xml_escape(in_response_to),
        idp = xml_escape(idp_entity_id),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};

    #[test]
    fn saml_xml_signature_verifies_valid_and_rejects_tamper_wrong_cert_xxe_and_xsw() {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let cert_pem = build_test_ec_p256_x509_pem(kp.public_key().as_ref());

        let now = Utc::now();
        let xml = sign_test_saml_response_ec_p256(
            pkcs8.as_ref(),
            "_assert_1",
            "https://idp.acme.example",
            "https://chat.acme.example/v1/auth/sso/acme/saml/metadata.xml",
            "https://chat.acme.example/v1/auth/sso/acme/saml/acs",
            "_oar_req_1",
            "ceo@acme.example",
            "Acme CEO",
            now,
        );

        // 1. Valid signed response passes
        let v = verify_saml_response_xml(
            &xml,
            &cert_pem,
            "https://idp.acme.example",
            "https://chat.acme.example/v1/auth/sso/acme/saml/metadata.xml",
            "https://chat.acme.example/v1/auth/sso/acme/saml/acs",
            now,
        )
        .expect("valid SAML signature must pass");
        assert_eq!(v.email, "ceo@acme.example");
        assert_eq!(v.display_name.as_deref(), Some("Acme CEO"));
        assert_eq!(v.in_response_to.as_deref(), Some("_oar_req_1"));

        // 2. Tampering NameID breaks DigestValue -> rejected
        let tampered = xml.replace("ceo@acme.example", "attacker@acme.example");
        let err = verify_saml_response_xml(
            &tampered,
            &cert_pem,
            "https://idp.acme.example",
            "https://chat.acme.example/v1/auth/sso/acme/saml/metadata.xml",
            "https://chat.acme.example/v1/auth/sso/acme/saml/acs",
            now,
        )
        .expect_err("tampered assertion must fail");
        assert_eq!(err.code(), "saml_digest_mismatch");

        // 3. Wrong IdP cert -> signature verification fails
        let pkcs8_2 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let kp_2 =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8_2.as_ref(), &rng)
                .unwrap();
        let wrong_cert = build_test_ec_p256_x509_pem(kp_2.public_key().as_ref());
        let err2 = verify_saml_response_xml(
            &xml,
            &wrong_cert,
            "https://idp.acme.example",
            "https://chat.acme.example/v1/auth/sso/acme/saml/metadata.xml",
            "https://chat.acme.example/v1/auth/sso/acme/saml/acs",
            now,
        )
        .expect_err("wrong IdP certificate must fail");
        assert_eq!(err2.code(), "saml_signature_invalid");

        // 4. XXE DOCTYPE -> hard rejected
        let xxe = format!("<!DOCTYPE foo [<!ENTITY xxe SYSTEM \"file:///etc/passwd\">]>{xml}");
        let err3 = verify_saml_response_xml(
            &xxe,
            &cert_pem,
            "https://idp.acme.example",
            "https://chat.acme.example/v1/auth/sso/acme/saml/metadata.xml",
            "https://chat.acme.example/v1/auth/sso/acme/saml/acs",
            now,
        )
        .expect_err("XXE DOCTYPE must fail");
        assert_eq!(err3.code(), "saml_xxe_rejected");

        // 5. XSW duplicate ID attack -> rejected
        let xsw = xml.replace(
            "</samlp:Response>",
            "<saml:Assertion ID=\"_assert_1\"><saml:Subject><saml:NameID>evil@acme.example</saml:NameID></saml:Subject></saml:Assertion></samlp:Response>",
        );
        let err4 = verify_saml_response_xml(
            &xsw,
            &cert_pem,
            "https://idp.acme.example",
            "https://chat.acme.example/v1/auth/sso/acme/saml/metadata.xml",
            "https://chat.acme.example/v1/auth/sso/acme/saml/acs",
            now,
        )
        .expect_err("XSW duplicate ID must fail");
        assert_eq!(err4.code(), "saml_xsw_duplicate_id");
    }

    fn sign_custom_assertion_response(
        pkcs8_bytes: &[u8],
        assertion_id: &str,
        unsigned_assertion: &str,
        outer_in_response_to: Option<&str>,
    ) -> String {
        let rng = SystemRandom::new();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8_bytes, &rng)
            .expect("valid P-256 PKCS8 key");
        let parsed_assertion = parse_xml_strict(unsigned_assertion).expect("valid assertion xml");
        let c14n_assertion =
            canonicalize_xml_element(&parsed_assertion, &BTreeMap::new(), &BTreeMap::new())
                .expect("valid c14n assertion");
        let digest_b64 = B64_STD.encode(Sha256::digest(c14n_assertion.as_bytes()));
        let signed_info_xml = format!(
            "<ds:SignedInfo xmlns:ds=\"http://www.w3.org/2000/09/xmldsig#\">\
             <ds:CanonicalizationMethod Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#\"/>\
             <ds:SignatureMethod Algorithm=\"http://www.w3.org/2001/04/xmldsig-more#ecdsa-sha256\"/>\
             <ds:Reference URI=\"#{aid}\">\
               <ds:Transforms>\
                 <ds:Transform Algorithm=\"http://www.w3.org/2000/09/xmldsig#enveloped-signature\"/>\
                 <ds:Transform Algorithm=\"http://www.w3.org/2001/10/xml-exc-c14n#\"/>\
               </ds:Transforms>\
               <ds:DigestMethod Algorithm=\"http://www.w3.org/2001/04/xmlenc#sha256\"/>\
               <ds:DigestValue>{digest_b64}</ds:DigestValue>\
             </ds:Reference>\
             </ds:SignedInfo>",
            aid = xml_escape(assertion_id),
        );
        let parsed_si = parse_xml_strict(&signed_info_xml).expect("valid signed info xml");
        let c14n_si = canonicalize_xml_element(&parsed_si, &BTreeMap::new(), &BTreeMap::new())
            .expect("valid c14n signed info");
        let sig = kp.sign(&rng, c14n_si.as_bytes()).expect("ecdsa sign");
        let sig_b64 = B64_STD.encode(sig.as_ref());
        let signature_xml = format!(
            "<ds:Signature xmlns:ds=\"http://www.w3.org/2000/09/xmldsig#\">{signed_info_xml}<ds:SignatureValue>{sig_b64}</ds:SignatureValue></ds:Signature>"
        );
        let signed_assertion = unsigned_assertion.replacen(
            "</saml:Issuer>",
            &format!("</saml:Issuer>{signature_xml}"),
            1,
        );
        let irt_attr = outer_in_response_to
            .map(|v| format!(" InResponseTo=\"{}\"", xml_escape(v)))
            .unwrap_or_default();
        format!(
            "<samlp:Response xmlns:samlp=\"urn:oasis:names:tc:SAML:2.0:protocol\" xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" ID=\"_resp_custom\" Version=\"2.0\" IssueInstant=\"2026-01-01T00:00:00Z\"{irt_attr}>\
             <saml:Issuer>https://idp.acme.example</saml:Issuer>\
             <samlp:Status><samlp:StatusCode Value=\"urn:oasis:names:tc:SAML:2.0:status:Success\"/></samlp:Status>\
             {signed_assertion}\
             </samlp:Response>"
        )
    }

    #[test]
    fn saml_rejects_missing_conditions_audience_subject_confirmation_and_unsigned_in_response_to() {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let cert_pem = build_test_ec_p256_x509_pem(kp.public_key().as_ref());
        let now = Utc::now();
        let ii = now.format("%Y-%m-%dT%H:%M:%SZ").to_string();
        let noa = (now + Duration::minutes(10))
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string();
        let idp = "https://idp.acme.example";
        let sp = "https://chat.acme.example/v1/auth/sso/acme/saml/metadata.xml";
        let acs = "https://chat.acme.example/v1/auth/sso/acme/saml/acs";

        // 1. Omitting <Conditions> -> 401 saml_conditions_missing
        let no_conds = format!(
            "<saml:Assertion xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" ID=\"_a_nocond\" Version=\"2.0\" IssueInstant=\"{ii}\">\
             <saml:Issuer>{idp}</saml:Issuer>\
             <saml:Subject><saml:NameID>ceo@acme.example</saml:NameID>\
               <saml:SubjectConfirmation Method=\"urn:oasis:names:tc:SAML:2.0:cm:bearer\">\
                 <saml:SubjectConfirmationData InResponseTo=\"_oar_req_1\" NotOnOrAfter=\"{noa}\" Recipient=\"{acs}\"/>\
               </saml:SubjectConfirmation>\
             </saml:Subject></saml:Assertion>"
        );
        let xml_no_conds = sign_custom_assertion_response(
            pkcs8.as_ref(),
            "_a_nocond",
            &no_conds,
            Some("_oar_req_1"),
        );
        assert_eq!(
            verify_saml_response_xml(&xml_no_conds, &cert_pem, idp, sp, acs, now)
                .unwrap_err()
                .code(),
            "saml_conditions_missing"
        );

        // 2. Omitting NotOnOrAfter -> 401 saml_not_on_or_after_missing
        let no_noa = format!(
            "<saml:Assertion xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" ID=\"_a_nonoa\" Version=\"2.0\" IssueInstant=\"{ii}\">\
             <saml:Issuer>{idp}</saml:Issuer>\
             <saml:Subject><saml:NameID>ceo@acme.example</saml:NameID>\
               <saml:SubjectConfirmation Method=\"urn:oasis:names:tc:SAML:2.0:cm:bearer\">\
                 <saml:SubjectConfirmationData InResponseTo=\"_oar_req_1\" Recipient=\"{acs}\"/>\
               </saml:SubjectConfirmation>\
             </saml:Subject>\
             <saml:Conditions><saml:AudienceRestriction><saml:Audience>{sp}</saml:Audience></saml:AudienceRestriction></saml:Conditions>\
             </saml:Assertion>"
        );
        let xml_no_noa =
            sign_custom_assertion_response(pkcs8.as_ref(), "_a_nonoa", &no_noa, Some("_oar_req_1"));
        assert_eq!(
            verify_saml_response_xml(&xml_no_noa, &cert_pem, idp, sp, acs, now)
                .unwrap_err()
                .code(),
            "saml_not_on_or_after_missing"
        );

        // 3. Omitting <Audience> -> 401 saml_audience_missing
        let no_aud = format!(
            "<saml:Assertion xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" ID=\"_a_noaud\" Version=\"2.0\" IssueInstant=\"{ii}\">\
             <saml:Issuer>{idp}</saml:Issuer>\
             <saml:Subject><saml:NameID>ceo@acme.example</saml:NameID>\
               <saml:SubjectConfirmation Method=\"urn:oasis:names:tc:SAML:2.0:cm:bearer\">\
                 <saml:SubjectConfirmationData InResponseTo=\"_oar_req_1\" NotOnOrAfter=\"{noa}\" Recipient=\"{acs}\"/>\
               </saml:SubjectConfirmation>\
             </saml:Subject>\
             <saml:Conditions NotOnOrAfter=\"{noa}\"></saml:Conditions>\
             </saml:Assertion>"
        );
        let xml_no_aud =
            sign_custom_assertion_response(pkcs8.as_ref(), "_a_noaud", &no_aud, Some("_oar_req_1"));
        assert_eq!(
            verify_saml_response_xml(&xml_no_aud, &cert_pem, idp, sp, acs, now)
                .unwrap_err()
                .code(),
            "saml_audience_missing"
        );

        // 4. Omitting <SubjectConfirmationData> -> 401 saml_subject_confirmation_missing
        let no_scd = format!(
            "<saml:Assertion xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" ID=\"_a_noscd\" Version=\"2.0\" IssueInstant=\"{ii}\">\
             <saml:Issuer>{idp}</saml:Issuer>\
             <saml:Subject><saml:NameID>ceo@acme.example</saml:NameID></saml:Subject>\
             <saml:Conditions NotOnOrAfter=\"{noa}\"><saml:AudienceRestriction><saml:Audience>{sp}</saml:Audience></saml:AudienceRestriction></saml:Conditions>\
             </saml:Assertion>"
        );
        let xml_no_scd =
            sign_custom_assertion_response(pkcs8.as_ref(), "_a_noscd", &no_scd, Some("_oar_req_1"));
        assert_eq!(
            verify_saml_response_xml(&xml_no_scd, &cert_pem, idp, sp, acs, now)
                .unwrap_err()
                .code(),
            "saml_subject_confirmation_missing"
        );

        // 5. Signed Assertion omits SubjectConfirmationData/@InResponseTo, while attacker puts
        //    InResponseTo on the unsigned outer <Response> -> MUST reject (401 saml_in_response_to_missing)!
        let unsigned_irt = format!(
            "<saml:Assertion xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" ID=\"_a_noirt\" Version=\"2.0\" IssueInstant=\"{ii}\">\
             <saml:Issuer>{idp}</saml:Issuer>\
             <saml:Subject><saml:NameID>ceo@acme.example</saml:NameID>\
               <saml:SubjectConfirmation Method=\"urn:oasis:names:tc:SAML:2.0:cm:bearer\">\
                 <saml:SubjectConfirmationData NotOnOrAfter=\"{noa}\" Recipient=\"{acs}\"/>\
               </saml:SubjectConfirmation>\
             </saml:Subject>\
             <saml:Conditions NotOnOrAfter=\"{noa}\"><saml:AudienceRestriction><saml:Audience>{sp}</saml:Audience></saml:AudienceRestriction></saml:Conditions>\
             </saml:Assertion>"
        );
        let xml_unsigned_irt = sign_custom_assertion_response(
            pkcs8.as_ref(),
            "_a_noirt",
            &unsigned_irt,
            Some("_oar_req_forged_outer"),
        );
        assert_eq!(
            verify_saml_response_xml(&xml_unsigned_irt, &cert_pem, idp, sp, acs, now)
                .unwrap_err()
                .code(),
            "saml_in_response_to_missing"
        );

        // 6. SSRF check on validate_sso_url rejects cloud metadata & RFC1918 private ranges even when allow_loopback=true
        for ssrf_url in [
            "https://169.254.169.254/latest/meta-data/",
            "https://10.0.0.5/oauth/token",
            "https://172.16.0.10/saml",
            "https://192.168.1.20/jwks.json",
            "https://metadata.google.internal/computeMetadata/v1/",
        ] {
            assert_eq!(
                validate_sso_url(ssrf_url, "oidc_token_url", true)
                    .unwrap_err()
                    .code(),
                "invalid_sso_url",
                "SSRF URL {ssrf_url} must be rejected"
            );
        }
    }

    #[test]
    fn saml_rejects_duplicate_and_prefixed_shadow_attributes_p0_1() {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let cert_pem = build_test_ec_p256_x509_pem(kp.public_key().as_ref());
        let issued_at = Utc::now() - Duration::hours(2);
        let idp = "https://idp.acme.example";
        let sp = "https://chat.acme.example/v1/auth/sso/acme/saml/metadata.xml";
        let acs = "https://chat.acme.example/v1/auth/sso/acme/saml/acs";

        // Sign an already-expired assertion (issued 2h ago, expired 1h50m ago)
        let expired_xml = sign_test_saml_response_ec_p256(
            pkcs8.as_ref(),
            "_assert_expired",
            idp,
            sp,
            acs,
            "_oar_req_old",
            "ceo@acme.example",
            "Acme CEO",
            issued_at,
        );
        // Verify it fails as expired at Utc::now()
        assert_eq!(
            verify_saml_response_xml(&expired_xml, &cert_pem, idp, sp, acs, Utc::now())
                .unwrap_err()
                .code(),
            "saml_assertion_expired"
        );

        // Attack 1 (P0-1): Prepend duplicate NotOnOrAfter="2099-01-01T00:00:00Z" before signed NotOnOrAfter
        let dup_attack = expired_xml.replacen(
            "<saml:Conditions ",
            "<saml:Conditions NotOnOrAfter=\"2099-01-01T00:00:00Z\" ",
            1,
        );
        assert_eq!(
            verify_saml_response_xml(&dup_attack, &cert_pem, idp, sp, acs, Utc::now())
                .unwrap_err()
                .code(),
            "saml_xml_invalid",
            "duplicate attribute must be hard-rejected during XML parsing"
        );

        // Attack 2 (P0-1): Namespace-aliased duplicate attributes
        let ns_dup = "<root xmlns:a=\"urn:dup\" xmlns:b=\"urn:dup\" a:x=\"1\" b:x=\"2\"/>";
        assert_eq!(
            parse_xml_strict(ns_dup).unwrap_err().code(),
            "saml_xml_invalid"
        );

        // Attack 3 (P0-1): Prefixed attribute must never shadow unprefixed lookup
        let prefixed = parse_xml_strict(
            "<saml:Conditions xmlns:saml=\"urn:oasis:names:tc:SAML:2.0:assertion\" xmlns:x=\"urn:evil\" x:NotOnOrAfter=\"2099-01-01T00:00:00Z\" NotOnOrAfter=\"2020-01-01T00:00:00Z\"/>",
        )
        .unwrap();
        assert_eq!(prefixed.attr("NotOnOrAfter"), Some("2020-01-01T00:00:00Z"));
    }

    #[test]
    fn xml_unescape_decodes_numeric_entities_and_handoff_accepts_native() {
        assert_eq!(xml_unescape("a&#13;&#xA;b&#65;&#x42;"), "a\r\nbAB");
        assert_eq!(xml_unescape("safe &amp; &lt;tag&gt;"), "safe & <tag>");

        // P0-1: client_kind=native must be accepted with and without challenge
        let (ch1, ck1) = normalize_handoff_params(None, Some("native")).unwrap();
        assert_eq!(ck1, "native");
        assert_eq!(ch1, None);
        let ch = "A".repeat(43);
        let (ch2, ck2) = normalize_handoff_params(Some(&ch), Some("native")).unwrap();
        assert_eq!(ck2, "native");
        assert_eq!(ch2, Some(ch.as_str()));
    }

    #[test]
    fn saml_c14n_orders_unprefixed_attrs_before_prefixed_and_checks_status_and_destination() {
        // W3C Exclusive C14N: unprefixed attributes sorted by local name come before prefixed
        // attributes sorted by (namespace_uri, local_name).
        let elem = parse_xml_strict(
            "<root xmlns:b=\"urn:b\" xmlns:a=\"urn:a\" b:z=\"1\" a:a=\"2\" y=\"3\" x=\"4\"/>",
        )
        .unwrap();
        let out = canonicalize_xml_element(&elem, &BTreeMap::new(), &BTreeMap::new()).unwrap();
        assert_eq!(
            out,
            "<root xmlns:a=\"urn:a\" xmlns:b=\"urn:b\" x=\"4\" y=\"3\" a:a=\"2\" b:z=\"1\"></root>"
        );

        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let cert_pem = build_test_ec_p256_x509_pem(kp.public_key().as_ref());
        let idp = "https://idp.acme.example";
        let sp = "https://chat.acme.example/v1/auth/sso/acme/saml/metadata.xml";
        let acs = "https://chat.acme.example/v1/auth/sso/acme/saml/acs";
        let valid_xml = sign_test_saml_response_ec_p256(
            pkcs8.as_ref(),
            "_assert_dest_check",
            idp,
            sp,
            acs,
            "_oar_req_1",
            "alice@acme.example",
            "Alice",
            Utc::now(),
        );
        // Mismatched Destination on <Response> must be rejected
        let wrong_dest = if valid_xml.contains(&format!("Destination=\"{acs}\"")) {
            valid_xml.replacen(
                &format!("Destination=\"{acs}\""),
                "Destination=\"https://evil.example/acs\"",
                1,
            )
        } else {
            valid_xml.replacen(
                "<samlp:Response ",
                "<samlp:Response Destination=\"https://evil.example/acs\" ",
                1,
            )
        };
        assert_eq!(
            verify_saml_response_xml(&wrong_dest, &cert_pem, idp, sp, acs, Utc::now())
                .unwrap_err()
                .code(),
            "saml_destination_mismatch"
        );
        // Non-Success StatusCode must be rejected
        let failed_status = valid_xml.replacen(
            "urn:oasis:names:tc:SAML:2.0:status:Success",
            "urn:oasis:names:tc:SAML:2.0:status:AuthnFailed",
            1,
        );
        assert_eq!(
            verify_saml_response_xml(&failed_status, &cert_pem, idp, sp, acs, Utc::now())
                .unwrap_err()
                .code(),
            "saml_status_not_success"
        );
    }

    #[test]
    fn parse_xml_strict_normalizes_crlf_preserving_numeric_char_refs() {
        // XML 1.0 §2.11: raw CRLF / CR line endings normalize to LF, while &#13; / &#xD; remain CR.
        let xml = "<root>\r\n<line>a\r\nb\rc</line><ent>x&#13;&#xD;y</ent>\r\n</root>";
        let root = parse_xml_strict(xml).expect("CRLF XML should parse");
        assert_eq!(
            root.child_by_local("line").unwrap().text_content(),
            "a\nb\nc"
        );
        assert_eq!(root.child_by_local("ent").unwrap().text_content(), "x\r\ry");
    }

    #[test]
    fn normalize_handoff_params_requires_challenge_for_browser_mobile_and_manual() {
        // Interactive web/mobile/manual flows without PKCE challenge must be rejected up front.
        for kind in ["web", "mobile", "manual"] {
            let err = normalize_handoff_params(None, Some(kind)).unwrap_err();
            assert_eq!(
                err.code(),
                "sso_handoff_challenge_required",
                "client_kind={kind} without handoff_challenge must fail"
            );
        }
        // API-mode callbacks without challenge remain supported for programmatic clients/tests.
        assert_eq!(normalize_handoff_params(None, None).unwrap(), (None, "api"));
        assert_eq!(
            normalize_handoff_params(None, Some("api")).unwrap(),
            (None, "api")
        );
        // Valid 43-char S256 challenge succeeds for web, mobile, native, manual.
        let ch = "B".repeat(43);
        for kind in ["web", "mobile", "native", "manual"] {
            assert_eq!(
                normalize_handoff_params(Some(&ch), Some(kind)).unwrap(),
                (Some(ch.as_str()), kind)
            );
        }
    }

    #[test]
    fn compute_sso_attempt_ip_cap_bounds_unknown_and_known_ips() {
        assert_eq!(
            compute_sso_attempt_ip_cap("unknown", 4096, None),
            MAX_PENDING_SSO_ATTEMPTS_UNKNOWN_IP
        );
        assert_eq!(
            compute_sso_attempt_ip_cap("203.0.113.10", 4096, None),
            DEFAULT_MAX_PENDING_SSO_ATTEMPTS_PER_IP
        );
        assert_eq!(compute_sso_attempt_ip_cap("203.0.113.10", 64, None), 4);
        assert_eq!(
            compute_sso_attempt_ip_cap("203.0.113.10", 4096, Some(1000)),
            256
        );
        assert_eq!(compute_sso_attempt_ip_cap("203.0.113.10", 4096, Some(1)), 4);
    }

    #[test]
    fn saml_xml_parser_caps_xmlns_declarations_and_canonicalizes_linearly() {
        // Exceeding MAX_SAML_XML_NS_DECLS (64) must fail closed.
        let mut excess_ns = String::from("<root");
        for i in 0..65 {
            excess_ns.push_str(&format!(" xmlns:p{i}=\"urn:ns:{i}\""));
        }
        excess_ns.push_str("/>");
        let err = parse_xml_strict(&excess_ns).unwrap_err();
        assert_eq!(err.code(), "saml_xml_invalid");

        // 50 xmlns declarations on root with 500 children must parse and C14N linearly without cloning DoS.
        let mut xml = String::from("<root");
        for i in 0..50 {
            xml.push_str(&format!(" xmlns:p{i}=\"urn:example:ns:{i}\""));
        }
        xml.push('>');
        for _ in 0..500 {
            xml.push_str("<p0:item p1:attr=\"v\"/>");
        }
        xml.push_str("</root>");
        let root = parse_xml_strict(&xml).expect("valid bounded xmlns XML should parse");
        assert_eq!(root.children.len(), 500);
        let c14n = canonicalize_xml_element(&root, &BTreeMap::new(), &BTreeMap::new()).unwrap();
        assert!(c14n.contains("xmlns:p0=\"urn:example:ns:0\""));
        assert!(c14n.contains("xmlns:p1=\"urn:example:ns:1\""));
        assert!(!c14n.contains("xmlns:p49="));
    }

    #[test]
    fn saml_rejects_oversized_xmlns_uri_and_caps_c14n_output_f3efd60adf() {
        // 1. Oversized single `xmlns` URI (> 512 bytes) is rejected at parse time before c14n.
        let huge_uri = "u".repeat(4096);
        let huge_ns_xml = format!("<root xmlns:p0=\"{huge_uri}\"><p0:a/></root>");
        assert_eq!(
            parse_xml_strict(&huge_ns_xml).unwrap_err().code(),
            "saml_xml_invalid"
        );

        // 2. Sibling exc-c14n amplification using max-allowed 512-byte distinct URIs across 60
        //    prefixes visibly utilized on sibling elements (so `rendered_ns` is reset between
        //    siblings) would expand past 1 MiB without output cap -> hard-capped at 512 KiB.
        let pad = "a".repeat(495);
        let mut amp_xml = String::from("<root");
        let mut sibling_attrs = String::new();
        for i in 0..60 {
            amp_xml.push_str(&format!(" xmlns:p{i}=\"urn:{i:02}:{pad}\""));
            sibling_attrs.push_str(&format!(" p{i}:k=\"1\""));
        }
        amp_xml.push('>');
        for _ in 0..25 {
            amp_xml.push_str(&format!("<child{sibling_attrs}/>"));
        }
        amp_xml.push_str("</root>");
        let root = parse_xml_strict(&amp_xml).expect("within parse limits");
        let err = canonicalize_xml_element(&root, &BTreeMap::new(), &BTreeMap::new()).unwrap_err();
        assert_eq!(err.code(), "saml_xml_invalid");

        // 3. InclusiveNamespaces with > 64 prefixes OR an oversized single token (> 256 bytes)
        //    is rejected before canonicalization (F-f3efd60adf ~558 MiB churn PoC).
        let many_pfx = (0..65)
            .map(|i| format!("p{i}"))
            .collect::<Vec<_>>()
            .join(" ");
        let inc_elem = parse_xml_strict(&format!(
            "<CanonicalizationMethod><InclusiveNamespaces PrefixList=\"{many_pfx}\"/></CanonicalizationMethod>"
        ))
        .unwrap();
        assert_eq!(
            extract_inclusive_prefixes(&inc_elem).unwrap_err().code(),
            "saml_xml_invalid"
        );

        let giant_tok = "p".repeat(16_384);
        let giant_inc = parse_xml_strict(&format!(
            "<CanonicalizationMethod><InclusiveNamespaces PrefixList=\"{giant_tok}\"/></CanonicalizationMethod>"
        ))
        .unwrap();
        assert_eq!(
            extract_inclusive_prefixes(&giant_inc).unwrap_err().code(),
            "saml_xml_invalid"
        );

        // 4. <SignedInfo> containing > 128 child elements is rejected prior to canonicalization.
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let cert_pem = build_test_ec_p256_x509_pem(kp.public_key().as_ref());
        let mut bloated_si = String::from(
            "<samlp:Response xmlns:samlp=\"urn:oasis:names:tc:SAML:2.0:protocol\">\
             <samlp:Status><samlp:StatusCode Value=\"urn:oasis:names:tc:SAML:2.0:status:Success\"/></samlp:Status>\
             <ds:Signature xmlns:ds=\"http://www.w3.org/2000/09/xmldsig#\"><ds:SignedInfo>",
        );
        for _ in 0..200 {
            bloated_si.push_str("<x/>");
        }
        bloated_si.push_str("</ds:SignedInfo></ds:Signature></samlp:Response>");
        assert_eq!(
            verify_saml_response_xml(
                &bloated_si,
                &cert_pem,
                "https://idp.acme.example",
                "https://sp.acme.example",
                "https://sp.acme.example/acs",
                Utc::now(),
            )
            .unwrap_err()
            .code(),
            "saml_xml_invalid"
        );
    }

    #[test]
    fn parse_x509_spki_from_pem_accepts_multiline_single_line_and_space_collapsed_pem() {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        let multiline_pem = build_test_ec_p256_x509_pem(kp.public_key().as_ref());
        let expected = parse_x509_spki_from_pem(&multiline_pem).expect("multiline PEM parses");

        // Single-line PEM with newlines stripped (e.g., pasted from single-line input)
        let single_line_pem: String = multiline_pem.lines().collect();
        let parsed_single =
            parse_x509_spki_from_pem(&single_line_pem).expect("single-line PEM parses");
        assert!(matches!(
            (&expected, &parsed_single),
            (
                X509PublicKey::EcP256Uncompressed(a),
                X509PublicKey::EcP256Uncompressed(b)
            ) if a == b
        ));

        // Space-collapsed PEM (newlines replaced with spaces)
        let space_collapsed_pem = multiline_pem.lines().collect::<Vec<_>>().join(" ");
        let parsed_spaces =
            parse_x509_spki_from_pem(&space_collapsed_pem).expect("space-collapsed PEM parses");
        assert!(matches!(
            (&expected, &parsed_spaces),
            (
                X509PublicKey::EcP256Uncompressed(a),
                X509PublicKey::EcP256Uncompressed(b)
            ) if a == b
        ));

        // Empty / header-only PEM must fail cleanly
        assert!(
            parse_x509_spki_from_pem("-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----")
                .is_err()
        );
    }

    #[test]
    fn oidc_jwks_filters_key_use_and_alg_and_iterates_multiple_candidates() {
        let rng = SystemRandom::new();
        let pkcs8_wrong =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let kp_wrong =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8_wrong.as_ref(), &rng)
                .unwrap();
        let pkcs8_right =
            EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let kp_right =
            EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8_right.as_ref(), &rng)
                .unwrap();

        let ec_xy = |kp: &EcdsaKeyPair| -> (String, String) {
            let pub_bytes = kp.public_key().as_ref();
            assert_eq!(pub_bytes.len(), 65);
            assert_eq!(pub_bytes[0], 0x04);
            (
                URL_SAFE_NO_PAD.encode(&pub_bytes[1..33]),
                URL_SAFE_NO_PAD.encode(&pub_bytes[33..65]),
            )
        };
        let (wx, wy) = ec_xy(&kp_wrong);
        let (rx, ry) = ec_xy(&kp_right);

        let header = jsonwebtoken::Header {
            alg: Algorithm::ES256,
            kid: Some("shared-kid".into()),
            ..Default::default()
        };
        let claims_json = serde_json::json!({
            "iss": "https://idp.acme.example",
            "aud": "oarchat-client",
            "exp": (Utc::now() + Duration::minutes(10)).timestamp(),
            "nonce": "nonce-123",
            "email": "alice@acme.example",
            "email_verified": true
        });
        let enc_key = jsonwebtoken::EncodingKey::from_ec_der(pkcs8_right.as_ref());
        let id_token = jsonwebtoken::encode(&header, &claims_json, &enc_key).unwrap();

        // JWKS places an encryption key (`use: "enc"`), a mismatched-alg key, and a wrong signing
        // key with the SAME `kid` before the actual signing key.
        let jwks = JwksDocument {
            keys: vec![
                JwkKey {
                    kty: "EC".into(),
                    kid: Some("shared-kid".into()),
                    key_use: Some("enc".into()),
                    alg: Some("ES256".into()),
                    n: None,
                    e: None,
                    x: Some(rx.clone()),
                    y: Some(ry.clone()),
                    crv: Some("P-256".into()),
                },
                JwkKey {
                    kty: "EC".into(),
                    kid: Some("shared-kid".into()),
                    key_use: Some("sig".into()),
                    alg: Some("ES384".into()),
                    n: None,
                    e: None,
                    x: Some(rx.clone()),
                    y: Some(ry.clone()),
                    crv: Some("P-256".into()),
                },
                JwkKey {
                    kty: "EC".into(),
                    kid: Some("shared-kid".into()),
                    key_use: Some("sig".into()),
                    alg: Some("ES256".into()),
                    n: None,
                    e: None,
                    x: Some(wx),
                    y: Some(wy),
                    crv: Some("P-256".into()),
                },
                JwkKey {
                    kty: "EC".into(),
                    kid: Some("shared-kid".into()),
                    key_use: Some("sig".into()),
                    alg: Some("ES256".into()),
                    n: None,
                    e: None,
                    x: Some(rx.clone()),
                    y: Some(ry.clone()),
                    crv: Some("P-256".into()),
                },
            ],
        };

        let verified = verify_oidc_id_token_with_jwks(
            &id_token,
            &header,
            &jwks,
            "https://idp.acme.example",
            "oarchat-client",
        )
        .expect("should skip enc/wrong-alg/wrong-sig keys and verify against matching sig key");
        assert_eq!(verified.email.as_deref(), Some("alice@acme.example"));

        // Encryption-only JWK MUST be rejected even if its raw key matches.
        let enc_only_jwks = JwksDocument {
            keys: vec![JwkKey {
                kty: "EC".into(),
                kid: Some("shared-kid".into()),
                key_use: Some("enc".into()),
                alg: Some("ES256".into()),
                n: None,
                e: None,
                x: Some(rx),
                y: Some(ry),
                crv: Some("P-256".into()),
            }],
        };
        assert_eq!(
            verify_oidc_id_token_with_jwks(
                &id_token,
                &header,
                &enc_only_jwks,
                "https://idp.acme.example",
                "oarchat-client",
            )
            .unwrap_err()
            .code(),
            "oidc_jwk_not_found"
        );
    }

    #[test]
    fn dns_verification_policy_protects_primary_self_hosted_and_preserves_dev_ci() {
        let primary_ws = Uuid::new_v4();
        let secondary_ws = Uuid::new_v4();

        // 1. Local dev / CI (`!deployed && !billing_enabled`): all workspaces exempt.
        let dev_pol = DnsVerificationPolicy::evaluate(false, false, false, Some(primary_ws));
        assert_eq!(dev_pol, DnsVerificationPolicy::ExemptAll);
        assert!(!dev_pol.requires_dns_for_workspace(primary_ws));
        assert!(!dev_pol.requires_dns_for_workspace(secondary_ws));

        // 2. Deployed self-hosted (unrestricted or commercial `.oar-license`):
        //    ONLY primary workspace is exempt; secondary workspaces MUST verify DNS TXT.
        let sh_pol = DnsVerificationPolicy::evaluate(true, false, true, Some(primary_ws));
        assert_eq!(
            sh_pol,
            DnsVerificationPolicy::ExemptPrimaryOnly(Some(primary_ws))
        );
        assert!(!sh_pol.requires_dns_for_workspace(primary_ws));
        assert!(sh_pol.requires_dns_for_workspace(secondary_ws));

        // 3. Deployed self-hosted Community (not entitled): all workspaces require DNS.
        let comm_pol = DnsVerificationPolicy::evaluate(true, false, false, Some(primary_ws));
        assert_eq!(comm_pol, DnsVerificationPolicy::RequireAll);
        assert!(comm_pol.requires_dns_for_workspace(primary_ws));
        assert!(comm_pol.requires_dns_for_workspace(secondary_ws));

        // 4. Multi-tenant Cloud (`billing_enabled = true`): all workspaces require DNS,
        //    even in non-deployed dev mode.
        let cloud_pol = DnsVerificationPolicy::evaluate(false, true, true, Some(primary_ws));
        assert_eq!(cloud_pol, DnsVerificationPolicy::RequireAll);
        assert!(cloud_pol.requires_dns_for_workspace(primary_ws));
        assert!(cloud_pol.requires_dns_for_workspace(secondary_ws));
    }
}
