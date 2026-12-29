//! OarChat Open-Core Ed25519 Offline License Engine (`.oar-license`).
//!
//! Zero network I/O, zero mandatory phone-home:
//! - Format: `OARLIC1.<base64url_nopad(payload_json)>.<base64url_nopad(ed25519_sig_64b)>`
//! - Signature domain separation: Ed25519 sign/verify over `b"OARLIC1." || payload_b64`
//! - Lifecycle state machine:
//!   `Valid` (`now <= expires_at`) -> `GracePeriod` (`expires_at < now <= expires_at + grace_days`)
//!   -> `ExpiredFallbackCommunity` (smooth fallback to AGPLv3 Community; NEVER locks or deletes data).

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

pub const LICENSE_PREFIX: &str = "OARLIC1";
pub const DEFAULT_GRACE_DAYS: u32 = 14;
pub const COMMUNITY_PUSH_RELAY_MONTHLY_LIMIT: u64 = 1_500;
pub const COMMERCIAL_PUSH_RELAY_MONTHLY_LIMIT: u64 = 500_000;

/// Default official Ed25519 verifying public key (32 bytes, base64url no-pad) baked into
/// open-source binaries for zero-config air-gapped verification. Operators running private
/// signing setups or integration tests may override via `OARCHAT_LICENSE_PUBLIC_KEY`.
pub const DEFAULT_OFFICIAL_PUBLIC_KEY_B64: &str = "X3J1-P0t8o6pQ2Y7kH9N5mB4xV1wL8zR3cT6vA0dE2s";

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum LicenseError {
    #[error("license format invalid: {0}")]
    InvalidFormat(String),
    #[error("license signature verification failed")]
    InvalidSignature,
    #[error("license payload JSON invalid: {0}")]
    InvalidPayload(String),
    #[error("license tier `{0}` is not valid for a commercial .oar-license")]
    InvalidCommercialTier(String),
    #[error("license instance_id `{licensed}` does not match this server instance `{actual}`")]
    InstanceMismatch { licensed: String, actual: String },
    #[error("signing key error: {0}")]
    SigningKey(String),
    #[error("verifying public key error: {0}")]
    PublicKey(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LicenseTier {
    Community,
    PushRelayAddon,
    SelfHostedPro,
    SelfHostedBusiness,
}

impl LicenseTier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Community => "community",
            Self::PushRelayAddon => "push_relay_addon",
            Self::SelfHostedPro => "self_hosted_pro",
            Self::SelfHostedBusiness => "self_hosted_business",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "community" | "agpl" | "free" => Some(Self::Community),
            "push_relay_addon" | "push_relay" | "push_relay_pack" => Some(Self::PushRelayAddon),
            "self_hosted_pro" | "pro" => Some(Self::SelfHostedPro),
            "self_hosted_business" | "business" | "biz" => Some(Self::SelfHostedBusiness),
            _ => None,
        }
    }

    pub fn is_commercial(self) -> bool {
        matches!(
            self,
            Self::PushRelayAddon | Self::SelfHostedPro | Self::SelfHostedBusiness
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LicenseStatus {
    Community,
    Valid,
    GracePeriod,
    ExpiredFallbackCommunity,
}

impl LicenseStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Community => "community",
            Self::Valid => "valid",
            Self::GracePeriod => "grace_period",
            Self::ExpiredFallbackCommunity => "expired_fallback_community",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicensePayload {
    pub jti: Uuid,
    pub tier: LicenseTier,
    #[serde(default = "default_wildcard_instance")]
    pub instance_id: String,
    #[serde(default)]
    pub customer_name: String,
    #[serde(default)]
    pub customer_email: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    #[serde(default = "default_grace_days")]
    pub grace_days: u32,
    #[serde(default)]
    pub air_gapped: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_id: Option<String>,
}

fn default_wildcard_instance() -> String {
    "*".to_string()
}

const fn default_grace_days() -> u32 {
    DEFAULT_GRACE_DAYS
}

/// Capabilities unlocked by the currently effective Open-Core license tier.
/// Notice: Core messaging, channels, search, webhooks, `/meet`, full export, VAPID Web Push,
/// and Android UnifiedPush are ALWAYS enabled across all tiers (including Community).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LicenseCapabilities {
    pub push_relay_monthly_limit: u64,
    pub magic_link_single_channel: bool,
    pub magic_link_multi_channel: bool,
    pub ee_integrations: bool,
    pub sso_scim: bool,
    pub offboarding_kill_switch: bool,
    pub siem_audit_export: bool,
    pub white_label_login: bool,
    pub air_gapped_offline: bool,
}

impl LicenseCapabilities {
    pub fn for_tier(tier: LicenseTier, air_gapped_flag: bool) -> Self {
        match tier {
            LicenseTier::Community => Self {
                push_relay_monthly_limit: COMMUNITY_PUSH_RELAY_MONTHLY_LIMIT,
                magic_link_single_channel: false,
                magic_link_multi_channel: false,
                ee_integrations: false,
                sso_scim: false,
                offboarding_kill_switch: false,
                siem_audit_export: false,
                white_label_login: false,
                air_gapped_offline: false,
            },
            LicenseTier::PushRelayAddon => Self {
                push_relay_monthly_limit: COMMERCIAL_PUSH_RELAY_MONTHLY_LIMIT,
                magic_link_single_channel: false,
                magic_link_multi_channel: false,
                ee_integrations: false,
                sso_scim: false,
                offboarding_kill_switch: false,
                siem_audit_export: false,
                white_label_login: false,
                air_gapped_offline: false,
            },
            LicenseTier::SelfHostedPro => Self {
                push_relay_monthly_limit: COMMERCIAL_PUSH_RELAY_MONTHLY_LIMIT,
                magic_link_single_channel: true,
                magic_link_multi_channel: false,
                ee_integrations: true,
                sso_scim: false,
                offboarding_kill_switch: false,
                siem_audit_export: false,
                white_label_login: false,
                air_gapped_offline: false,
            },
            LicenseTier::SelfHostedBusiness => Self {
                push_relay_monthly_limit: COMMERCIAL_PUSH_RELAY_MONTHLY_LIMIT,
                magic_link_single_channel: true,
                magic_link_multi_channel: true,
                ee_integrations: true,
                sso_scim: true,
                offboarding_kill_switch: true,
                siem_audit_export: true,
                white_label_login: true,
                air_gapped_offline: air_gapped_flag,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedLicense {
    pub payload: LicensePayload,
    pub status: LicenseStatus,
    pub effective_tier: LicenseTier,
    pub in_grace_period: bool,
    pub grace_ends_at: DateTime<Utc>,
    pub days_until_expiry: i64,
    pub capabilities: LicenseCapabilities,
}

/// Generates a fresh Ed25519 PKCS#8 keypair and returns `(pkcs8_b64url, raw_public_key_32b_b64url)`.
pub fn generate_keypair_b64() -> Result<(String, String), LicenseError> {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
        .map_err(|_| LicenseError::SigningKey("failed to generate Ed25519 keypair".into()))?;
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|e| LicenseError::SigningKey(format!("parse generated pkcs8 failed: {e}")))?;
    Ok((
        URL_SAFE_NO_PAD.encode(pkcs8.as_ref()),
        URL_SAFE_NO_PAD.encode(kp.public_key().as_ref()),
    ))
}

/// Parses an Ed25519 signing key from either base64url/base64 PKCS#8 bytes or a 32-byte raw seed.
pub fn parse_signing_key(raw: &str) -> Result<Ed25519KeyPair, LicenseError> {
    let bytes = decode_flexible_key_bytes(raw)
        .map_err(|e| LicenseError::SigningKey(format!("invalid key encoding: {e}")))?;
    if bytes.len() == 32 {
        Ed25519KeyPair::from_seed_unchecked(&bytes)
            .map_err(|e| LicenseError::SigningKey(format!("invalid 32-byte Ed25519 seed: {e}")))
    } else {
        Ed25519KeyPair::from_pkcs8_maybe_unchecked(&bytes)
            .map_err(|e| LicenseError::SigningKey(format!("invalid Ed25519 PKCS#8 key: {e}")))
    }
}

/// Derives the base64url-encoded 32-byte raw Ed25519 public key from a signing key string.
pub fn public_key_b64_from_signing_key(raw_signing_key: &str) -> Result<String, LicenseError> {
    let kp = parse_signing_key(raw_signing_key)?;
    Ok(URL_SAFE_NO_PAD.encode(kp.public_key().as_ref()))
}

/// Decodes a 32-byte raw Ed25519 public key from base64url or standard base64.
pub fn parse_public_key_bytes(raw: &str) -> Result<[u8; 32], LicenseError> {
    let bytes = decode_flexible_key_bytes(raw)
        .map_err(|e| LicenseError::PublicKey(format!("invalid public key encoding: {e}")))?;
    let arr: [u8; 32] = bytes.try_into().map_err(|v: Vec<u8>| {
        LicenseError::PublicKey(format!(
            "expected 32-byte Ed25519 public key, got {} bytes",
            v.len()
        ))
    })?;
    Ok(arr)
}

fn decode_flexible_key_bytes(raw: &str) -> Result<Vec<u8>, String> {
    let stripped: String = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("-----"))
        .collect();
    if stripped.is_empty() {
        return Err("empty key".into());
    }
    URL_SAFE_NO_PAD
        .decode(stripped.as_bytes())
        .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(stripped.as_bytes()))
        .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(stripped.as_bytes()))
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(stripped.as_bytes()))
        .map_err(|e| e.to_string())
}

