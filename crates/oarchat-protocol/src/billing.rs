use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

pub fn canonical_plan_tier(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "team" | "pro" => "team",
        "business" | "enterprise" | "official" => "business",
        _ => "free",
    }
}

pub fn plan_tier_rank(canonical: &str) -> u8 {
    match canonical_plan_tier(canonical) {
        "business" => 2,
        "team" => 1,
        _ => 0,
    }
}

pub fn default_lifecycle_status() -> String {
    "active".to_string()
}

pub fn workspace_buyer_identity(workspace_id: Uuid) -> String {
    format!("ws_{workspace_id}")
}

macro_rules! def_entitlements {
    ($($field:ident : $min_rank:literal),* $(,)?) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        pub struct WorkspaceEntitlementsDto { $(#[serde(default)] pub $field: bool,)* }
        pub fn entitlements_for_plan(plan_tier: &str, overrides: Option<&Value>) -> WorkspaceEntitlementsDto {
            let (rank, ov) = (plan_tier_rank(plan_tier) as i8, overrides.and_then(Value::as_object));
            WorkspaceEntitlementsDto {
                $($field: ov.and_then(|o| o.get(stringify!($field))).and_then(Value::as_bool).unwrap_or(rank >= $min_rank),)*
            }
        }
    };
}

def_entitlements! {
    unlimited_members: 0, unlimited_history: 0, large_file_uploads: 1, extra_storage_addons: 1,
    single_channel_guests: 1, multi_channel_guests: 2, managed_integrations: 1, native_mobile_push: 1,
    scheduled_backups_export: 1, group_huddles: 1, custom_domain: 2, sso_oidc_saml: 2,
    audit_export_siem: 2, retention_policies: 2, data_residency: 2, priority_support: 2,
}

dto! {
    struct BillingUsageDto {
        active_members: i64, seat_limit: Option<i32>, storage_used_bytes: i64, base_storage_quota_bytes: i64,
        extra_storage_packs: i32, extra_storage_pack_gb: i64, storage_quota_bytes: i64,
        max_upload_bytes: i64, active_webhooks: i64, webhook_limit: i32,
    }
    struct BillingSubscriptionDto {
        id: Uuid, kind: String, plan_tier: String, billing_period: String, status: String,
        waffo_order_id: String, product_name: Option<String>, currency: String, amount_display: Option<String>,
        founding_lock: bool, storage_packs: i32, current_period_start: Option<DateTime<Utc>>,
        current_period_end: Option<DateTime<Utc>>, canceled_at: Option<DateTime<Utc>>,
        pending_plan_tier: Option<String>, pending_plan_effective_at: Option<DateTime<Utc>>,
    }
    struct BillingOfferDto {
        code: String, kind: String, plan_tier: String, billing_period: String, currency: String,
        price_display: String, monthly_equivalent_display: Option<String>, founding_lock: bool, available: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")] storage_gb: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")] max_file_mb: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")] storage_packs: Option<i32>,
    }
    struct WorkspaceIssuedLicenseDto {
        jti: String, tier: String, instance_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] order_id: Option<String>,
        issued_at: DateTime<Utc>, expires_at: DateTime<Utc>,
        license_blob: String,
    }
    struct WorkspaceBillingDto {
        workspace_id: Uuid, plan_tier: String, raw_plan_tier: String, founding_lock: bool,
        founding_lock_cap: i64, founding_lock_claimed: i64, founding_lock_remaining: i64,
        billing_enabled: bool, provider: String, environment: String, can_manage_billing: bool,
        #[serde(default)] self_hosted_unrestricted: bool,
        #[serde(default)] free_storage_gb: i64, #[serde(default)] free_max_file_mb: i64,
        #[serde(default = "default_lifecycle_status")] lifecycle_status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")] trial_ends_at: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")] grace_ends_at: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")] frozen_at: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")] cleanup_warned_at: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")] storage_cleaned_at: Option<DateTime<Utc>>,
        #[serde(default)] trial_invite_daily_limit: i64,
        usage: BillingUsageDto, entitlements: WorkspaceEntitlementsDto,
        subscription: Option<BillingSubscriptionDto>, addons: Vec<BillingSubscriptionDto>, offers: Vec<BillingOfferDto>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")] licenses: Vec<WorkspaceIssuedLicenseDto>,
    }
    struct CreateBillingCheckoutRequest { plan_code: String, #[serde(default)] language: Option<String>, #[serde(default)] dark_mode: Option<bool> }
    struct CreateBillingCheckoutResponse { session_id: String, checkout_url: String, expires_at: DateTime<Utc>, environment: String, plan_change: bool }
    struct BillingPortalResponse { portal_url: String, expires_at: DateTime<Utc>, environment: String }
    struct WaffoProbeResult { store_id: String, store_name: String, store_slug: String, store_status: String, environment: String, subscription_product_count: usize }
}
