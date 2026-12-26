use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpsListResponse<T> {
    #[serde(default = "Vec::new")]
    pub items: Vec<T>,
}

impl<T> Default for OpsListResponse<T> {
    fn default() -> Self {
        Self { items: Vec::new() }
    }
}

impl OpsSessionResponse {
    pub fn has_perm(&self, perm: &str) -> bool {
        self.permissions.iter().any(|p| p == perm)
    }
}

dto! {
    struct OpsBootstrapStatus [PartialEq, Eq] { has_operators: bool, allow_dev_setup: bool, app_env: String }
    struct OpsOperatorDto [PartialEq, Eq] {
        id: String, email: String, display_name: String, role: String,
        #[serde(default)] passkey_label: Option<String>, #[serde(default)] mfa_enabled: bool,
        #[serde(default)] deactivated_at: Option<String>,
        #[serde(default)] last_login_at: Option<String>, #[serde(default)] last_login_ip: Option<String>, #[serde(default)] created_at: String,
    }
    struct OpsSessionResponse [PartialEq, Eq] {
        operator: OpsOperatorDto, csrf_token: String, permissions: Vec<String>, app_env: String,
        #[serde(default)] mfa_enrollment_required: bool,
    }
    #[serde(default)] struct OpsWorkspacesSummary [Default, PartialEq, Eq] { total: i64, paid: i64, suspended: i64 }
    #[serde(default)] struct OpsUsersSummary [Default, PartialEq, Eq] { total: i64, reset_blocked: i64, deactivated: i64 }
    #[serde(default)] struct OpsMailOutboxSummary [Default, PartialEq, Eq] { pending: i64, retrying: i64, abandoned: i64, sent_24h: i64 }
    #[serde(default)] struct OpsStorageSummary [Default, PartialEq, Eq] { total_bytes: i64, committed_files: i64, stale_leases: i64, active_backend: String, active_target: String }
    #[serde(default)] struct OpsConfigSummary [Default, PartialEq, Eq] {
        revision_max: i64, mail_transport: String, mail_ready: bool, mail_from: String,
        public_registration: bool, active_jwt_kid: String, storage_backend: String,
        storage_bucket: String, max_file_size_mb: i64,
        drain_mode: bool, maintenance_banner: String, billing_enabled: bool,
        billing_environment: String, apns_ready: bool,
        apns_env: String,
        fcm_ready: bool,
        fcm_project_id: String,
        google_enabled: bool, apple_enabled: bool,
        slow_ack_threshold_ms: u64,
    }
    #[serde(default)] struct OpsOverviewResponse [Default, PartialEq, Eq] {
        ws_connections_active: i64, messages_24h: i64, workspaces: OpsWorkspacesSummary,
        users: OpsUsersSummary, mail_outbox: OpsMailOutboxSummary, storage: OpsStorageSummary,
        abuse_hits_count: i64, operators_active: i64, config_summary: OpsConfigSummary,
    }
    struct OpsDomainSnapshot [PartialEq] { config_public: Value, #[serde(default)] secrets_masked: Value, #[serde(default)] version: i64, #[serde(default)] updated_at: Option<String> }
    struct OpsConfigRevision [Default, PartialEq] { id: i64, domain: String, version: i64, #[serde(default)] change_note: String, #[serde(default)] operator_name: Option<String>, #[serde(default)] created_at: String }
    #[serde(default)] struct OpsAllConfigsResponse [Default, PartialEq] { domains: BTreeMap<String, OpsDomainSnapshot>, revisions: Vec<OpsConfigRevision> }
    struct OpsUpdateDomainConfigRequest { expected_version: Option<i64>, config_public: Value, #[serde(default)] secrets: BTreeMap<String, Value>, #[serde(default)] ticket_id: String, #[serde(default)] reason: String }
    struct OpsRollbackConfigRequest [Default, PartialEq, Eq] { expected_version: Option<i64>, target_version: Option<i64>, #[serde(default)] ticket_id: String, #[serde(default)] reason: String }
    struct OpsTestSendMailRequest { to: String, #[serde(default)] kind: String }
    struct OpsMailOutboxItem [PartialEq, Eq] {
        id: String, #[serde(default)] kind: String, #[serde(default)] recipient: String, #[serde(default)] attempts: i32,
        #[serde(default)] status: String, #[serde(default)] last_error: Option<String>, #[serde(default)] created_at: String,
    }
    struct OpsWorkspaceItem [PartialEq] {
        id: String, name: String, #[serde(default)] slug: String, #[serde(default)] owner_email: String, #[serde(default)] plan_tier: String,
        #[serde(default)] active_members: i64, #[serde(default)] seat_limit: Option<i32>, #[serde(default)] seat_limit_override: Option<i32>,
        #[serde(default)] msg_30d: i64, #[serde(default)] storage_bytes: i64, #[serde(default)] storage_quota_bytes: i64,
        #[serde(default)] storage_quota_bytes_override: Option<i64>, #[serde(default)] extra_storage_packs: i32, #[serde(default)] max_upload_bytes: i64,
        #[serde(default)] max_upload_bytes_override: Option<i64>, #[serde(default)] active_webhooks: i64, #[serde(default)] status: String,
        #[serde(default)] lifecycle_status: String, #[serde(default)] trial_ends_at: Option<String>,
        #[serde(default)] grace_ends_at: Option<String>, #[serde(default)] frozen_at: Option<String>,
        #[serde(default)] cleanup_warned_at: Option<String>, #[serde(default)] storage_cleaned_at: Option<String>,
        #[serde(default)] sponsored_reason: Option<String>, #[serde(default)] sponsored_at: Option<String>,
        #[serde(default)] suspended_at: Option<String>, #[serde(default)] suspended_reason: Option<String>, #[serde(default)] created_at: String,
    }
    struct OpsSponsorWorkspaceRequest {
        sponsored: bool,
        #[serde(default)] ticket_id: String,
        #[serde(default)] reason: String,
    }
    struct OpsUpdateWorkspaceQuotaRequest {
        plan_tier: String,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")] seat_limit: Option<Option<i32>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")] storage_quota_gb: Option<Option<i64>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")] max_upload_mb: Option<Option<i64>>,
        #[serde(default)] ticket_id: String, #[serde(default)] reason: String,
    }
    struct OpsSuspendActionRequest { #[serde(default)] ticket_id: String, #[serde(default)] reason: String }
    struct OpsSuspendApprovalItem [PartialEq, Eq] {
        id: String, workspace_id: String, #[serde(default)] workspace_name: String,
        #[serde(default)] workspace_slug: String, #[serde(default)] ticket_id: String,
        #[serde(default)] reason: String, #[serde(default)] requested_by: String,
        #[serde(default)] requested_by_email: String, #[serde(default)] approved_by_email: Option<String>,
        #[serde(default)] status: String, #[serde(default)] expires_at: String,
        #[serde(default)] created_at: String, #[serde(default)] decided_at: Option<String>,
    }
    struct OpsUserItem [PartialEq] {
        id: String, email: String, #[serde(default)] display_name: String, #[serde(default)] email_verified: bool,
        #[serde(default)] email_reset_blocked: bool, #[serde(default)] deactivated_at: Option<String>,
        #[serde(default)] auth_kind: String, #[serde(default)] workspace_count: i64, #[serde(default)] created_at: String,
    }
    struct OpsIssueRecoveryRequest { #[serde(skip_serializing_if = "Option::is_none")] new_email: Option<String>, send_email: bool, ticket_id: String, reason: String }
    struct OpsRecoveryApprovalItem [PartialEq, Eq] {
        id: String, target_user_id: String, #[serde(default)] current_email: String,
        #[serde(default)] display_name: String, #[serde(default)] new_email: Option<String>,
        #[serde(default)] ticket_id: String, #[serde(default)] reason: String,
        #[serde(default)] requested_by: String, #[serde(default)] requested_by_email: String,
        #[serde(default)] approved_by_email: Option<String>, #[serde(default)] status: String,
        #[serde(default)] expires_at: String, #[serde(default)] created_at: String,
        #[serde(default)] decided_at: Option<String>,
    }
    struct OpsUserDeactivationRequest { deactivated: bool, #[serde(default)] ticket_id: String, #[serde(default)] reason: String }
    #[serde(default)] struct OpsAbuseHitItem [Default, PartialEq, Eq] { scope: String, subject: String, blockable_ip: Option<String>, hits_429: u64, last_seen_at: Option<String> }
    #[serde(default)] struct OpsSecurityResponse [Default, PartialEq] { abuse_hits: Vec<OpsAbuseHitItem>, active_webhooks: Vec<Value>, storage_leases: Vec<Value> }
    struct OpsBlockIpRequest { ip: String, #[serde(default)] reason: String }
    struct OpsStorageGcOutcome [Default, PartialEq, Eq] { #[serde(default, alias = "deleted")] reclaimed: u64, #[serde(default)] failed: u64 }
    struct OpsCreateOperatorRequest { email: String, display_name: String, password: String, role: String }
    struct OpsPatchOperatorRequest { #[serde(skip_serializing_if = "Option::is_none")] role: Option<String>, #[serde(skip_serializing_if = "Option::is_none")] deactivated: Option<bool> }
    struct OpsAuditLogItem [PartialEq] {
        id: i64, #[serde(default)] operator_email: String, #[serde(default)] operator_role: String, #[serde(default)] ticket_id: String,
        #[serde(default)] action: String, #[serde(default)] target_type: String, #[serde(default)] target_id: String,
        #[serde(default)] reason: String, #[serde(default)] diff: Value, #[serde(default)] peer_ip: Option<String>, #[serde(default)] created_at: String,
    }
    #[serde(default)] struct OpsLicenseCapabilitiesDto [Default, PartialEq, Eq] {
        push_relay_monthly_limit: u64,
        magic_link_single_channel: bool,
        magic_link_multi_channel: bool,
        ee_integrations: bool,
        sso_scim: bool,
        offboarding_kill_switch: bool,
        siem_audit_export: bool,
        white_label_login: bool,
        air_gapped_offline: bool,
    }
    #[serde(default)] struct OpsLicenseStatusDto [Default, PartialEq, Eq] {
        status: String,
        effective_tier: String,
        source: String,
        #[serde(default)] jti: Option<String>,
        #[serde(default)] licensed_tier: Option<String>,
        #[serde(default)] instance_id: Option<String>,
        #[serde(default)] customer_name: Option<String>,
        #[serde(default)] customer_email: Option<String>,
        #[serde(default)] issued_at: Option<String>,
        #[serde(default)] expires_at: Option<String>,
        #[serde(default)] grace_ends_at: Option<String>,
        grace_days: u32,
        in_grace_period: bool,
        air_gapped: bool,
        #[serde(default)] days_until_expiry: Option<i64>,
        #[serde(default)] installed_at: Option<String>,
        #[serde(default)] installed_by_email: Option<String>,
        #[serde(default)] verify_error: Option<String>,
        capabilities: OpsLicenseCapabilitiesDto,
    }
    struct OpsIssuedLicenseItem [PartialEq, Eq] {
        jti: String,
        tier: String,
        instance_id: String,
        #[serde(default)] customer_name: String,
        #[serde(default)] customer_email: String,
        #[serde(default)] order_id: Option<String>,
        issued_at: String,
        expires_at: String,
        grace_days: i32,
        air_gapped: bool,
        #[serde(default)] license_blob: String,
        #[serde(default)] revoked_at: Option<String>,
        #[serde(default)] revoked_reason: Option<String>,
        created_at: String,
    }
    struct OpsRevokedLicenseItem [PartialEq, Eq] {
        jti: String,
        #[serde(default)] order_id: Option<String>,
        #[serde(default)] reason: String,
        revoked_at: String,
        #[serde(default)] synced_to_relay_at: Option<String>,
    }
    struct OpsPushRelayNoticeDto [PartialEq, Eq] {
        year_month: String,
        instance_id: String,
        used_count: i64,
        limit_count: i64,
        #[serde(default)] reset_at: Option<String>,
        notified_at: String,
    }
    #[serde(default)] struct OpsLicensePanelResponse [Default, PartialEq, Eq] {
        active: OpsLicenseStatusDto,
        can_issue: bool,
        push_delivery_mode: String,
        #[serde(default)] push_relay_url: String,
        #[serde(default)] push_relay_instance_id: String,
        #[serde(default)] latest_relay_notice: Option<OpsPushRelayNoticeDto>,
        #[serde(default)] issued_licenses: Vec<OpsIssuedLicenseItem>,
        #[serde(default)] revoked_jtis: Vec<OpsRevokedLicenseItem>,
    }
    struct OpsInstallLicenseRequest {
        license_blob: String,
        #[serde(default)] ticket_id: String,
        #[serde(default)] reason: String,
    }
    struct OpsIssueLicenseRequest {
        tier: String,
        #[serde(default)] instance_id: String,
        customer_name: String,
        customer_email: String,
        #[serde(default)] duration_days: Option<i64>,
        #[serde(default)] grace_days: Option<u32>,
        #[serde(default)] air_gapped: bool,
        #[serde(default)] order_id: Option<String>,
        #[serde(default)] ticket_id: String,
        #[serde(default)] reason: String,
    }
    struct OpsRevokeLicenseRequest {
        #[serde(default)] ticket_id: String,
        #[serde(default)] reason: String,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ops_config_summary_defaults_and_roundtrips_json() {
        let empty: OpsConfigSummary = serde_json::from_str("{}").expect("empty object defaults");
        assert_eq!(empty, OpsConfigSummary::default());

        let partial: OpsConfigSummary = serde_json::from_str(
            r#"{
                "revision_max": 7,
                "mail_transport": "resend",
                "mail_ready": true,
                "mail_from": "no-reply@example.com",
                "public_registration": true,
                "active_jwt_kid": "kid-1",
                "storage_backend": "s3",
                "max_file_size_mb": 25,
                "drain_mode": false,
                "maintenance_banner": "",
                "billing_enabled": true,
                "apns_ready": true
            }"#,
        )
        .expect("partial config summary deserializes with defaults");
        assert_eq!(partial.revision_max, 7);
        assert_eq!(partial.storage_bucket, "");
        assert_eq!(partial.billing_environment, "");
        assert_eq!(partial.apns_env, "");
        assert!(!partial.google_enabled);
        assert!(!partial.apple_enabled);
        assert_eq!(partial.slow_ack_threshold_ms, 0);

        let encoded = serde_json::to_string(&partial).expect("serialize summary");
        let roundtrip: OpsConfigSummary = serde_json::from_str(&encoded).expect("roundtrip");
        assert_eq!(roundtrip, partial);
    }

    #[test]
    fn ops_rollback_config_request_defaults_and_roundtrips_json() {
        let empty: OpsRollbackConfigRequest =
            serde_json::from_str("{}").expect("empty rollback request");
        assert_eq!(empty, OpsRollbackConfigRequest::default());
        assert_eq!(empty.expected_version, None);
        assert_eq!(empty.target_version, None);
        assert_eq!(empty.ticket_id, "");
        assert_eq!(empty.reason, "");

        let partial: OpsRollbackConfigRequest =
            serde_json::from_str(r#"{"expected_version":5,"target_version":3}"#)
                .expect("partial rollback request");
        assert_eq!(partial.expected_version, Some(5));
        assert_eq!(partial.target_version, Some(3));
        assert_eq!(partial.ticket_id, "");
        assert_eq!(partial.reason, "");

        let full = OpsRollbackConfigRequest {
            expected_version: Some(5),
            target_version: Some(3),
            ticket_id: "OPS-42".to_string(),
            reason: "revert regression".to_string(),
        };
        let encoded = serde_json::to_string(&full).expect("serialize rollback");
        let decoded: OpsRollbackConfigRequest = serde_json::from_str(&encoded).expect("decode");
        assert_eq!(decoded, full);
    }
}