/// Strips optional PEM/comment header lines and joins wrapped lines so pasted or file-stored
/// `.oar-license` blobs parse reliably.
pub fn normalize_license_blob(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("-----"))
        .collect::<Vec<_>>()
        .join("")
}

/// Signs a `LicensePayload` into a compact `OARLIC1.<payload_b64>.<sig_b64>` `.oar-license` token.
pub fn sign_license(
    payload: &LicensePayload,
    signing_key: &Ed25519KeyPair,
) -> Result<String, LicenseError> {
    if !payload.tier.is_commercial() {
        return Err(LicenseError::InvalidCommercialTier(
            payload.tier.as_str().to_string(),
        ));
    }
    let payload_json =
        serde_json::to_vec(payload).map_err(|e| LicenseError::InvalidPayload(e.to_string()))?;
    let payload_b64 = URL_SAFE_NO_PAD.encode(&payload_json);
    let signing_input = format!("{LICENSE_PREFIX}.{payload_b64}");
    let sig = signing_key.sign(signing_input.as_bytes());
    let sig_b64 = URL_SAFE_NO_PAD.encode(sig.as_ref());
    Ok(format!("{signing_input}.{sig_b64}"))
}

/// Verifies the Ed25519 signature of a raw `.oar-license` blob and decodes its
/// [`LicensePayload`] without checking `instance_id` binding or expiry.
///
/// Use [`verify_offline`] for all entitlement / authorization decisions. This helper exists
/// strictly for reading diagnostic metadata (e.g., checking whether an existing license already
/// binds to a legacy instance ID during startup migration).
pub fn verify_signature_and_decode_payload(
    raw_blob: &str,
    public_key_bytes: &[u8; 32],
) -> Result<LicensePayload, LicenseError> {
    let cleaned = normalize_license_blob(raw_blob);
    let mut parts = cleaned.split('.');
    let Some(prefix) = parts.next() else {
        return Err(LicenseError::InvalidFormat("empty license blob".into()));
    };
    let Some(payload_b64) = parts.next() else {
        return Err(LicenseError::InvalidFormat(
            "missing payload segment".into(),
        ));
    };
    let Some(sig_b64) = parts.next() else {
        return Err(LicenseError::InvalidFormat(
            "missing signature segment".into(),
        ));
    };
    if parts.next().is_some() {
        return Err(LicenseError::InvalidFormat(
            "unexpected extra dot segments".into(),
        ));
    }
    if prefix != LICENSE_PREFIX {
        return Err(LicenseError::InvalidFormat(format!(
            "unsupported prefix `{prefix}` (expected `{LICENSE_PREFIX}`)"
        )));
    }

    let sig_bytes = URL_SAFE_NO_PAD
        .decode(sig_b64.as_bytes())
        .map_err(|e| LicenseError::InvalidFormat(format!("invalid signature base64: {e}")))?;
    if sig_bytes.len() != 64 {
        return Err(LicenseError::InvalidSignature);
    }

    let signing_input = format!("{LICENSE_PREFIX}.{payload_b64}");
    let verifier = UnparsedPublicKey::new(&ED25519, public_key_bytes.as_slice());
    verifier
        .verify(signing_input.as_bytes(), &sig_bytes)
        .map_err(|_| LicenseError::InvalidSignature)?;

    let payload_bytes = URL_SAFE_NO_PAD
        .decode(payload_b64.as_bytes())
        .map_err(|e| LicenseError::InvalidFormat(format!("invalid payload base64: {e}")))?;
    let payload: LicensePayload = serde_json::from_slice(&payload_bytes)
        .map_err(|e| LicenseError::InvalidPayload(e.to_string()))?;

    if !payload.tier.is_commercial() {
        return Err(LicenseError::InvalidCommercialTier(
            payload.tier.as_str().to_string(),
        ));
    }

    Ok(payload)
}

