//! OarChat Pilot — Multi-Agent Coding Orchestration Subsystem.
//!
//! Security & Architecture Invariants:
//! - Outbound-only runner connections (`POST /v1/pilot/runner/heartbeat`, `GET /v1/pilot/ws/runner`)
//!   authenticated via per-host SHA-256 hashed Bearer tokens (`ocp_live_*`).
//! - Strict 4-Role RBAC (`Owner`/`Admin` manage hosts & tokens; `Member` orchestrates
//!   projects/workspaces/prompts/approvals/share-card; `Guest` receives `403 guest_pilot_forbidden`).
//! - Blind E2EE relay (`relay.rs`) routes encrypted frames between `oarchat-runner` and
//!   Desktop/Mobile clients without inspecting plaintext, with Paseo-style attention-aware push
//!   suppression.
//! - Server-controlled `messages.body["pilot_card"]` undergoes secret-pattern scrubbing on share
//!   and strict Guest redaction across HTTP, WebSocket, and exports (Zero-Peek).

pub mod api;
pub mod relay;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use rand::RngCore;
use sha2::{Digest, Sha256};

pub const RUNNER_TOKEN_PREFIX: &str = "ocp_live_";
pub const HOST_OFFLINE_GRACE_SECS: i64 = 60;

pub(crate) fn random_token(prefix: &str, bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(buf))
}

pub(crate) fn sha256_hex(raw: &str) -> String {
    hex::encode(Sha256::digest(raw.as_bytes()))
}

pub(crate) fn truncate_clean(raw: &str, max_chars: usize) -> String {
    raw.trim()
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

pub(crate) fn generate_prefixed_id(prefix: &str, label: &str) -> String {
    let slug: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(18)
        .collect();
    let mut rnd = [0u8; 4];
    rand::rngs::OsRng.fill_bytes(&mut rnd);
    let suffix = hex::encode(rnd);
    if slug.is_empty() {
        format!("{prefix}-{suffix}")
    } else {
        format!("{prefix}-{slug}-{suffix}")
    }
}

pub(crate) fn compute_live_host_status(
    stored_status: &str,
    last_seen_at: Option<DateTime<Utc>>,
    ws_connected: bool,
) -> String {
    if ws_connected {
        return "online".to_string();
    }
    let Some(seen) = last_seen_at else {
        return "pending".to_string();
    };
    let age_secs = (Utc::now() - seen).num_seconds();
    if age_secs > HOST_OFFLINE_GRACE_SECS || stored_status == "offline" {
        "offline".to_string()
    } else {
        "online".to_string()
    }
}

/// Scrubs common credential/token patterns before any Pilot summary text is posted
/// into a shared workspace channel (`messages.body["pilot_card"]`).
pub fn scrub_secrets_for_channel_card(raw: &str) -> String {
    let mut out = raw.to_string();
    for prefix in [
        "ocp_live_",
        "ocm_live_",
        "oca_live_",
        "sk-ant-",
        "sk-proj-",
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "AKIA",
    ] {
        while let Some(idx) = out.find(prefix) {
            let tail = &out[idx..];
            let token_len = tail
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')'))
                .unwrap_or(tail.len());
            if token_len <= prefix.len() {
                break;
            }
            out.replace_range(idx..idx + token_len, "[REDACTED]");
        }
    }
    if out.contains("BEGIN PRIVATE KEY") || out.contains("BEGIN RSA PRIVATE KEY") {
        return "[REDACTED_PRIVATE_KEY_MATERIAL]".to_string();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubs_api_keys_and_runner_tokens_before_channel_sharing() {
        let dirty = "Rotated ocp_live_secret123456 and sk-proj-abc987xyz for gh ghp_tokenvalue";
        let clean = scrub_secrets_for_channel_card(dirty);
        assert!(!clean.contains("secret123456"));
        assert!(!clean.contains("abc987xyz"));
        assert!(!clean.contains("tokenvalue"));
        assert_eq!(clean.matches("[REDACTED]").count(), 3);
    }

    #[test]
    fn validates_auto_pair_machine_fingerprint_strictly() {
        assert_eq!(
            api::validate_machine_fingerprint("a1b2c3d4e5f60718293a4b5c6d7e8f90").unwrap(),
            "a1b2c3d4e5f60718293a4b5c6d7e8f90"
        );
        assert!(api::validate_machine_fingerprint("short").is_err());
        assert!(api::validate_machine_fingerprint("bad/chars/../../etc/passwd123456").is_err());
    }
}
