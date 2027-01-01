//! Isolated Official Web Admin Console (`apps/ops_console`, Pure Rust NSH `--target web`).

pub mod api;
pub mod config_view;
pub mod kit;
pub mod views;

use crate::api::*;
use crate::kit::{
    PillTone, busy_btn, count_chip, danger_cancel_btn_busy, mono, ops_confirm_dialog, status_pill,
    txt, txt_m, txt_sb,
};
use nsh_core::prelude::*;
use oarchat_theme::{OpsToastTone, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, TideAdaptivePalette as P, TideIcon, ViewportProfile,
    oarchat_action_button, oarchat_brand_mark, tide_icon, tide_toast_reactive, ui_col, ui_icon_btn,
    ui_pressable, ui_row, ui_txt,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
type ProbeMeta = (&'static str, &'static str, OpsToastTone, &'static str);

macro_rules! st {
    ($e:expr; $($m:ident $(($($a:tt)*))?),+ $(,)?) => {{ let v = $e; $(let v = v.$m($($($a)*)?);)+ v }};
}

macro_rules! def_routes {
    ($($v:ident => ($p:literal, $api:literal, $lbl:literal, $perm:literal));+ $(;)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum OpsRoute { $($v),+ }
        impl OpsRoute {
            pub const ALL: [Self; 8] = [$(Self::$v),+];
            const fn meta(self) -> (&'static str, &'static str, &'static str, &'static str) {
                match self { $(Self::$v => ($p, $api, $lbl, $perm)),+ }
            }
            pub const fn path(self) -> &'static str { self.meta().0 }
            pub const fn api_path(self) -> &'static str { self.meta().1 }
            pub const fn label(self) -> &'static str { self.meta().2 }
            pub const fn read_perm(self) -> &'static str { self.meta().3 }
            pub fn from_pathname(raw: &str) -> (Self, Option<&'static str>) {
                let t = raw.trim_end_matches('/');
                if let Some(tab) = t.strip_prefix("/config/") {
                    return (Self::Config, CONFIG_DOMAINS.iter().map(|(k, _)| *k).find(|k| *k == tab));
                }
                (Self::ALL.into_iter().find(|r| r.path() == t).unwrap_or(Self::Overview), None)
            }
        }
    };
}

def_routes! {
    Overview => ("/overview", "/ops/v1/overview", "概览遥测", "overview_read");
    Config => ("/config", "/ops/v1/config", "动态配置中心", "cfg_read");
    License => ("/license", "/ops/v1/license", "商业授权", "cfg_read");
    MailOutbox => ("/mail-outbox", "/ops/v1/mail-outbox", "邮件队列", "mail_read");
    Tenants => ("/tenants", "/ops/v1/workspaces", "租户工作区", "ws_read");
    UsersRecovery => ("/users-recovery", "/ops/v1/users", "用户与账户救援", "user_read");
    SecurityOps => ("/security-ops", "/ops/v1/security", "安全与存储 GC", "security_read");
    StaffAdmins => ("/staff-admins", "/ops/v1/audit-logs", "运维人员与审计", "audit_read");
}

impl OpsRoute {
    pub const fn icon(self) -> TideIcon {
        match self {
            Self::Overview => TideIcon::LayoutGrid,
            Self::Config => TideIcon::Sliders,
            Self::License => TideIcon::KeyRound,
            Self::MailOutbox => TideIcon::Mail,
            Self::Tenants => TideIcon::Building,
            Self::UsersRecovery => TideIcon::Users,
            Self::SecurityOps => TideIcon::Shield,
            Self::StaffAdmins => TideIcon::FileText,
        }
    }
}

const NAV_GROUPS: [(&str, &[OpsRoute]); 4] = [
    ("监控与总览", &[OpsRoute::Overview]),
    (
        "租户与支持",
        &[
            OpsRoute::Tenants,
            OpsRoute::UsersRecovery,
            OpsRoute::MailOutbox,
        ],
    ),
    ("平台配置", &[OpsRoute::Config, OpsRoute::License]),
    (
        "安全与治理",
        &[OpsRoute::SecurityOps, OpsRoute::StaffAdmins],
    ),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpsToastMessage {
    pub text: String,
    pub tone: OpsToastTone,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OpsDrawer {
    Tenant(Box<OpsWorkspaceItem>),
    User(OpsUserItem),
    AuditItem(Box<OpsAuditLogItem>),
    ConfigRevisions(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmClearField {
    BlockIp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingConfirmAction {
    RunStorageGc,
    CloseMaintenanceDrain,
    ResetWorkspaceQuota { ws_id: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingConfirm {
    pub meta: [String; 6],
    pub destructive: bool,
    pub payload: Value,
    pub clear_fields: Vec<ConfirmClearField>,
    pub custom_action: Option<PendingConfirmAction>,
}

impl PendingConfirm {
    pub fn new(meta: [String; 6], destructive: bool, payload: Value) -> Self {
        Self {
            meta,
            destructive,
            payload,
            clear_fields: Vec::new(),
            custom_action: None,
        }
    }

    pub fn with_clear(
        meta: [String; 6],
        destructive: bool,
        payload: Value,
        clear_fields: Vec<ConfirmClearField>,
    ) -> Self {
        Self {
            meta,
            destructive,
            payload,
            clear_fields,
            custom_action: None,
        }
    }

    pub fn custom(
        title: impl Into<String>,
        body: impl Into<String>,
        cta: impl Into<String>,
        destructive: bool,
        action: PendingConfirmAction,
    ) -> Self {
        Self {
            meta: [
                title.into(),
                body.into(),
                cta.into(),
                String::new(),
                String::new(),
                String::new(),
            ],
            destructive,
            payload: Value::Null,
            clear_fields: Vec::new(),
            custom_action: Some(action),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSponsor {
    pub ws_id: String,
    pub ws_name: String,
    pub target_sponsored: bool,
}

pub fn email_delivery_failure_toast(val: &Value) -> Option<OpsToastMessage> {
    if val.get("email_sent").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let detail = val
        .get("email_error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let text = match detail {
        Some(err) => format!("救援记录已创建，但邮件发送失败：{err}"),
        None => "救援记录已创建，但邮件发送失败，请检查邮件通道配置".to_string(),
    };
    Some(OpsToastMessage {
        text,
        tone: OpsToastTone::Error,
    })
}

fn config_domain_from_mutation_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix("/ops/v1/config/")?;
    let dom = rest.strip_suffix("/rollback").unwrap_or(rest);
    CONFIG_DOMAINS
        .iter()
        .any(|(k, _)| *k == dom)
        .then(|| dom.to_string())
}

pub fn toast_for_storage_gc(o: &StorageGcOutcome) -> OpsToastMessage {
    use OpsToastTone as TT;
    let (text, tone) = match (o.reclaimed, o.failed) {
        (0, f) if f > 0 => (format!("存储 GC 失败：{f} 个对象清理异常"), TT::Error),
        (r, f) if f > 0 => (
            format!("存储 GC 部分完成：已清理 {r}，失败 {f}"),
            TT::Warning,
        ),
        (r, _) => (format!("存储 GC 完成：已清理 {r} 个过期对象"), TT::Success),
    };
    OpsToastMessage { text, tone }
}
pub fn parse_soft_deleted_purge_days(raw: &str) -> Result<u32, &'static str> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(30);
    }
    t.parse().map_err(|_| "请输入大于或等于 0 的整数天数")
}
pub fn format_soft_deleted_purge_days(days: Option<u32>) -> String {
    days.unwrap_or(30).to_string()
}
fn read_initial_browser_path() -> String {
    #[cfg(target_arch = "wasm32")]
    if let Some(p) = web_sys::window().and_then(|w| w.location().pathname().ok()) {
        return p;
    }
    "/overview".into()
}
fn sync_browser_path(path: &str) {
    #[cfg(target_arch = "wasm32")]
    if let Some(win) = web_sys::window() {
        if win.location().pathname().ok().as_deref() == Some(path) {
            return;
        }
        if let Ok(h) = win.history() {
            let _ = h.push_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(path));
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = path;
}
pub(crate) fn replace_browser_path(path: &str) {
    #[cfg(target_arch = "wasm32")]
    if let Some(win) = web_sys::window() {
        if win.location().pathname().ok().as_deref() == Some(path) {
            return;
        }
        if let Ok(h) = win.history() {
            let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(path));
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = path;
}
async fn get_ops<T: DeserializeOwned>(base: &str, path: &str) -> Result<T, OpsApiError> {
    ops_request_typed::<Value, T>(base, "GET", path, None, None).await
}

macro_rules! def_ops_state {
    (empty_str: [$($es:ident),+ $(,)?]; strs: [$($sk:ident = $sv:literal),+ $(,)?]; bools: [$($bk:ident = $bv:literal),+ $(,)?]; nones: [$($nk:ident : $nt:ty),+ $(,)?]; vecs: [$($vk:ident : $vt:ty),+ $(,)?]; extra: [$($ek:ident : $et:ty = $ev:expr),+ $(,)?];) => {
        #[derive(Clone, Copy)]
        pub struct OpsConsoleState {
            $(pub $es: Signal<String>,)+ $(pub $sk: Signal<String>,)+ $(pub $bk: Signal<bool>,)+
            $(pub $nk: Signal<Option<$nt>>,)+ $(pub $vk: Signal<Vec<$vt>>,)+ $(pub $ek: Signal<$et>,)+
        }
        impl OpsConsoleState {
            fn build_default() -> Self {
                Self {
                    $($es: signal(String::new()),)+ $($sk: signal($sv.to_string()),)+ $($bk: signal($bv),)+
                    $($nk: signal(None),)+ $($vk: signal(Vec::new()),)+ $($ek: signal($ev),)+
                }
            }

            fn reset_all_defaults(self) {
                $(self.$es.set(String::new());)+
                $(self.$sk.set($sv.to_string());)+
                $(self.$bk.set($bv);)+
                $(self.$nk.set(None);)+
                $(self.$vk.set(Vec::new());)+
                $(self.$ek.set($ev);)+
            }
        }
    };
}

def_ops_state! {
    empty_str: [
        login_email, login_password, login_totp_code, totp_setup_password, totp_verify_code,
        bootstrap_name,
        mail_probe_to_input, mail_webhook_url_input, maintenance_banner_input,
        live_maintenance_banner, drain_modal_banner_input,
        secret_resend_api_key, secret_google_client_secret,
        secret_apns_p8_key, secret_fcm_service_account_json, secret_push_relay_auth_secret, secret_s3_secret_access_key,
        secret_waffo_private_key, cmd_query, config_search_query, mail_search_query,
        tenants_search_query, audit_search_query,
        oauth_google_client_id, push_team_id, push_apns_key_id, push_fcm_project_id, push_relay_url,
        push_relay_instance_id, license_install_blob_input, license_issue_customer_name,
        license_issue_customer_email, license_issue_instance_id, license_revoke_reason_input,
        license_revoke_ticket_id,
        storage_endpoint,
        storage_access_key_id, storage_bucket, billing_store_id, billing_merchant_id,
        billing_team_monthly_pid, billing_team_yearly_pid, billing_team_founding_yearly_pid,
        billing_founding_coupon_id, billing_founding_yearly_coupon_id, billing_biz_monthly_pid,
        billing_biz_yearly_pid, billing_storage_100gb_pid, billing_storage_100gb_yearly_pid,
        billing_storage_500gb_pid, billing_push_relay_monthly_pid, billing_push_relay_yearly_pid,
        billing_sh_pro_monthly_pid, billing_sh_pro_yearly_pid,
        billing_sh_biz_yearly_pid, billing_webhook_public_key, billing_checkout_success_url,
        sponsor_reason_input, sponsor_ticket_id,
        target_max_upload_mb, user_search_query, recovery_new_email,
        action_ticket_id, block_ip_input, block_ip_reason_input, new_operator_email,
        new_operator_name, new_operator_password,
    ];
    strs: [
        active_config_domain = "mail", unsaved_mail_from = "oarchat@localhost",
        mail_transport_input = "log", mail_resend_url_input = "https://api.resend.com/emails",
        mail_verify_ttl_input = "15", ops_audit_retention_input = "365",
        ops_slow_ack_ms_input = "500", ops_session_ttl_input = "4",
        config_ticket_id = "OPS-WEB", config_change_note = "动态配置中心在线更新",
        auth_access_ttl_mins = "15", auth_min_password = "8", push_apns_env = "auto",
        push_bundle_id = "com.oarchat.app", push_delivery_mode = "direct",
        push_vapid_subject = "mailto:admin@oarchat.com",
        license_issue_tier = "self_hosted_pro", license_issue_days = "365",
        storage_backend = "local", storage_region = "auto",
        storage_max_file_mb = "512", messaging_max_chars = "10000",
        messaging_max_attachments = "10", messaging_presence_ttl = "90", plans_free_gb = "5",
        plans_team_gb = "100", plans_business_gb = "500", plans_trial_days = "14",
        plans_trial_storage_gb = "10", plans_trial_invite_daily_limit = "20",
        plans_grace_period_days = "7", billing_env = "test",
        billing_currency = "USD", billing_founding_cap = "100",
        ratelimit_msg_rpm = "30", ratelimit_login_rpm = "10",
        ratelimit_upload_rpm = "20", release_min_version = "1.0.0",
        release_macos_latest = "1.4.2", release_win_latest = "1.4.2",
        release_app_base_url = "http://127.0.0.1:8091", target_plan_tier = "team",
        target_seat_limit = "50", target_quota_gb = "100",
        action_reason = "官方运维工单核验操作", new_operator_role = "sre",
        mail_filter = "all", tenants_tab = "all", tenants_plan_filter = "all",
        tenants_lifecycle_filter = "all",
        tenant_drawer_tab = "overview", users_tab = "all", users_status_filter = "all",
        security_tab = "abuse", lease_filter = "all", license_tab = "active",
        staff_tab = "audit", audit_category_filter = "all",
    ];
    bools: [
        dark_mode = false, maintenance_active = false, live_drain_mode = false,
        auth_busy = false, mutation_busy = false, users_searching = false,
        mail_outbox_loaded = false, security_fresher_than_overview = false,
        cmd_palette_open = false,
        billing_show_legacy = false, create_operator_modal_open = false,
        issue_license_modal_open = false, config_review_modal_open = false,
        drain_modal_open = false, logout_confirm_open = false, synced_ready = false,
        auth_public_reg = true, oauth_google_enabled = false, push_apns_enabled = false,
        push_fcm_enabled = false,
        push_vapid_enabled = true, push_unifiedpush_enabled = true,
        license_issue_air_gapped = false,
        plans_cloud_trial_enforced = false,
        plans_self_hosted_unrestricted = false,
        billing_enabled = false, ops_require_four_eyes_on_suspend = false,
    ];
    nones: [
        session: OperatorSession, bootstrap: BootstrapStatus, toast: (String, OpsToastTone),
        pending_confirm: PendingConfirm, pending_sponsor: PendingSponsor,
        pending_revoke_jti: String, license_panel: OpsLicensePanelResponse,
        mail_probe_result: String, push_probe_result: String,
        storage_probe_result: String, billing_probe_result: String, overview: OpsOverviewResponse,
        configs: OpsAllConfigsResponse, security: OpsSecurityResponse, active_drawer: OpsDrawer,
        totp_setup_secret: String, totp_setup_uri: String,
        login_error: String, totp_error: String,
    ];
    vecs: [
        mail_outbox: OpsMailOutboxItem, workspaces: OpsWorkspaceItem,
        suspend_approvals: OpsSuspendApprovalItem, users: OpsUserItem,
        recovery_approvals: OpsRecoveryApprovalItem, operators: OperatorInfo,
        audit_logs: OpsAuditLogItem,
    ];
    extra: [
        base_url: String = same_origin_base_url(),
        route: OpsRoute = OpsRoute::Overview,
        purge_days_input: String = format_soft_deleted_purge_days(None),
        config_baseline: std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>> = std::collections::BTreeMap::new(),
        config_base_versions: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new(),
        session_epoch: u64 = 0,
        route_epoch: u64 = 0,
        toast_generation: u64 = 0,
        mutation_seq: u64 = 0,
        auth_seq: u64 = 0,
        users_search_seq: u64 = 0,
    ];
}

macro_rules! def_probes {
    ($($fn:ident($p:literal, $slot:ident, $ok_s:literal, $ok_t:literal, $tone:ident, $fail:literal);)+) => {
        $(pub fn $fn(self) {
            self.spawn_probe($p, json!({}), self.$slot, ($ok_s, $ok_t, OpsToastTone::$tone, $fail));
        })+
    };
}

impl OpsConsoleState {
    pub fn init() -> Self {
        let s = Self::build_default();
        let (route, tab) = OpsRoute::from_pathname(&read_initial_browser_path());
        s.route.set(route);
        if let Some(t) = tab {
            s.active_config_domain.set(t.into());
        }
        if nsh_core::storage::Storage::get_item("oarchat.ops.theme").as_deref() == Some("dark") {
            s.dark_mode.set(true);
            set_color_scheme(Appearance::Dark);
        }
        s
    }

    pub fn has_modal_above_drawer(self) -> bool {
        self.cmd_palette_open.get()
            || self.pending_confirm.get().is_some()
            || self.pending_sponsor.get().is_some()
            || self.pending_revoke_jti.get().is_some()
            || self.create_operator_modal_open.get()
            || self.issue_license_modal_open.get()
            || self.config_review_modal_open.get()
            || self.drain_modal_open.get()
            || self.logout_confirm_open.get()
    }

    pub fn has_blocking_overlay(self) -> bool {
        self.active_drawer.get().is_some() || self.has_modal_above_drawer()
    }

    pub fn current_session_epoch(self) -> u64 {
        self.session_epoch.get_untracked()
    }
    pub fn bump_session_epoch(self) -> u64 {
        let next = self.session_epoch.get_untracked().wrapping_add(1);
        self.session_epoch.set(next);
        next
    }
    pub fn is_session_epoch(self, expected: u64) -> bool {
        self.session_epoch.get_untracked() == expected
    }
    pub fn current_route_epoch(self) -> u64 {
        self.route_epoch.get_untracked()
    }
    pub fn bump_route_epoch(self) -> u64 {
        let next = self.route_epoch.get_untracked().wrapping_add(1);
        self.route_epoch.set(next);
        next
    }
    pub fn is_route_refresh_current(
        self,
        session_epoch: u64,
        route_epoch: u64,
        expected_route: OpsRoute,
    ) -> bool {
        self.is_session_epoch(session_epoch)
            && self.route_epoch.get_untracked() == route_epoch
            && self.route.get_untracked() == expected_route
    }
    pub fn current_users_search_seq(self) -> u64 {
        self.users_search_seq.get_untracked()
    }
    pub fn bump_users_search_seq(self) -> u64 {
        let next = self.users_search_seq.get_untracked().wrapping_add(1);
        self.users_search_seq.set(next);
        next
    }
    pub fn is_users_refresh_current(
        self,
        session_epoch: u64,
        route_epoch: u64,
        expected_route: OpsRoute,
        search_seq: u64,
    ) -> bool {
        self.is_route_refresh_current(session_epoch, route_epoch, expected_route)
            && self.users_search_seq.get_untracked() == search_seq
    }

    pub fn show_toast(self, text: impl Into<String>, tone: OpsToastTone) {
        self.show_toast_with_duration(text, tone, u64::from(tone.duration_ms()));
    }

    pub(crate) fn show_toast_with_duration(
        self,
        text: impl Into<String>,
        tone: OpsToastTone,
        duration_ms: u64,
    ) {
        let next_gen = self.toast_generation.get_untracked().wrapping_add(1);
        self.toast_generation.set(next_gen);
        self.toast.set(Some((text.into(), tone)));
        if duration_ms == 0 {
            return;
        }
        let epoch = self.current_session_epoch();
        Owner::detached().run(move || {
            spawn(async move {
                nsh_core::prelude::timer(std::time::Duration::from_millis(duration_ms)).await;
                if self.toast_generation.get_untracked() == next_gen
                    && self.is_session_epoch(epoch)
                    && self.toast.with_untracked(Option::is_some)
                {
                    self.toast.set(None);
                }
            });
        });
    }

    pub fn begin_auth_request(self) -> Option<(u64, u64)> {
        if self.auth_busy.get_untracked() {
            return None;
        }
        self.auth_busy.set(true);
        let epoch = self.current_session_epoch();
        let seq = self.auth_seq.get_untracked().wrapping_add(1);
        self.auth_seq.set(seq);
        Some((epoch, seq))
    }

    pub fn is_auth_request_current(self, epoch: u64, seq: u64) -> bool {
        self.is_session_epoch(epoch) && self.auth_seq.get_untracked() == seq
    }

    pub fn finish_auth_request(self, epoch: u64, seq: u64) -> bool {
        if !self.is_auth_request_current(epoch, seq) {
            return false;
        }
        self.auth_busy.set(false);
        true
    }

    pub fn begin_mutation(self) -> Option<(u64, u64)> {
        if self.mutation_busy.get_untracked() {
            return None;
        }
        self.mutation_busy.set(true);
        let epoch = self.current_session_epoch();
        let seq = self.mutation_seq.get_untracked().wrapping_add(1);
        self.mutation_seq.set(seq);
        Some((epoch, seq))
    }

    pub fn is_mutation_current(self, epoch: u64, seq: u64) -> bool {
        self.is_session_epoch(epoch) && self.mutation_seq.get_untracked() == seq
    }

    pub fn finish_mutation(self, epoch: u64, seq: u64) -> bool {
        if !self.is_mutation_current(epoch, seq) {
            return false;
        }
        self.mutation_busy.set(false);
        true
    }

    pub fn csrf_token(self) -> Option<String> {
        self.session
            .with(|s| s.as_ref().map(|x| x.csrf_token.clone()))
    }
    pub fn has_perm(self, perm: &str) -> bool {
        self.session
            .with(|s| s.as_ref().is_some_and(|x| x.has_perm(perm)))
    }
    pub fn mfa_enrollment_required(self) -> bool {
        self.session
            .with(|s| s.as_ref().is_some_and(|x| x.mfa_enrollment_required))
    }

    pub fn clear_session_state(self) {
        let next_epoch = self.session_epoch.get_untracked().wrapping_add(1);
        let next_route_epoch = self.route_epoch.get_untracked().wrapping_add(1);
        let next_toast_gen = self.toast_generation.get_untracked().wrapping_add(1);
        let next_mut_seq = self.mutation_seq.get_untracked().wrapping_add(1);
        let next_auth_seq = self.auth_seq.get_untracked().wrapping_add(1);
        let next_users_seq = self.users_search_seq.get_untracked().wrapping_add(1);
        let dark = self.dark_mode.get_untracked();
        let toast = self.toast.get_untracked();
        let bootstrap = self.bootstrap.get_untracked();
        let base = self.base_url.get_untracked();
        self.reset_all_defaults();
        self.session_epoch.set(next_epoch);
        self.route_epoch.set(next_route_epoch);
        self.toast_generation.set(next_toast_gen);
        self.mutation_seq.set(next_mut_seq);
        self.auth_seq.set(next_auth_seq);
        self.users_search_seq.set(next_users_seq);
        self.dark_mode.set(dark);
        self.toast.set(toast);
        self.bootstrap.set(bootstrap);
        self.base_url.set(base);
    }

    pub(crate) fn reset_domain_defaults(self, dom: &str) {
        match dom {
            "mail" => {
                self.secret_resend_api_key.set(String::new());
                self.unsaved_mail_from.set("oarchat@localhost".into());
                self.mail_transport_input.set("log".into());
                self.mail_resend_url_input
                    .set("https://api.resend.com/emails".into());
                self.mail_webhook_url_input.set(String::new());
                self.mail_verify_ttl_input.set("15".into());
            }
            "auth" => {
                self.auth_public_reg.set(true);
                self.auth_access_ttl_mins.set("15".into());
                self.auth_min_password.set("8".into());
            }
            "oauth" => {
                self.oauth_google_enabled.set(false);
                self.oauth_google_client_id.set(String::new());
                self.secret_google_client_secret.set(String::new());
            }
            "push" => {
                self.push_delivery_mode.set("direct".into());
                self.push_relay_url.set(String::new());
                self.push_relay_instance_id.set(String::new());
                self.secret_push_relay_auth_secret.set(String::new());
                self.push_vapid_enabled.set(true);
                self.push_vapid_subject
                    .set("mailto:admin@oarchat.com".into());
                self.push_unifiedpush_enabled.set(true);
                self.push_apns_enabled.set(false);
                self.push_apns_env.set("auto".into());
                self.push_bundle_id.set("com.oarchat.app".into());
                self.push_team_id.set(String::new());
                self.push_apns_key_id.set(String::new());
                self.secret_apns_p8_key.set(String::new());
                self.push_fcm_enabled.set(false);
                self.push_fcm_project_id.set(String::new());
                self.secret_fcm_service_account_json.set(String::new());
            }
            "storage" => {
                self.storage_backend.set("local".into());
                self.storage_endpoint.set(String::new());
                self.storage_access_key_id.set(String::new());
                self.storage_bucket.set(String::new());
                self.storage_region.set("auto".into());
                self.storage_max_file_mb.set("512".into());
                self.secret_s3_secret_access_key.set(String::new());
            }
            "messaging" => {
                self.messaging_max_chars.set("10000".into());
                self.messaging_max_attachments.set("10".into());
                self.messaging_presence_ttl.set("90".into());
            }
            "plans" => {
                self.plans_self_hosted_unrestricted.set(false);
                self.plans_cloud_trial_enforced.set(false);
                self.plans_trial_days.set("14".into());
                self.plans_trial_storage_gb.set("10".into());
                self.plans_trial_invite_daily_limit.set("20".into());
                self.plans_grace_period_days.set("7".into());
                self.plans_free_gb.set("5".into());
                self.plans_team_gb.set("100".into());
                self.plans_business_gb.set("500".into());
            }
            "billing" => {
                self.billing_enabled.set(false);
                self.billing_env.set("test".into());
                self.billing_merchant_id.set(String::new());
                self.billing_store_id.set(String::new());
                self.billing_currency.set("USD".into());
                self.billing_founding_cap.set("100".into());
                for s in [
                    self.billing_team_monthly_pid,
                    self.billing_team_yearly_pid,
                    self.billing_team_founding_yearly_pid,
                    self.billing_founding_coupon_id,
                    self.billing_founding_yearly_coupon_id,
                    self.billing_biz_monthly_pid,
                    self.billing_biz_yearly_pid,
                    self.billing_storage_100gb_pid,
                    self.billing_storage_100gb_yearly_pid,
                    self.billing_storage_500gb_pid,
                    self.billing_push_relay_monthly_pid,
                    self.billing_push_relay_yearly_pid,
                    self.billing_sh_pro_monthly_pid,
                    self.billing_sh_pro_yearly_pid,
                    self.billing_sh_biz_yearly_pid,
                    self.billing_webhook_public_key,
                    self.billing_checkout_success_url,
                    self.secret_waffo_private_key,
                ] {
                    s.set(String::new());
                }
            }
            "ratelimit" => {
                self.ratelimit_msg_rpm.set("30".into());
                self.ratelimit_login_rpm.set("10".into());
                self.ratelimit_upload_rpm.set("20".into());
            }
            "release" => {
                self.release_min_version.set("1.0.0".into());
                self.release_macos_latest.set("1.4.2".into());
                self.release_win_latest.set("1.4.2".into());
                self.release_app_base_url
                    .set("http://127.0.0.1:8091".into());
                self.maintenance_active.set(false);
                self.maintenance_banner_input.set(String::new());
            }
            "ops_self" => {
                self.purge_days_input
                    .set(format_soft_deleted_purge_days(None));
                self.ops_audit_retention_input.set("365".into());
                self.ops_slow_ack_ms_input.set("500".into());
                self.ops_session_ttl_input.set("4".into());
                self.ops_require_four_eyes_on_suspend.set(false);
            }
            _ => {}
        }
    }

    pub fn can_access_route(self, route: OpsRoute) -> bool {
        if self.session.with(Option::is_none) {
            return false;
        }
        if route == OpsRoute::StaffAdmins {
            // Self-service "我的安全与 MFA" tab is accessible to every authenticated operator.
            return true;
        }
        self.has_perm(route.read_perm())
    }

    pub fn resolve_permitted_route(self, desired: OpsRoute) -> Option<OpsRoute> {
        if self.mfa_enrollment_required() {
            return None;
        }
        if self.can_access_route(desired) {
            return Some(desired);
        }
        OpsRoute::ALL
            .into_iter()
            .find(|r| self.has_perm(r.read_perm()))
            .or_else(|| {
                self.session
                    .with(Option::is_some)
                    .then_some(OpsRoute::StaffAdmins)
            })
    }

    pub fn is_session_expired_error(err: &OpsApiError) -> bool {
        err.status == 401
            && !matches!(
                err.code.as_str(),
                "login_invalid_credentials" | "invalid_mfa_code"
            )
    }

    pub fn handle_api_error(self, err: &OpsApiError) {
        if Self::is_session_expired_error(err) {
            self.clear_session_state();
            self.show_toast("运维会话已失效，请重新登录", OpsToastTone::Warning);
        } else if err.status == 401 {
            self.show_toast(err.message.clone(), OpsToastTone::Error);
        }
    }
    pub fn report_err(self, err: OpsApiError) {
        if Self::is_session_expired_error(&err) {
            self.handle_api_error(&err)
        } else {
            self.show_toast(err.message, OpsToastTone::Error)
        }
    }
    pub(crate) fn route_browser_path(self, route: OpsRoute) -> String {
        if route == OpsRoute::Config {
            format!("/config/{}", self.active_config_domain.get_untracked())
        } else {
            route.path().into()
        }
    }
    pub fn open_drain_modal(self) {
        self.drain_modal_banner_input
            .set(self.live_maintenance_banner.get_untracked());
        self.drain_modal_open.set(true);
    }
    fn sync_live_drain_from_public(self, pub_cfg: &Value) {
        if let Some(dm) = pub_cfg.get("drain_mode").and_then(Value::as_bool) {
            self.live_drain_mode.set(dm);
        }
        if let Some(b) = pub_cfg.get("maintenance_banner").and_then(Value::as_str) {
            self.live_maintenance_banner.set(b.to_string());
        }
    }
    pub(crate) fn apply_config_domain_mutation_result(self, dom: &str, val: &Value) {
        let new_ver = val.get("version").and_then(Value::as_i64);
        let new_pub = val.get("config_public").filter(|v| v.is_object()).cloned();
        let new_masked = val.get("secrets_masked").filter(|v| v.is_object()).cloned();
        if new_ver.is_none() && new_pub.is_none() {
            return;
        }
        let mut all = self.configs.get_untracked().unwrap_or_default();
        let entry = all
            .domains
            .entry(dom.to_string())
            .or_insert_with(|| OpsDomainSnapshot {
                config_public: json!({}),
                secrets_masked: json!({}),
                version: 0,
                updated_at: None,
            });
        if let Some(v) = new_ver {
            entry.version = v;
        }
        if let Some(ref p) = new_pub {
            entry.config_public = p.clone();
        }
        if let Some(ref m) = new_masked {
            entry.secrets_masked = m.clone();
        }
        if dom == "release" {
            self.sync_live_drain_from_public(&entry.config_public);
        }
        self.configs.set(Some(all.clone()));
        config_view::hydrate_domain(self, &all, dom);
    }
    pub fn users_backend_filter(ui_filter: &str) -> &'static str {
        match ui_filter {
            "active" => "active",
            "locked" => "locked",
            "deactivated" => "deactivated",
            "github" => "github",
            _ => "all",
        }
    }
    pub fn build_users_search_path(raw_q: &str, ui_filter: &str) -> String {
        let q = raw_q.trim();
        let bf = Self::users_backend_filter(ui_filter);
        if q.is_empty() && bf == "all" {
            return "/ops/v1/users".to_string();
        }
        let mut params = Vec::new();
        if !q.is_empty() {
            params.push(format!("q={}", encode_query_component(q)));
        }
        params.push(format!("filter={bf}"));
        format!("/ops/v1/users?{}", params.join("&"))
    }
    pub fn schedule_users_search(self, debounce_ms: u64, surface_error: bool) {
        if self.mfa_enrollment_required() || !self.has_perm("user_read") {
            return;
        }
        let seq = self.bump_users_search_seq();
        let epoch = self.current_session_epoch();
        let base = self.base_url.get_untracked();
        Owner::detached().run(move || {
            spawn(async move {
                if debounce_ms > 0 {
                    nsh_core::prelude::timer(std::time::Duration::from_millis(debounce_ms)).await;
                }
                if !self.is_session_epoch(epoch)
                    || self.users_search_seq.get_untracked() != seq
                    || self.route.get_untracked() != OpsRoute::UsersRecovery
                {
                    return;
                }
                let path = Self::build_users_search_path(
                    &self.user_search_query.get_untracked(),
                    &self.users_status_filter.get_untracked(),
                );
                self.users_searching.set(true);
                let res = get_ops::<OpsListResponse<OpsUserItem>>(&base, &path).await;
                if !self.is_session_epoch(epoch)
                    || self.users_search_seq.get_untracked() != seq
                    || self.route.get_untracked() != OpsRoute::UsersRecovery
                {
                    return;
                }
                self.users_searching.set(false);
                match res {
                    Ok(list) => self.users.set(list.items),
                    Err(e) => {
                        if Self::is_session_expired_error(&e) {
                            self.handle_api_error(&e);
                        } else if surface_error {
                            self.show_toast(e.message, OpsToastTone::Error);
                        }
                    }
                }
            });
        });
    }
    pub fn toggle_theme(self) {
        let next = !self.dark_mode.get();
        self.dark_mode.set(next);
        let (k, sc) = if next {
            ("dark", Appearance::Dark)
        } else {
            ("light", Appearance::Light)
        };
        let _ = nsh_core::storage::Storage::set_item("oarchat.ops.theme", k);
        set_color_scheme(sc);
    }
    fn set_route(self, r: OpsRoute) {
        self.active_drawer.set(None);
        self.pending_confirm.set(None);
        self.pending_sponsor.set(None);
        self.pending_revoke_jti.set(None);
        self.cmd_palette_open.set(false);
        self.create_operator_modal_open.set(false);
        self.issue_license_modal_open.set(false);
        self.config_review_modal_open.set(false);
        self.drain_modal_open.set(false);
        self.logout_confirm_open.set(false);
        self.users_searching.set(false);
        self.bump_users_search_seq();
        self.route.set(r);
        self.bump_route_epoch();
    }
    pub fn navigate(self, target: OpsRoute) {
        let Some(allowed) = self.resolve_permitted_route(target) else {
            return;
        };
        self.set_route(allowed);
        sync_browser_path(&self.route_browser_path(allowed));
        self.refresh_active_route();
    }
    pub fn navigate_config_domain(self, domain: &str) {
        if !self.has_perm("cfg_read") {
            return;
        }
        self.active_config_domain.set(domain.into());
        self.navigate(OpsRoute::Config);
    }
    pub fn select_config_domain(self, domain: &str) {
        if !self.has_perm("cfg_read") {
            return;
        }
        let changed = self.active_config_domain.get_untracked() != domain;
        self.active_config_domain.set(domain.into());
        if changed && self.route.get_untracked() == OpsRoute::Config {
            sync_browser_path(&format!("/config/{domain}"));
        }
    }
    pub fn refresh_session(self) {
        let base = self.base_url.get();
        let epoch = self.current_session_epoch();
        Owner::detached().run(move || {
            spawn(async move {
                if let Ok(sess) = get_ops::<OperatorSession>(&base, "/ops/v1/auth/me").await {
                    if !self.is_session_epoch(epoch) {
                        return;
                    }
                    if self.mail_probe_to_input.get().trim().is_empty() {
                        self.mail_probe_to_input.set(sess.operator.email.clone());
                    }
                    let cur = self.route.get();
                    let allowed_cur =
                        cur == OpsRoute::StaffAdmins || sess.has_perm(cur.read_perm());
                    if !allowed_cur
                        && let Some(first) = OpsRoute::ALL
                            .into_iter()
                            .find(|r| sess.has_perm(r.read_perm()))
                    {
                        self.route.set(first);
                        self.bump_route_epoch();
                        replace_browser_path(&self.route_browser_path(first));
                    }
                    let needs_mfa = sess.mfa_enrollment_required;
                    self.session.set(Some(sess));
                    if !needs_mfa {
                        self.refresh_active_route();
                    }
                } else if let Ok(st) = get_ops(&base, "/ops/v1/auth/bootstrap-status").await {
                    if !self.is_session_epoch(epoch) {
                        return;
                    }
                    self.bootstrap.set(Some(st));
                }
            });
        });
    }

    pub fn bootstrap_session(self) {
        self.refresh_session();
    }
    pub fn refresh_active_route(self) {
        self.refresh_active_route_inner_with_force(false, None);
    }
    pub fn refresh_with_feedback(self) {
        self.refresh_active_route_inner_with_force(true, None);
    }
    pub fn hydrate_config_inputs(self, cfg: &OpsAllConfigsResponse) {
        config_view::hydrate_domains(self, cfg);
    }

    pub(crate) async fn req_json(
        self,
        method: &str,
        path: &str,
        body: Value,
    ) -> Result<Value, OpsApiError> {
        let (base, csrf) = (self.base_url.get(), self.csrf_token());
        ops_request_json(&base, method, path, csrf.as_deref(), Some(&body)).await
    }

    async fn load_list_if_current<T>(
        self,
        epoch: u64,
        route_epoch: u64,
        expected_route: OpsRoute,
        base: &str,
        path: &str,
        slot: Signal<Vec<T>>,
    ) -> Result<(), OpsApiError>
    where
        T: DeserializeOwned + 'static,
    {
        let list = get_ops::<OpsListResponse<T>>(base, path).await?;
        if self.is_route_refresh_current(epoch, route_epoch, expected_route) {
            slot.set(list.items);
        }
        Ok(())
    }

    fn apply_overview_response(self, ov: OpsOverviewResponse) {
        self.live_drain_mode.set(ov.config_summary.drain_mode);
        self.live_maintenance_banner
            .set(ov.config_summary.maintenance_banner.clone());
        self.mail_outbox_loaded.set(false);
        self.security_fresher_than_overview.set(false);
        self.overview.set(Some(ov));
    }

    fn refresh_active_route_inner_with_force(
        self,
        emit_ok: bool,
        force_config_domain: Option<String>,
    ) {
        if self.mfa_enrollment_required() {
            return;
        }
        let (cur, b) = (self.route.get(), self.base_url.get());
        if !self.can_access_route(cur) {
            return;
        }
        let epoch = self.current_session_epoch();
        let route_epoch = self.bump_route_epoch();
        let users_search_seq = if cur == OpsRoute::UsersRecovery {
            self.users_searching.set(false);
            self.bump_users_search_seq()
        } else {
            self.current_users_search_seq()
        };
        Owner::detached().run(move || {
            spawn(async move {
                let res = match cur {
                    OpsRoute::Overview => {
                        let ov = match get_ops::<OpsOverviewResponse>(&b, "/ops/v1/overview").await
                        {
                            Ok(ov) => ov,
                            Err(e) => {
                                if Self::is_session_expired_error(&e)
                                    && self.is_session_epoch(epoch)
                                {
                                    self.handle_api_error(&e);
                                } else if self.is_route_refresh_current(epoch, route_epoch, cur)
                                    && emit_ok
                                {
                                    self.show_toast(e.message, OpsToastTone::Error);
                                }
                                return;
                            }
                        };
                        if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                            return;
                        }
                        self.apply_overview_response(ov);

                        // Best-effort secondary enrichment for Attention Inbox & Recent Audit preview.
                        if self.has_perm("audit_read") {
                            if let Err(e) = self
                                .load_list_if_current(
                                    epoch,
                                    route_epoch,
                                    cur,
                                    &b,
                                    "/ops/v1/audit-logs",
                                    self.audit_logs,
                                )
                                .await
                                && Self::is_session_expired_error(&e)
                                && self.is_session_epoch(epoch)
                            {
                                return self.handle_api_error(&e);
                            }
                            if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                                return;
                            }
                        }
                        if self.has_perm("ws_read") {
                            if let Err(e) = self
                                .load_list_if_current(
                                    epoch,
                                    route_epoch,
                                    cur,
                                    &b,
                                    "/ops/v1/workspaces/suspend-approvals",
                                    self.suspend_approvals,
                                )
                                .await
                                && Self::is_session_expired_error(&e)
                                && self.is_session_epoch(epoch)
                            {
                                return self.handle_api_error(&e);
                            }
                            if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                                return;
                            }
                        }
                        if self.has_perm("user_read") {
                            if let Err(e) = self
                                .load_list_if_current(
                                    epoch,
                                    route_epoch,
                                    cur,
                                    &b,
                                    "/ops/v1/users/recovery-approvals",
                                    self.recovery_approvals,
                                )
                                .await
                                && Self::is_session_expired_error(&e)
                                && self.is_session_epoch(epoch)
                            {
                                return self.handle_api_error(&e);
                            }
                            if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                                return;
                            }
                        }
                        if self.has_perm("cfg_read") {
                            match get_ops::<OpsLicensePanelResponse>(&b, "/ops/v1/license").await {
                                Ok(panel) => {
                                    if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                                        return;
                                    }
                                    self.license_panel.set(Some(panel));
                                }
                                Err(e) => {
                                    if Self::is_session_expired_error(&e)
                                        && self.is_session_epoch(epoch)
                                    {
                                        return self.handle_api_error(&e);
                                    }
                                }
                            }
                        }
                        Ok(())
                    }
                    OpsRoute::Config => get_ops::<OpsAllConfigsResponse>(&b, "/ops/v1/config")
                        .await
                        .map(|cfg| {
                            if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                                return;
                            }
                            if let Some(rel) = cfg.domains.get("release") {
                                self.sync_live_drain_from_public(&rel.config_public);
                            }
                            config_view::hydrate_domains_preserving_dirty(
                                self,
                                &cfg,
                                force_config_domain.as_deref(),
                            );
                            self.configs.set(Some(cfg));
                        }),
                    OpsRoute::License => get_ops::<OpsLicensePanelResponse>(&b, "/ops/v1/license")
                        .await
                        .map(|panel| {
                            if self.is_route_refresh_current(epoch, route_epoch, cur) {
                                self.license_panel.set(Some(panel));
                            }
                        }),
                    OpsRoute::MailOutbox => {
                        let mail_res = self
                            .load_list_if_current(
                                epoch,
                                route_epoch,
                                cur,
                                &b,
                                "/ops/v1/mail-outbox",
                                self.mail_outbox,
                            )
                            .await;
                        if mail_res.is_ok()
                            && self.is_route_refresh_current(epoch, route_epoch, cur)
                        {
                            self.mail_outbox_loaded.set(true);
                        }
                        mail_res
                    }
                    OpsRoute::Tenants => {
                        let ws_res = self
                            .load_list_if_current(
                                epoch,
                                route_epoch,
                                cur,
                                &b,
                                "/ops/v1/workspaces",
                                self.workspaces,
                            )
                            .await;
                        if let Err(ref e) = ws_res
                            && Self::is_session_expired_error(e)
                            && self.is_session_epoch(epoch)
                        {
                            return self.handle_api_error(e);
                        }
                        if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                            return;
                        }
                        if let Err(e) = self
                            .load_list_if_current(
                                epoch,
                                route_epoch,
                                cur,
                                &b,
                                "/ops/v1/workspaces/suspend-approvals",
                                self.suspend_approvals,
                            )
                            .await
                        {
                            if Self::is_session_expired_error(&e) && self.is_session_epoch(epoch) {
                                return self.handle_api_error(&e);
                            }
                            if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                                return;
                            }
                            self.suspend_approvals.set(Vec::new());
                        }
                        ws_res
                    }
                    OpsRoute::UsersRecovery => {
                        let users_res = if self.is_users_refresh_current(
                            epoch,
                            route_epoch,
                            cur,
                            users_search_seq,
                        ) {
                            let users_path = Self::build_users_search_path(
                                &self.user_search_query.get_untracked(),
                                &self.users_status_filter.get_untracked(),
                            );
                            match get_ops::<OpsListResponse<OpsUserItem>>(&b, &users_path).await {
                                Ok(list) => {
                                    if self.is_users_refresh_current(
                                        epoch,
                                        route_epoch,
                                        cur,
                                        users_search_seq,
                                    ) {
                                        self.users.set(list.items);
                                    }
                                    Ok(())
                                }
                                Err(e) => {
                                    if Self::is_session_expired_error(&e)
                                        && self.is_session_epoch(epoch)
                                    {
                                        return self.handle_api_error(&e);
                                    }
                                    if self.is_users_refresh_current(
                                        epoch,
                                        route_epoch,
                                        cur,
                                        users_search_seq,
                                    ) {
                                        Err(e)
                                    } else {
                                        Ok(())
                                    }
                                }
                            }
                        } else {
                            Ok(())
                        };
                        if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                            return;
                        }
                        if let Err(e) = self
                            .load_list_if_current(
                                epoch,
                                route_epoch,
                                cur,
                                &b,
                                "/ops/v1/users/recovery-approvals",
                                self.recovery_approvals,
                            )
                            .await
                        {
                            if Self::is_session_expired_error(&e) && self.is_session_epoch(epoch) {
                                return self.handle_api_error(&e);
                            }
                            if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                                return;
                            }
                            self.recovery_approvals.set(Vec::new());
                        }
                        users_res
                    }
                    OpsRoute::SecurityOps => get_ops::<OpsSecurityResponse>(&b, "/ops/v1/security")
                        .await
                        .map(|s| {
                            if self.is_route_refresh_current(epoch, route_epoch, cur) {
                                self.security.set(Some(s));
                                self.security_fresher_than_overview.set(true);
                            }
                        }),
                    OpsRoute::StaffAdmins => {
                        if self.has_perm("staff_read") {
                            if let Err(e) = self
                                .load_list_if_current(
                                    epoch,
                                    route_epoch,
                                    cur,
                                    &b,
                                    "/ops/v1/operators",
                                    self.operators,
                                )
                                .await
                            {
                                if Self::is_session_expired_error(&e)
                                    && self.is_session_epoch(epoch)
                                {
                                    return self.handle_api_error(&e);
                                }
                                if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                                    return;
                                }
                                self.operators.set(Vec::new());
                            }
                            if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                                return;
                            }
                        } else {
                            self.operators.set(Vec::new());
                        }
                        if self.has_perm("audit_read") {
                            self.load_list_if_current(
                                epoch,
                                route_epoch,
                                cur,
                                &b,
                                "/ops/v1/audit-logs",
                                self.audit_logs,
                            )
                            .await
                        } else {
                            self.audit_logs.set(Vec::new());
                            Ok(())
                        }
                    }
                };
                if let Err(ref e) = res
                    && Self::is_session_expired_error(e)
                    && self.is_session_epoch(epoch)
                {
                    return self.handle_api_error(e);
                }
                if !self.is_route_refresh_current(epoch, route_epoch, cur) {
                    return;
                }
                match res {
                    Ok(()) => {
                        self.synced_ready.set(true);
                        if emit_ok {
                            self.show_toast("运维视图数据已刷新", OpsToastTone::Info);
                        }
                    }
                    Err(e) if emit_ok => self.show_toast(e.message, OpsToastTone::Error),
                    _ => {}
                }
            });
        });
    }

    pub fn set_maintenance_drain_mode(self, enable: bool) {
        if !self.has_perm("drain") && !self.has_perm("cfg_trust") {
            return self.show_toast("当前角色缺少 drain 维护排空权限", OpsToastTone::Error);
        }
        let Some((epoch, seq)) = self.begin_mutation() else {
            return;
        };
        let base = self.base_url.get_untracked();
        let banner = self.drain_modal_banner_input.get_untracked();
        Owner::detached().run(move || {
            spawn(async move {
                let err_m = "无法读取当前 release 配置版本，操作已中止";
                let all_cfg = match get_ops::<OpsAllConfigsResponse>(&base, "/ops/v1/config").await
                {
                    Ok(c) => c,
                    Err(e) => {
                        if !self.finish_mutation(epoch, seq) {
                            return;
                        }
                        if Self::is_session_expired_error(&e) {
                            return self.handle_api_error(&e);
                        }
                        return self.show_toast(err_m, OpsToastTone::Error);
                    }
                };
                if !self.is_mutation_current(epoch, seq) {
                    return;
                }
                let ex = all_cfg.domains.get("release");
                let mut merged = ex.map_or_else(|| json!({}), |d| d.config_public.clone());
                if let Some(obj) = merged.as_object_mut() {
                    obj.insert("drain_mode".into(), json!(enable));
                    if enable {
                        obj.insert("maintenance_banner".into(), json!(banner.trim()));
                    }
                }
                let reason = ["关闭全站维护排空广播", "开启全站维护排空广播"][enable as usize];
                let body = json!({
                    "expected_version": ex.map(|d| d.version),
                    "config_public": merged,
                    "secrets": {},
                    "ticket_id": "OPS-DRAIN",
                    "reason": reason,
                });
                match self.req_json("PUT", "/ops/v1/config/release", body).await {
                    Ok(val) => {
                        if !self.finish_mutation(epoch, seq) {
                            return;
                        }
                        self.drain_modal_open.set(false);
                        self.live_drain_mode.set(enable);
                        if enable {
                            self.live_maintenance_banner.set(banner.trim().to_string());
                        }
                        if let Some(pub_cfg) = val.get("config_public").filter(|v| v.is_object()) {
                            self.sync_live_drain_from_public(pub_cfg);
                        }
                        // Update cached server snapshot for `release`, but NEVER overwrite an
                        // unsaved `/config/release` draft (e.g., version numbers / base URL)!
                        let release_dirty =
                            !config_view::compute_domain_diffs(self, "release").is_empty();
                        if release_dirty {
                            let new_ver = val.get("version").and_then(Value::as_i64);
                            let new_pub =
                                val.get("config_public").filter(|v| v.is_object()).cloned();
                            let new_masked =
                                val.get("secrets_masked").filter(|v| v.is_object()).cloned();
                            if new_ver.is_some() || new_pub.is_some() {
                                self.configs.update(|opt| {
                                    let cfg =
                                        opt.get_or_insert_with(OpsAllConfigsResponse::default);
                                    let entry =
                                        cfg.domains.entry("release".into()).or_insert_with(|| {
                                            OpsDomainSnapshot {
                                                config_public: json!({}),
                                                secrets_masked: json!({}),
                                                version: 0,
                                                updated_at: None,
                                            }
                                        });
                                    if let Some(v) = new_ver {
                                        entry.version = v;
                                    }
                                    if let Some(p) = new_pub {
                                        entry.config_public = p;
                                    }
                                    if let Some(m) = new_masked {
                                        entry.secrets_masked = m;
                                    }
                                });
                            }
                        } else {
                            self.apply_config_domain_mutation_result("release", &val);
                        }
                        let (m, t) = [
                            ("维护排空广播已关闭", OpsToastTone::Success),
                            ("维护排空广播已开启", OpsToastTone::Warning),
                        ][enable as usize];
                        self.show_toast(m, t);
                        self.refresh_active_route_inner_with_force(false, None);
                    }
                    Err(e) => {
                        if !self.finish_mutation(epoch, seq) {
                            return;
                        }
                        self.report_err(e);
                    }
                }
            });
        });
    }

    fn spawn_probe(
        self,
        path: &'static str,
        body: Value,
        slot: Signal<Option<String>>,
        meta: ProbeMeta,
    ) {
        let epoch = self.current_session_epoch();
        Owner::detached().run(move || {
            spawn(async move {
                match self.req_json("POST", path, body).await {
                    Ok(_) => {
                        if !self.is_session_epoch(epoch) {
                            return;
                        }
                        slot.set(Some(meta.0.into()));
                        self.show_toast(meta.1, meta.2);
                    }
                    Err(e) => {
                        if !self.is_session_epoch(epoch) {
                            return;
                        }
                        if Self::is_session_expired_error(&e) {
                            self.handle_api_error(&e);
                        } else {
                            slot.set(Some(format!("{}：{}", meta.3, e.message)));
                            self.show_toast(e.message, OpsToastTone::Error);
                        }
                    }
                }
            });
        });
    }

    pub fn run_mail_probe(self) {
        let t = self.mail_probe_to_input.get();
        let def = || {
            self.session
                .get()
                .map_or_else(|| "ops@oarchat.com".into(), |s| s.operator.email)
        };
        let to = Some(t.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(def);
        let m = (
            "邮件通道连通性检测正常",
            "测试邮件已投递",
            OpsToastTone::Success,
            "邮件探测失败",
        );
        self.spawn_probe(
            "/ops/v1/config/mail/test-send",
            json!({ "to": to, "kind": "probe" }),
            self.mail_probe_result,
            m,
        );
    }

    def_probes! {
        run_push_probe("/ops/v1/config/push/test", push_probe_result, "APNs 凭据校验通过", "APNs 探测完成", Info, "APNs 探测失败");
        run_fcm_probe("/ops/v1/config/push/test-fcm", push_probe_result, "Google FCM OAuth2 凭据校验通过", "FCM 探测通过", Success, "FCM 探测失败");
        run_storage_probe("/ops/v1/config/storage/probe", storage_probe_result, "对象存储连通性探测通过", "对象存储探测通过", Success, "对象存储探测失败");
        run_billing_probe("/ops/v1/config/billing/probe", billing_probe_result, "计费通道 (Waffo) 连通性探测通过", "计费通道探测通过", Success, "计费探测失败");
    }

    pub fn run_storage_gc(self) {
        views::run_gc_request(self);
    }

    pub(crate) fn queue_storage_gc_confirm(self) {
        if !self.has_perm("security") {
            return self.show_toast("当前角色缺少 security 运维权限", OpsToastTone::Error);
        }
        if self.mutation_busy.get_untracked() {
            return;
        }
        self.pending_confirm.set(Some(PendingConfirm::custom(
            "确认执行存储孤儿租约 GC？",
            "将扫描并物理清理已过期的孤儿对象存储文件与租约记录，此操作不可撤销。",
            "确认执行 GC",
            true,
            PendingConfirmAction::RunStorageGc,
        )));
    }

    pub(crate) fn queue_close_maintenance_confirm(self) {
        if !self.has_perm("drain") && !self.has_perm("cfg_trust") {
            return self.show_toast("当前角色缺少 drain 维护排空权限", OpsToastTone::Error);
        }
        if self.mutation_busy.get_untracked() {
            return;
        }
        self.pending_confirm.set(Some(PendingConfirm::custom(
            "确认关闭全站维护排空广播？",
            "关闭后将立即撤下客户端维护横幅并恢复全集群正常对外流量状态。",
            "确认关闭广播",
            false,
            PendingConfirmAction::CloseMaintenanceDrain,
        )));
    }

    pub fn run_mutation(self, m: &str, ep: &str, body: Value, ok: &str, tone: OpsToastTone) {
        self.mutate_on_ok(m, ep, body, ok, tone, Vec::new(), None);
    }

    pub(crate) fn mutate(
        self,
        m: &str,
        ep: &str,
        body: Value,
        ok: &str,
        tone: OpsToastTone,
        clr: Vec<Signal<String>>,
    ) {
        self.mutate_on_ok(m, ep, body, ok, tone, clr, None);
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn mutate_on_ok(
        self,
        m: &str,
        ep: &str,
        body: Value,
        ok: &str,
        tone: OpsToastTone,
        clr: Vec<Signal<String>>,
        on_ok: Option<Box<dyn FnOnce()>>,
    ) {
        let Some((epoch, seq)) = self.begin_mutation() else {
            return;
        };
        let (m, path, msg) = (m.to_string(), ep.to_string(), ok.to_string());
        Owner::detached().run(move || {
            spawn(async move {
                match self.req_json(&m, &path, body).await {
                    Ok(val) => {
                        if !self.finish_mutation(epoch, seq) {
                            return;
                        }
                        for sig in clr {
                            sig.set(String::new());
                        }
                        if let Some(cb) = on_ok {
                            cb();
                        }
                        let force_dom = config_domain_from_mutation_path(&path);
                        if let Some(ref dom) = force_dom {
                            self.apply_config_domain_mutation_result(dom, &val);
                        }
                        let pending_approval = val
                            .get("requires_approval")
                            .and_then(Value::as_bool)
                            .unwrap_or(false)
                            || val.get("status").and_then(Value::as_str) == Some("pending");
                        if pending_approval {
                            self.show_toast(
                                "已提交四眼复核审批队列，需第二名管理员批准后生效",
                                OpsToastTone::Warning,
                            );
                        } else if let Some(fail) = email_delivery_failure_toast(&val) {
                            self.show_toast(fail.text, fail.tone);
                        } else {
                            self.show_toast(msg, tone);
                        }
                        self.refresh_active_route_inner_with_force(false, force_dom);
                    }
                    Err(e) => {
                        if !self.finish_mutation(epoch, seq) {
                            return;
                        }
                        self.report_err(e);
                    }
                }
            });
        });
    }
}

#[native_module("oarchat-ops-console/native")]
fn native(registry: &mut Registry) {
    registry.register::<OpsConsoleRoot>();
}

#[component]
pub fn OpsConsoleRoot() -> impl IntoElement {
    st!(nsh_core::element::desktop::window(); id("main"), content(ops_console_view))
}

#[component]
pub fn OpsConsoleApp() -> impl IntoElement {
    ops_console_view()
}

fn render_drain_banner(state: OpsConsoleState) -> View {
    let lbl = move || {
        let m = state.live_maintenance_banner.get();
        if m.trim().is_empty() {
            "维护排空广播已开启：客户端正在显示维护横幅".into()
        } else {
            format!("维护排空广播已开启：{m}")
        }
    };
    let cls = move || {
        busy_btn(
            "btnCloseMaintenance",
            "关闭广播",
            "关闭中…",
            V::Secondary,
            state.mutation_busy,
            move || state.queue_close_maintenance_confirm(),
        )
    };
    ui_row(10.0)
        .test_id("ops-maintenance-banner")
        .w_full()
        .px(px(20.0))
        .py(px(9.0))
        .bg(P::amber_soft())
        .border_b_1()
        .border_color(P::amber_border())
        .justify_between()
        .child(
            ui_row(8.0)
                .flex_1()
                .child(tide_icon(TideIcon::AlertTriangle, 14.5, P::amber_text()))
                .child(ui_txt(
                    lbl,
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    P::amber_text(),
                )),
        )
        .child(when(
            move || state.has_perm("drain") || state.has_perm("cfg_trust"),
            cls,
        ))
}

fn route_badge(state: OpsConsoleState, item: OpsRoute) -> Option<(String, PillTone)> {
    match item {
        OpsRoute::Tenants => {
            let n = state
                .suspend_approvals
                .with(|v| v.iter().filter(|a| a.status == "pending").count());
            (n > 0).then(|| (n.to_string(), PillTone::Amber))
        }
        OpsRoute::UsersRecovery => {
            let n = state
                .recovery_approvals
                .with(|v| v.iter().filter(|a| a.status == "pending").count());
            (n > 0).then(|| (n.to_string(), PillTone::Amber))
        }
        OpsRoute::MailOutbox => {
            let n = if state.mail_outbox_loaded.get() {
                state.mail_outbox.with(|v| {
                    v.iter()
                        .filter(|i| views::is_failed_mail_status(&i.status))
                        .count() as i64
                })
            } else {
                state.overview.with(|ov| {
                    ov.as_ref()
                        .map_or(0, |x| x.mail_outbox.retrying + x.mail_outbox.abandoned)
                })
            };
            (n > 0).then(|| (n.to_string(), PillTone::Red))
        }
        OpsRoute::SecurityOps => {
            let n = if state.security_fresher_than_overview.get()
                && state.security.with(Option::is_some)
            {
                state.security.with(|sec| {
                    sec.as_ref().map_or(0, |s| {
                        let stale = s
                            .storage_leases
                            .iter()
                            .filter(|l| {
                                l.get("state").and_then(Value::as_str) == Some("stale_lease")
                            })
                            .count();
                        (s.abuse_hits.len() + stale) as i64
                    })
                })
            } else {
                state.overview.with(|ov| {
                    ov.as_ref()
                        .map_or(0, |x| x.abuse_hits_count + x.storage.stale_leases)
                })
            };
            (n > 0).then(|| (n.to_string(), PillTone::Amber))
        }
        OpsRoute::License => {
            let in_grace = state
                .license_panel
                .with(|p| p.as_ref().is_some_and(|x| x.active.in_grace_period));
            in_grace.then(|| ("宽限".to_string(), PillTone::Amber))
        }
        _ => None,
    }
}

fn render_authed_shell(state: OpsConsoleState) -> View {
    // 1. Left Navigation Rail (directly on warm Alabaster / Obsidian canvas)
    let env_pill = dynamic(move || {
        let drain = state.live_drain_mode.get();
        let env_str = state.session.with(|s| {
            s.as_ref()
                .map(|x| x.app_env.as_str())
                .unwrap_or("prod")
                .to_ascii_uppercase()
        });
        let label = if drain {
            "DRAIN".to_string()
        } else if env_str.starts_with("PROD") {
            "PROD".to_string()
        } else if env_str.starts_with("DEV") {
            "DEV".to_string()
        } else {
            env_str
        };
        status_pill(
            label,
            if drain {
                PillTone::Amber
            } else {
                PillTone::Green
            },
            true,
        )
    });

    let brand_header = ui_row(8.0)
        .w_full()
        .px(px(6.0))
        .py(px(4.0))
        .justify_between()
        .child(
            ui_row(9.0)
                .child(
                    view()
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded(px(8.0))
                        .bg(P::ink())
                        .items_center()
                        .justify_center()
                        .child(oarchat_brand_mark(16.0, P::on_ink())),
                )
                .child(
                    ui_col(0.0)
                        .child(txt_sb("OarChat Ops", T::SUBHEAD, P::ink()))
                        .child(txt("Official Ops Console", T::MICRO, P::ink3())),
                ),
        )
        .child(env_pill);

    // Integrated ⌘K Command Trigger inside sidebar (hidden/blocked under mandatory MFA gate)
    let cmd_trigger = when(
        move || !state.mfa_enrollment_required(),
        move || {
            ui_pressable("btnOpsCmdK", move || {
                if state.mfa_enrollment_required() || state.has_modal_above_drawer() {
                    return;
                }
                state.cmd_query.set(String::new());
                state.cmd_palette_open.set(true);
            })
            .w_full()
            .h(px(34.0))
            .px(px(10.0))
            .rounded(px(R::SM))
            .bg(P::well())
            .border_1()
            .border_color(P::transparent())
            .hover(|s| s.bg(P::surface()).border_color(P::line_strong()))
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                ui_row(7.0)
                    .child(tide_icon(TideIcon::Search, 13.5, P::ink3()))
                    .child(txt("快速跳转或执行命令…", T::CAPTION, P::ink3())),
            )
            .child(
                view()
                    .px(px(5.0))
                    .py(px(1.5))
                    .rounded(px(5.0))
                    .bg(P::keycap_bg())
                    .border_1()
                    .border_color(P::line_strong())
                    .child(mono("⌘K", T::MICRO, P::ink3())),
            )
        },
    );

    // Per-domain memoized dirty indicators so editing one domain NEVER recomputes the other 10
    // or rebuilds the sidebar navigation tree on every keystroke.
    let domain_dirty_memos: Vec<_> = CONFIG_DOMAINS
        .iter()
        .map(|&(dom, _)| {
            computed(move || !config_view::compute_domain_diffs(state, dom).is_empty())
        })
        .collect();
    let any_config_dirty = computed(move || domain_dirty_memos.iter().any(|m| m.get()));

    // 4 Grouped Navigation Sections
    let nav_groups = dynamic(move || {
        let cur_route = state.route.get();
        let mfa_locked = state.mfa_enrollment_required();
        let mut container = ui_col(12.0).w_full();
        for &(group_lbl, items) in &NAV_GROUPS {
            let visible: Vec<OpsRoute> = items
                .iter()
                .copied()
                .filter(|r| !mfa_locked && state.has_perm(r.read_perm()))
                .collect();
            if visible.is_empty() {
                continue;
            }
            let mut gcol =
                ui_col(2.0)
                    .w_full()
                    .child(view().px(px(10.0)).pb(px(3.0)).child(txt_sb(
                        group_lbl.to_string(),
                        T::MICRO,
                        P::ink3(),
                    )));
            for item in visible {
                let is_act = cur_route == item;
                let id = format!("ops-nav-{}", item.path().trim_start_matches('/'));
                let left = ui_row(9.0)
                    .flex_1()
                    .child(tide_icon(
                        item.icon(),
                        15.0,
                        if is_act { P::accent() } else { P::ink3() },
                    ))
                    .child(ui_txt(
                        item.label(),
                        T::SUBHEAD,
                        if is_act {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        if is_act { P::ink() } else { P::ink2() },
                    ));
                let trailing = if item == OpsRoute::Config {
                    view().child(when(
                        move || any_config_dirty.get(),
                        move || {
                            view()
                                .test_id("ops-nav-config-dirty-dot")
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded(px(R::FULL))
                                .bg(P::accent())
                        },
                    ))
                } else {
                    view().child(dynamic(move || {
                        if let Some((b_txt, b_tone)) = route_badge(state, item) {
                            count_chip(b_txt, b_tone)
                        } else {
                            view()
                        }
                    }))
                };
                let mut row_btn = ui_pressable(&id, move || state.navigate(item))
                    .w_full()
                    .h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .border_1()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(left)
                    .child(trailing);
                row_btn = if is_act {
                    row_btn
                        .bg(P::surface())
                        .border_color(P::line())
                        .shadow_2xs()
                } else {
                    row_btn
                        .bg(P::transparent())
                        .border_color(P::transparent())
                        .hover(|s| s.bg(P::well()))
                };
                gcol = gcol.child(row_btn);
            }
            container = container.child(gcol);
        }
        container
    });

    // Bottom Privacy Posture + Operator Profile Card + Safe Logout
    let privacy_pill = ui_row(7.0)
        .w_full()
        .px(px(9.0))
        .py(px(6.0))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(tide_icon(TideIcon::Shield, 13.0, P::accent()))
        .child(txt("Zero-Content-Peek · 仅元数据", T::MICRO, P::ink2()));

    let operator_card = dynamic(move || {
        let (name, role, mfa) = state.session.with(|s| {
            s.as_ref().map_or_else(
                || ("Operator".to_string(), "OPS".to_string(), false),
                |x| {
                    (
                        x.operator.display_name.clone(),
                        x.operator.role.to_ascii_uppercase(),
                        x.operator.mfa_enabled,
                    )
                },
            )
        });
        let initials: String = name
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .take(2)
            .collect::<String>()
            .to_ascii_uppercase();
        let initials = if initials.is_empty() {
            "OP".into()
        } else {
            initials
        };
        let av = view()
            .w(px(28.0))
            .h(px(28.0))
            .rounded(px(8.0))
            .bg(P::brand_surface())
            .items_center()
            .justify_center()
            .child(txt_sb(initials, 11.0, P::on_brand()));
        let info = ui_pressable("btnOpAccountMfa", move || {
            state.staff_tab.set("mfa".into());
            state.navigate(OpsRoute::StaffAdmins);
        })
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(av)
        .child(
            ui_col(0.0)
                .min_w(px(0.0))
                .child(txt_sb(name, T::CAPTION, P::ink()).truncate())
                .child(
                    ui_row(4.0)
                        .child(mono(role, T::MICRO, P::ink3()))
                        .child(txt("·", T::MICRO, P::ink3()))
                        .child(txt(
                            if mfa { "MFA 已启用" } else { "未绑 MFA" },
                            10.0,
                            if mfa { P::green() } else { P::amber_text() },
                        )),
                ),
        );
        ui_row(6.0)
            .w_full()
            .px(px(6.0))
            .py(px(5.0))
            .rounded(px(R::SM))
            .justify_between()
            .hover(|s| s.bg(P::well()))
            .child(info)
            .child(ui_icon_btn(
                "btnOpsLogout",
                TideIcon::LogOut,
                14.0,
                28.0,
                7.0,
                P::ink2(),
                false,
                move || state.logout_confirm_open.set(true),
            ))
    });

    let rail = ui_col(10.0)
        .w(px(244.0))
        .h_full()
        .pl(px(12.0))
        .pr(px(10.0))
        .py(px(12.0))
        .child(brand_header)
        .child(cmd_trigger)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .bounces(false)
                .smooth_wheel(true)
                .wheel_line_height(px(28.0))
                .child(nav_groups),
        )
        .child(
            ui_col(8.0)
                .w_full()
                .pt(px(8.0))
                .border_t_1()
                .border_color(P::line())
                .child(privacy_pill)
                .child(operator_card),
        );

    // 2. Main Floating Ceramic Island Header (Breadcrumbs + Refresh + Theme Icon)
    let breadcrumbs = dynamic(move || {
        let cur = state.route.get();
        let route_lbl = if cur == OpsRoute::StaffAdmins
            && !state.has_perm("audit_read")
            && !state.has_perm("staff_read")
        {
            "我的安全与 MFA"
        } else {
            cur.label()
        };
        let mut r = ui_row(7.0)
            .child(txt("OarChat Official Ops Console", T::SUBHEAD, P::ink3()))
            .child(txt("/", T::SUBHEAD, P::ink4()))
            .child(txt_sb(route_lbl, T::SUBHEAD, P::ink()));
        if cur == OpsRoute::Config {
            let dom = state.active_config_domain.get();
            let meta = config_domain_meta(&dom);
            r = r
                .child(txt("/", T::SUBHEAD, P::ink4()))
                .child(status_pill(dom, PillTone::Accent, false))
                .child(txt_m(meta.title.to_string(), T::CAPTION, P::ink2()));
        }
        r
    });

    let sync_pill = dynamic(move || {
        if !state.synced_ready.get() {
            return view();
        }
        ui_row(5.0)
            .pr(px(4.0))
            .child(
                view()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(P::green_dot()),
            )
            .child(txt("已同步", T::MICRO, P::ink3()))
    });

    let header_actions = ui_row(8.0)
        .child(sync_pill)
        .child(oarchat_action_button(
            "btnRefreshData",
            Some(TideIcon::RefreshCw),
            "刷新数据",
            V::Soft,
            ViewportProfile::default(),
            true,
            false,
            false,
            move || state.refresh_with_feedback(),
        ))
        .child(dynamic(move || {
            let dark = state.dark_mode.get();
            ui_icon_btn(
                "btnOpsTheme",
                if dark { TideIcon::Sun } else { TideIcon::Moon },
                14.5,
                32.0,
                R::SM,
                P::ink2(),
                true,
                move || state.toggle_theme(),
            )
        }));

    let island_header = ui_row(12.0)
        .w_full()
        .h(px(52.0))
        .px(px(22.0))
        .justify_between()
        .border_b_1()
        .border_color(P::line())
        .bg(P::surface())
        .child(breadcrumbs)
        .child(header_actions);

    let route_view = dynamic(move || {
        if state.mfa_enrollment_required() {
            return views::render_mfa_enrollment_gate(state);
        }
        let Some(effective) = state.resolve_permitted_route(state.route.get()) else {
            return views::render_no_permission_view();
        };
        match effective {
            OpsRoute::Overview => views::render_overview(state),
            OpsRoute::Config => views::render_config(state),
            OpsRoute::License => views::render_license(state),
            OpsRoute::MailOutbox => views::render_mail_outbox(state),
            OpsRoute::Tenants => views::render_tenants(state),
            OpsRoute::UsersRecovery => views::render_users_recovery(state),
            OpsRoute::SecurityOps => views::render_security_ops(state),
            OpsRoute::StaffAdmins => views::render_staff_admins(state),
        }
    });

    let island = view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .my(px(10.0))
        .mr(px(10.0))
        .ml(px(2.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .shadow_sm()
        .overflow_hidden()
        .flex_col()
        .child(when(
            move || state.live_drain_mode.get(),
            move || render_drain_banner(state),
        ))
        .child(island_header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .bounces(false)
                .smooth_wheel(true)
                .wheel_line_height(px(28.0))
                .child(route_view),
        )
        .child(when(
            move || state.route.get() == OpsRoute::Config,
            move || config_view::render_unsaved_bar(state),
        ));

    view()
        .size_full()
        .bg(P::canvas())
        .flex_row()
        .child(rail)
        .child(island)
}

fn render_logout_confirm_dialog(state: OpsConsoleState, vp: ViewportProfile) -> View {
    ops_confirm_dialog(
        "ops-logout-confirm-dialog",
        "确认安全登出运维台？",
        "登出将销毁当前 HttpOnly 运维会话 Cookie 与 CSRF 令牌，重新访问需通过邮箱密码与 TOTP 验证码认证。",
        "取消",
        "确认登出",
        false,
        state.auth_busy,
        vp,
        move || {
            if !state.auth_busy.get_untracked() {
                state.logout_confirm_open.set(false);
            }
        },
        move || {
            let Some((epoch, seq)) = state.begin_auth_request() else {
                return;
            };
            Owner::detached().run(move || {
                spawn(async move {
                    let s = state;
                    match s.req_json("POST", "/ops/v1/auth/logout", json!({})).await {
                        Ok(_) => {
                            if !s.finish_auth_request(epoch, seq) {
                                return;
                            }
                            s.clear_session_state();
                            s.show_toast("已安全退出运维台", OpsToastTone::Info);
                        }
                        Err(e) if e.status == 401 => {
                            if !s.finish_auth_request(epoch, seq) {
                                return;
                            }
                            s.clear_session_state();
                            s.show_toast("已安全退出运维台", OpsToastTone::Info);
                        }
                        Err(e) => {
                            if !s.finish_auth_request(epoch, seq) {
                                return;
                            }
                            s.logout_confirm_open.set(false);
                            s.show_toast(
                                format!("安全登出失败，服务端会话可能仍有效：{}", e.message),
                                OpsToastTone::Error,
                            );
                        }
                    }
                });
            });
        },
    )
}

fn render_confirm_dialog(s: OpsConsoleState, vp: ViewportProfile) -> View {
    view().absolute().inset_0().child(dynamic(move || {
        let Some(PendingConfirm {
            meta: [t, b, l, _, _, _],
            destructive: dest,
            ..
        }) = s.pending_confirm.get()
        else {
            return view();
        };
        let tone = [OpsToastTone::Success, OpsToastTone::Warning][dest as usize];
        let on_ok = move || {
            if s.mutation_busy.get_untracked() {
                return;
            }
            if let Some(PendingConfirm {
                meta: [_, _, _, m, ep, ok],
                payload: pl,
                clear_fields,
                custom_action,
                ..
            }) = s.pending_confirm.get_untracked()
            {
                if let Some(action) = custom_action {
                    match action {
                        PendingConfirmAction::RunStorageGc => {
                            s.pending_confirm.set(None);
                            views::run_gc_request(s);
                        }
                        PendingConfirmAction::CloseMaintenanceDrain => {
                            s.pending_confirm.set(None);
                            s.set_maintenance_drain_mode(false);
                        }
                        PendingConfirmAction::ResetWorkspaceQuota { ws_id } => {
                            views::execute_confirmed_workspace_quota_reset(s, &ws_id);
                        }
                    }
                    return;
                }
                let mut clr: Vec<Signal<String>> = Vec::new();
                for f in clear_fields {
                    match f {
                        ConfirmClearField::BlockIp => {
                            clr.push(s.block_ip_input);
                            clr.push(s.block_ip_reason_input);
                        }
                    }
                }
                s.mutate_on_ok(
                    &m,
                    &ep,
                    pl,
                    &ok,
                    tone,
                    clr,
                    Some(Box::new(move || {
                        s.pending_confirm.set(None);
                    })),
                );
            }
        };
        ops_confirm_dialog(
            "ops-confirm-dialog",
            &t,
            &b,
            "取消",
            &l,
            dest,
            s.mutation_busy,
            vp,
            move || {
                if !s.mutation_busy.get_untracked() {
                    s.pending_confirm.set(None);
                }
            },
            on_ok,
        )
    }))
}

fn render_sponsor_dialog(s: OpsConsoleState, vp: ViewportProfile) -> View {
    view().absolute().inset_0().child(dynamic(move || {
        let Some(ps) = s.pending_sponsor.get() else {
            return view();
        };
        let (ws_id, ws_name, target) = (ps.ws_id.clone(), ps.ws_name.clone(), ps.target_sponsored);
        let title = if target {
            format!("设为公益赞助云 · {ws_name}")
        } else {
            format!("取消公益赞助云 · {ws_name}")
        };
        let desc = if target {
            "审核通过后，该工作区将永久享有 Cloud Team 级配额（100 GB 存储、250 MB 单文件与官方 iOS/Android 锁屏推送）。请填写明确的公益 / 开源 / 教育审核依据（将写入审计日志）。"
        } else {
            "取消公益赞助标记后，该工作区将按当前有效订阅（或默认规则）重新计算套餐配额与生命周期状态。请填写操作备注（将写入审计日志）。"
        };
        let confirm_lbl = if target {
            "确认设为公益赞助"
        } else {
            "确认取消赞助"
        };
        let confirm_var = if target { V::Primary } else { V::Danger };
        let form_err: Signal<Option<String>> = signal(None);
        let on_close = move || {
            if !s.mutation_busy.get_untracked() {
                form_err.set(None);
                s.pending_sponsor.set(None);
            }
        };
        let on_submit = move || {
            if s.mutation_busy.get_untracked() {
                return;
            }
            let reason = s.sponsor_reason_input.get_untracked().trim().to_string();
            if reason.chars().count() < 2 {
                form_err.set(Some("请填写至少 2 个字的审核备注".into()));
                return;
            }
            form_err.set(None);
            let ticket_id = s.sponsor_ticket_id.get_untracked().trim().to_string();
            let payload = json!({
                "sponsored": target,
                "ticket_id": ticket_id,
                "reason": reason,
            });
            let ok_msg = if target {
                "已将该工作区设为公益赞助云"
            } else {
                "已取消该工作区的公益赞助标记"
            };
            let tone = if target {
                OpsToastTone::Success
            } else {
                OpsToastTone::Info
            };
            s.mutate_on_ok(
                "POST",
                &format!("/ops/v1/workspaces/{ws_id}/sponsor"),
                payload,
                ok_msg,
                tone,
                vec![s.sponsor_reason_input, s.sponsor_ticket_id],
                Some(Box::new(move || {
                    s.pending_sponsor.set(None);
                })),
            );
        };
        let reason_inp = oarchat_ui::oarchat_input(
            "ops-sponsor-reason-input",
            s.sponsor_reason_input,
            "填写审核备注（必填，例如：开源项目 / 公益组织核验通过）",
            vp,
            false,
        )
        .on_change(move |v: &str| {
            s.sponsor_reason_input.set(v.to_string());
            if form_err.with_untracked(Option::is_some) {
                form_err.set(None);
            }
        });
        let ticket_inp = oarchat_ui::oarchat_input(
            "ops-sponsor-ticket-input",
            s.sponsor_ticket_id,
            "关联工单号（可选，例如 OPS-204）",
            vp,
            false,
        );
        let err_slot = dynamic(move || {
            form_err.get().map_or_else(view, |msg| {
                view()
                    .w_full()
                    .pb(px(6.0))
                    .child(oarchat_ui::oarchat_dialog_banner(
                        "ops-sponsor-error-banner",
                        msg,
                        oarchat_ui::OarChatDialogBannerTone::Error,
                    ))
            })
        });
        let actions = ui_row(8.0)
            .w_full()
            .justify_end()
            .pt(px(6.0))
            .child(danger_cancel_btn_busy(
                "ops-sponsor-cancel",
                "取消",
                s.mutation_busy,
                on_close,
            ))
            .child(busy_btn(
                "ops-sponsor-confirm",
                confirm_lbl,
                "提交中…",
                confirm_var,
                s.mutation_busy,
                on_submit,
            ));
        let card = ui_col(12.0)
            .test_id("ops-sponsor-dialog")
            .relative()
            .w(px(460.0))
            .max_w(px(460.0))
            .p(px(20.0))
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line_strong())
            .shadow_lg()
            .on_press(|_: &()| {})
            .child(ui_txt(title, T::TITLE, FontWeight::SEMIBOLD, P::ink()).line_height(px(22.0)))
            .child(ui_txt(desc, T::CAPTION, FontWeight::NORMAL, P::ink2()).line_height(px(19.0)))
            .child(
                ui_col(6.0)
                    .w_full()
                    .child(
                        ui_txt("审核备注（必填）", T::MICRO, FontWeight::MEDIUM, P::ink2())
                            .line_height(px(16.0)),
                    )
                    .child(reason_inp),
            )
            .child(
                ui_col(6.0)
                    .w_full()
                    .child(
                        ui_txt("工单号（可选）", T::MICRO, FontWeight::MEDIUM, P::ink2())
                            .line_height(px(16.0)),
                    )
                    .child(ticket_inp),
            )
            .child(ui_col(0.0).w_full().child(err_slot).child(actions));
        let scrim = view()
            .test_id("ops-sponsor-scrim")
            .absolute()
            .inset_0()
            .bg(P::backdrop())
            .on_press(move |_: &()| on_close());
        view()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .child(scrim)
            .child(card)
    }))
}

fn render_revoke_jti_dialog(s: OpsConsoleState, vp: ViewportProfile) -> View {
    view().absolute().inset_0().child(dynamic(move || {
        let Some(jti) = s.pending_revoke_jti.get() else {
            return view();
        };
        let jti_c = jti.clone();
        let form_err: Signal<Option<String>> = signal(None);
        let on_close = move || {
            if !s.mutation_busy.get_untracked() {
                form_err.set(None);
                s.pending_revoke_jti.set(None);
            }
        };
        let on_submit = move || {
            if s.mutation_busy.get_untracked() {
                return;
            }
            let reason = s.license_revoke_reason_input.get_untracked().trim().to_string();
            if reason.chars().count() < 2 {
                form_err.set(Some("请填写至少 2 个字的吊销原因".into()));
                return;
            }
            form_err.set(None);
            let ticket_id = s.license_revoke_ticket_id.get_untracked().trim().to_string();
            s.mutate_on_ok(
                "POST",
                &format!("/ops/v1/license/{jti_c}/revoke"),
                json!({ "ticket_id": ticket_id, "reason": reason }),
                "已吊销商业授权 JTI 并同步推送中继吊销列表",
                OpsToastTone::Warning,
                vec![s.license_revoke_reason_input, s.license_revoke_ticket_id],
                Some(Box::new(move || {
                    s.pending_revoke_jti.set(None);
                })),
            );
        };
        let reason_inp = oarchat_ui::oarchat_input(
            "ops-revoke-jti-reason-input",
            s.license_revoke_reason_input,
            "填写吊销原因（必填，例如：全额退款 / 拒付 / 密钥泄漏）",
            vp,
            false,
        )
        .on_change(move |v: &str| {
            s.license_revoke_reason_input.set(v.to_string());
            if form_err.with_untracked(Option::is_some) {
                form_err.set(None);
            }
        });
        let ticket_inp = oarchat_ui::oarchat_input(
            "ops-revoke-jti-ticket-input",
            s.license_revoke_ticket_id,
            "关联工单号（可选，例如 OPS-LIC-REV）",
            vp,
            false,
        );
        let err_slot = dynamic(move || {
            form_err.get().map_or_else(view, |msg| {
                view()
                    .w_full()
                    .pb(px(6.0))
                    .child(oarchat_ui::oarchat_dialog_banner(
                        "ops-revoke-jti-error-banner",
                        msg,
                        oarchat_ui::OarChatDialogBannerTone::Error,
                    ))
            })
        });
        let actions = ui_row(8.0)
            .w_full()
            .justify_end()
            .pt(px(6.0))
            .child(danger_cancel_btn_busy(
                "ops-revoke-jti-cancel",
                "取消",
                s.mutation_busy,
                on_close,
            ))
            .child(busy_btn(
                "ops-revoke-jti-confirm",
                "确认吊销 JTI",
                "吊销中…",
                V::Danger,
                s.mutation_busy,
                on_submit,
            ));
        let card = ui_col(12.0)
            .test_id("ops-revoke-jti-dialog")
            .relative()
            .w(px(460.0))
            .max_w(px(460.0))
            .p(px(20.0))
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line_strong())
            .shadow_lg()
            .on_press(|_: &()| {})
            .child(ui_txt(format!("吊销商业授权 · {jti}"), T::TITLE, FontWeight::SEMIBOLD, P::ink()).line_height(px(22.0)))
            .child(
                ui_txt(
                    "吊销后该 JTI 将立即写入黑名单并同步至官方 ID-Only 推送中继服务（商业配额即时回退至 Community 1,500 次/月）。此操作不可撤销。",
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink2(),
                )
                .line_height(px(19.0)),
            )
            .child(
                ui_col(6.0)
                    .w_full()
                    .child(ui_txt("吊销原因（必填）", T::MICRO, FontWeight::MEDIUM, P::ink2()).line_height(px(16.0)))
                    .child(reason_inp),
            )
            .child(
                ui_col(6.0)
                    .w_full()
                    .child(ui_txt("工单号（可选）", T::MICRO, FontWeight::MEDIUM, P::ink2()).line_height(px(16.0)))
                    .child(ticket_inp),
            )
            .child(ui_col(0.0).w_full().child(err_slot).child(actions));
        let scrim = view()
            .test_id("ops-revoke-jti-scrim")
            .absolute()
            .inset_0()
            .bg(P::backdrop())
            .on_press(move |_: &()| on_close());
        view()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(16.0))
            .child(scrim)
            .child(card)
    }))
}