/// Performs 100% local offline Ed25519 verification of a `.oar-license` blob.
///
/// - Verifies cryptographic signature & fail-closed `instance_id` match (non-wildcard licenses
///   require a matching non-empty `expected_instance_id`).
/// - Evaluates `Valid` -> `GracePeriod` (default 14 days) -> `ExpiredFallbackCommunity`.
/// - Never contacts any network service and never returns an error merely because a valid
///   license has expired (it returns `ExpiredFallbackCommunity` so data stays unlocked).
pub fn verify_offline(
    raw_blob: &str,
    public_key_bytes: &[u8; 32],
    expected_instance_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<VerifiedLicense, LicenseError> {
    let payload = verify_signature_and_decode_payload(raw_blob, public_key_bytes)?;

    let licensed_instance = payload.instance_id.trim();
    if !licensed_instance.is_empty() && licensed_instance != "*" {
        let actual = expected_instance_id
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match actual {
            Some(act) if licensed_instance.eq_ignore_ascii_case(act) => {}
            other => {
                return Err(LicenseError::InstanceMismatch {
                    licensed: licensed_instance.to_string(),
                    actual: other.unwrap_or_default().to_string(),
                });
            }
        }
    }

    let grace_days = i64::from(payload.grace_days);
    let grace_ends_at = payload.expires_at + Duration::days(grace_days);
    let (status, effective_tier, in_grace_period) = if now <= payload.expires_at {
        (LicenseStatus::Valid, payload.tier, false)
    } else if now <= grace_ends_at {
        (LicenseStatus::GracePeriod, payload.tier, true)
    } else {
        (
            LicenseStatus::ExpiredFallbackCommunity,
            LicenseTier::Community,
            false,
        )
    };

    let days_until_expiry = (payload.expires_at - now).num_days();
    let capabilities = LicenseCapabilities::for_tier(effective_tier, payload.air_gapped);

    Ok(VerifiedLicense {
        payload,
        status,
        effective_tier,
        in_grace_period,
        grace_ends_at,
        days_until_expiry,
        capabilities,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_payload(
        tier: LicenseTier,
        expires_at: DateTime<Utc>,
        grace_days: u32,
        instance_id: &str,
        air_gapped: bool,
    ) -> LicensePayload {
        LicensePayload {
            jti: Uuid::new_v4(),
            tier,
            instance_id: instance_id.into(),
            customer_name: "Acme Engineering".into(),
            customer_email: "ops@acme.dev".into(),
            issued_at: expires_at - Duration::days(365),
            expires_at,
            grace_days,
            air_gapped,
            order_id: Some("waffo-ord-001".into()),
        }
    }

    #[test]
    fn sign_and_verify_offline_valid_grace_and_smooth_community_fallback() {
        let (priv_b64, pub_b64) = generate_keypair_b64().unwrap();
        let kp = parse_signing_key(&priv_b64).unwrap();
        let pk = parse_public_key_bytes(&pub_b64).unwrap();
        assert_eq!(public_key_b64_from_signing_key(&priv_b64).unwrap(), pub_b64);

        let now = Utc::now();
        let expires = now + Duration::days(30);
        let payload = sample_payload(
            LicenseTier::SelfHostedBusiness,
            expires,
            14,
            "inst-berlin-01",
            true,
        );
        let blob = sign_license(&payload, &kp).unwrap();
        assert!(blob.starts_with("OARLIC1."));

        // 1. Valid active period
        let verified = verify_offline(&blob, &pk, Some("inst-berlin-01"), now).unwrap();
        assert_eq!(verified.status, LicenseStatus::Valid);
        assert_eq!(verified.effective_tier, LicenseTier::SelfHostedBusiness);
        assert!(!verified.in_grace_period);
        assert!(verified.capabilities.sso_scim);
        assert!(verified.capabilities.air_gapped_offline);
        assert_eq!(
            verified.capabilities.push_relay_monthly_limit,
            COMMERCIAL_PUSH_RELAY_MONTHLY_LIMIT
        );

        // 2. Inside 14-day grace period (Day 7 past expiry)
        let in_grace = verify_offline(
            &blob,
            &pk,
            Some("inst-berlin-01"),
            expires + Duration::days(7),
        )
        .unwrap();
        assert_eq!(in_grace.status, LicenseStatus::GracePeriod);
        assert_eq!(in_grace.effective_tier, LicenseTier::SelfHostedBusiness);
        assert!(in_grace.in_grace_period);
        assert!(in_grace.capabilities.sso_scim);

        // 3. Past 14-day grace period (Day 15 past expiry) -> smooth fallback to Community!
        let fallback = verify_offline(
            &blob,
            &pk,
            Some("inst-berlin-01"),
            expires + Duration::days(15),
        )
        .unwrap();
        assert_eq!(fallback.status, LicenseStatus::ExpiredFallbackCommunity);
        assert_eq!(fallback.effective_tier, LicenseTier::Community);
        assert!(!fallback.in_grace_period);
        assert!(!fallback.capabilities.sso_scim);
        assert_eq!(
            fallback.capabilities.push_relay_monthly_limit,
            COMMUNITY_PUSH_RELAY_MONTHLY_LIMIT
        );
    }

    #[test]
    fn tampered_payload_wrong_key_and_instance_mismatch_rejected() {
        let (priv_b64, pub_b64) = generate_keypair_b64().unwrap();
        let (_, other_pub_b64) = generate_keypair_b64().unwrap();
        let kp = parse_signing_key(&priv_b64).unwrap();
        let pk = parse_public_key_bytes(&pub_b64).unwrap();
        let other_pk = parse_public_key_bytes(&other_pub_b64).unwrap();

        let now = Utc::now();
        let payload = sample_payload(
            LicenseTier::SelfHostedPro,
            now + Duration::days(60),
            14,
            "inst-alpha",
            false,
        );
        let blob = sign_license(&payload, &kp).unwrap();

        // Wrong verifying key fails
        assert_eq!(
            verify_offline(&blob, &other_pk, Some("inst-alpha"), now).unwrap_err(),
            LicenseError::InvalidSignature
        );

        // Tampered payload fails signature check
        let mut parts: Vec<String> = blob.split('.').map(str::to_string).collect();
        let mut altered = payload.clone();
        altered.tier = LicenseTier::SelfHostedBusiness;
        parts[1] = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&altered).unwrap());
        let tampered = parts.join(".");
        assert_eq!(
            verify_offline(&tampered, &pk, Some("inst-alpha"), now).unwrap_err(),
            LicenseError::InvalidSignature
        );

        // Instance mismatch fails
        assert!(matches!(
            verify_offline(&blob, &pk, Some("inst-beta"), now),
            Err(LicenseError::InstanceMismatch { .. })
        ));
        // Missing or empty expected_instance_id MUST fail closed for non-wildcard licenses (S1-2)
        assert!(matches!(
            verify_offline(&blob, &pk, None, now),
            Err(LicenseError::InstanceMismatch { .. })
        ));
        assert!(matches!(
            verify_offline(&blob, &pk, Some("   "), now),
            Err(LicenseError::InstanceMismatch { .. })
        ));
        // Diagnostic payload decoder still reads the signed instance_id hint safely
        assert_eq!(
            verify_signature_and_decode_payload(&blob, &pk)
                .unwrap()
                .instance_id,
            "inst-alpha"
        );

        // Wrapped multi-line / commented file format verifies cleanly
        let wrapped = format!(
            "# OarChat Commercial License\n-----BEGIN OARCHAT LICENSE-----\n{}\n{}\n-----END OARCHAT LICENSE-----\n",
            &blob[..40],
            &blob[40..]
        );
        let ok = verify_offline(&wrapped, &pk, Some("inst-alpha"), now).unwrap();
        assert_eq!(ok.effective_tier, LicenseTier::SelfHostedPro);
        assert!(ok.capabilities.ee_integrations);
        assert!(!ok.capabilities.sso_scim);
    }

    #[test]
    fn default_official_public_key_decodes_to_32_bytes() {
        let pk = parse_public_key_bytes(DEFAULT_OFFICIAL_PUBLIC_KEY_B64).unwrap();
        assert_eq!(pk.len(), 32);
    }

    #[test]
    fn push_relay_addon_tier_unlocks_only_500k_relay_quota() {
        let (sk_b64, pk_b64) = generate_keypair_b64().unwrap();
        let sk = parse_signing_key(&sk_b64).unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let now = Utc::now();

        let payload = sample_payload(
            LicenseTier::PushRelayAddon,
            now + Duration::days(31),
            14,
            "*",
            false,
        );
        let blob = sign_license(&payload, &sk).unwrap();
        let verified = verify_offline(&blob, &pk, Some("inst-any"), now).unwrap();
        assert_eq!(verified.status, LicenseStatus::Valid);
        assert_eq!(verified.effective_tier, LicenseTier::PushRelayAddon);
        assert_eq!(verified.capabilities.push_relay_monthly_limit, 500_000);
        // Must NOT escalate to Pro/Business enterprise capabilities
        assert!(!verified.capabilities.magic_link_single_channel);
        assert!(!verified.capabilities.magic_link_multi_channel);
        assert!(!verified.capabilities.ee_integrations);
        assert!(!verified.capabilities.sso_scim);
        assert!(!verified.capabilities.white_label_login);
    }
}