pub fn ops_console_view() -> View {
    oarchat_ui::register_oarchat_fonts();
    let (profile, state) = (ViewportProfile::default(), OpsConsoleState::init());
    state.bootstrap_session();

    #[cfg(target_arch = "wasm32")]
    if let Some(win) = web_sys::window() {
        use wasm_bindgen::{JsCast, closure::Closure};
        let cb = Closure::<dyn FnMut(web_sys::Event)>::new(move |_: web_sys::Event| {
            let (nr, nt) = OpsRoute::from_pathname(&read_initial_browser_path());
            if let Some(allowed) = state.resolve_permitted_route(nr) {
                state.set_route(allowed);
                if allowed == OpsRoute::Config
                    && let Some(t) = nt
                {
                    state.active_config_domain.set(t.into());
                }
                if allowed != nr {
                    replace_browser_path(&state.route_browser_path(allowed));
                }
                state.refresh_active_route();
            }
        });
        let _ = win.add_event_listener_with_callback("popstate", cb.as_ref().unchecked_ref());
        cb.forget();
    }

    for k in ["cmd+k", "ctrl+k"] {
        on_key(k, move |_| {
            if state.session.get().is_some() && !state.mfa_enrollment_required() {
                if state.cmd_palette_open.get() {
                    state.cmd_palette_open.set(false);
                } else if !state.has_modal_above_drawer() {
                    state.cmd_query.set(String::new());
                    state.cmd_palette_open.set(true);
                }
            }
        });
    }
    // Escape closes overlays in strict reverse visual z-order (top-most first).
    // Active mutation / auth confirmation modals cannot be dismissed while in flight.
    on_key("Escape", move |_| {
        let mut_busy = state.mutation_busy.get_untracked();
        let auth_busy = state.auth_busy.get_untracked();
        if state.pending_revoke_jti.get().is_some() {
            if !mut_busy {
                state.pending_revoke_jti.set(None);
            }
        } else if state.pending_sponsor.get().is_some() {
            if !mut_busy {
                state.pending_sponsor.set(None);
            }
        } else if state.pending_confirm.get().is_some() {
            if !mut_busy {
                state.pending_confirm.set(None);
            }
        } else if state.logout_confirm_open.get() {
            if !auth_busy {
                state.logout_confirm_open.set(false);
            }
        } else if state.drain_modal_open.get() {
            if !mut_busy {
                state.drain_modal_open.set(false);
            }
        } else if state.config_review_modal_open.get() {
            if !mut_busy {
                state.config_review_modal_open.set(false);
            }
        } else if state.issue_license_modal_open.get() {
            if !mut_busy {
                state.issue_license_modal_open.set(false);
            }
        } else if state.create_operator_modal_open.get() {
            if !mut_busy {
                state.create_operator_modal_open.set(false);
            }
        } else if state.cmd_palette_open.get() {
            state.cmd_palette_open.set(false);
        } else if state.active_drawer.get().is_some() && !mut_busy {
            state.active_drawer.set(None);
        }
    });

    let authed = move || state.session.with(Option::is_some);
    let toast_layer = when(
        move || state.toast.get().is_some(),
        move || st!(view(); absolute, inset_0, flex_col, items_center, justify_end, pb(px(28.0)), pointer_events(PointerEvents::BoxNone), child(tide_toast_reactive("ops-toast", state.toast))),
    );
    st!(view(); relative, size_full,
        child(when(move || !authed(), move || views::render_auth_gate(state))),
        child(when(authed, move || render_authed_shell(state))),
        child(when(move || authed() && state.active_drawer.with(Option::is_some), move || views::render_ops_drawer(state))),
        child(when(move || authed() && !state.mfa_enrollment_required() && state.cmd_palette_open.get(), move || views::render_cmd_palette(state))),
        child(when(move || authed() && state.create_operator_modal_open.get(), move || views::render_create_operator_modal(state))),
        child(when(move || authed() && state.issue_license_modal_open.get(), move || views::render_issue_license_modal(state))),
        child(when(move || authed() && state.config_review_modal_open.get(), move || config_view::render_save_review_modal(state))),
        child(when(move || authed() && state.drain_modal_open.get(), move || views::render_drain_modal(state))),
        child(when(move || authed() && state.logout_confirm_open.get(), move || render_logout_confirm_dialog(state, profile))),
        child(when(move || authed() && state.pending_confirm.with(Option::is_some), move || render_confirm_dialog(state, profile))),
        child(when(move || authed() && state.pending_sponsor.with(Option::is_some), move || render_sponsor_dialog(state, profile))),
        child(when(move || authed() && state.pending_revoke_jti.with(Option::is_some), move || render_revoke_jti_dialog(state, profile))),
        child(toast_layer))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, StubNetwork, StubResponse, windowed_root};
    use std::sync::Arc;

    fn json_ok(body: serde_json::Value) -> StubResponse {
        let mut resp = StubResponse::default();
        resp.status = 200;
        resp.headers
            .push(("content-type".to_string(), "application/json".to_string()));
        resp.body = serde_json::to_vec(&body).unwrap();
        resp
    }

    #[test]
    fn route_pathname_parser_handles_deep_links_and_config_tabs() {
        assert_eq!(
            OpsRoute::from_pathname("/tenants"),
            (OpsRoute::Tenants, None)
        );
        assert_eq!(
            OpsRoute::from_pathname("/config/release"),
            (OpsRoute::Config, Some("release"))
        );
        assert_eq!(
            OpsRoute::from_pathname("/security-ops/"),
            (OpsRoute::SecurityOps, None)
        );
    }

    #[test]
    fn preserves_zero_soft_deleted_purge_days_and_gc_failure_tones() {
        assert_eq!(format_soft_deleted_purge_days(Some(0)), "0");
        assert_eq!(format_soft_deleted_purge_days(None), "30");
        assert_eq!(parse_soft_deleted_purge_days("0"), Ok(0));
        assert_eq!(parse_soft_deleted_purge_days("30"), Ok(30));

        let partial = toast_for_storage_gc(&StorageGcOutcome {
            reclaimed: 3,
            failed: 1,
        });
        assert_eq!(partial.tone, OpsToastTone::Warning);
        let total_fail = toast_for_storage_gc(&StorageGcOutcome {
            reclaimed: 0,
            failed: 2,
        });
        assert_eq!(total_fail.tone, OpsToastTone::Error);
        let clean = toast_for_storage_gc(&StorageGcOutcome {
            reclaimed: 5,
            failed: 0,
        });
        assert_eq!(clean.tone, OpsToastTone::Success);
    }

    /// Uses exact real backend JSON shapes from `backend/src/ops_web.rs` across all redesigned routes.
    #[test]
    fn headless_ops_console_matches_exact_backend_contracts_end_to_end() {
        let stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(json!({
                    "operator": {
                        "id": "00000000-0000-0000-0000-000000000001",
                        "email": "owner@oarchat.com",
                        "display_name": "Official Owner",
                        "role": "owner",
                        "passkey_label": "TOTP MFA Enabled",
                        "mfa_enabled": true,
                        "deactivated_at": null,
                        "last_login_at": null,
                        "last_login_ip": "127.0.0.1",
                        "created_at": "2026-01-01T00:00:00Z"
                    },
                    "csrf_token": "csrf_test_token_123",
                    "permissions": [
                        "overview_read", "cfg_read", "cfg", "cfg_trust", "drain",
                        "mail_read", "mail_retry", "ws_read", "ws", "user_read", "user",
                        "security_read", "security", "staff_read", "staff", "audit_read"
                    ],
                    "mfa_enrollment_required": false,
                    "app_env": "development"
                })),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({
                    "ws_connections_active": 42,
                    "messages_24h": 1200,
                    "workspaces": { "total": 7, "paid": 2, "suspended": 0 },
                    "users": { "total": 99, "reset_blocked": 1, "deactivated": 0 },
                    "mail_outbox": { "pending": 0, "retrying": 0, "abandoned": 0, "sent_24h": 18 },
                    "storage": {
                        "total_bytes": 104857600,
                        "committed_files": 32,
                        "stale_leases": 2,
                        "active_backend": "local",
                        "active_target": "local-disk"
                    },
                    "abuse_hits_count": 1,
                    "operators_active": 2,
                    "config_summary": {
                        "revision_max": 5,
                        "mail_transport": "log",
                        "mail_ready": true,
                        "mail_from": "noreply@oarchat.com",
                        "public_registration": true,
                        "active_jwt_kid": "k1",
                        "storage_backend": "local",
                        "storage_bucket": "oarchat-media",
                        "max_file_size_mb": 512,
                        "drain_mode": false,
                        "maintenance_banner": "",
                        "billing_enabled": false,
                        "billing_environment": "test",
                        "apns_ready": false,
                        "google_enabled": true
                    }
                })),
            ),
            (
                "GET http://ops.local/ops/v1/config".to_string(),
                json_ok(json!({
                    "domains": {
                        "mail": {
                            "version": 3,
                            "config_public": { "transport": "log", "mail_from": "noreply@oarchat.com", "verify_ttl_minutes": 15 },
                            "secrets_masked": { "resend_api_key": "****" }
                        },
                        "push": {
                            "version": 1,
                            "config_public": { "delivery_mode": "direct" },
                            "secrets_masked": {}
                        },
                        "storage": {
                            "version": 1,
                            "config_public": { "backend": "local" },
                            "secrets_masked": {}
                        },
                        "release": {
                            "version": 2,
                            "config_public": { "min_client_protocol": "1.0.0", "drain_mode": false, "maintenance_banner": "" },
                            "secrets_masked": {}
                        },
                        "ops_self": {
                            "version": 4,
                            "config_public": { "soft_deleted_purge_days": 0, "audit_retention_days": 365 },
                            "secrets_masked": {}
                        },
                        "billing": {
                            "version": 1,
                            "config_public": {
                                "enabled": false,
                                "environment": "test",
                                "merchant_id": "MER_TEST_1",
                                "store_id": "STO_TEST_1",
                                "currency": "USD",
                                "founding_lock_cap": 100,
                                "webhook_public_key": "",
                                "checkout_success_url": ""
                            },
                            "secrets_masked": {}
                        }
                    },
                    "revisions": [
                        {
                            "id": 10,
                            "domain": "mail",
                            "version": 3,
                            "change_note": "Update mail_from",
                            "operator_name": "Official Owner",
                            "created_at": "2026-12-20T08:00:00Z"
                        },
                        {
                            "id": 9,
                            "domain": "mail",
                            "version": 2,
                            "change_note": "Initial resend setup",
                            "operator_name": "Official Owner",
                            "created_at": "2026-12-18T08:00:00Z"
                        }
                    ]
                })),
            ),
            (
                "PUT http://ops.local/ops/v1/config/billing".to_string(),
                json_ok(json!({
                    "domain": "billing",
                    "version": 2,
                    "config_public": {
                        "enabled": false,
                        "environment": "prod",
                        "merchant_id": "MER_TEST_1",
                        "store_id": "STO_TEST_1",
                        "currency": "USD",
                        "founding_lock_cap": 100,
                        "webhook_public_key": "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A",
                        "checkout_success_url": "https://oarchat.com/billing/success"
                    },
                    "secrets_masked": { "waffo_private_key": "****" }
                })),
            ),
            (
                "PUT http://ops.local/ops/v1/config/mail".to_string(),
                json_ok(json!({
                    "domain": "mail",
                    "version": 4,
                    "config_public": { "transport": "resend", "mail_from": "noreply@oarchat.com" },
                    "secrets_masked": {}
                })),
            ),
            (
                "PUT http://ops.local/ops/v1/config/ops_self".to_string(),
                json_ok(json!({
                    "domain": "ops_self",
                    "version": 5,
                    "config_public": { "soft_deleted_purge_days": 0, "audit_retention_days": 365 },
                    "secrets_masked": {}
                })),
            ),
            (
                "POST http://ops.local/ops/v1/config/mail/test-send".to_string(),
                json_ok(json!({ "ok": true })),
            ),
            (
                "POST http://ops.local/ops/v1/config/push/test".to_string(),
                json_ok(json!({ "ok": true })),
            ),
            (
                "POST http://ops.local/ops/v1/config/storage/probe".to_string(),
                json_ok(json!({ "ok": true })),
            ),
            (
                "POST http://ops.local/ops/v1/config/billing/probe".to_string(),
                json_ok(json!({ "ok": true })),
            ),
            (
                "GET http://ops.local/ops/v1/license".to_string(),
                json_ok(json!({
                    "active": {
                        "status": "valid",
                        "effective_tier": "self_hosted_pro",
                        "source": "db",
                        "jti": "33333333-3333-3333-3333-333333333333",
                        "licensed_tier": "self_hosted_pro",
                        "instance_id": "inst-eu-01",
                        "customer_name": "Acme Engineering",
                        "customer_email": "ops@acme.dev",
                        "issued_at": "2026-01-01T00:00:00Z",
                        "expires_at": "2027-01-01T00:00:00Z",
                        "grace_ends_at": "2027-01-15T00:00:00Z",
                        "grace_days": 14,
                        "in_grace_period": false,
                        "air_gapped": false,
                        "days_until_expiry": 240,
                        "capabilities": {
                            "push_relay_monthly_limit": 500000,
                            "magic_link_single_channel": true,
                            "magic_link_multi_channel": false,
                            "ee_integrations": true,
                            "sso_scim": false,
                            "offboarding_kill_switch": false,
                            "siem_audit_export": false,
                            "white_label_login": false,
                            "air_gapped_offline": false
                        }
                    },
                    "can_issue": false,
                    "push_delivery_mode": "relay",
                    "push_relay_url": "https://push.oarchat.com",
                    "push_relay_instance_id": "inst-eu-01",
                    "latest_relay_notice": {
                        "year_month": "2026-12",
                        "instance_id": "inst-eu-01",
                        "used_count": 1500,
                        "limit_count": 1500,
                        "reset_at": "2027-01-01T00:00:00Z",
                        "notified_at": "2026-12-20T08:00:00Z"
                    },
                    "issued_licenses": [],
                    "revoked_jtis": []
                })),
            ),
            (
                "POST http://ops.local/ops/v1/license".to_string(),
                json_ok(json!({
                    "status": "valid",
                    "effective_tier": "self_hosted_business",
                    "source": "db",
                    "grace_days": 14,
                    "in_grace_period": false,
                    "air_gapped": true,
                    "capabilities": {
                        "push_relay_monthly_limit": 500000,
                        "magic_link_single_channel": true,
                        "magic_link_multi_channel": true,
                        "ee_integrations": true,
                        "sso_scim": true,
                        "offboarding_kill_switch": true,
                        "siem_audit_export": true,
                        "white_label_login": true,
                        "air_gapped_offline": true
                    }
                })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces".to_string(),
                json_ok(json!({
                    "items": [{
                        "id": "11111111-1111-1111-1111-111111111111",
                        "name": "Acme Studio",
                        "slug": "acme-studio",
                        "owner_email": "demo@oarchat.com",
                        "plan_tier": "team",
                        "active_members": 12,
                        "seat_limit": 50,
                        "msg_30d": 840,
                        "storage_bytes": 52428800,
                        "storage_quota_bytes": 10737418240_i64,
                        "active_webhooks": 2,
                        "status": "active",
                        "lifecycle_status": "trialing",
                        "created_at": "2026-01-01T00:00:00Z"
                    }]
                })),
            ),
            (
                "POST http://ops.local/ops/v1/workspaces/11111111-1111-1111-1111-111111111111/sponsor".to_string(),
                json_ok(json!({ "ok": true, "sponsored": true, "lifecycle_status": "sponsored" })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces/suspend-approvals".to_string(),
                json_ok(json!({
                    "items": [{
                        "id": "22222222-2222-2222-2222-222222222222",
                        "workspace_id": "11111111-1111-1111-1111-111111111111",
                        "workspace_name": "Acme Studio",
                        "workspace_slug": "acme-studio",
                        "ticket_id": "OPS-42",
                        "reason": "abuse review",
                        "requested_by": "00000000-0000-0000-0000-000000000002",
                        "requested_by_email": "support@oarchat.com",
                        "approved_by_email": null,
                        "status": "pending",
                        "expires_at": "2026-12-22T00:00:00Z",
                        "created_at": "2026-12-21T00:00:00Z",
                        "decided_at": null
                    }]
                })),
            ),
            (
                "GET http://ops.local/ops/v1/users/recovery-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/security".to_string(),
                json_ok(json!({
                    "abuse_hits": [{
                        "scope": "auth_login",
                        "subject": "ip:198.51.100.7",
                        "blockable_ip": "198.51.100.7",
                        "hits_429": 42,
                        "last_seen_at": "2026-12-17T08:00:00Z"
                    }],
                    "active_webhooks": [{ "id": "wh-1", "name": "CI Hook", "workspace_name": "Acme Studio", "channel_name": "general" }],
                    "storage_leases": [{ "id": "f-1", "workspace_name": "Acme Studio", "mime": "image/png", "size": 1024, "state": "stale_lease" }]
                })),
            ),
            (
                "POST http://ops.local/ops/v1/storage/gc".to_string(),
                json_ok(json!({ "reclaimed": 4, "failed": 1, "settled_jobs": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/operators".to_string(),
                json_ok(json!({
                    "items": [{
                        "id": "00000000-0000-0000-0000-000000000001",
                        "email": "owner@oarchat.com",
                        "display_name": "Official Owner",
                        "role": "owner",
                        "mfa_enabled": true,
                        "created_at": "2026-01-01T00:00:00Z"
                    }]
                })),
            ),
            (
                "GET http://ops.local/ops/v1/audit-logs".to_string(),
                json_ok(json!({
                    "items": [{
                        "id": 101,
                        "operator_email": "owner@oarchat.com",
                        "operator_role": "owner",
                        "ticket_id": "OPS-1",
                        "action": "config.updated",
                        "target_type": "config",
                        "target_id": "mail",
                        "reason": "test",
                        "diff": {},
                        "peer_ip": "127.0.0.1",
                        "created_at": "2026-12-17T08:00:00Z"
                    }]
                })),
            ),
        ]));

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(stub.clone());

        let mut app = Headless::start(cfg).expect("start headless OpsConsoleApp");

        app.wait_for("OarChat Official Ops Console")
            .expect("authenticated console shell rendered");
        app.wait_for("42")
            .expect("real ws_connections_active rendered");
        app.wait_for("核心子系统运行状态")
            .expect("subsystem health matrix rendered");

        // Verify Tenants table, lifecycle badge, sponsor modal, & four-eyes approval tab
        app.press("id:ops-nav-tenants").expect("open tenants");
        app.wait_for("Acme Studio")
            .expect("real workspace item rendered from items array");
        app.wait_for("14d 试用")
            .expect("workspace lifecycle status badge rendered");
        app.press("id:ops-tenant-row-11111111-1111-1111-1111-111111111111")
            .expect("open tenant drawer");
        app.wait_for("id:drawerBtnToggleSponsor")
            .expect("sponsor toggle button in tenant drawer");
        app.press("id:drawerBtnToggleSponsor")
            .expect("open centered sponsor modal");
        app.wait_for("id:ops-sponsor-dialog")
            .expect("centered sponsor modal rendered");
        app.press("id:ops-sponsor-confirm")
            .expect("attempt empty sponsor submit");
        app.wait_for("请填写至少 2 个字的审核备注")
            .expect("empty sponsor reason rejected with toast");
        app.type_text("id:ops-sponsor-reason-input", "核验为开源公益团队")
            .expect("fill sponsor audit note");
        app.press("id:ops-sponsor-confirm")
            .expect("submit sponsor modal");
        app.wait_for("已将该工作区设为公益赞助云")
            .expect("sponsor grant toast rendered");
        let sponsor_req = stub
            .requests()
            .into_iter()
            .find(|r| {
                r.url
                    .ends_with("/ops/v1/workspaces/11111111-1111-1111-1111-111111111111/sponsor")
            })
            .expect("POST /sponsor sent");
        let sponsor_body: Value = serde_json::from_slice(match &sponsor_req.body {
            nsh_core::platform::HttpBody::Bytes(b) => b.as_slice(),
            _ => &[],
        })
        .expect("sponsor json body");
        assert_eq!(sponsor_body["sponsored"], true);
        assert_eq!(sponsor_body["reason"], "核验为开源公益团队");

        // Switch to 4-eyes suspend approval tab
        app.press("id:tab-tenants-approvals")
            .expect("open suspend approvals tab");
        app.wait_for("租户工作区冻结四眼审批队列 (1)")
            .expect("workspace suspend approval queue header rendered");
        app.wait_for(
            "Acme Studio (acme-studio) · 工单 [OPS-42] · 申请人 support@oarchat.com · 原因: abuse review · 状态: pending",
        )
        .expect("workspace suspend approval item rendered");

        // Verify Config Center domain-scoped probes (mail -> push -> storage -> billing) keep edits intact
        app.press("id:ops-nav-config").expect("open config route");
        app.wait_for("动态配置中心")
            .expect("config center rendered");
        app.wait_for("已加密保存 · 留空不变")
            .expect("masked secret status pill rendered");
        app.type_text("id:cfg-mail-from", "unsaved-draft@oarchat.com")
            .expect("type unsaved mail_from");
        app.wait_for("id:ops-config-unsaved-bar")
            .expect("floating unsaved changes bar rendered on edit");
        app.press("id:btnFloatingReviewConfig")
            .expect("open config diff review modal");
        app.wait_for("id:ops-config-review-dialog")
            .expect("config diff review modal rendered");
        app.press("id:btnCancelReviewSave")
            .expect("close config diff review modal");
        app.press("id:btnProbeMail").expect("press btnProbeMail");
        app.wait_for("邮件通道连通性检测正常")
            .expect("mail probe updated");
        app.press("id:btnOpenConfigRevisions")
            .expect("open config revision history drawer");
        app.wait_for("Update mail_from")
            .expect("revision history item rendered");
        app.press("id:btnCloseDrawer")
            .expect("close revision history drawer");

        app.press("id:ops-cfg-tab-push")
            .expect("switch to push domain");
        app.press("id:btnTestPush").expect("press btnTestPush");
        app.wait_for("APNs 凭据校验通过")
            .expect("push probe updated");

        app.press("id:ops-cfg-tab-storage")
            .expect("switch to storage domain");
        app.press("id:btnProbeStorage")
            .expect("press btnProbeStorage");
        app.wait_for("对象存储连通性探测通过")
            .expect("storage probe updated");

        // Verify ops_self preserves soft_deleted_purge_days = 0 on save
        app.press("id:ops-cfg-tab-ops_self")
            .expect("switch to ops_self tab");
        app.press("id:btnSaveConfig").expect("save ops_self");
        app.wait_for("配置域 ops_self 已通过乐观锁校验并热生效")
            .expect("ops_self saved");
        let ops_self_req = stub
            .requests()
            .into_iter()
            .find(|r| r.url.ends_with("/ops/v1/config/ops_self"))
            .expect("PUT ops_self sent");
        let ops_self_body: Value = serde_json::from_slice(match &ops_self_req.body {
            nsh_core::platform::HttpBody::Bytes(b) => b.as_slice(),
            _ => &[],
        })
        .expect("ops_self json body");
        assert_eq!(ops_self_body["config_public"]["soft_deleted_purge_days"], 0);

        // Verify billing domain probe + webhook_public_key, checkout_success_url, and waffo_private_key
        app.press("id:ops-cfg-tab-billing")
            .expect("switch to billing tab");
        app.press("id:btnProbeBilling")
            .expect("press btnProbeBilling");
        app.wait_for("计费通道 (Waffo) 连通性探测通过")
            .expect("billing probe updated");
        app.type_text(
            "id:cfg-billing-webhook-pk",
            "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A",
        )
        .expect("fill webhook_public_key");
        app.type_text(
            "id:cfg-billing-success-url",
            "https://oarchat.com/billing/success",
        )
        .expect("fill checkout_success_url");
        app.type_text(
            "id:cfg-secret-waffo",
            "-----BEGIN PRIVATE KEY-----MIIEvA-----END PRIVATE KEY-----",
        )
        .expect("fill waffo_private_key");
        app.press("id:btnSaveConfig").expect("save billing");
        app.wait_for("配置域 billing 已通过乐观锁校验并热生效")
            .expect("billing saved");
        let billing_req = stub
            .requests()
            .into_iter()
            .find(|r| r.url.ends_with("/ops/v1/config/billing"))
            .expect("PUT billing sent");
        let billing_body: Value = serde_json::from_slice(match &billing_req.body {
            nsh_core::platform::HttpBody::Bytes(b) => b.as_slice(),
            _ => &[],
        })
        .expect("billing json body");
        assert_eq!(
            billing_body["config_public"]["webhook_public_key"],
            "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A"
        );
        assert_eq!(
            billing_body["config_public"]["checkout_success_url"],
            "https://oarchat.com/billing/success"
        );
        assert_eq!(
            billing_body["secrets"]["waffo_private_key"],
            "-----BEGIN PRIVATE KEY-----MIIEvA-----END PRIVATE KEY-----"
        );

        let mail_probe_req = stub
            .requests()
            .into_iter()
            .find(|r| r.url.ends_with("/ops/v1/config/mail/test-send"))
            .expect("mail probe request sent");
        assert!(mail_probe_req.headers.iter().any(|(k, v)| {
            k.eq_ignore_ascii_case("x-csrf-token") && v == "csrf_test_token_123"
        }));
        let body_json: Value = serde_json::from_slice(match &mail_probe_req.body {
            nsh_core::platform::HttpBody::Bytes(b) => b.as_slice(),
            _ => &[],
        })
        .expect("json probe body");
        assert_eq!(body_json["to"], "owner@oarchat.com");

        // Verify Security Ops sub-tabs (abuse hits, webhooks tab, storage GC)
        app.press("id:ops-nav-security-ops")
            .expect("open security-ops");
        app.wait_for("auth_login · ip:198.51.100.7 · 42 hits")
            .expect("typed abuse hit rendered");
        app.press("id:tab-sec-webhooks")
            .expect("switch to webhooks sub-tab");
        app.wait_for("CI Hook · Acme Studio / #general")
            .expect("active webhook rendered");
        app.press("id:tab-sec-storage")
            .expect("switch to storage leases sub-tab");
        app.wait_for("待回收租约")
            .expect("stale lease badge rendered in storage tab");
        app.press("id:btnRunGc").expect("press btnRunGc");
        app.wait_for("id:ops-confirm-dialog-confirm")
            .expect("storage GC confirmation dialog rendered");
        app.press("id:ops-confirm-dialog-confirm")
            .expect("confirm storage GC");
        app.wait_for("存储 GC 部分完成：已清理 4，失败 1")
            .expect("partial GC failure toast rendered");

        // Verify License panel renders offline status, capabilities, push relay quota notice, and install action
        app.press("id:ops-nav-license").expect("open license panel");
        app.wait_for("离线商业授权与 ID-Only 推送中继")
            .expect("license panel rendered");
        app.wait_for("Acme Engineering")
            .expect("active licensed customer rendered");
        app.wait_for("500,000 次/月")
            .expect("commercial push relay monthly quota rendered");
        app.type_text("id:ops-license-blob-input", "OARLIC1.test.sig")
            .expect("paste license blob");
        app.press("id:btnInstallLicense")
            .expect("submit install license");
        app.wait_for("离线商业授权已通过 Ed25519 验签并激活")
            .expect("license install toast rendered");

        // Verify Staff Admins audit tab AND team tab
        app.press("id:ops-nav-staff-admins")
            .expect("open staff-admins");
        app.wait_for("config.updated [OPS-1]")
            .expect("audit log rendered");
        app.press("id:tab-staff-team")
            .expect("switch to team sub-tab");
        app.wait_for("Official Owner (owner@oarchat.com)")
            .expect("operator rendered");
    }

    #[test]
    fn audit_regressions_cmd_k_tenant_binding_masked_secrets_and_scoped_discard() {
        let ws_a = "11111111-1111-1111-1111-111111111111";
        let ws_b = "22222222-2222-2222-2222-222222222222";
        let stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(json!({
                    "operator": {
                        "id": "00000000-0000-0000-0000-000000000001",
                        "email": "owner@oarchat.com",
                        "display_name": "Official Owner",
                        "role": "owner",
                        "passkey_label": "TOTP MFA Enabled",
                        "mfa_enabled": true,
                        "deactivated_at": null,
                        "last_login_at": null,
                        "last_login_ip": "127.0.0.1",
                        "created_at": "2026-01-01T00:00:00Z"
                    },
                    "csrf_token": "csrf_audit_123",
                    "permissions": [
                        "overview_read", "cfg_read", "cfg", "cfg_trust", "drain",
                        "mail_read", "ws_read", "ws", "user_read", "security_read", "staff_read", "audit_read"
                    ],
                    "mfa_enrollment_required": false,
                    "app_env": "development"
                })),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({
                    "ws_connections_active": 10,
                    "messages_24h": 50,
                    "workspaces": { "total": 2, "paid": 1, "suspended": 0 },
                    "users": { "total": 20, "reset_blocked": 0, "deactivated": 0 },
                    "mail_outbox": { "pending": 0, "retrying": 0, "abandoned": 0, "sent_24h": 2 },
                    "storage": { "total_bytes": 1024, "stale_leases": 0 },
                    "audit_24h": 1,
                    "recent_config_changes": []
                })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces".to_string(),
                json_ok(json!({
                    "items": [
                        {
                            "id": ws_a,
                            "name": "Alpha Corp",
                            "slug": "alpha-corp",
                            "owner_email": "alpha@oarchat.com",
                            "plan_tier": "team",
                            "active_members": 10,
                            "seat_limit": 50,
                            "seat_limit_override": 80,
                            "msg_30d": 100,
                            "storage_bytes": 1024,
                            "storage_quota_bytes": 10737418240_i64,
                            "active_webhooks": 1,
                            "status": "active",
                            "lifecycle_status": "active",
                            "created_at": "2026-01-01T00:00:00Z"
                        },
                        {
                            "id": ws_b,
                            "name": "Beta Labs",
                            "slug": "beta-labs",
                            "owner_email": "beta@oarchat.com",
                            "plan_tier": "business",
                            "active_members": 5,
                            "seat_limit": 200,
                            "seat_limit_override": 250,
                            "msg_30d": 40,
                            "storage_bytes": 2048,
                            "storage_quota_bytes": 53687091200_i64,
                            "active_webhooks": 0,
                            "status": "active",
                            "lifecycle_status": "active",
                            "created_at": "2026-02-01T00:00:00Z"
                        }
                    ]
                })),
            ),
            (
                format!("PUT http://ops.local/ops/v1/workspaces/{ws_b}/quota"),
                json_ok(json!({ "ok": true })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces/suspend-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/config".to_string(),
                json_ok(json!({
                    "domains": {
                        "mail": {
                            "version": 1,
                            "config_public": {
                                "transport": "log",
                                "mail_from": "orig@oarchat.com",
                                "resend_api_url": "https://api.resend.com/emails",
                                "verify_ttl_minutes": 15
                            },
                            "secrets_masked": {}
                        },
                        "auth": {
                            "version": 1,
                            "config_public": {
                                "public_registration": true,
                                "access_token_ttl_minutes": 15,
                                "min_password_chars": 8
                            },
                            "secrets_masked": {}
                        },
                        "push": {
                            "version": 1,
                            "config_public": {
                                "delivery_mode": "direct",
                                "apns_enabled": false,
                                "apns_env": "auto",
                                "apns_bundle_id": "com.oarchat.app",
                                "vapid_enabled": true,
                                "vapid_subject": "mailto:admin@oarchat.com",
                                "unifiedpush_enabled": true
                            },
                            "secrets_masked": {}
                        }
                    },
                    "revisions": []
                })),
            ),
        ]));

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleRoot>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(stub.clone());
        let mut app = Headless::start(cfg).expect("start OpsConsoleRoot");

        // #1: Open Alpha Corp via table row, then open Beta Labs via Cmd+K palette and save quota ->
        //     PUT MUST target Beta Labs (ws_b), NEVER Alpha Corp (ws_a)!
        app.wait_for("id:ops-nav-tenants").expect("sidebar ready");
        app.press("id:ops-nav-tenants").expect("open tenants route");
        app.wait_for(&format!("id:ops-tenant-row-{ws_a}"))
            .expect("Alpha Corp row rendered");
        app.press(&format!("id:ops-tenant-row-{ws_a}"))
            .expect("open Alpha Corp drawer");
        app.wait_for("id:dr-ws-tab-quota")
            .expect("Alpha Corp drawer opened");
        app.press("id:btnCloseDrawer").expect("close Alpha drawer");

        app.press("id:btnOpsCmdK").expect("open Cmd+K palette");
        app.type_text("id:ops-cmd-input", "beta")
            .expect("search Beta Labs in Cmd+K");
        app.wait_for(&format!("id:cmd-ws-{ws_b}"))
            .expect("Beta Labs result rendered in Cmd+K");
        app.press(&format!("id:cmd-ws-{ws_b}"))
            .expect("open Beta Labs from Cmd+K");
        app.wait_for("id:dr-ws-tab-quota")
            .expect("Beta Labs drawer opened");
        app.press("id:dr-ws-tab-quota")
            .expect("switch to Beta Labs quota tab");
        app.wait_for("id:drawerBtnSaveQuota")
            .expect("save quota CTA visible");
        app.press("id:drawerBtnSaveQuota")
            .expect("submit Beta Labs quota");
        app.wait_for("租户工作区套餐与配额已更新")
            .expect("quota update succeeded");

        let quota_reqs: Vec<_> = stub
            .requests()
            .into_iter()
            .filter(|r| r.method == "PUT" && r.url.contains("/quota"))
            .collect();
        assert_eq!(quota_reqs.len(), 1);
        assert!(
            quota_reqs[0]
                .url
                .ends_with(&format!("/ops/v1/workspaces/{ws_b}/quota")),
            "Cmd+K tenant quota save MUST target Beta Labs ({ws_b}), got {}",
            quota_reqs[0].url
        );
        let quota_body: Value = serde_json::from_slice(match &quota_reqs[0].body {
            nsh_core::platform::HttpBody::Bytes(b) => b.as_slice(),
            _ => &[],
        })
        .expect("quota json");
        assert_eq!(quota_body["plan_tier"], "business");
        assert_eq!(quota_body["seat_limit"], 250);

        // #11: Discarding changes in `auth` domain must NOT wipe unsaved edits in `mail` domain!
        app.press("id:ops-nav-config").expect("open config route");
        app.wait_for("id:cfg-mail-from")
            .expect("mail domain rendered");
        app.type_text("id:cfg-mail-from", "edited-mail@oarchat.com")
            .expect("edit mail_from");
        app.wait_for("id:ops-config-unsaved-bar")
            .expect("mail unsaved bar visible");

        app.press("id:ops-cfg-tab-auth")
            .expect("switch to auth domain");
        app.wait_for("id:cfg-auth-ttl")
            .expect("auth domain rendered");
        app.type_text("id:cfg-auth-ttl", "45")
            .expect("edit auth access TTL");
        app.wait_for("id:btnFloatingDiscardConfig")
            .expect("auth discard button visible");
        app.press("id:btnFloatingDiscardConfig")
            .expect("discard ONLY auth changes");
        app.wait_for("已放弃当前配置域的未保存修改")
            .expect("scoped discard toast shown");

        // Switch back to `mail` -> unsaved bar MUST STILL be present (mail edits preserved)!
        app.press("id:ops-cfg-tab-mail")
            .expect("return to mail domain");
        app.wait_for("id:ops-config-unsaved-bar")
            .expect("mail unsaved edits must survive discarding auth domain");

        // #10: Multiline secret fields (APNs .p8 / Waffo merchant private key) must default to masked (`InputConfig.secure == true`).
        use nsh_core::{ApproxTextEngine, MountBatch, MountItem};
        use nsh_engine::{App, LocalEngine, MountSink, Root};
        use std::sync::Mutex;

        struct InputCollector(Arc<Mutex<Vec<(bool, bool)>>>);
        impl MountSink for InputCollector {
            fn submit(&self, batch: MountBatch) {
                for item in batch.items {
                    if let MountItem::Input { config, .. } = item {
                        self.0
                            .lock()
                            .unwrap()
                            .push((config.secure, config.multiline));
                    }
                }
            }
        }

        #[component]
        fn MultilineSecretProbe() -> impl IntoElement {
            let sig = signal(String::new());
            kit::secret_field(
                "APNs .p8 私钥",
                "apns_p8_key",
                "cfg-secret-apns",
                sig,
                "-----BEGIN PRIVATE KEY-----",
                false,
                true,
            )
        }

        let captured = Arc::new(Mutex::new(Vec::new()));
        let probe_cfg = EngineConfig::new(App::Rust(Root::of::<MultilineSecretProbe>()));
        let mut engine = LocalEngine::start(
            probe_cfg,
            ApproxTextEngine,
            InputCollector(captured.clone()),
        )
        .expect("start MultilineSecretProbe");
        engine.pump();
        let inputs = captured.lock().unwrap().clone();
        assert!(
            inputs
                .iter()
                .any(|&(secure, multiline)| secure && !multiline),
            "secret_field must mount single-line masked InputConfig (secure=true, multiline=false) for web <input type=password>, got {inputs:?}"
        );
        assert!(
            !inputs.iter().any(|&(_, multiline)| multiline),
            "secret_field must never mount unmasked <textarea> (multiline=true) on web, got {inputs:?}"
        );
    }

    fn json_status(status: u16, body: serde_json::Value) -> StubResponse {
        let mut resp = StubResponse::default();
        resp.status = status;
        resp.headers
            .push(("content-type".to_string(), "application/json".to_string()));
        resp.body = serde_json::to_vec(&body).unwrap();
        resp
    }

    fn body_json(body: &nsh_core::platform::HttpBody) -> Value {
        serde_json::from_slice(match body {
            nsh_core::platform::HttpBody::Bytes(b) => b.as_slice(),
            _ => &[],
        })
        .expect("recorded request JSON body")
    }

    fn owner_session_json() -> Value {
        json!({
            "operator": {
                "id": "00000000-0000-0000-0000-000000000001",
                "email": "owner@oarchat.com",
                "display_name": "Official Owner",
                "role": "owner",
                "passkey_label": "TOTP MFA Enabled",
                "mfa_enabled": true,
                "deactivated_at": null,
                "last_login_at": null,
                "last_login_ip": "127.0.0.1",
                "created_at": "2026-01-01T00:00:00Z"
            },
            "csrf_token": "csrf_reg_token",
            "permissions": [
                "overview_read", "cfg_read", "cfg", "cfg_trust", "drain",
                "mail_read", "mail_retry", "ws_read", "ws", "user_read", "user",
                "security_read", "security", "staff_read", "staff", "audit_read"
            ],
            "mfa_enrollment_required": false,
            "app_env": "production"
        })
    }

    #[test]
    fn unit_regressions_helpers_validation_and_session_epoch() {
        // HIGH #2: email_delivery_failure_toast
        let failed = email_delivery_failure_toast(&json!({
            "email_sent": false,
            "email_error": "SMTP 550 refused"
        }))
        .expect("email_sent=false must produce error toast");
        assert_eq!(failed.tone, OpsToastTone::Error);
        assert!(failed.text.contains("SMTP 550 refused"));

        let failed_no_err = email_delivery_failure_toast(&json!({
            "email_sent": false,
            "email_error": null
        }))
        .expect("email_sent=false with null error must still produce error toast");
        assert_eq!(failed_no_err.tone, OpsToastTone::Error);
        assert!(email_delivery_failure_toast(&json!({ "email_sent": true })).is_none());
        assert!(email_delivery_failure_toast(&json!({ "ok": true })).is_none());

        // MEDIUM #6: audit log security category filter matches real backend prefixes
        for act in [
            "ratelimit.ip.blocked",
            "webhook.emergency_revoked",
            "storage.stale_leases.gc",
            "storage.stale_leases.gc.completed",
            "admin_operator.created",
            "admin_operator.updated",
            "admin_operator.totp_enabled",
        ] {
            assert!(
                views::matches_audit_category("security", act),
                "security filter must match {act}"
            );
        }
        for act in [
            "config.mail.updated",
            "workspace.suspended",
            "user.deactivated",
        ] {
            assert!(
                !views::matches_audit_category("security", act),
                "security filter must NOT match {act}"
            );
        }

        // MEDIUM #7: license duration_days explicit validation
        assert_eq!(views::parse_license_duration_days("365"), Ok(365));
        assert_eq!(views::parse_license_duration_days("1"), Ok(1));
        assert_eq!(views::parse_license_duration_days("3650"), Ok(3650));
        assert!(views::parse_license_duration_days("").is_err());
        assert!(views::parse_license_duration_days("abc").is_err());
        assert!(views::parse_license_duration_days("0").is_err());
        assert!(views::parse_license_duration_days("-10").is_err());
        assert!(views::parse_license_duration_days("3651").is_err());

        // LOW #8: ws_status_badge_spec, mail failed status, TOTP whitespace normalization, config path parser
        assert_eq!(
            views::ws_status_badge_spec("read_only_frozen"),
            ("只读冻结", PillTone::Red)
        );
        assert_eq!(
            views::ws_status_badge_spec("quota_warn"),
            ("存储告警", PillTone::Amber)
        );
        assert_eq!(
            views::ws_status_badge_spec("suspended"),
            ("已冻结", PillTone::Red)
        );
        assert_eq!(
            views::ws_status_badge_spec("active"),
            ("活跃", PillTone::Green)
        );

        assert!(views::is_failed_mail_status("retrying"));
        assert!(views::is_failed_mail_status("abandoned"));
        assert!(!views::is_failed_mail_status("pending"));
        assert!(!views::is_failed_mail_status("sent"));

        assert_eq!(
            views::normalize_totp_code("123 456"),
            Some("123456".to_string())
        );
        assert_eq!(
            views::normalize_totp_code(" 123-456 "),
            Some("123456".to_string())
        );
        assert_eq!(views::normalize_totp_code("12345"), None);
        assert_eq!(views::normalize_totp_code("12345a"), None);

        assert_eq!(
            config_domain_from_mutation_path("/ops/v1/config/push"),
            Some("push".to_string())
        );
        assert_eq!(
            config_domain_from_mutation_path("/ops/v1/config/mail/rollback"),
            Some("mail".to_string())
        );
        assert_eq!(
            config_domain_from_mutation_path("/ops/v1/config/auth/rotate-jwt"),
            None
        );

        // HIGH #5, MEDIUM #7 & LOW #8: session_epoch, set_route/clear_session_state cleanup,
        // single Primary CTA variant transitions, and no-panic render_confirm_dialog(None) inside reactive runtime.
        use nsh_core::{ApproxTextEngine, MountBatch};
        use nsh_engine::{App, LocalEngine, MountSink, Root};

        struct NoopSink;
        impl MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }

        #[component]
        fn StateAndQuietPrecisionProbe() -> impl IntoElement {
            let state = OpsConsoleState::build_default();
            let e0 = state.current_session_epoch();
            let r0 = state.current_route_epoch();
            assert!(state.is_route_refresh_current(e0, r0, OpsRoute::Overview));
            state.pending_sponsor.set(Some(PendingSponsor {
                ws_id: "ws-1".into(),
                ws_name: "Demo".into(),
                target_sponsored: true,
            }));
            state.pending_revoke_jti.set(Some("jti-1".into()));
            state.set_route(OpsRoute::Tenants);
            assert!(state.pending_sponsor.get_untracked().is_none());
            assert!(state.pending_revoke_jti.get_untracked().is_none());
            let r1 = state.current_route_epoch();
            assert_eq!(r1, r0 + 1, "set_route must bump route_epoch");
            assert!(
                !state.is_route_refresh_current(e0, r0, OpsRoute::Overview),
                "stale Overview refresh must be rejected after switching to Tenants"
            );
            assert!(
                !state.is_route_refresh_current(e0, r1, OpsRoute::Overview),
                "mismatched route must be rejected even with current route_epoch"
            );
            assert!(state.is_route_refresh_current(e0, r1, OpsRoute::Tenants));
            let r2 = state.bump_route_epoch();
            assert!(
                !state.is_route_refresh_current(e0, r1, OpsRoute::Tenants),
                "earlier overlapping refresh on same route must be invalidated"
            );
            assert!(state.is_route_refresh_current(e0, r2, OpsRoute::Tenants));

            // R2-15: bumping users_search_seq invalidates an earlier UsersRecovery refresh write
            // even while session_epoch, route_epoch, and route stay unchanged.
            state.set_route(OpsRoute::UsersRecovery);
            let r_users = state.current_route_epoch();
            let s_users0 = state.current_users_search_seq();
            assert!(state.is_users_refresh_current(e0, r_users, OpsRoute::UsersRecovery, s_users0));
            let s_users1 = state.bump_users_search_seq();
            assert_eq!(s_users1, s_users0 + 1);
            assert!(
                !state.is_users_refresh_current(e0, r_users, OpsRoute::UsersRecovery, s_users0),
                "R2-15: bumping users_search_seq must invalidate earlier UsersRecovery refresh"
            );
            assert!(state.is_users_refresh_current(e0, r_users, OpsRoute::UsersRecovery, s_users1));
            state.set_route(OpsRoute::Tenants);
            let r2 = state.current_route_epoch();

            state.pending_sponsor.set(Some(PendingSponsor {
                ws_id: "ws-2".into(),
                ws_name: "Demo2".into(),
                target_sponsored: false,
            }));
            state.pending_revoke_jti.set(Some("jti-2".into()));
            state.clear_session_state();
            assert!(!state.is_session_epoch(e0));
            assert_eq!(state.current_session_epoch(), e0 + 1);
            assert_eq!(state.current_route_epoch(), r2 + 1);
            assert!(
                !state.is_route_refresh_current(e0, r2, OpsRoute::Tenants),
                "clear_session_state must invalidate prior route refresh epochs"
            );
            assert!(state.pending_sponsor.get_untracked().is_none());
            assert!(state.pending_revoke_jti.get_untracked().is_none());

            // Quiet Precision: btnSaveConfig is Primary when clean, demotes to Secondary when dirty (floating CTA takes Primary)
            let cfg_snap = OpsAllConfigsResponse {
                domains: [(
                    "mail".to_string(),
                    OpsDomainSnapshot {
                        config_public: json!({ "transport": "log", "mail_from": "orig@oarchat.com", "verify_ttl_minutes": 15 }),
                        secrets_masked: json!({}),
                        version: 1,
                        updated_at: None,
                    },
                )]
                .into_iter()
                .collect(),
                revisions: Vec::new(),
            };
            config_view::hydrate_domains(state, &cfg_snap);
            assert_eq!(
                config_view::config_save_button_variant(state, "mail"),
                V::Primary
            );
            state.unsaved_mail_from.set("draft@oarchat.com".into());
            assert_eq!(
                config_view::config_save_button_variant(state, "mail"),
                V::Secondary,
                "btnSaveConfig must demote to Secondary when floating unsaved bar CTA is visible"
            );

            // Quiet Precision: btnOpenCreateOperator demotes to Secondary when blocking modal is open
            assert_eq!(views::create_operator_button_variant(state), V::Primary);
            state.create_operator_modal_open.set(true);
            assert_eq!(
                views::create_operator_button_variant(state),
                V::Secondary,
                "btnOpenCreateOperator must demote to Secondary while create operator modal is open"
            );
            state.create_operator_modal_open.set(false);

            // R2-21: drawer Primary CTAs (drawerBtnSaveQuota / drawerBtnIssueRecovery) demote to Secondary
            // whenever a modal opens above the drawer.
            assert_eq!(views::drawer_primary_cta_variant(state), V::Primary);
            state.cmd_palette_open.set(true);
            assert_eq!(
                views::drawer_primary_cta_variant(state),
                V::Secondary,
                "R2-21: drawer Primary CTA must demote to Secondary when modal opens above drawer"
            );
            state.cmd_palette_open.set(false);
            assert_eq!(views::drawer_primary_cta_variant(state), V::Primary);

            // LOW #8: render_confirm_dialog must NOT panic when pending_confirm is None
            let _ = render_confirm_dialog(state, ViewportProfile::default());

            // MEDIUM #7: custom danger dialogs mount Cancel buttons with autofocus cleanly
            state.pending_sponsor.set(Some(PendingSponsor {
                ws_id: "ws-3".into(),
                ws_name: "Revoke".into(),
                target_sponsored: false,
            }));
            state.pending_revoke_jti.set(Some("jti-3".into()));
            state.drain_modal_open.set(true);
            view()
                .child(render_sponsor_dialog(state, ViewportProfile::default()))
                .child(render_revoke_jti_dialog(state, ViewportProfile::default()))
                .child(views::render_drain_modal(state))
        }

        let probe_cfg = EngineConfig::new(App::Rust(Root::of::<StateAndQuietPrecisionProbe>()));
        let mut engine =
            LocalEngine::start(probe_cfg, ApproxTextEngine, NoopSink).expect("start probe");
        engine.pump();
    }

    #[test]
    fn headless_high_cmd_k_user_drawer_recovery_email_sent_false_and_error_retention() {
        let u_a = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
        let u_b = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
        let appr_1 = "cccccccc-cccc-cccc-cccc-cccccccccccc";
        let stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(owner_session_json()),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({ "ws_connections_active": 1 })),
            ),
            (
                "GET http://ops.local/ops/v1/audit-logs".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces/suspend-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/license".to_string(),
                json_ok(
                    json!({ "active": { "status": "community", "effective_tier": "community", "source": "none" } }),
                ),
            ),
            (
                "GET http://ops.local/ops/v1/users".to_string(),
                json_ok(json!({
                    "items": [
                        {
                            "id": u_a,
                            "email": "alice@oarchat.com",
                            "display_name": "Alice Ops",
                            "email_verified": true,
                            "email_reset_blocked": false,
                            "deactivated_at": null,
                            "auth_kind": "password",
                            "workspace_count": 1,
                            "created_at": "2026-01-01T00:00:00Z"
                        },
                        {
                            "id": u_b,
                            "email": "bob@oarchat.com",
                            "display_name": "Bob Target",
                            "email_verified": true,
                            "email_reset_blocked": false,
                            "deactivated_at": null,
                            "auth_kind": "password",
                            "workspace_count": 2,
                            "created_at": "2026-01-02T00:00:00Z"
                        }
                    ]
                })),
            ),
            (
                "GET http://ops.local/ops/v1/users/recovery-approvals".to_string(),
                json_ok(json!({
                    "items": [{
                        "id": appr_1,
                        "target_user_id": u_b,
                        "current_email": "bob@oarchat.com",
                        "display_name": "Bob Target",
                        "new_email": "bob-new@oarchat.com",
                        "ticket_id": "SUP-2026-999",
                        "reason": "verified via video call",
                        "requested_by": "00000000-0000-0000-0000-000000000002",
                        "requested_by_email": "support@oarchat.com",
                        "approved_by_email": null,
                        "status": "pending",
                        "expires_at": "2026-12-30T00:00:00Z",
                        "created_at": "2026-12-22T00:00:00Z",
                        "decided_at": null
                    }]
                })),
            ),
            (
                format!("POST http://ops.local/ops/v1/users/{u_a}/recovery-token"),
                json_status(
                    400,
                    json!({ "code": "invalid_ticket_id", "message": "工单号格式无效" }),
                ),
            ),
            (
                format!("POST http://ops.local/ops/v1/users/{u_b}/recovery-token"),
                json_ok(json!({
                    "email_sent": false,
                    "email_error": "SMTP 550 mailbox unavailable",
                    "requires_approval": false
                })),
            ),
            (
                format!("POST http://ops.local/ops/v1/users/recovery-approvals/{appr_1}/approve"),
                json_ok(json!({
                    "email_sent": false,
                    "email_error": "Resend 429 rate limited",
                    "requires_approval": false
                })),
            ),
        ]));

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(stub.clone());
        let mut app = Headless::start(cfg).expect("start headless");

        app.wait_for("id:ops-nav-users-recovery")
            .expect("nav ready");
        app.press("id:ops-nav-users-recovery")
            .expect("open users route");
        app.wait_for(&format!("id:ops-user-row-{u_a}"))
            .expect("Alice rendered");

        // Open Alice, fill recovery_new_email + ticket, hit 400 error -> drawer stays open & input kept!
        app.press(&format!("id:ops-user-row-{u_a}"))
            .expect("open Alice drawer");
        app.wait_for("id:drawer-user-new-email")
            .expect("user drawer opened");
        app.type_text("id:drawer-user-ticket", "BAD")
            .expect("fill ticket");
        app.type_text("id:drawer-user-new-email", "alice-leak@oarchat.com")
            .expect("fill Alice new_email");
        app.press("id:drawerBtnIssueRecovery")
            .expect("submit failing Alice recovery");
        app.wait_for("工单号格式无效")
            .expect("400 error toast shown");
        assert!(
            app.screen()
                .layout("id:drawer-user-new-email")
                .expect("query drawer")
                .is_some(),
            "user drawer must stay open when recovery request fails"
        );

        // HIGH #1 + MEDIUM #7 z-order: Open Cmd+K ABOVE open drawer and jump to Bob -> MUST clear recovery_new_email!
        app.press_key("cmd+k")
            .expect("open Cmd+K above open drawer");
        app.wait_for("id:ops-cmd-input")
            .expect("Cmd+K overlay mounted above drawer");
        app.type_text("id:ops-cmd-input", "bob")
            .expect("search Bob in Cmd+K");
        app.wait_for(&format!("id:cmd-user-{u_b}"))
            .expect("Bob match rendered in Cmd+K");
        app.press(&format!("id:cmd-user-{u_b}"))
            .expect("jump to Bob drawer via Cmd+K");
        app.wait_for("Bob Target")
            .expect("Bob drawer rendered reactively");

        app.clear("id:drawer-user-ticket").expect("clear ticket");
        app.type_text("id:drawer-user-ticket", "SUP-2026-100")
            .expect("fill valid ticket");
        app.press("id:drawerBtnIssueRecovery")
            .expect("submit Bob recovery");
        // HIGH #2: email_sent == false must display email_error instead of claiming queued!
        app.wait_for("救援记录已创建，但邮件发送失败：SMTP 550 mailbox unavailable")
            .expect("email_sent=false error toast rendered for direct recovery");

        let bob_req = stub
            .requests()
            .into_iter()
            .find(|r| {
                r.url
                    .ends_with(&format!("/ops/v1/users/{u_b}/recovery-token"))
            })
            .expect("Bob recovery POST sent");
        let bob_body = body_json(&bob_req.body);
        assert!(
            bob_body.get("new_email").is_none() || bob_body["new_email"].is_null(),
            "Cmd+K jump to Bob MUST have cleared Alice's recovery_new_email, got {bob_body}"
        );

        // HIGH #2 (4-eyes approval path): approve recovery approval returning email_sent=false
        app.press("id:tab-users-approvals")
            .expect("open recovery approvals tab");
        app.wait_for(&format!("id:btn-approve-rec-{appr_1}"))
            .expect("approve button rendered");
        app.press(&format!("id:btn-approve-rec-{appr_1}"))
            .expect("open confirm dialog for approval");
        app.wait_for("id:ops-confirm-dialog-confirm")
            .expect("confirm dialog rendered");
        app.press("id:ops-confirm-dialog-confirm")
            .expect("confirm 4-eyes approval");
        app.wait_for("救援记录已创建，但邮件发送失败：Resend 429 rate limited")
            .expect("4-eyes approval email_sent=false must surface email_error");
    }

    #[test]
    fn headless_high_config_empty_banner_multi_secret_dirty_drafts_and_mail_webhook_url() {
        let stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(owner_session_json()),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({
                    "ws_connections_active": 5,
                    "config_summary": {
                        "drain_mode": false,
                        "maintenance_banner": "Server old banner"
                    }
                })),
            ),
            (
                "GET http://ops.local/ops/v1/audit-logs".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces/suspend-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/users/recovery-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/license".to_string(),
                json_ok(
                    json!({ "active": { "status": "community", "effective_tier": "community", "source": "none" } }),
                ),
            ),
            (
                "GET http://ops.local/ops/v1/config".to_string(),
                json_ok(json!({
                    "domains": {
                        "mail": {
                            "version": 1,
                            "config_public": {
                                "transport": "log",
                                "mail_from": "noreply@oarchat.com",
                                "resend_api_url": "https://api.resend.com/emails",
                                "webhook_url": "",
                                "verify_ttl_minutes": 15
                            },
                            "secrets_masked": {}
                        },
                        "push": {
                            "version": 1,
                            "config_public": {
                                "delivery_mode": "direct",
                                "relay_url": "",
                                "relay_instance_id": "",
                                "vapid_enabled": true,
                                "vapid_subject": "mailto:admin@oarchat.com",
                                "unifiedpush_enabled": true,
                                "apns_enabled": false,
                                "apns_env": "auto",
                                "apns_bundle_id": "com.oarchat.app",
                                "apns_team_id": "",
                                "apns_key_id": "",
                                "fcm_enabled": false,
                                "fcm_project_id": ""
                            },
                            "secrets_masked": {}
                        },
                        "release": {
                            "version": 1,
                            "config_public": {
                                "min_client_protocol": "1.0.0",
                                "macos_latest": "1.4.2",
                                "win_latest": "1.4.2",
                                "app_base_url": "https://oarchat.com",
                                "drain_mode": false,
                                "maintenance_banner": ""
                            },
                            "secrets_masked": {}
                        },
                        "storage": {
                            "version": 1,
                            "config_public": { "backend": "local", "max_file_size_mb": 512 },
                            "secrets_masked": {}
                        },
                        "billing": {
                            "version": 1,
                            "config_public": { "enabled": false, "environment": "test", "currency": "USD", "founding_lock_cap": 100 },
                            "secrets_masked": {}
                        }
                    },
                    "revisions": []
                })),
            ),
            (
                "PUT http://ops.local/ops/v1/config/push".to_string(),
                json_ok(json!({
                    "domain": "push",
                    "version": 2,
                    "config_public": { "delivery_mode": "direct", "fcm_enabled": false, "fcm_project_id": "oarchat-example" },
                    "secrets_masked": { "relay_auth_secret": "****", "apns_p8_key": "****", "fcm_service_account_json": "****" }
                })),
            ),
            (
                "POST http://ops.local/ops/v1/config/push/test-fcm".to_string(),
                json_ok(
                    json!({ "ok": true, "mode": "credentials_only", "project_id": "oarchat-example" }),
                ),
            ),
            (
                "PUT http://ops.local/ops/v1/config/mail".to_string(),
                json_ok(json!({
                    "domain": "mail",
                    "version": 2,
                    "config_public": { "transport": "webhook", "webhook_url": "https://hooks.oarchat.test/mail" },
                    "secrets_masked": {}
                })),
            ),
            (
                "PUT http://ops.local/ops/v1/config/release".to_string(),
                json_ok(json!({
                    "domain": "release",
                    "version": 2,
                    "config_public": { "drain_mode": false, "maintenance_banner": "" },
                    "secrets_masked": {}
                })),
            ),
        ]));

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(stub.clone());
        let mut app = Headless::start(cfg).expect("start headless");

        app.wait_for("id:ops-nav-config").expect("nav ready");
        app.press("id:ops-nav-config").expect("open config");
        app.wait_for("id:ops-cfg-tab-release")
            .expect("config tabs rendered");

        // HIGH #3: Empty maintenance_banner from backend stays "" (NOT overwritten by Chinese default)
        app.press("id:ops-cfg-tab-release")
            .expect("open release domain");
        app.wait_for("id:cfg-rel-banner")
            .expect("release banner input rendered");
        assert!(
            app.screen()
                .layout("id:ops-config-unsaved-bar")
                .expect("query unsaved bar")
                .is_none(),
            "release with empty backend maintenance_banner must be clean"
        );
        app.press("id:btnSaveConfig")
            .expect("save release with empty banner");
        app.wait_for("配置域 release 已通过乐观锁校验并热生效")
            .expect("release saved");
        let rel_req = stub
            .requests()
            .into_iter()
            .find(|r| r.method == "PUT" && r.url.ends_with("/ops/v1/config/release"))
            .expect("PUT release sent");
        assert_eq!(
            body_json(&rel_req.body)["config_public"]["maintenance_banner"],
            "",
            "release.maintenance_banner must remain empty string instead of Chinese default"
        );

        // HIGH #5: Dirty release maintenance_banner must NOT be clobbered when visiting Overview!
        app.type_text("id:cfg-rel-banner", "Planned upgrade")
            .expect("edit release banner draft");
        app.wait_for("id:ops-config-unsaved-bar")
            .expect("release marked dirty");
        app.press("id:ops-nav-overview")
            .expect("visit overview while release is dirty");
        app.wait_for("核心子系统运行状态").expect("overview loaded");
        app.press("id:ops-nav-config").expect("return to config");
        app.wait_for("id:ops-config-unsaved-bar")
            .expect("dirty release banner draft survived Overview reload");

        // MEDIUM #6: mail transport == "webhook" shows webhook_url field and diffs/persists it
        app.press("id:ops-cfg-tab-mail").expect("switch to mail");
        app.wait_for("id:cfg-mail-transport-webhook")
            .expect("webhook transport option rendered");
        app.press("id:cfg-mail-transport-webhook")
            .expect("select webhook transport");
        app.wait_for("id:cfg-mail-webhook-url")
            .expect("webhook_url input rendered when transport == webhook");
        app.type_text("id:cfg-mail-webhook-url", "https://hooks.oarchat.test/mail")
            .expect("fill mail webhook_url draft");
        app.wait_for("id:ops-config-unsaved-bar")
            .expect("mail marked dirty");

        // HIGH #4: Saving `push` clears BOTH secrets AND preserves unsaved `mail` draft!
        app.press("id:ops-cfg-tab-push").expect("switch to push");
        app.wait_for("id:cfg-secret-push-relay")
            .expect("push relay secret input rendered");
        app.type_text("id:cfg-secret-push-relay", "relay-sec-1")
            .expect("fill first push secret");
        app.type_text("id:cfg-secret-apns", "-----BEGIN PRIVATE KEY-----abc")
            .expect("fill second push secret");
        app.type_text("id:cfg-push-fcm-project", "oarchat-example")
            .expect("fill fcm project id");
        app.type_text(
            "id:cfg-secret-fcm",
            "{\"type\":\"service_account\",\"project_id\":\"oarchat-example\"}",
        )
        .expect("fill fcm service account secret");
        app.wait_for("id:ops-config-unsaved-bar")
            .expect("push marked dirty");
        app.press("id:btnSaveConfig").expect("save push");
        app.wait_for("配置域 push 已通过乐观锁校验并热生效")
            .expect("push saved");
        app.wait_for_gone(
            "id:ops-config-unsaved-bar",
            std::time::Duration::from_secs(3),
        )
        .expect("ALL push secret signals must be cleared so push is clean after save");

        let push_req = stub
            .requests()
            .into_iter()
            .find(|r| r.method == "PUT" && r.url.ends_with("/ops/v1/config/push"))
            .expect("PUT push sent");
        let push_body = body_json(&push_req.body);
        assert_eq!(
            push_body["config_public"]["fcm_project_id"],
            "oarchat-example"
        );
        assert_eq!(push_body["secrets"]["relay_auth_secret"], "relay-sec-1");
        assert_eq!(
            push_body["secrets"]["apns_p8_key"],
            "-----BEGIN PRIVATE KEY-----abc"
        );
        assert_eq!(
            push_body["secrets"]["fcm_service_account_json"],
            "{\"type\":\"service_account\",\"project_id\":\"oarchat-example\"}"
        );

        // Probe Google FCM OAuth2 credentials directly from Push Config header
        app.press("id:btnTestFcm").expect("probe FCM credentials");
        app.wait_for("Google FCM OAuth2 凭据校验通过")
            .expect("FCM probe success rendered");

        // Switch back to `mail` -> unsaved webhook_url draft MUST STILL be intact!
        app.press("id:ops-cfg-tab-mail")
            .expect("switch back to mail");
        app.wait_for("id:ops-config-unsaved-bar")
            .expect("saving push must NOT wipe unsaved mail draft");
        app.press("id:btnSaveConfig").expect("save mail webhook");
        app.wait_for("配置域 mail 已通过乐观锁校验并热生效")
            .expect("mail saved");
        let mail_req = stub
            .requests()
            .into_iter()
            .find(|r| r.method == "PUT" && r.url.ends_with("/ops/v1/config/mail"))
            .expect("PUT mail sent");
        let mail_body = body_json(&mail_req.body);
        assert_eq!(mail_body["config_public"]["transport"], "webhook");
        assert_eq!(
            mail_body["config_public"]["webhook_url"],
            "https://hooks.oarchat.test/mail"
        );

        // LOW #8: storage & billing probe helper text clarifies probing saved server config
        app.press("id:ops-cfg-tab-storage")
            .expect("switch to storage");
        app.wait_for("「探测对象存储」将检测服务端当前已保存的生效配置（不含未保存草稿）；修改后端参数后请先保存再执行探测")
            .expect("storage probe helper text clarifies saved config");
        app.press("id:ops-cfg-tab-billing")
            .expect("switch to billing");
        app.wait_for("「探测计费通道」将检测服务端当前已保存的生效配置（不含未保存草稿）；生产模式开启前请先保存 LIVE 公钥与凭据后再探测")
            .expect("billing probe helper text clarifies saved config");
    }

    #[test]
    fn headless_high_overview_401_short_circuits_followup_requests() {
        // Case A: Primary /ops/v1/overview returns 401 -> MUST NOT fire the 4 follow-up sub-requests!
        let stub_a = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(owner_session_json()),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_status(401, json!({ "code": "unauthorized", "message": "expired" })),
            ),
            (
                "GET http://ops.local/ops/v1/audit-logs".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces/suspend-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/users/recovery-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/license".to_string(),
                json_ok(json!({ "active": {} })),
            ),
        ]));
        let mut cfg_a = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg_a.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg_a.network = Some(stub_a.clone());
        let mut app_a = Headless::start(cfg_a).expect("start headless A");
        app_a
            .wait_for("id:ops-auth-card")
            .expect("401 on overview must clear session back to auth gate");
        app_a
            .wait_for("运维会话已失效，请重新登录")
            .expect("401 session expired toast shown");
        let urls_a: Vec<String> = stub_a.requests().into_iter().map(|r| r.url).collect();
        for forbidden in [
            "/ops/v1/audit-logs",
            "/ops/v1/workspaces/suspend-approvals",
            "/ops/v1/users/recovery-approvals",
            "/ops/v1/license",
        ] {
            assert!(
                !urls_a.iter().any(|u| u.ends_with(forbidden)),
                "401 on primary overview must short-circuit without calling {forbidden}, got {urls_a:?}"
            );
        }

        // Case B: Sub-request 401 MUST NOT be swallowed!
        let stub_b = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(owner_session_json()),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({ "ws_connections_active": 7 })),
            ),
            (
                "GET http://ops.local/ops/v1/audit-logs".to_string(),
                json_status(401, json!({ "code": "unauthorized", "message": "expired" })),
            ),
            (
                "GET http://ops.local/ops/v1/license".to_string(),
                json_ok(json!({ "active": {} })),
            ),
        ]));
        let mut cfg_b = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg_b.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg_b.network = Some(stub_b.clone());
        let mut app_b = Headless::start(cfg_b).expect("start headless B");
        app_b
            .wait_for("id:ops-auth-card")
            .expect("401 on overview sub-request must trigger sign-out");
        let urls_b: Vec<String> = stub_b.requests().into_iter().map(|r| r.url).collect();
        assert!(
            !urls_b.iter().any(|u| u.ends_with("/ops/v1/license")),
            "sub-request 401 must stop remaining follow-up requests, got {urls_b:?}"
        );
    }

    #[test]
    fn headless_medium_rbac_sre_support_mfa_gate_and_forms() {
        // 1. SRE (has cfg + cfg_read, NO cfg_trust): cannot see JWT rotate or license write actions, CAN see verify_error
        let sre_stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(json!({
                    "operator": {
                        "id": "00000000-0000-0000-0000-000000000002",
                        "email": "sre@oarchat.com",
                        "display_name": "SRE Ops",
                        "role": "sre",
                        "mfa_enabled": true,
                        "created_at": "2026-01-01T00:00:00Z"
                    },
                    "csrf_token": "csrf_sre",
                    "permissions": [
                        "overview_read", "cfg_read", "cfg", "drain",
                        "mail_read", "mail_retry", "security_read", "security", "audit_read"
                    ],
                    "mfa_enrollment_required": false,
                    "app_env": "production"
                })),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({ "ws_connections_active": 3 })),
            ),
            (
                "GET http://ops.local/ops/v1/audit-logs".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/config".to_string(),
                json_ok(json!({
                    "domains": {
                        "auth": { "version": 1, "config_public": { "public_registration": true }, "secrets_masked": {} }
                    },
                    "revisions": []
                })),
            ),
            (
                "GET http://ops.local/ops/v1/license".to_string(),
                json_ok(json!({
                    "active": {
                        "status": "community",
                        "effective_tier": "community",
                        "source": "db",
                        "verify_error": "Ed25519 signature verification failed",
                        "capabilities": { "push_relay_monthly_limit": 1500 }
                    },
                    "can_issue": true,
                    "push_delivery_mode": "direct",
                    "issued_licenses": [{
                        "jti": "44444444-4444-4444-4444-444444444444",
                        "tier": "self_hosted_pro",
                        "instance_id": "*",
                        "customer_name": "Acme",
                        "customer_email": "ops@acme.dev",
                        "issued_at": "2026-01-01T00:00:00Z",
                        "expires_at": "2027-01-01T00:00:00Z",
                        "grace_days": 14,
                        "air_gapped": false,
                        "created_at": "2026-01-01T00:00:00Z"
                    }],
                    "revoked_jtis": []
                })),
            ),
        ]));
        let mut sre_cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        sre_cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        sre_cfg.network = Some(sre_stub);
        let mut sre = Headless::start(sre_cfg).expect("start sre");
        sre.wait_for("id:ops-nav-config").expect("sre nav ready");
        sre.press("id:ops-nav-config").expect("open config");
        sre.wait_for("id:ops-cfg-tab-auth").expect("auth tab ready");
        sre.press("id:ops-cfg-tab-auth").expect("open auth domain");
        sre.wait_for("id:cfg-auth-ttl")
            .expect("auth domain rendered");
        assert!(
            sre.screen().layout("id:btnRotateJwt").expect("q").is_none(),
            "SRE without cfg_trust must NOT see btnRotateJwt"
        );
        sre.press("id:ops-nav-license").expect("open license");
        sre.wait_for("id:ops-license-verify-error")
            .expect("verify_error banner must be visible");
        sre.wait_for("Ed25519 signature verification failed")
            .expect("verify_error detail rendered");
        assert!(
            sre.screen()
                .layout("id:btnInstallLicense")
                .expect("q")
                .is_none(),
            "SRE without cfg_trust must NOT see btnInstallLicense"
        );
        assert!(
            sre.screen()
                .layout("id:btnOpenIssueLicense")
                .expect("q")
                .is_none(),
            "SRE without cfg_trust must NOT see btnOpenIssueLicense"
        );

        // 2. Support role (NO audit_read, NO staff_read): sidebar avatar opens self-MFA; TOTP whitespace accepted;
        //    ws_status_badge & mail outbox failed-only count verified!
        let sup_stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(json!({
                    "operator": {
                        "id": "00000000-0000-0000-0000-000000000003",
                        "email": "support@oarchat.com",
                        "display_name": "Support Agent",
                        "role": "support",
                        "mfa_enabled": false,
                        "created_at": "2026-01-01T00:00:00Z"
                    },
                    "csrf_token": "csrf_sup",
                    "permissions": [
                        "overview_read", "mail_read", "mail_retry",
                        "ws_read", "ws", "user_read", "user"
                    ],
                    "mfa_enrollment_required": false,
                    "app_env": "development"
                })),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({ "ws_connections_active": 2 })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces/suspend-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/users/recovery-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "POST http://ops.local/ops/v1/auth/totp/setup".to_string(),
                json_ok(json!({
                    "secret_base32": "JBSWY3DPEHPK3PXP",
                    "otpauth_uri": "otpauth://totp/OarChat:support@oarchat.com?secret=JBSWY3DPEHPK3PXP"
                })),
            ),
            (
                "POST http://ops.local/ops/v1/auth/totp/enable".to_string(),
                json_ok(json!({ "ok": true, "csrf_token": "csrf_sup_mfa" })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces".to_string(),
                json_ok(json!({
                    "items": [
                        {
                            "id": "11111111-1111-1111-1111-111111111111",
                            "name": "Frozen Team",
                            "slug": "frozen-team",
                            "owner_email": "f@oarchat.com",
                            "plan_tier": "free",
                            "active_members": 3,
                            "storage_bytes": 100,
                            "storage_quota_bytes": 1000,
                            "status": "read_only_frozen",
                            "lifecycle_status": "read_only_frozen",
                            "created_at": "2026-01-01T00:00:00Z"
                        },
                        {
                            "id": "22222222-2222-2222-2222-222222222222",
                            "name": "Warn Team",
                            "slug": "warn-team",
                            "owner_email": "w@oarchat.com",
                            "plan_tier": "team",
                            "active_members": 8,
                            "storage_bytes": 900,
                            "storage_quota_bytes": 1000,
                            "status": "quota_warn",
                            "lifecycle_status": "active",
                            "created_at": "2026-01-01T00:00:00Z"
                        }
                    ]
                })),
            ),
            (
                "GET http://ops.local/ops/v1/mail-outbox".to_string(),
                json_ok(json!({
                    "items": [
                        { "id": "m1", "kind": "verify", "recipient": "a@x.com", "attempts": 0, "status": "pending", "created_at": "2026-12-20T00:00:00Z" },
                        { "id": "m2", "kind": "verify", "recipient": "b@x.com", "attempts": 2, "status": "retrying", "created_at": "2026-12-20T00:00:00Z" },
                        { "id": "m3", "kind": "verify", "recipient": "c@x.com", "attempts": 1, "status": "sent", "created_at": "2026-12-20T00:00:00Z" }
                    ]
                })),
            ),
        ]));
        let mut sup_cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        sup_cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        sup_cfg.network = Some(sup_stub.clone());
        let mut sup = Headless::start(sup_cfg).expect("start support");
        sup.wait_for("id:btnOpAccountMfa")
            .expect("sidebar operator card rendered");
        sup.press("id:btnOpAccountMfa")
            .expect("support clicks sidebar avatar for self-MFA");
        sup.wait_for("管理员双因素认证 (TOTP MFA)")
            .expect("support must stay on self-MFA instead of being kicked back to Overview");

        // LOW #8: TOTP enrollment strips whitespace ("123 456" -> "123456")
        sup.type_text("id:ops-totp-setup-password", "SecretPass123")
            .expect("fill totp password");
        sup.press("id:btnSetupTotp").expect("setup totp");
        sup.wait_for("id:ops-totp-verify-code")
            .expect("totp verify input shown");
        sup.type_text("id:ops-totp-verify-code", "123 456")
            .expect("type spaced TOTP code");
        sup.press("id:btnEnableTotp").expect("enable totp");
        sup.wait_for("TOTP 双因素认证已启用")
            .expect("spaced TOTP code accepted");
        let totp_req = sup_stub
            .requests()
            .into_iter()
            .find(|r| r.url.ends_with("/ops/v1/auth/totp/enable"))
            .expect("POST totp/enable sent");
        assert_eq!(body_json(&totp_req.body)["code"], "123456");

        // LOW #8: ws_status_badge distinct labels for read_only_frozen and quota_warn
        sup.press("id:ops-nav-tenants").expect("open tenants");
        sup.wait_for("存储告警")
            .expect("quota_warn rendered as Amber pill");
        sup.wait_for("只读冻结")
            .expect("read_only_frozen rendered as Red pill");

        // LOW #8: Mail Outbox "重试全部异常任务" counts only retrying/abandoned (1), excluding pending
        sup.press("id:ops-nav-mail-outbox")
            .expect("open mail outbox");
        sup.wait_for("重试全部异常任务 (1)")
            .expect("retry-all count excludes healthy pending task");

        // 3. Mandatory MFA gate blocks Cmd+K
        let mfa_stub = Arc::new(StubNetwork::new([(
            "GET http://ops.local/ops/v1/auth/me".to_string(),
            json_ok(json!({
                "operator": {
                    "id": "00000000-0000-0000-0000-000000000004",
                    "email": "newop@oarchat.com",
                    "display_name": "New Op",
                    "role": "owner",
                    "mfa_enabled": false,
                    "created_at": "2026-01-01T00:00:00Z"
                },
                "csrf_token": "csrf_mfa_gate",
                "permissions": ["overview_read", "cfg_read", "cfg", "cfg_trust"],
                "mfa_enrollment_required": true,
                "app_env": "production"
            })),
        )]));
        let mut mfa_cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        mfa_cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        mfa_cfg.network = Some(mfa_stub);
        let mut mfa_app = Headless::start(mfa_cfg).expect("start mfa gate");
        mfa_app
            .wait_for("强制启用 TOTP 双因素认证")
            .expect("MFA gate rendered");
        assert!(
            mfa_app
                .screen()
                .layout("id:btnOpsCmdK")
                .expect("q")
                .is_none(),
            "btnOpsCmdK must be hidden during mandatory MFA enrollment"
        );
        mfa_app.press_key("cmd+k").expect("attempt cmd+k");
        mfa_app.settle();
        assert!(
            mfa_app
                .screen()
                .layout("id:ops-cmd-palette-overlay")
                .expect("q")
                .is_none(),
            "cmd+k shortcut must be blocked when mfa_enrollment_required is true"
        );

        // 4. Owner: Overview grace link -> active tab, duration_days validation, error retention on
        //    revoke JTI / create operator / ban IP, and audit security filter!
        let jti_id = "55555555-5555-5555-5555-555555555555";
        let owner_stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(owner_session_json()),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({ "ws_connections_active": 9 })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces/suspend-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/users/recovery-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/license".to_string(),
                json_ok(json!({
                    "active": {
                        "status": "grace_period",
                        "effective_tier": "self_hosted_pro",
                        "source": "db",
                        "in_grace_period": true,
                        "grace_days": 14,
                        "capabilities": { "push_relay_monthly_limit": 500000 }
                    },
                    "can_issue": true,
                    "push_delivery_mode": "relay",
                    "issued_licenses": [{
                        "jti": jti_id,
                        "tier": "self_hosted_pro",
                        "instance_id": "*",
                        "customer_name": "Acme",
                        "customer_email": "ops@acme.dev",
                        "issued_at": "2026-01-01T00:00:00Z",
                        "expires_at": "2027-01-01T00:00:00Z",
                        "grace_days": 14,
                        "air_gapped": false,
                        "created_at": "2026-01-01T00:00:00Z"
                    }],
                    "revoked_jtis": []
                })),
            ),
            (
                format!("POST http://ops.local/ops/v1/license/{jti_id}/revoke"),
                json_status(
                    400,
                    json!({ "code": "revoke_failed", "message": "吊销拒绝" }),
                ),
            ),
            (
                "GET http://ops.local/ops/v1/operators".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "POST http://ops.local/ops/v1/operators".to_string(),
                json_status(
                    409,
                    json!({ "code": "duplicate_email", "message": "邮箱已存在" }),
                ),
            ),
            (
                "GET http://ops.local/ops/v1/security".to_string(),
                json_ok(json!({ "abuse_hits": [], "active_webhooks": [], "storage_leases": [] })),
            ),
            (
                "POST http://ops.local/ops/v1/security/block-ip".to_string(),
                json_status(
                    400,
                    json!({ "code": "invalid_ip", "message": "无效 IP 地址" }),
                ),
            ),
            (
                "GET http://ops.local/ops/v1/audit-logs".to_string(),
                json_ok(json!({
                    "items": [
                        {
                            "id": 1, "operator_email": "owner@oarchat.com", "operator_role": "owner",
                            "ticket_id": "SEC-1", "action": "ratelimit.ip.blocked", "target_type": "ip",
                            "target_id": "203.0.113.1", "reason": "abuse", "diff": {}, "created_at": "2026-12-20T00:00:00Z"
                        },
                        {
                            "id": 2, "operator_email": "owner@oarchat.com", "operator_role": "owner",
                            "ticket_id": "OPS-2", "action": "config.mail.updated", "target_type": "config",
                            "target_id": "mail", "reason": "update", "diff": {}, "created_at": "2026-12-20T00:00:00Z"
                        }
                    ]
                })),
            ),
        ]));
        let mut o_cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        o_cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        o_cfg.network = Some(owner_stub.clone());
        let mut owner = Headless::start(o_cfg).expect("start owner");

        // MEDIUM #6: Overview "续约授权" navigates to "active" tab (NOT nonexistent "install")
        owner
            .wait_for("id:att-license-grace")
            .expect("license grace attention row rendered");
        owner.press("id:att-license-grace").expect("click 续约授权");
        owner
            .wait_for("当前实例授权能力矩阵")
            .expect("license active tab rendered");

        // MEDIUM #7: duration_days explicit validation rejects non-numeric and <= 0
        owner
            .press("id:btnOpenIssueLicense")
            .expect("open issue license modal");
        owner
            .wait_for("id:ops-issue-license-dialog")
            .expect("issue license dialog open");
        owner
            .type_text("id:ops-lic-cname", "Beta Corp")
            .expect("fill customer name");
        owner
            .type_text("id:ops-lic-cemail", "ops@beta.dev")
            .expect("fill customer email");
        owner.clear("id:ops-lic-days").expect("clear days");
        owner
            .type_text("id:ops-lic-days", "abc")
            .expect("fill invalid non-numeric days");
        owner
            .press("id:btnIssueLicense")
            .expect("submit invalid days");
        owner
            .wait_for("有效天数必须为正整数（1 ~ 3650）")
            .expect("non-numeric duration_days rejected");
        owner.clear("id:ops-lic-days").expect("clear days");
        owner
            .type_text("id:ops-lic-days", "0")
            .expect("fill zero days");
        owner.press("id:btnIssueLicense").expect("submit zero days");
        owner
            .wait_for("有效天数必须在 1 ~ 3650 天之间")
            .expect("<= 0 duration_days rejected");
        assert!(
            !owner_stub
                .requests()
                .iter()
                .any(|r| r.url.ends_with("/ops/v1/license/issue")),
            "invalid duration_days must never submit POST /ops/v1/license/issue"
        );
        owner
            .press("id:btnCancelIssueLicense")
            .expect("close issue modal");

        // MEDIUM #7: Revoke JTI keeps dialog open & reason intact on server error
        owner.press("id:tab-lic-issued").expect("open issued tab");
        owner
            .wait_for("id:btnRevokeLic-55555555-555")
            .expect("revoke button visible for cfg_trust owner");
        owner
            .press("id:btnRevokeLic-55555555-555")
            .expect("open revoke JTI dialog");
        owner
            .wait_for("id:ops-revoke-jti-dialog")
            .expect("revoke dialog opened");
        owner
            .type_text("id:ops-revoke-jti-reason-input", "全额退款吊销")
            .expect("fill revoke reason");
        owner
            .press("id:ops-revoke-jti-confirm")
            .expect("submit failing revoke");
        owner.wait_for("吊销拒绝").expect("revoke 400 toast shown");
        assert!(
            owner
                .screen()
                .layout("id:ops-revoke-jti-dialog")
                .expect("q")
                .is_some(),
            "revoke JTI dialog must stay open when server returns error"
        );
        owner
            .press("id:ops-revoke-jti-cancel")
            .expect("close revoke JTI dialog");

        // MEDIUM #7: Create Operator keeps modal open & inputs intact on server error
        owner
            .press("id:ops-nav-staff-admins")
            .expect("open staff admins");
        owner
            .wait_for("id:audit-cat-security")
            .expect("audit security category filter visible");
        // MEDIUM #6: Audit "安全风控" filter shows ratelimit.ip.blocked and hides config.mail.updated
        owner
            .press("id:audit-cat-security")
            .expect("select 安全风控 filter");
        owner
            .wait_for("ratelimit.ip.blocked [SEC-1]")
            .expect("ratelimit audit row matched by 安全风控");
        assert!(
            !owner
                .screen()
                .texts()
                .iter()
                .any(|t| t.contains("config.mail.updated")),
            "config.mail.updated must be filtered out under 安全风控"
        );

        owner.press("id:tab-staff-team").expect("open team tab");
        owner
            .wait_for("id:btnOpenCreateOperator")
            .expect("create operator button rendered");
        owner
            .press("id:btnOpenCreateOperator")
            .expect("open create operator modal");
        owner
            .wait_for("id:ops-create-operator-dialog")
            .expect("create operator modal opened");
        owner
            .type_text("id:ops-new-op-email", "dup@oarchat.com")
            .expect("fill email");
        owner
            .type_text("id:ops-new-op-name", "Dup Op")
            .expect("fill name");
        owner
            .type_text("id:ops-new-op-password", "StrongPass123!")
            .expect("fill password");
        owner
            .press("id:btnCreateOperator")
            .expect("submit failing create operator");
        owner.wait_for("邮箱已存在").expect("409 toast shown");
        assert!(
            owner
                .screen()
                .layout("id:ops-create-operator-dialog")
                .expect("q")
                .is_some(),
            "create operator modal must stay open on 409 error"
        );
        owner
            .press("id:btnCancelCreateOperator")
            .expect("close create operator modal");

        // MEDIUM #7: Ban IP does NOT clear block_ip_input on confirm cancel OR on 400 error
        owner
            .press("id:ops-nav-security-ops")
            .expect("open security ops");
        owner
            .wait_for("id:ops-block-ip")
            .expect("block ip input rendered");
        owner
            .type_text("id:ops-block-ip", "bad-ip")
            .expect("fill invalid ip");
        owner.press("id:btnBlockIp").expect("click ban ip");
        owner
            .wait_for("id:ops-confirm-dialog-cancel")
            .expect("confirm dialog shown");
        owner
            .press("id:ops-confirm-dialog-cancel")
            .expect("cancel confirm");
        owner
            .wait_for_gone("id:ops-confirm-dialog", std::time::Duration::from_secs(3))
            .expect("closed");
        // Clicking btnBlockIp again WITHOUT retyping must still open confirm (input was NOT wiped!)
        owner
            .press("id:btnBlockIp")
            .expect("re-open ban ip confirm with preserved input");
        owner
            .wait_for("id:ops-confirm-dialog-confirm")
            .expect("confirm reopened because block_ip_input was preserved on Cancel");
        owner
            .press("id:ops-confirm-dialog-confirm")
            .expect("submit failing ban ip");
        owner
            .wait_for("无效 IP 地址")
            .expect("ban ip 400 toast shown");
        owner
            .press("id:ops-confirm-dialog-cancel")
            .expect("dismiss confirm after error");
        // Still preserved after 400 error -> clicking btnBlockIp re-opens confirm!
        owner
            .press("id:btnBlockIp")
            .expect("re-open ban ip confirm after 400 error");
        owner
            .wait_for("id:ops-confirm-dialog-confirm")
            .expect("block_ip_input remained intact after server 400 error");
    }

    #[test]
    fn headless_quiet_precision_single_primary_cta_and_danger_dialog_autofocus() {
        // Verify custom danger dialogs mount with Cancel buttons and trigger focus without panicking,
        // and verify Quiet Precision button variant rules when overlays/unsaved bar are active.
        let stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(owner_session_json()),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({ "ws_connections_active": 1 })),
            ),
            (
                "GET http://ops.local/ops/v1/audit-logs".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces/suspend-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/users/recovery-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/license".to_string(),
                json_ok(
                    json!({ "active": { "status": "community", "effective_tier": "community", "source": "none" } }),
                ),
            ),
            (
                "GET http://ops.local/ops/v1/config".to_string(),
                json_ok(json!({
                    "domains": {
                        "mail": {
                            "version": 1,
                            "config_public": { "transport": "log", "mail_from": "orig@oarchat.com", "verify_ttl_minutes": 15 },
                            "secrets_masked": {}
                        }
                    },
                    "revisions": []
                })),
            ),
        ]));

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(stub);
        let mut app = Headless::start(cfg).expect("start headless");

        // Open Drain Modal (custom danger dialog) and verify Cancel button renders & Escape closes it
        app.wait_for("id:btnToggleDrain")
            .expect("drain button ready");
        app.press("id:btnToggleDrain").expect("open drain modal");
        app.wait_for("id:btnCancelDrainModal")
            .expect("drain modal cancel button rendered with autofocus");
        app.press_key("Escape").expect("escape closes drain modal");
        app.wait_for_gone("id:ops-drain-modal", std::time::Duration::from_secs(3))
            .expect("drain modal closed via Escape");

        // Config Center: when dirty, floating unsaved bar appears and review modal opens cleanly
        app.press("id:ops-nav-config").expect("open config");
        app.wait_for("id:cfg-mail-from").expect("mail form ready");
        app.type_text("id:cfg-mail-from", "dirty@oarchat.com")
            .expect("make mail dirty");
        app.wait_for("id:btnFloatingReviewConfig")
            .expect("floating review CTA rendered");
        app.press("id:btnFloatingReviewConfig")
            .expect("open review modal");
        app.wait_for("id:ops-config-review-dialog")
            .expect("review modal rendered");
        app.press("id:btnCancelReviewSave")
            .expect("close review modal");
        app.wait_for_gone(
            "id:ops-config-review-dialog",
            std::time::Duration::from_secs(3),
        )
        .expect("review modal closed");
    }

    type DynamicFetchHandler = Box<
        dyn Fn(&nsh_core::platform::HttpRequest) -> (u16, Value, Option<std::time::Duration>)
            + Send
            + Sync,
    >;

    struct DynamicTestNetwork {
        handler: DynamicFetchHandler,
        recorded: std::sync::Mutex<Vec<(String, String, Value)>>,
    }

    impl DynamicTestNetwork {
        fn new(
            handler: impl Fn(
                &nsh_core::platform::HttpRequest,
            ) -> (u16, Value, Option<std::time::Duration>)
            + Send
            + Sync
            + 'static,
        ) -> Arc<Self> {
            Arc::new(Self {
                handler: Box::new(handler),
                recorded: std::sync::Mutex::new(Vec::new()),
            })
        }

        fn requests(&self) -> Vec<(String, String, Value)> {
            self.recorded.lock().unwrap().clone()
        }
    }

    struct TestFetchTask;
    impl nsh_engine::FetchTask for TestFetchTask {
        fn send(&mut self, _chunk: Vec<u8>) {}
        fn finish(&mut self) {}
        fn pause(&mut self, _paused: bool) {}
        fn cancel(self: Box<Self>) {}
    }

    impl nsh_engine::Network for DynamicTestNetwork {
        fn fetch(
            &self,
            request: nsh_core::platform::HttpRequest,
            mut events: nsh_engine::FetchEvents,
        ) -> Box<dyn nsh_engine::FetchTask> {
            let parsed_body = match &request.body {
                nsh_core::platform::HttpBody::Bytes(b) if !b.is_empty() => {
                    serde_json::from_slice(b).unwrap_or(Value::Null)
                }
                _ => Value::Null,
            };
            self.recorded.lock().unwrap().push((
                request.method.clone(),
                request.url.clone(),
                parsed_body,
            ));
            let (status, body, delay) = (self.handler)(&request);
            let url = request.url;
            let bytes = serde_json::to_vec(&body).unwrap_or_default();
            let send = move || {
                events(nsh_core::platform::FetchEvent::Head(
                    nsh_core::platform::HttpHead {
                        status,
                        status_text: String::new(),
                        redirected: false,
                        url,
                        headers: vec![("content-type".into(), "application/json".into())],
                    },
                ));
                events(nsh_core::platform::FetchEvent::Data(bytes));
                events(nsh_core::platform::FetchEvent::End);
            };
            if let Some(d) = delay {
                std::thread::spawn(move || {
                    std::thread::sleep(d);
                    send();
                });
            } else {
                send();
            }
            Box::new(TestFetchTask)
        }
    }

    #[test]
    fn unit_batch2_o1_o5_o7_o8_o9_o11_helpers_and_invariants() {
        // O5: 401 with login_invalid_credentials / invalid_mfa_code must NOT be treated as session expiry
        assert!(!OpsConsoleState::is_session_expired_error(&OpsApiError {
            status: 401,
            code: "login_invalid_credentials".into(),
            message: "wrong password".into(),
        }));
        assert!(!OpsConsoleState::is_session_expired_error(&OpsApiError {
            status: 401,
            code: "invalid_mfa_code".into(),
            message: "bad code".into(),
        }));
        assert!(OpsConsoleState::is_session_expired_error(&OpsApiError {
            status: 401,
            code: "unauthorized".into(),
            message: "expired".into(),
        }));
        assert!(!OpsConsoleState::is_session_expired_error(&OpsApiError {
            status: 403,
            code: "cfg_trust_required".into(),
            message: "forbidden".into(),
        }));

        // O7: trust-boundary domain classification
        assert!(!config_view::domain_is_trust_boundary("messaging"));
        assert!(!config_view::domain_is_trust_boundary("release"));
        for dom in [
            "mail",
            "auth",
            "oauth",
            "push",
            "storage",
            "plans",
            "billing",
            "ratelimit",
            "ops_self",
        ] {
            assert!(
                config_view::domain_is_trust_boundary(dom),
                "{dom} must be classified as trust boundary"
            );
        }
        assert!(!config_view::release_has_non_drain_diffs(&[
            config_view::ConfigDiffRow {
                key: "drain_mode".into(),
                old_val: "false".into(),
                new_val: "true".into(),
            },
            config_view::ConfigDiffRow {
                key: "maintenance_banner".into(),
                old_val: "".into(),
                new_val: "Upgrade".into(),
            },
        ]));
        assert!(config_view::release_has_non_drain_diffs(&[
            config_view::ConfigDiffRow {
                key: "macos_latest".into(),
                old_val: "1.4.2".into(),
                new_val: "2.0.0".into(),
            },
        ]));

        // O8: URL query encoding & users backend filter mapping
        assert_eq!(
            encode_query_component("alice@oarchat.com"),
            "alice%40oarchat.com"
        );
        assert_eq!(
            encode_query_component("张三 test+1"),
            "%E5%BC%A0%E4%B8%89%20test%2B1"
        );
        assert_eq!(OpsConsoleState::users_backend_filter("all"), "all");
        assert_eq!(OpsConsoleState::users_backend_filter("active"), "active");
        assert_eq!(OpsConsoleState::users_backend_filter("locked"), "locked");
        assert_eq!(
            OpsConsoleState::users_backend_filter("deactivated"),
            "deactivated"
        );
        assert_eq!(
            OpsConsoleState::build_users_search_path("", "all"),
            "/ops/v1/users"
        );
        assert_eq!(
            OpsConsoleState::build_users_search_path("", "active"),
            "/ops/v1/users?filter=active"
        );
        assert_eq!(
            OpsConsoleState::build_users_search_path("alice@x.com", "active"),
            "/ops/v1/users?q=alice%40x.com&filter=active"
        );
        assert_eq!(
            OpsConsoleState::build_users_search_path("alice@x.com", "locked"),
            "/ops/v1/users?q=alice%40x.com&filter=locked"
        );
        assert_eq!(
            OpsConsoleState::build_users_search_path("", "deactivated"),
            "/ops/v1/users?filter=deactivated"
        );

        // O9: exhaustive 5-status Storage Lease badges
        assert_eq!(
            views::storage_lease_badge_spec("committed"),
            ("已提交", PillTone::Green)
        );
        assert_eq!(
            views::storage_lease_badge_spec("stale_lease"),
            ("待回收租约", PillTone::Amber)
        );
        assert_eq!(
            views::storage_lease_badge_spec("uploading"),
            ("上传中", PillTone::Accent)
        );
        assert_eq!(
            views::storage_lease_badge_spec("presigned"),
            ("已预签名", PillTone::Neutral)
        );
        assert_eq!(
            views::storage_lease_badge_spec("expired_ticket"),
            ("票据已过期", PillTone::Red)
        );

        // O11: arbitrary u64 thousands separator formatting (not hardcoded >= 500_000)
        assert_eq!(kit::fmt_u64_commas(0), "0");
        assert_eq!(kit::fmt_u64_commas(999), "999");
        assert_eq!(kit::fmt_u64_commas(1_500), "1,500");
        assert_eq!(kit::fmt_u64_commas(25_000), "25,000");
        assert_eq!(kit::fmt_u64_commas(500_000), "500,000");
        assert_eq!(kit::fmt_u64_commas(750_000), "750,000");
        assert_eq!(kit::fmt_u64_commas(1_234_567), "1,234,567");
        assert_eq!(views::fmt_limit_num(750_000), "750,000 次/月");
        assert_eq!(views::fmt_limit_num(1_000_000), "1,000,000 次/月");
    }

    #[test]
    fn headless_batch2_o1_toast_auto_dismiss_generation_and_session_guard() {
        #[component]
        fn ToastAutoDismissProbe() -> impl IntoElement {
            let s = OpsConsoleState::build_default();
            let toast_layer = when(
                move || s.toast.get().is_some(),
                move || {
                    st!(view(); absolute, inset_0, flex_col, items_center, justify_end, pb(px(28.0)), pointer_events(PointerEvents::BoxNone),
                        child(tide_toast_reactive("ops-toast", s.toast)))
                },
            );
            view()
                .relative()
                .size_full()
                .child(
                    ui_col(8.0)
                        .p(px(16.0))
                        .child(kit::btn(
                            "btnShortToast",
                            "short",
                            V::Secondary,
                            move || {
                                s.show_toast_with_duration(
                                    "first-success",
                                    OpsToastTone::Success,
                                    400,
                                );
                            },
                        ))
                        .child(kit::btn(
                            "btnOverrideToast",
                            "override",
                            V::Secondary,
                            move || {
                                s.show_toast_with_duration("first-old", OpsToastTone::Info, 120);
                                s.show_toast_with_duration(
                                    "second-newer",
                                    OpsToastTone::Warning,
                                    700,
                                );
                            },
                        ))
                        .child(kit::btn(
                            "btnSessionClearToast",
                            "clear",
                            V::Secondary,
                            move || {
                                s.show_toast_with_duration(
                                    "old-session-toast",
                                    OpsToastTone::Info,
                                    120,
                                );
                                s.clear_session_state();
                                s.show_toast_with_duration(
                                    "post-clear-toast",
                                    OpsToastTone::Warning,
                                    700,
                                );
                            },
                        )),
                )
                .child(toast_layer)
        }

        let mut cfg = EngineConfig::new(windowed_root::<ToastAutoDismissProbe>());
        cfg.viewport = Size::new(Points(800.0), Points(600.0));
        let mut app = Headless::start(cfg).expect("start toast probe");
        app.wait_for("id:btnShortToast").expect("buttons ready");

        // 1. Non-error toast auto-dismisses after duration
        app.press("id:btnShortToast").expect("trigger short toast");
        app.wait_for("first-success").expect("toast visible");
        app.wait_for_gone("first-success", std::time::Duration::from_secs(2))
            .expect("O1: non-error toast must auto-dismiss via detached timer");

        // 2. Older timer must NOT clear a newer toast (toast_generation guard)
        app.press("id:btnOverrideToast")
            .expect("trigger overridden toast");
        app.wait_for("second-newer").expect("second toast visible");
        app.wait(std::time::Duration::from_millis(220))
            .expect("advance past first-old 120ms timer");
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("second-newer")),
            "O1: earlier toast timer must NOT dismiss newer toast after generation bump"
        );
        app.wait_for_gone("second-newer", std::time::Duration::from_secs(2))
            .expect("second toast eventually auto-dismisses");

        // 3. Session epoch change invalidates old toast timer
        app.press("id:btnSessionClearToast")
            .expect("trigger session clear toast");
        app.wait_for("post-clear-toast")
            .expect("post-clear toast visible");
        app.wait(std::time::Duration::from_millis(220))
            .expect("advance past old-session 120ms timer");
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("post-clear-toast")),
            "O1: pre-clear timer must NOT dismiss post-clear toast"
        );
    }

    #[test]
    fn headless_batch2_o2_o10_search_inputs_never_remount_on_keystrokes() {
        use nsh_core::{ApproxTextEngine, MountBatch, MountItem};
        use nsh_engine::{App, LocalEngine, MountSink, Root};
        use std::sync::Mutex;

        struct MountTracker {
            input_mounts: Arc<Mutex<usize>>,
        }
        impl MountSink for MountTracker {
            fn submit(&self, batch: MountBatch) {
                for item in batch.items {
                    if matches!(item, MountItem::Input { .. }) {
                        *self.input_mounts.lock().unwrap() += 1;
                    }
                }
            }
        }

        // Mount all 4 routes' views directly with a shared state and mutate their search signals
        // across multiple keystrokes — ZERO new MountItem::Input should be created while typing!
        #[component]
        fn SearchStabilityProbe() -> impl IntoElement {
            let s = OpsConsoleState::build_default();
            s.session.set(Some(
                serde_json::from_value(owner_session_json()).expect("owner session"),
            ));
            s.mail_outbox.set(vec![
                OpsMailOutboxItem {
                    id: "m1".into(),
                    kind: "verify".into(),
                    recipient: "alpha@oarchat.com".into(),
                    attempts: 1,
                    status: "sent".into(),
                    last_error: None,
                    created_at: "2026-12-20T00:00:00Z".into(),
                },
                OpsMailOutboxItem {
                    id: "m2".into(),
                    kind: "verify".into(),
                    recipient: "beta@oarchat.com".into(),
                    attempts: 2,
                    status: "retrying".into(),
                    last_error: Some("timeout".into()),
                    created_at: "2026-12-20T00:00:00Z".into(),
                },
            ]);
            s.workspaces.set(vec![
                serde_json::from_value(json!({
                    "id": "11111111-1111-1111-1111-111111111111",
                    "name": "Alpha Studio",
                    "slug": "alpha-studio",
                    "owner_email": "a@oarchat.com",
                    "plan_tier": "team",
                    "active_members": 5,
                    "seat_limit": 50,
                    "msg_30d": 10,
                    "storage_bytes": 100,
                    "storage_quota_bytes": 1000,
                    "active_webhooks": 0,
                    "status": "active",
                    "lifecycle_status": "active",
                    "created_at": "2026-12-20T00:00:00Z"
                }))
                .expect("workspace item"),
            ]);
            s.users.set(vec![OpsUserItem {
                id: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa".into(),
                email: "alice@oarchat.com".into(),
                display_name: "Alice".into(),
                email_verified: true,
                email_reset_blocked: false,
                deactivated_at: None,
                auth_kind: "Password".into(),
                workspace_count: 1,
                created_at: "2026-12-20T00:00:00Z".into(),
            }]);
            s.audit_logs.set(vec![OpsAuditLogItem {
                id: 1,
                operator_email: "owner@oarchat.com".into(),
                operator_role: "owner".into(),
                ticket_id: "OPS-1".into(),
                action: "config.mail.updated".into(),
                target_type: "platform_settings".into(),
                target_id: "mail".into(),
                reason: "update".into(),
                diff: json!({}),
                peer_ip: Some("127.0.0.1".into()),
                created_at: "2026-12-20T00:00:00Z".into(),
            }]);
            // Drive 3 sequential keystrokes across all 4 search bars asynchronously so each
            // keystroke triggers a full reactive flush while MountTracker counts Input mounts.
            Owner::detached().run(move || {
                spawn(async move {
                    for (m, t, u, a) in [
                        ("a", "al", "al", "cfg"),
                        ("alp", "alpha", "ali", "mail"),
                        ("beta", "none", "alice", "config.mail"),
                    ] {
                        nsh_core::prelude::timer(std::time::Duration::from_millis(5)).await;
                        s.mail_search_query.set(m.into());
                        s.tenants_search_query.set(t.into());
                        s.user_search_query.set(u.into());
                        s.audit_search_query.set(a.into());
                    }
                });
            });
            ui_col(16.0)
                .child(views::render_mail_outbox(s))
                .child(views::render_tenants(s))
                .child(views::render_users_recovery(s))
                .child(views::render_staff_admins(s))
        }

        let mounts = Arc::new(Mutex::new(0usize));
        let probe_cfg = EngineConfig::new(App::Rust(Root::of::<SearchStabilityProbe>()));
        let mut engine = LocalEngine::start(
            probe_cfg,
            ApproxTextEngine,
            MountTracker {
                input_mounts: mounts.clone(),
            },
        )
        .expect("start SearchStabilityProbe");
        engine.pump();
        assert_eq!(
            *mounts.lock().unwrap(),
            4,
            "all 4 search inputs (Mail, Tenants, Users, Audit) should mount once"
        );
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            engine.pump();
        }
        assert_eq!(
            *mounts.lock().unwrap(),
            4,
            "O2: typing across all 4 search inputs must NEVER destroy or remount any Input node"
        );
        // Simulate typing into all 4 search inputs via Headless as well, and verify zero remounts
        // by also running a Headless session typing directly into each search input.
        let stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(owner_session_json()),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({ "ws_connections_active": 1 })),
            ),
            (
                "GET http://ops.local/ops/v1/audit-logs".to_string(),
                json_ok(json!({
                    "items": [
                        { "id": 1, "operator_email": "owner@oarchat.com", "operator_role": "owner", "ticket_id": "OPS-1", "action": "config.mail.updated", "target_type": "config", "target_id": "mail", "reason": "mail change", "diff": {}, "created_at": "2026-12-20T00:00:00Z" },
                        { "id": 2, "operator_email": "owner@oarchat.com", "operator_role": "owner", "ticket_id": "OPS-2", "action": "workspace.suspended", "target_type": "workspace", "target_id": "ws-1", "reason": "abuse", "diff": {}, "created_at": "2026-12-20T00:00:00Z" }
                    ]
                })),
            ),
            (
                "GET http://ops.local/ops/v1/mail-outbox".to_string(),
                json_ok(json!({
                    "items": [
                        { "id": "m1", "kind": "verify", "recipient": "alpha@oarchat.com", "attempts": 1, "status": "sent", "created_at": "2026-12-20T00:00:00Z" },
                        { "id": "m2", "kind": "verify", "recipient": "beta@oarchat.com", "attempts": 2, "status": "retrying", "created_at": "2026-12-20T00:00:00Z" }
                    ]
                })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces".to_string(),
                json_ok(json!({
                    "items": [
                        { "id": "11111111-1111-1111-1111-111111111111", "name": "Alpha Studio", "slug": "alpha-studio", "owner_email": "a@oarchat.com", "plan_tier": "team", "active_members": 3, "storage_bytes": 100, "storage_quota_bytes": 1000, "status": "active", "lifecycle_status": "active", "created_at": "2026-12-20T00:00:00Z" },
                        { "id": "22222222-2222-2222-2222-222222222222", "name": "Beta Org", "slug": "beta-org", "owner_email": "b@oarchat.com", "plan_tier": "free", "active_members": 1, "storage_bytes": 50, "storage_quota_bytes": 1000, "status": "active", "lifecycle_status": "active", "created_at": "2026-12-20T00:00:00Z" }
                    ]
                })),
            ),
            (
                "GET http://ops.local/ops/v1/workspaces/suspend-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/users/recovery-approvals".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/license".to_string(),
                json_ok(
                    json!({ "active": { "status": "community", "effective_tier": "community", "source": "none" } }),
                ),
            ),
            (
                "GET http://ops.local/ops/v1/operators".to_string(),
                json_ok(json!({ "items": [] })),
            ),
        ]));
        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(stub);
        let mut app = Headless::start(cfg).expect("start headless O2");

        // Mail search preserves focus across sequential typing
        app.wait_for("id:ops-nav-mail-outbox").expect("nav ready");
        app.press("id:ops-nav-mail-outbox").expect("open mail");
        app.wait_for("alpha@oarchat.com").expect("mail rows");
        app.type_text("id:ops-mail-search", "beta")
            .expect("type mail search");
        app.wait_for_gone("alpha@oarchat.com", std::time::Duration::from_secs(2))
            .expect("mail filtered");
        app.wait_for("beta@oarchat.com").expect("beta visible");

        // Tenants search preserves focus across typing
        app.press("id:ops-nav-tenants").expect("open tenants");
        app.wait_for("Alpha Studio").expect("tenants rows");
        app.type_text("id:ops-tenants-search", "beta")
            .expect("type tenants search");
        app.wait_for_gone("Alpha Studio", std::time::Duration::from_secs(2))
            .expect("tenants filtered");
        app.wait_for("Beta Org").expect("beta org visible");

        // Audit search preserves focus across typing
        app.press("id:ops-nav-staff-admins").expect("open audit");
        app.wait_for("config.mail.updated [OPS-1]")
            .expect("audit rows");
        app.type_text("id:ops-audit-search", "workspace")
            .expect("type audit search");
        app.wait_for_gone(
            "config.mail.updated [OPS-1]",
            std::time::Duration::from_secs(2),
        )
        .expect("audit filtered");
        app.wait_for("workspace.suspended [OPS-2]")
            .expect("workspace audit visible");
        // Verify clicking a row in the virtualized `nsh_base::DataTable` opens the Audit Detail Drawer
        let ops_dt = app
            .screen()
            .layout("id:ops-audit-data-table")
            .expect("query ops audit DataTable")
            .expect("ops audit DataTable layout")
            .bounds;
        assert!(
            ops_dt.size.width.0 > 400.0 && ops_dt.size.height.0 >= 150.0,
            "ops audit DataTable must have real non-collapsed bounds, got {ops_dt:?}"
        );
        app.press("text:workspace.suspended [OPS-2]")
            .expect("click filtered row in ops audit DataTable");
        app.wait_for("不可变审计日志详情")
            .expect("Audit Detail Drawer opened for clicked DataTable row");
        app.wait_for("OPS-2")
            .expect("Audit Detail Drawer displays clicked ticket OPS-2");
        app.press("text:关闭").expect("close Audit Detail Drawer");
        app.wait_for_gone("不可变审计日志详情", std::time::Duration::from_secs(2))
            .expect("Audit Detail Drawer dismissed");

        // O10: search_bar inside vertical ui_col (config rail) keeps non-collapsed 34pt height
        app.press("id:ops-nav-config").expect("open config");
        app.wait_for("id:ops-cfg-search-wrap")
            .expect("config search wrapper ready");
        let sr = app
            .screen()
            .layout("id:ops-cfg-search-wrap")
            .expect("query config search wrapper")
            .expect("config search wrapper layout");
        assert!(
            sr.bounds.size.height >= Points(30.0) && sr.bounds.size.height <= Points(40.0),
            "O10: search_bar outer wrapper inside vertical ui_col must keep 34pt height, got height={:?}",
            sr.bounds.size.height
        );
    }

    #[test]
    fn headless_batch2_o3_config_base_versions_conflict_and_expected_version() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let cfg_gets = Arc::new(AtomicUsize::new(0));
        let cfg_gets_c = cfg_gets.clone();
        let net = DynamicTestNetwork::new(move |req| {
            let p = req.url.strip_prefix("http://ops.local").unwrap_or(&req.url);
            match (req.method.as_str(), p) {
                ("GET", "/ops/v1/auth/me") => (200, owner_session_json(), None),
                ("GET", "/ops/v1/overview") => (200, json!({ "ws_connections_active": 1 }), None),
                ("GET", "/ops/v1/audit-logs")
                | ("GET", "/ops/v1/workspaces/suspend-approvals")
                | ("GET", "/ops/v1/users/recovery-approvals") => {
                    (200, json!({ "items": [] }), None)
                }
                ("GET", "/ops/v1/license") => (
                    200,
                    json!({ "active": { "status": "community", "effective_tier": "community", "source": "none" } }),
                    None,
                ),
                ("GET", "/ops/v1/config") => {
                    let n = cfg_gets_c.fetch_add(1, Ordering::SeqCst);
                    let ver = if n == 0 { 3 } else { 4 };
                    let from = if n == 0 {
                        "v3@oarchat.com"
                    } else {
                        "v4-other-op@oarchat.com"
                    };
                    (
                        200,
                        json!({
                            "domains": {
                                "mail": {
                                    "version": ver,
                                    "config_public": { "transport": "log", "mail_from": from, "verify_ttl_minutes": 15 },
                                    "secrets_masked": {}
                                }
                            },
                            "revisions": []
                        }),
                        None,
                    )
                }
                ("PUT", "/ops/v1/config/mail") => (
                    409,
                    json!({ "code": "config_version_conflict", "message": "配置域 mail 最新版本为 v4" }),
                    None,
                ),
                _ => (
                    404,
                    json!({ "code": "not_found", "message": "not found" }),
                    None,
                ),
            }
        });

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(net.clone());
        let mut app = Headless::start(cfg).expect("start headless O3");

        app.wait_for("id:ops-nav-config").expect("nav ready");
        app.press("id:ops-nav-config").expect("open config");
        app.wait_for("id:cfg-mail-from").expect("mail loaded at v3");
        app.type_text("id:cfg-mail-from", "my-draft@oarchat.com")
            .expect("make mail dirty on v3");
        app.wait_for("id:ops-config-unsaved-bar")
            .expect("mail marked dirty");

        // Refresh -> server returns v4, dirty form must keep base_version=3 and warn!
        app.press("id:btnRefreshData")
            .expect("refresh config to v4");
        app.wait_for("id:ops-config-version-conflict-banner")
            .expect("O3: editor must render version conflict warning banner");

        // Diff review modal must also warn AND display expected_version: 3
        app.press("id:btnFloatingReviewConfig")
            .expect("open review modal");
        app.wait_for("id:ops-config-review-conflict-banner")
            .expect("O3: review modal must render version conflict warning banner");
        app.wait_for(
            "将携带乐观锁 expected_version: 3 写入配置并通过 PostgreSQL NOTIFY 广播至全部后端节点。",
        )
        .expect("O3: review modal must show base expected_version 3");

        // Submitting MUST send expected_version == 3 (NOT server's 4!)
        app.press("id:btnConfirmReviewSave")
            .expect("submit stale draft");
        app.wait_for("配置域 mail 最新版本为 v4")
            .expect("409 conflict toast surfaced");
        let put_req = net
            .requests()
            .into_iter()
            .find(|(m, u, _)| m == "PUT" && u.ends_with("/ops/v1/config/mail"))
            .expect("PUT mail sent");
        assert_eq!(
            put_req.2["expected_version"], 3,
            "O3: dirty form must send original base version (3), NEVER refreshed server version (4)"
        );

        // Close modal and click Reload v4 -> clears conflict banner and dirty bar
        app.press("id:btnCancelReviewSave")
            .expect("close review modal");
        app.press("id:btnReloadLatestDomain")
            .expect("reload latest server v4");
        app.wait_for_gone(
            "id:ops-config-version-conflict-banner",
            std::time::Duration::from_secs(2),
        )
        .expect("conflict banner cleared after reloading v4");
    }

    #[test]
    fn headless_batch2_o4_busy_locks_block_double_submit_and_escape() {
        let (gate_tx, gate_rx) = std::sync::mpsc::channel::<()>();
        let gate_rx = Arc::new(std::sync::Mutex::new(gate_rx));
        let recorded = Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));

        struct GatedNetwork {
            gate_rx: Arc<std::sync::Mutex<std::sync::mpsc::Receiver<()>>>,
            recorded: Arc<std::sync::Mutex<Vec<(String, String)>>>,
        }
        impl nsh_engine::Network for GatedNetwork {
            fn fetch(
                &self,
                request: nsh_core::platform::HttpRequest,
                mut events: nsh_engine::FetchEvents,
            ) -> Box<dyn nsh_engine::FetchTask> {
                let p = request
                    .url
                    .strip_prefix("http://ops.local")
                    .unwrap_or(&request.url)
                    .to_string();
                self.recorded
                    .lock()
                    .unwrap()
                    .push((request.method.clone(), p.clone()));
                let url = request.url;
                let reply = |body: Value| {
                    let bytes = serde_json::to_vec(&body).unwrap_or_default();
                    (url, bytes)
                };
                if request.method == "POST" && p == "/ops/v1/operators" {
                    let (url, bytes) = reply(json!({ "ok": true }));
                    let rx = self.gate_rx.clone();
                    std::thread::spawn(move || {
                        let _ = rx
                            .lock()
                            .unwrap()
                            .recv_timeout(std::time::Duration::from_secs(5));
                        events(nsh_core::platform::FetchEvent::Head(
                            nsh_core::platform::HttpHead {
                                status: 200,
                                status_text: String::new(),
                                redirected: false,
                                url,
                                headers: vec![("content-type".into(), "application/json".into())],
                            },
                        ));
                        events(nsh_core::platform::FetchEvent::Data(bytes));
                        events(nsh_core::platform::FetchEvent::End);
                    });
                    return Box::new(TestFetchTask);
                }
                let body = match (request.method.as_str(), p.as_str()) {
                    ("GET", "/ops/v1/auth/me") => owner_session_json(),
                    ("GET", "/ops/v1/overview") => json!({ "ws_connections_active": 1 }),
                    ("GET", "/ops/v1/license") => {
                        json!({ "active": { "status": "community", "effective_tier": "community", "source": "none" } })
                    }
                    _ => json!({ "items": [] }),
                };
                let (url, bytes) = reply(body);
                events(nsh_core::platform::FetchEvent::Head(
                    nsh_core::platform::HttpHead {
                        status: 200,
                        status_text: String::new(),
                        redirected: false,
                        url,
                        headers: vec![("content-type".into(), "application/json".into())],
                    },
                ));
                events(nsh_core::platform::FetchEvent::Data(bytes));
                events(nsh_core::platform::FetchEvent::End);
                Box::new(TestFetchTask)
            }
        }

        let net = Arc::new(GatedNetwork {
            gate_rx,
            recorded: recorded.clone(),
        });

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(net);
        let mut app = Headless::start(cfg).expect("start headless O4");

        app.wait_for("id:ops-nav-staff-admins").expect("nav ready");
        app.press("id:ops-nav-staff-admins").expect("open staff");
        app.wait_for("id:tab-staff-team").expect("team tab ready");
        app.press("id:tab-staff-team").expect("open team tab");
        app.wait_for("id:btnOpenCreateOperator").expect("btn ready");
        app.press("id:btnOpenCreateOperator")
            .expect("open create modal");
        app.wait_for("id:ops-create-operator-dialog")
            .expect("modal open");
        app.type_text("id:ops-new-op-email", "new-sre@oarchat.com")
            .expect("fill email");
        app.type_text("id:ops-new-op-name", "New SRE")
            .expect("fill name");
        app.type_text("id:ops-new-op-password", "StrongPass123!")
            .expect("fill password");

        // Submit -> held in flight by gate_tx!
        app.press("id:btnCreateOperator").expect("submit once");
        app.wait_for("创建中…")
            .expect("submit button switched to busy state");

        // While mutation_busy is true: Escape & backdrop click & disabled submit must NOT dismiss or double-post
        app.press_key("Escape").expect("press Escape while busy");
        let _ = app.press("id:ops-create-operator-scrim");
        let _ = app.press("id:btnCreateOperator");
        let _ = app.press("id:btnCancelCreateOperator");
        app.settle();
        assert!(
            app.screen()
                .layout("id:ops-create-operator-dialog")
                .expect("query modal")
                .is_some(),
            "O4: Escape, cancel, and backdrop click must NOT dismiss modal while mutation_busy is true"
        );
        let in_flight_posts = recorded
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p)| m == "POST" && p == "/ops/v1/operators")
            .count();
        assert_eq!(
            in_flight_posts, 1,
            "O4: clicking disabled submit while mutation_busy must NOT fire a duplicate POST"
        );

        // Release in-flight POST -> modal closes cleanly and only ONE POST was sent
        gate_tx.send(()).expect("release POST /ops/v1/operators");
        app.wait_for("已创建新运维员账号")
            .expect("create operator completed");
        app.wait_for_gone(
            "id:ops-create-operator-dialog",
            std::time::Duration::from_secs(2),
        )
        .expect("modal closed after completion");
        let post_count = recorded
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p)| m == "POST" && p == "/ops/v1/operators")
            .count();
        assert_eq!(
            post_count, 1,
            "O4: busy lock must prevent duplicate POST /ops/v1/operators"
        );

        // Also unit-verify stale (epoch, seq) cannot clear newer busy lock
        use nsh_core::{ApproxTextEngine, MountBatch};
        use nsh_engine::{App, LocalEngine, MountSink, Root};
        struct NoopSink;
        impl MountSink for NoopSink {
            fn submit(&self, _batch: MountBatch) {}
        }
        #[component]
        fn SeqGuardProbe() -> impl IntoElement {
            let s = OpsConsoleState::build_default();
            let (e1, seq1) = s.begin_mutation().expect("first mutation lock");
            assert!(
                s.begin_mutation().is_none(),
                "concurrent begin_mutation must short-circuit"
            );
            assert!(!s.finish_mutation(e1, seq1 + 1), "wrong seq must fail");
            assert!(s.mutation_busy.get_untracked(), "still busy");
            assert!(s.finish_mutation(e1, seq1), "matching seq clears busy");
            assert!(!s.mutation_busy.get_untracked());

            let (e2, seq2) = s.begin_auth_request().expect("first auth lock");
            assert!(
                s.begin_auth_request().is_none(),
                "concurrent begin_auth_request must short-circuit"
            );
            s.clear_session_state();
            assert!(!s.auth_busy.get_untracked(), "clear resets auth_busy");
            assert!(
                !s.finish_auth_request(e2, seq2),
                "stale auth request after clear_session_state must be rejected"
            );
            view()
        }
        let mut engine = LocalEngine::start(
            EngineConfig::new(App::Rust(Root::of::<SeqGuardProbe>())),
            ApproxTextEngine,
            NoopSink,
        )
        .expect("start SeqGuardProbe");
        engine.pump();
    }

    #[test]
    fn headless_batch2_o5_totp_401_wrong_password_does_not_logout() {
        let stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(json!({
                    "operator": {
                        "id": "00000000-0000-0000-0000-000000000003",
                        "email": "support@oarchat.com",
                        "display_name": "Support Agent",
                        "role": "support",
                        "mfa_enabled": false,
                        "created_at": "2026-01-01T00:00:00Z"
                    },
                    "csrf_token": "csrf_sup",
                    "permissions": ["overview_read"],
                    "mfa_enrollment_required": true,
                    "app_env": "production"
                })),
            ),
            (
                "POST http://ops.local/ops/v1/auth/totp/setup".to_string(),
                json_ok(json!({
                    "secret_base32": "JBSWY3DPEHPK3PXP",
                    "otpauth_uri": "otpauth://totp/OarChat:support@oarchat.com?secret=JBSWY3DPEHPK3PXP"
                })),
            ),
            (
                "POST http://ops.local/ops/v1/auth/totp/enable".to_string(),
                json_status(
                    401,
                    json!({ "code": "login_invalid_credentials", "message": "当前管理员密码错误" }),
                ),
            ),
        ]));

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(stub);
        let mut app = Headless::start(cfg).expect("start headless O5");

        app.wait_for("id:ops-totp-setup-password")
            .expect("MFA gate ready");
        app.type_text("id:ops-totp-setup-password", "WrongPass123")
            .expect("enter password");
        app.press("id:btnSetupTotp").expect("setup totp");
        app.wait_for("Base32 Secret: JBSWY3DPEHPK3PXP")
            .expect("totp secret generated");
        app.type_text("id:ops-totp-verify-code", "123456")
            .expect("enter totp code");
        app.press("id:btnEnableTotp")
            .expect("submit with wrong password -> 401 login_invalid_credentials");
        app.wait_for("当前管理员密码错误")
            .expect("O5: error toast rendered");
        assert!(
            app.screen()
                .layout("id:ops-auth-card")
                .expect("query auth card")
                .is_none(),
            "O5: 401 login_invalid_credentials during TOTP enable must NOT log operator out"
        );
        app.wait_for("Base32 Secret: JBSWY3DPEHPK3PXP")
            .expect("O5: TOTP enrollment secret must remain preserved");
    }

    #[test]
    fn headless_batch2_o6_live_drain_decoupled_from_release_draft_and_modal() {
        let server_drain = Arc::new(std::sync::Mutex::new((false, String::new())));
        let sd_c = server_drain.clone();
        let net = DynamicTestNetwork::new(move |req| {
            let p = req.url.strip_prefix("http://ops.local").unwrap_or(&req.url);
            match (req.method.as_str(), p) {
                ("GET", "/ops/v1/auth/me") => (200, owner_session_json(), None),
                ("GET", "/ops/v1/overview") => {
                    let (dm, bn) = sd_c.lock().unwrap().clone();
                    (
                        200,
                        json!({
                            "ws_connections_active": 4,
                            "config_summary": { "drain_mode": dm, "maintenance_banner": bn }
                        }),
                        None,
                    )
                }
                ("GET", "/ops/v1/audit-logs")
                | ("GET", "/ops/v1/workspaces/suspend-approvals")
                | ("GET", "/ops/v1/users/recovery-approvals") => {
                    (200, json!({ "items": [] }), None)
                }
                ("GET", "/ops/v1/license") => (
                    200,
                    json!({ "active": { "status": "community", "effective_tier": "community", "source": "none" } }),
                    None,
                ),
                ("GET", "/ops/v1/config") => {
                    let (dm, bn) = sd_c.lock().unwrap().clone();
                    (
                        200,
                        json!({
                            "domains": {
                                "release": {
                                    "version": if dm { 3 } else { 2 },
                                    "config_public": {
                                        "min_client_protocol": "1.0.0",
                                        "macos_latest": "1.4.2",
                                        "win_latest": "1.4.2",
                                        "app_base_url": "https://oarchat.com",
                                        "drain_mode": dm,
                                        "maintenance_banner": bn
                                    },
                                    "secrets_masked": {}
                                }
                            },
                            "revisions": []
                        }),
                        None,
                    )
                }
                ("PUT", "/ops/v1/config/release") => {
                    let body: Value = match &req.body {
                        nsh_core::platform::HttpBody::Bytes(b) => {
                            serde_json::from_slice(b).unwrap_or(Value::Null)
                        }
                        _ => Value::Null,
                    };
                    let dm = body["config_public"]["drain_mode"]
                        .as_bool()
                        .unwrap_or(false);
                    let bn = body["config_public"]["maintenance_banner"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    *sd_c.lock().unwrap() = (dm, bn.clone());
                    (
                        200,
                        json!({
                            "domain": "release",
                            "version": 3,
                            "config_public": {
                                "min_client_protocol": "1.0.0",
                                "macos_latest": "1.4.2",
                                "win_latest": "1.4.2",
                                "app_base_url": "https://oarchat.com",
                                "drain_mode": dm,
                                "maintenance_banner": bn
                            },
                            "secrets_masked": {}
                        }),
                        None,
                    )
                }
                _ => (200, json!({}), None),
            }
        });

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(net.clone());
        let mut app = Headless::start(cfg).expect("start headless O6");

        // 1. Edit /config/release draft (macos_latest + drain toggle + draft banner) WITHOUT saving
        app.wait_for("id:ops-nav-config").expect("nav ready");
        app.press("id:ops-nav-config").expect("open config");
        app.wait_for("id:ops-cfg-tab-release")
            .expect("release tab ready");
        app.press("id:ops-cfg-tab-release")
            .expect("open release domain");
        app.wait_for("id:cfg-rel-macos")
            .expect("release form ready");
        app.clear("id:cfg-rel-macos").expect("clear macos");
        app.type_text("id:cfg-rel-macos", "2.9.9")
            .expect("edit unsaved macos_latest");
        app.press("id:cfg-rel-drain")
            .expect("toggle draft drain switch");
        app.type_text("id:cfg-rel-banner", "Unsaved draft banner")
            .expect("type draft banner");
        app.settle();

        // Unsaved draft edits MUST NOT flip live DRAIN banner or sidebar DRAIN badge!
        assert!(
            app.screen()
                .layout("id:ops-maintenance-banner")
                .expect("query banner")
                .is_none(),
            "O6: unsaved /config/release drain toggle must NOT show live top maintenance banner"
        );
        assert!(
            !app.screen().texts().contains(&"DRAIN"),
            "O6: unsaved /config/release drain toggle must NOT flip sidebar badge to DRAIN"
        );

        // 2. Navigate to Overview, open Drain Modal, enable drain with a SEPARATE banner
        app.press("id:ops-nav-overview").expect("go to overview");
        app.wait_for("id:btnToggleDrain")
            .expect("overview drain button ready");
        app.press("id:btnToggleDrain").expect("open drain modal");
        app.wait_for("id:ops-drain-modal-banner")
            .expect("drain modal open");
        app.type_text("id:ops-drain-modal-banner", "Live outage banner")
            .expect("fill modal banner");
        app.press("id:btnConfirmDrainModal")
            .expect("confirm drain modal");
        app.wait_for("维护排空广播已开启")
            .expect("drain enabled toast");
        app.wait_for("id:ops-maintenance-banner")
            .expect("live maintenance banner now visible");
        app.wait_for("维护排空广播已开启：Live outage banner")
            .expect("live banner shows modal text");
        app.wait_for("DRAIN")
            .expect("sidebar badge flipped to DRAIN");

        // Verify PUT /ops/v1/config/release used modal banner & server macos_latest (1.4.2, NOT 2.9.9)
        let (_, _, put_body) = net
            .requests()
            .into_iter()
            .find(|(m, u, _)| m == "PUT" && u.ends_with("/ops/v1/config/release"))
            .expect("PUT release sent");
        assert_eq!(put_body["config_public"]["drain_mode"], true);
        assert_eq!(
            put_body["config_public"]["maintenance_banner"],
            "Live outage banner"
        );
        assert_eq!(
            put_body["config_public"]["macos_latest"], "1.4.2",
            "O6: drain modal must NOT send unsaved /config/release macos_latest draft"
        );

        // 3. Return to /config/release -> unsaved draft (`2.9.9`) must STILL be intact (dirty)!
        app.press("id:ops-nav-config").expect("return to config");
        app.wait_for("id:ops-config-unsaved-bar")
            .expect("O6: toggling drain from modal must NOT wipe unsaved /config/release draft");
    }

    #[test]
    fn headless_batch2_o7_sre_rbac_trust_boundary_and_release_drain_only() {
        let stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(json!({
                    "operator": {
                        "id": "00000000-0000-0000-0000-000000000002",
                        "email": "sre@oarchat.com",
                        "display_name": "SRE Ops",
                        "role": "sre",
                        "mfa_enabled": true,
                        "created_at": "2026-01-01T00:00:00Z"
                    },
                    "csrf_token": "csrf_sre_o7",
                    "permissions": [
                        "overview_read", "cfg_read", "cfg", "drain",
                        "mail_read", "mail_retry", "security_read", "security", "audit_read"
                    ],
                    "mfa_enrollment_required": false,
                    "app_env": "production"
                })),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({ "ws_connections_active": 2 })),
            ),
            (
                "GET http://ops.local/ops/v1/audit-logs".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/license".to_string(),
                json_ok(
                    json!({ "active": { "status": "community", "effective_tier": "community", "source": "none" } }),
                ),
            ),
            (
                "GET http://ops.local/ops/v1/config".to_string(),
                json_ok(json!({
                    "domains": {
                        "mail": {
                            "version": 2,
                            "config_public": { "transport": "log", "mail_from": "noreply@oarchat.com", "verify_ttl_minutes": 15 },
                            "secrets_masked": {}
                        },
                        "messaging": {
                            "version": 1,
                            "config_public": { "max_message_chars": 10000, "max_attachments_per_msg": 10, "presence_ttl_secs": 90 },
                            "secrets_masked": {}
                        },
                        "release": {
                            "version": 1,
                            "config_public": { "min_client_protocol": "1.0.0", "macos_latest": "1.4.2", "win_latest": "1.4.2", "app_base_url": "https://oarchat.com", "drain_mode": false, "maintenance_banner": "" },
                            "secrets_masked": {}
                        }
                    },
                    "revisions": [
                        { "id": 2, "domain": "mail", "version": 2, "change_note": "v2", "operator_name": "Owner", "created_at": "2026-12-20T00:00:00Z" },
                        { "id": 1, "domain": "mail", "version": 1, "change_note": "v1", "operator_name": "Owner", "created_at": "2026-12-19T00:00:00Z" }
                    ]
                })),
            ),
            (
                "PUT http://ops.local/ops/v1/config/messaging".to_string(),
                json_ok(json!({
                    "domain": "messaging",
                    "version": 2,
                    "config_public": { "max_message_chars": 12000, "max_attachments_per_msg": 10, "presence_ttl_secs": 90 },
                    "secrets_masked": {}
                })),
            ),
            (
                "PUT http://ops.local/ops/v1/config/release".to_string(),
                json_ok(json!({
                    "domain": "release",
                    "version": 2,
                    "config_public": { "min_client_protocol": "1.0.0", "macos_latest": "1.4.2", "win_latest": "1.4.2", "app_base_url": "https://oarchat.com", "drain_mode": true, "maintenance_banner": "SRE drain" },
                    "secrets_masked": {}
                })),
            ),
        ]));

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(stub.clone());
        let mut app = Headless::start(cfg).expect("start headless O7");

        // Overview drain button IS visible for SRE
        app.wait_for("id:btnToggleDrain")
            .expect("SRE with drain perm must see btnToggleDrain");

        // Trust-boundary domain `mail`: readonly banner shown, save & rollback disabled!
        app.press("id:ops-nav-config").expect("open config");
        app.wait_for("id:ops-config-trust-readonly-banner")
            .expect("O7: SRE on mail must see trust-boundary read-only banner");
        app.wait_for("保存受限（需 cfg_trust）")
            .expect("O7: save button indicates cfg_trust required");
        app.press("id:btnOpenConfigRevisions")
            .expect("open mail revisions drawer");
        app.wait_for("id:ops-revisions-trust-readonly-notice")
            .expect("O7: revisions drawer shows cfg_trust notice");
        assert!(
            app.screen()
                .layout("id:btnRollback-mail-v1")
                .expect("query rollback")
                .is_none(),
            "O7: SRE without cfg_trust must NOT see rollback button on trust-boundary domain"
        );
        app.press("id:btnCloseDrawer").expect("close drawer");

        // Non-trust domain `messaging`: SRE CAN save cleanly!
        app.press("id:ops-cfg-tab-messaging")
            .expect("switch to messaging");
        app.wait_for("id:cfg-msg-maxchars")
            .expect("messaging loaded");
        assert!(
            app.screen()
                .layout("id:ops-config-trust-readonly-banner")
                .expect("query banner")
                .is_none(),
            "messaging is NOT a trust-boundary domain"
        );
        app.clear("id:cfg-msg-maxchars").expect("clear maxchars");
        app.type_text("id:cfg-msg-maxchars", "12000")
            .expect("edit maxchars");
        app.press("id:btnSaveConfig").expect("save messaging");
        app.wait_for("配置域 messaging 已通过乐观锁校验并热生效")
            .expect("O7: SRE can save messaging domain");

        // `release` domain: SRE sees drain-only notice and CAN save drain-only changes!
        app.press("id:ops-cfg-tab-release")
            .expect("switch to release");
        app.wait_for("id:ops-config-release-drain-only-notice")
            .expect("O7: SRE on release sees drain-only notice");
        app.press("id:cfg-rel-drain").expect("toggle release drain");
        app.type_text("id:cfg-rel-banner", "SRE drain")
            .expect("fill release banner");
        app.press("id:btnSaveConfig")
            .expect("save release drain-only");
        app.wait_for("配置域 release 已通过乐观锁校验并热生效")
            .expect("O7: SRE can save drain-only changes on release");
    }

    #[test]
    fn headless_batch2_o8_route_switch_config_hydration_and_users_server_search() {
        let net = DynamicTestNetwork::new(move |req| {
            let p = req.url.strip_prefix("http://ops.local").unwrap_or(&req.url);
            match (req.method.as_str(), p) {
                ("GET", "/ops/v1/auth/me") => (200, owner_session_json(), None),
                ("GET", "/ops/v1/overview") => (200, json!({ "ws_connections_active": 1 }), None),
                ("GET", "/ops/v1/audit-logs")
                | ("GET", "/ops/v1/workspaces/suspend-approvals")
                | ("GET", "/ops/v1/users/recovery-approvals") => {
                    (200, json!({ "items": [] }), None)
                }
                ("GET", "/ops/v1/license") => (
                    200,
                    json!({ "active": { "status": "community", "effective_tier": "community", "source": "none" } }),
                    None,
                ),
                ("GET", "/ops/v1/config") => (
                    200,
                    json!({
                        "domains": {
                            "mail": {
                                "version": 1,
                                "config_public": { "transport": "log", "mail_from": "orig@oarchat.com", "verify_ttl_minutes": 15 },
                                "secrets_masked": {}
                            }
                        },
                        "revisions": []
                    }),
                    None,
                ),
                ("PUT", "/ops/v1/config/mail") => (
                    200,
                    json!({
                        "domain": "mail",
                        "version": 2,
                        "config_public": { "transport": "log", "mail_from": "updated@oarchat.com", "verify_ttl_minutes": 15 },
                        "secrets_masked": {}
                    }),
                    Some(std::time::Duration::from_millis(120)),
                ),
                ("GET", "/ops/v1/users") => (
                    200,
                    json!({
                        "items": [{
                            "id": "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
                            "email": "alice@oarchat.com",
                            "display_name": "Alice First200",
                            "email_verified": true,
                            "email_reset_blocked": false,
                            "deactivated_at": null,
                            "auth_kind": "Password",
                            "workspace_count": 1,
                            "created_at": "2026-01-01T00:00:00Z"
                        }]
                    }),
                    None,
                ),
                ("GET", "/ops/v1/users?q=zara%40example.com&filter=all") => (
                    200,
                    json!({
                        "items": [{
                            "id": "zzzzzzzz-zzzz-zzzz-zzzz-zzzzzzzzzzzz",
                            "email": "zara@example.com",
                            "display_name": "Zara Beyond200",
                            "email_verified": true,
                            "email_reset_blocked": false,
                            "deactivated_at": null,
                            "auth_kind": "Password",
                            "workspace_count": 2,
                            "created_at": "2026-06-01T00:00:00Z"
                        }]
                    }),
                    None,
                ),
                ("GET", "/ops/v1/users?q=zara%40example.com&filter=locked") => {
                    (200, json!({ "items": [] }), None)
                }
                _ => (200, json!({ "items": [] }), None),
            }
        });

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(net.clone());
        let mut app = Headless::start(cfg).expect("start headless O8");

        // Part A: Save `mail` (120ms delay), IMMEDIATELY switch to Overview before PUT finishes ->
        //         when PUT completes, `mail` MUST be hydrated clean (sidebar dirty dot disappears)!
        app.wait_for("id:ops-nav-config").expect("nav ready");
        app.press("id:ops-nav-config").expect("open config");
        app.wait_for("id:cfg-mail-from").expect("mail ready");
        app.clear("id:cfg-mail-from").expect("clear mail_from");
        app.type_text("id:cfg-mail-from", "updated@oarchat.com")
            .expect("edit mail_from");
        app.wait_for("id:ops-nav-config-dirty-dot")
            .expect("sidebar config dirty dot shown");
        app.press("id:btnSaveConfig").expect("start mail save");
        app.press("id:ops-nav-overview")
            .expect("switch route to Overview while save is in flight");
        app.wait_for("配置域 mail 已通过乐观锁校验并热生效")
            .expect("mail save finished while on Overview");
        app.wait_for_gone(
            "id:ops-nav-config-dirty-dot",
            std::time::Duration::from_secs(2),
        )
        .expect("O8: saved domain must hydrate clean even after switching away from Config route");

        // Part B: Users server-side search beyond first 200 users
        app.press("id:ops-nav-users-recovery")
            .expect("open users route");
        app.wait_for("Alice First200")
            .expect("initial 200 users loaded");
        app.type_text("id:ops-user-search", "zara@example.com")
            .expect("type search query");
        app.press("id:btnSearchUsersServer")
            .expect("trigger server search");
        app.wait_for("Zara Beyond200")
            .expect("O8: server-side search result rendered");
        assert!(
            net.requests().iter().any(|(m, u, _)| {
                m == "GET" && u.ends_with("/ops/v1/users?q=zara%40example.com&filter=all")
            }),
            "O8: URL-encoded server search query must be sent"
        );
        app.press("id:users-status-locked")
            .expect("switch to locked filter");
        app.wait_for("未找到匹配的用户")
            .expect("locked filter refreshed from server");
        assert!(
            net.requests().iter().any(|(m, u, _)| {
                m == "GET" && u.ends_with("/ops/v1/users?q=zara%40example.com&filter=locked")
            }),
            "O8: status filter must query backend with filter=locked"
        );
    }

    #[test]
    fn headless_batch2_o9_o11_leases_5_statuses_mail_readonly_truncation_cmdk_and_auditor() {
        // 55 mail items to exercise truncation footer (>50) + non-retryable operator check
        let mail_items: Vec<Value> = (0..55)
            .map(|i| {
                json!({
                    "id": format!("m-{i}"),
                    "kind": "verify",
                    "recipient": format!("user{i}@oarchat.com"),
                    "attempts": 2,
                    "status": if i == 0 { "retrying" } else { "sent" },
                    "created_at": "2026-12-20T00:00:00Z"
                })
            })
            .collect();

        // Operator with mail_read (NO mail_retry), security_read, overview_read, drain
        let stub = Arc::new(StubNetwork::new([
            (
                "GET http://ops.local/ops/v1/auth/me".to_string(),
                json_ok(json!({
                    "operator": {
                        "id": "00000000-0000-0000-0000-000000000010",
                        "email": "observer@oarchat.com",
                        "display_name": "ReadOnly Ops",
                        "role": "auditor",
                        "mfa_enabled": true,
                        "created_at": "2026-01-01T00:00:00Z"
                    },
                    "csrf_token": "csrf_obs",
                    "permissions": ["overview_read", "mail_read", "security_read", "drain", "audit_read"],
                    "mfa_enrollment_required": false,
                    "app_env": "production"
                })),
            ),
            (
                "GET http://ops.local/ops/v1/overview".to_string(),
                json_ok(json!({
                    "ws_connections_active": 8,
                    "workspaces": { "total": 5, "paid": 1, "suspended": 0 },
                    "mail_outbox": { "pending": 0, "retrying": 3, "abandoned": 0, "sent_24h": 54 },
                    "storage": { "total_bytes": 1024, "committed_files": 1, "stale_leases": 2, "active_backend": "local", "active_target": "disk" },
                    "abuse_hits_count": 0
                })),
            ),
            (
                "GET http://ops.local/ops/v1/audit-logs".to_string(),
                json_ok(json!({ "items": [] })),
            ),
            (
                "GET http://ops.local/ops/v1/mail-outbox".to_string(),
                json_ok(json!({ "items": mail_items })),
            ),
            (
                "GET http://ops.local/ops/v1/security".to_string(),
                json_ok(json!({
                    "abuse_hits": [],
                    "active_webhooks": [],
                    "storage_leases": [
                        { "id": "l1", "workspace_name": "W1", "mime": "image/png", "size": 100, "state": "committed" },
                        { "id": "l2", "workspace_name": "W2", "mime": "image/png", "size": 200, "state": "stale_lease" },
                        { "id": "l3", "workspace_name": "W3", "mime": "video/mp4", "size": 300, "state": "uploading" },
                        { "id": "l4", "workspace_name": "W4", "mime": "application/pdf", "size": 400, "state": "presigned" },
                        { "id": "l5", "workspace_name": "W5", "mime": "text/plain", "size": 500, "state": "expired_ticket" }
                    ]
                })),
            ),
        ]));

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(stub);
        let mut app = Headless::start(cfg).expect("start headless O9/O11");

        // O11: Overview drilldown gating — lacking ws_read / cfg_read hides btnHealthGotoCfg
        app.wait_for("核心子系统运行状态")
            .expect("overview rendered");
        assert!(
            app.screen()
                .layout("id:btnHealthGotoCfg")
                .expect("query health cfg btn")
                .is_none(),
            "O11: operator without cfg_read must NOT see btnHealthGotoCfg"
        );

        // O11: Cmd+K blocked when a modal (drain modal) is open above drawer
        app.press("id:btnToggleDrain").expect("open drain modal");
        app.wait_for("id:ops-drain-modal")
            .expect("drain modal open");
        app.press_key("cmd+k")
            .expect("attempt cmd+k while modal open");
        app.settle();
        assert!(
            app.screen()
                .layout("id:ops-cmd-palette-overlay")
                .expect("query cmd palette")
                .is_none(),
            "O11: Cmd+K must be blocked while a modal is open"
        );
        app.press("id:btnCancelDrainModal")
            .expect("close drain modal");
        app.wait_for_gone("id:ops-drain-modal", std::time::Duration::from_secs(2))
            .expect("drain modal closed");

        // O11: Mail Outbox without mail_retry shows read-only label (NOT "已完成") + truncation footer (50 / 55)
        app.press("id:ops-nav-mail-outbox")
            .expect("open mail outbox");
        app.wait_for("只读（无重试权）")
            .expect("O11: retrying item without mail_retry must show read-only label, not 已完成");
        app.wait_for("id:ops-table-truncation-footer")
            .expect("O11: truncated table (>50 rows) must render truncation footer");
        app.wait_for("50 / 55")
            .expect("O11: truncation footer shows shown / total count");

        // O9: Storage Leases renders ALL 5 backend statuses
        app.press("id:ops-nav-security-ops")
            .expect("open security ops");
        app.wait_for("id:tab-sec-storage")
            .expect("storage tab ready");
        app.press("id:tab-sec-storage").expect("open storage tab");
        for badge in ["已提交", "待回收租约", "上传中", "已预签名", "票据已过期"]
        {
            app.wait_for(badge)
                .unwrap_or_else(|_| panic!("O9: storage lease badge `{badge}` must be rendered"));
        }
    }

    #[test]
    fn headless_r2_15_r2_16_users_recovery_stale_route_refresh_cannot_clobber_newer_active_search()
    {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let approvals_hits = Arc::new(AtomicUsize::new(0));
        let approvals_hits_h = approvals_hits.clone();
        let net = DynamicTestNetwork::new(move |req| {
            let p = req.url.strip_prefix("http://ops.local").unwrap_or(&req.url);
            match (req.method.as_str(), p) {
                ("GET", "/ops/v1/auth/me") => (200, owner_session_json(), None),
                ("GET", "/ops/v1/overview") => (200, json!({ "ws_connections_active": 1 }), None),
                ("GET", "/ops/v1/audit-logs") | ("GET", "/ops/v1/workspaces/suspend-approvals") => {
                    (200, json!({ "items": [] }), None)
                }
                ("GET", "/ops/v1/license") => (
                    200,
                    json!({ "active": { "status": "community", "effective_tier": "community", "source": "none" } }),
                    None,
                ),
                ("GET", "/ops/v1/users") => (
                    200,
                    json!({
                        "items": [{
                            "id": "11111111-1111-1111-1111-111111111111",
                            "email": "stale@oarchat.com",
                            "display_name": "Alice StaleRouteRefresh",
                            "email_verified": true,
                            "email_reset_blocked": false,
                            "deactivated_at": null,
                            "auth_kind": "Password",
                            "workspace_count": 1,
                            "created_at": "2026-01-01T00:00:00Z"
                        }]
                    }),
                    Some(std::time::Duration::from_millis(180)),
                ),
                ("GET", "/ops/v1/users?filter=active") => (
                    200,
                    json!({
                        "items": [{
                            "id": "22222222-2222-2222-2222-222222222222",
                            "email": "fresh@oarchat.com",
                            "display_name": "Alice FreshActiveSearch",
                            "email_verified": true,
                            "email_reset_blocked": false,
                            "deactivated_at": null,
                            "auth_kind": "Password",
                            "workspace_count": 2,
                            "created_at": "2026-06-01T00:00:00Z"
                        }]
                    }),
                    None,
                ),
                ("GET", "/ops/v1/users/recovery-approvals") => {
                    let hit = approvals_hits_h.fetch_add(1, Ordering::SeqCst);
                    if hit == 0 {
                        (200, json!({ "items": [] }), None)
                    } else {
                        (
                            200,
                            json!({
                                "items": [{
                                    "id": "33333333-3333-3333-3333-333333333333",
                                    "target_user_id": "22222222-2222-2222-2222-222222222222",
                                    "current_email": "fresh@oarchat.com",
                                    "new_email": "fresh-new@oarchat.com",
                                    "ticket_id": "SUP-2026-215",
                                    "reason": "verified",
                                    "requested_by_email": "support@oarchat.com",
                                    "status": "pending",
                                    "created_at": "2026-06-01T00:00:00Z",
                                    "expires_at": "2026-06-02T00:00:00Z"
                                }]
                            }),
                            None,
                        )
                    }
                }
                _ => (200, json!({ "items": [] }), None),
            }
        });

        let mut cfg = EngineConfig::new(windowed_root::<OpsConsoleApp>());
        cfg.viewport = Size::new(Points(1440.0), Points(900.0));
        cfg.network = Some(net.clone());
        let mut app = Headless::start(cfg).expect("start headless R2-15/R2-16");

        app.wait_for("id:ops-nav-users-recovery")
            .expect("nav ready");
        app.press("id:ops-nav-users-recovery")
            .expect("open users recovery route");
        app.wait_for("id:users-status-active")
            .expect("active status filter ready while route refresh is in flight");
        assert!(
            net.requests()
                .iter()
                .any(|(m, u, _)| m == "GET" && u.ends_with("/ops/v1/users")),
            "R2-15: slow initial UsersRecovery route refresh must already be in flight"
        );

        // Trigger a newer active-status search while the initial route refresh is still in flight.
        app.press("id:users-status-active")
            .expect("switch to active status filter");
        app.wait_for("Alice FreshActiveSearch")
            .expect("R2-16: filter=active search result must render");
        assert!(
            net.requests()
                .iter()
                .any(|(m, u, _)| m == "GET" && u.ends_with("/ops/v1/users?filter=active")),
            "R2-16: clicking 正常 must query /ops/v1/users?filter=active"
        );

        // Waiting for the pending approvals callout guarantees the slow initial `/ops/v1/users`
        // finished and the UsersRecovery route refresh proceeded to `/ops/v1/users/recovery-approvals`.
        app.wait_for("当前有 1 项用户换绑邮箱救援申请正在等待四眼审批复核")
            .expect(
                "R2-15: slow UsersRecovery route refresh must still complete recovery_approvals",
            );
        let screen_texts = app.screen().texts().join("\n");
        assert!(
            screen_texts.contains("Alice FreshActiveSearch"),
            "R2-15: newer search result must remain visible after stale route refresh finishes; screen={screen_texts}"
        );
        assert!(
            !screen_texts.contains("Alice StaleRouteRefresh"),
            "R2-15: stale UsersRecovery route refresh must NOT overwrite newer search results; screen={screen_texts}"
        );
    }

    #[test]
    fn headless_r2_21_drawer_save_quota_reactively_demotes_when_modal_opens_above_drawer() {
        use nsh_core::{ApproxTextEngine, Color, MountBatch, MountItem, NodeId};
        use nsh_engine::{App, LocalEngine, MountSink, Root};
        use std::collections::HashMap;
        use std::sync::Mutex;

        #[derive(Default)]
        struct ButtonStyleLog {
            test_ids: HashMap<NodeId, Arc<str>>,
            bg_colors: HashMap<NodeId, Color>,
            has_border: HashMap<NodeId, bool>,
        }

        impl ButtonStyleLog {
            fn current_for(&self, tid: &str) -> Option<(Color, bool)> {
                let id = self
                    .test_ids
                    .iter()
                    .find_map(|(&id, name)| (name.as_ref() == tid).then_some(id))?;
                Some((
                    *self.bg_colors.get(&id)?,
                    *self.has_border.get(&id).unwrap_or(&false),
                ))
            }
        }

        struct StyleCollector(Arc<Mutex<ButtonStyleLog>>);
        impl MountSink for StyleCollector {
            fn submit(&self, batch: MountBatch) {
                let mut log = self.0.lock().unwrap();
                for item in batch.items {
                    match item {
                        MountItem::ViewProps { id, props } => {
                            if let Some(tid) = props.test_id {
                                log.test_ids.insert(id, tid);
                            } else {
                                log.test_ids.remove(&id);
                            }
                        }
                        MountItem::ViewStyle { id, style } => {
                            log.bg_colors.insert(id, style.background_color);
                            let bordered = style.borders.widths.top.0 > 0.0
                                || style.borders.widths.right.0 > 0.0
                                || style.borders.widths.bottom.0 > 0.0
                                || style.borders.widths.left.0 > 0.0;
                            log.has_border.insert(id, bordered);
                        }
                        MountItem::Delete { id } => {
                            log.test_ids.remove(&id);
                            log.bg_colors.remove(&id);
                            log.has_border.remove(&id);
                        }
                        _ => {}
                    }
                }
            }
        }

        #[component]
        fn DrawerSaveQuotaReactiveProbe() -> impl IntoElement {
            let s = OpsConsoleState::build_default();
            s.session.set(Some(
                serde_json::from_value(owner_session_json()).expect("owner session"),
            ));
            let ws: OpsWorkspaceItem = serde_json::from_value(json!({
                "id": "11111111-1111-1111-1111-111111111111",
                "name": "Alpha Studio",
                "slug": "alpha-studio",
                "owner_email": "a@oarchat.com",
                "plan_tier": "team",
                "active_members": 5,
                "seat_limit": 50,
                "msg_30d": 10,
                "storage_bytes": 100,
                "storage_quota_bytes": 1000,
                "active_webhooks": 0,
                "status": "active",
                "lifecycle_status": "active",
                "created_at": "2026-12-20T00:00:00Z"
            }))
            .expect("workspace");
            s.active_drawer.set(Some(OpsDrawer::Tenant(Box::new(ws))));
            s.tenant_drawer_tab.set("quota".into());

            Owner::detached().run(move || {
                spawn(async move {
                    nsh_core::prelude::timer(std::time::Duration::from_millis(20)).await;
                    s.pending_confirm.set(Some(PendingConfirm::new(
                        [
                            "确认".into(),
                            "二次确认".into(),
                            "确认".into(),
                            "POST".into(),
                            "/ops/v1/workspaces/test/revoke-webhooks".into(),
                            "ok".into(),
                        ],
                        true,
                        json!({}),
                    )));
                    nsh_core::prelude::timer(std::time::Duration::from_millis(60)).await;
                    s.pending_confirm.set(None);
                });
            });

            views::render_ops_drawer(s)
        }

        let log = Arc::new(Mutex::new(ButtonStyleLog::default()));
        let probe_cfg = EngineConfig::new(App::Rust(Root::of::<DrawerSaveQuotaReactiveProbe>()));
        let mut engine =
            LocalEngine::start(probe_cfg, ApproxTextEngine, StyleCollector(log.clone()))
                .expect("start DrawerSaveQuotaReactiveProbe");
        engine.pump();

        let (initial_bg, initial_border) = log
            .lock()
            .unwrap()
            .current_for("drawerBtnSaveQuota")
            .expect("drawerBtnSaveQuota mounted initially");
        assert!(
            !initial_border,
            "R2-21: drawerBtnSaveQuota starts as Primary (no border)"
        );

        // Wait until Confirm modal opens above the tenant drawer (at ~20ms).
        let mut demoted = None;
        for _ in 0..15 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            engine.pump();
            if let Some((bg, bordered)) = log.lock().unwrap().current_for("drawerBtnSaveQuota")
                && bg != initial_bg
            {
                demoted = Some((bg, bordered));
                break;
            }
        }
        let (demoted_bg, demoted_border) = demoted.expect(
            "R2-21: drawerBtnSaveQuota must reactively re-render to Secondary when modal opens above drawer",
        );
        assert_ne!(
            demoted_bg, initial_bg,
            "R2-21: Secondary background must differ from Primary brand surface"
        );
        assert!(
            demoted_border,
            "R2-21: Secondary button variant must render border"
        );

        // Wait until Confirm modal closes (at ~80ms) and verify Primary restores reactively.
        let mut restored = false;
        for _ in 0..25 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            engine.pump();
            if let Some((bg, bordered)) = log.lock().unwrap().current_for("drawerBtnSaveQuota")
                && bg == initial_bg
                && !bordered
            {
                restored = true;
                break;
            }
        }
        assert!(
            restored,
            "R2-21: drawerBtnSaveQuota must reactively restore Primary style when modal closes"
        );
    }

    #[test]
    fn ops_login_error_renders_inline_above_submit_and_clears_on_edit() {
        #[component]
        fn OpsLoginInlineErrorFixture() -> impl IntoElement {
            let s = OpsConsoleState::init();
            s.login_email.set("owner@oarchat.com".into());
            s.login_password.set(String::new());
            let toast_probe = dynamic(move || {
                let st = if s.toast.with(Option::is_some) {
                    "ops-toast=some"
                } else {
                    "ops-toast=none"
                };
                text(st)
            });
            view()
                .relative()
                .size_full()
                .child(views::render_auth_gate(s))
                .child(
                    view()
                        .absolute()
                        .top(px(2.0))
                        .left(px(2.0))
                        .child(toast_probe),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<OpsLoginInlineErrorFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start OpsLoginInlineErrorFixture");
        app.wait_for("id:btnOpsLogin")
            .expect("Ops login CTA mounted");

        app.press("id:btnOpsLogin")
            .expect("submit Ops login with empty password");
        app.wait_for("id:ops-login-error-banner")
            .expect("Ops inline login error banner rendered");
        app.wait_for("ops-toast=none")
            .expect("Ops login validation error must not fire floating toast");

        let pw_b = app
            .screen()
            .layout("id:ops-login-password")
            .unwrap()
            .unwrap()
            .bounds;
        let err_b = app
            .screen()
            .layout("id:ops-login-error-banner")
            .unwrap()
            .unwrap()
            .bounds;
        let btn_b = app
            .screen()
            .layout("id:btnOpsLogin")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            pw_b.origin.y.0 + pw_b.size.height.0 <= err_b.origin.y.0 + 1.0
                && err_b.origin.y.0 + err_b.size.height.0 <= btn_b.origin.y.0 + 1.0,
            "Ops login error banner must sit below password input and directly above login CTA"
        );

        app.type_text("id:ops-login-password", "x")
            .expect("type into Ops password input");
        app.settle();
        assert!(
            app.screen()
                .layout("id:ops-login-error-banner")
                .unwrap()
                .is_none(),
            "typing into Ops password input must clear stale login error banner"
        );
    }
}
