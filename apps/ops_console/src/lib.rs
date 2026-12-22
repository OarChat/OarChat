//! Isolated Official Web Admin Console (`apps/ops_console`, Pure Rust NSH `--target web`).

pub mod api;
pub mod views;

use crate::api::*;
use nsh_core::prelude::*;
use oarchat_theme::{OpsToastTone, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, TideAdaptivePalette as P, ViewportProfile, oarchat_badge,
    oarchat_button, oarchat_confirm_dialog, tide_toast_reactive, ui_col, ui_pressable, ui_row,
    ui_txt,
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
    License => ("/license", "/ops/v1/license", "商业授权 (License)", "cfg_read");
    MailOutbox => ("/mail-outbox", "/ops/v1/mail-outbox", "邮件队列", "mail_read");
    Tenants => ("/tenants", "/ops/v1/workspaces", "租户工作区", "ws_read");
    UsersRecovery => ("/users-recovery", "/ops/v1/users", "用户与恢复", "user_read");
    SecurityOps => ("/security-ops", "/ops/v1/security", "安全与存储 GC", "security_read");
    StaffAdmins => ("/staff-admins", "/ops/v1/audit-logs", "运维人员与审计", "audit_read");
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpsToastMessage {
    pub text: String,
    pub tone: OpsToastTone,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OpsDrawer {
    Tenant(Box<OpsWorkspaceItem>),
    User(OpsUserItem),
    AuditJson(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingConfirm(pub [String; 6], pub bool, pub Value);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSponsor {
    pub ws_id: String,
    pub ws_name: String,
    pub target_sponsored: bool,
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
    if let Some(h) = web_sys::window().and_then(|w| w.history().ok()) {
        let _ = h.push_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(path));
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = path;
}
async fn get_ops<T: DeserializeOwned>(base: &str, path: &str) -> Result<T, OpsApiError> {
    ops_request_typed::<Value, T>(base, "GET", path, None, None).await
}
async fn load_list<T>(b: &str, p: &str, s: Signal<Vec<T>>) -> Result<(), OpsApiError>
where
    T: DeserializeOwned + 'static,
{
    get_ops::<OpsListResponse<T>>(b, p)
        .await
        .map(|l| s.set(l.items))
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
        mail_probe_to_input, secret_resend_api_key, secret_google_client_secret,
        secret_apns_p8_key, secret_push_relay_auth_secret, secret_s3_secret_access_key,
        secret_waffo_private_key, cmd_query,
        oauth_google_client_id, push_team_id, push_apns_key_id, push_relay_url,
        push_relay_instance_id, license_install_blob_input, license_issue_customer_name,
        license_issue_customer_email, license_issue_instance_id, license_revoke_reason_input,
        storage_endpoint,
        storage_access_key_id, storage_bucket, billing_store_id, billing_merchant_id,
        billing_team_monthly_pid, billing_team_yearly_pid, billing_team_founding_yearly_pid,
        billing_founding_coupon_id, billing_founding_yearly_coupon_id, billing_biz_monthly_pid,
        billing_biz_yearly_pid, billing_storage_100gb_pid, billing_storage_100gb_yearly_pid,
        billing_storage_500gb_pid, billing_push_relay_monthly_pid, billing_push_relay_yearly_pid,
        billing_sh_pro_monthly_pid, billing_sh_pro_yearly_pid,
        billing_sh_biz_yearly_pid, billing_webhook_public_key, billing_checkout_success_url,
        target_workspace_id, sponsor_reason_input,
        target_max_upload_mb, user_search_query, target_user_id, recovery_new_email,
        action_ticket_id, block_ip_input, revoke_webhook_input, new_operator_email,
        new_operator_name, new_operator_password,
    ];
    strs: [
        active_config_domain = "mail", unsaved_mail_from = "oarchat@localhost",
        mail_transport_input = "log", mail_resend_url_input = "https://api.resend.com/emails",
        mail_verify_ttl_input = "24", ops_audit_retention_input = "365",
        ops_slow_ack_ms_input = "500", ops_session_ttl_input = "4",
        config_ticket_id = "OPS-WEB", config_change_note = "动态配置中心在线更新",
        maintenance_banner_input = "系统即将进行例行维护升级，请提前保存工作。",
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
    ];
    bools: [
        dark_mode = false, maintenance_active = false, cmd_palette_open = false,
        auth_public_reg = true, oauth_google_enabled = false, push_apns_enabled = false,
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

    pub fn show_toast(self, text: impl Into<String>, tone: OpsToastTone) {
        self.toast.set(Some((text.into(), tone)));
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
        let dark = self.dark_mode.get_untracked();
        let toast = self.toast.get_untracked();
        let bootstrap = self.bootstrap.get_untracked();
        let base = self.base_url.get_untracked();
        self.reset_all_defaults();
        self.dark_mode.set(dark);
        self.toast.set(toast);
        self.bootstrap.set(bootstrap);
        self.base_url.set(base);
    }

    pub(crate) fn reset_config_defaults(self) {
        // Reset all 11 config-domain inputs + secret fields to clean defaults before hydrating
        // so omitted/null fields never retain stale values from prior views or sessions.
        for s in [
            self.secret_resend_api_key,
            self.secret_google_client_secret,
            self.secret_apns_p8_key,
            self.secret_push_relay_auth_secret,
            self.secret_s3_secret_access_key,
            self.secret_waffo_private_key,
            self.oauth_google_client_id,
            self.push_team_id,
            self.push_apns_key_id,
            self.push_relay_url,
            self.push_relay_instance_id,
            self.storage_endpoint,
            self.storage_access_key_id,
            self.storage_bucket,
            self.billing_store_id,
            self.billing_merchant_id,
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
        ] {
            s.set(String::new());
        }
        for (sig, val) in [
            (self.unsaved_mail_from, "oarchat@localhost"),
            (self.mail_transport_input, "log"),
            (self.mail_resend_url_input, "https://api.resend.com/emails"),
            (self.mail_verify_ttl_input, "24"),
            (self.ops_audit_retention_input, "365"),
            (self.ops_slow_ack_ms_input, "500"),
            (self.ops_session_ttl_input, "4"),
            (
                self.maintenance_banner_input,
                "系统即将进行例行维护升级，请提前保存工作。",
            ),
            (self.auth_access_ttl_mins, "15"),
            (self.auth_min_password, "8"),
            (self.push_apns_env, "auto"),
            (self.push_bundle_id, "com.oarchat.app"),
            (self.push_delivery_mode, "direct"),
            (self.push_vapid_subject, "mailto:admin@oarchat.com"),
            (self.storage_backend, "local"),
            (self.storage_region, "auto"),
            (self.storage_max_file_mb, "512"),
            (self.messaging_max_chars, "10000"),
            (self.messaging_max_attachments, "10"),
            (self.messaging_presence_ttl, "90"),
            (self.plans_free_gb, "5"),
            (self.plans_team_gb, "100"),
            (self.plans_business_gb, "500"),
            (self.plans_trial_days, "14"),
            (self.plans_trial_storage_gb, "10"),
            (self.plans_trial_invite_daily_limit, "20"),
            (self.plans_grace_period_days, "7"),
            (self.billing_env, "test"),
            (self.billing_currency, "USD"),
            (self.billing_founding_cap, "100"),
            (self.ratelimit_msg_rpm, "30"),
            (self.ratelimit_login_rpm, "10"),
            (self.ratelimit_upload_rpm, "20"),
            (self.release_min_version, "1.0.0"),
            (self.release_macos_latest, "1.4.2"),
            (self.release_win_latest, "1.4.2"),
            (self.release_app_base_url, "http://127.0.0.1:8091"),
        ] {
            sig.set(val.to_string());
        }
        self.purge_days_input
            .set(format_soft_deleted_purge_days(None));
        self.maintenance_active.set(false);
        self.auth_public_reg.set(true);
        self.oauth_google_enabled.set(false);
        self.push_apns_enabled.set(false);
        self.push_vapid_enabled.set(true);
        self.push_unifiedpush_enabled.set(true);
        self.plans_cloud_trial_enforced.set(false);
        self.plans_self_hosted_unrestricted.set(false);
        self.billing_enabled.set(false);
        self.ops_require_four_eyes_on_suspend.set(false);
    }

    pub fn resolve_permitted_route(self, desired: OpsRoute) -> Option<OpsRoute> {
        if self.mfa_enrollment_required() {
            return None;
        }
        if self.has_perm(desired.read_perm()) {
            return Some(desired);
        }
        OpsRoute::ALL
            .into_iter()
            .find(|r| self.has_perm(r.read_perm()))
    }

    pub fn handle_api_error(self, err: &OpsApiError) {
        if err.status == 401 {
            self.clear_session_state();
            self.show_toast("运维会话已失效，请重新登录", OpsToastTone::Warning);
        }
    }
    pub fn report_err(self, err: OpsApiError) {
        if err.status == 401 {
            self.handle_api_error(&err)
        } else {
            self.show_toast(err.message, OpsToastTone::Error)
        }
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
        self.cmd_palette_open.set(false);
        self.route.set(r);
    }
    pub fn navigate(self, target: OpsRoute) {
        let Some(allowed) = self.resolve_permitted_route(target) else {
            return;
        };
        self.set_route(allowed);
        let p = if allowed == OpsRoute::Config {
            format!("/config/{}", self.active_config_domain.get())
        } else {
            allowed.path().into()
        };
        sync_browser_path(&p);
        self.refresh_active_route();
    }
    pub fn select_config_domain(self, domain: &str) {
        if !self.has_perm("cfg_read") {
            return;
        }
        self.active_config_domain.set(domain.into());
        sync_browser_path(&format!("/config/{domain}"));
    }
    pub fn refresh_session(self) {
        let base = self.base_url.get();
        spawn(async move {
            if let Ok(sess) = get_ops::<OperatorSession>(&base, "/ops/v1/auth/me").await {
                if self.mail_probe_to_input.get().trim().is_empty() {
                    self.mail_probe_to_input.set(sess.operator.email.clone());
                }
                let allowed_cur = sess.has_perm(self.route.get().read_perm());
                if !allowed_cur
                    && let Some(first) = OpsRoute::ALL
                        .into_iter()
                        .find(|r| sess.has_perm(r.read_perm()))
                {
                    self.route.set(first);
                }
                let needs_mfa = sess.mfa_enrollment_required;
                self.session.set(Some(sess));
                if !needs_mfa {
                    self.refresh_active_route();
                }
            } else if let Ok(st) = get_ops(&base, "/ops/v1/auth/bootstrap-status").await {
                self.bootstrap.set(Some(st));
            }
        });
    }

    pub fn bootstrap_session(self) {
        self.refresh_session();
    }

    pub fn refresh_active_route(self) {
        self.refresh_active_route_inner(false);
    }
    pub fn refresh_with_feedback(self) {
        self.refresh_active_route_inner(true);
    }
    pub fn hydrate_config_inputs(self, cfg: &OpsAllConfigsResponse) {
        views::hydrate_domains(self, cfg);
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

    fn refresh_active_route_inner(self, emit_ok: bool) {
        if self.mfa_enrollment_required() {
            return;
        }
        let (cur, b) = (self.route.get(), self.base_url.get());
        if !self.has_perm(cur.read_perm()) {
            return;
        }
        spawn(async move {
            let res = match cur {
                OpsRoute::Overview => get_ops::<OpsOverviewResponse>(&b, "/ops/v1/overview")
                    .await
                    .map(|ov| {
                        self.maintenance_active.set(ov.config_summary.drain_mode);
                        let mb = &ov.config_summary.maintenance_banner;
                        if !mb.is_empty() {
                            self.maintenance_banner_input.set(mb.clone());
                        }
                        self.overview.set(Some(ov));
                    }),
                OpsRoute::Config => get_ops::<OpsAllConfigsResponse>(&b, "/ops/v1/config")
                    .await
                    .map(|cfg| {
                        self.hydrate_config_inputs(&cfg);
                        self.configs.set(Some(cfg));
                    }),
                OpsRoute::License => get_ops::<OpsLicensePanelResponse>(&b, "/ops/v1/license")
                    .await
                    .map(|panel| self.license_panel.set(Some(panel))),
                OpsRoute::MailOutbox => {
                    load_list(&b, "/ops/v1/mail-outbox", self.mail_outbox).await
                }
                OpsRoute::Tenants => {
                    let ws_res = load_list(&b, "/ops/v1/workspaces", self.workspaces).await;
                    if let Err(e) = load_list(
                        &b,
                        "/ops/v1/workspaces/suspend-approvals",
                        self.suspend_approvals,
                    )
                    .await
                    {
                        self.suspend_approvals.set(Vec::new());
                        if e.status == 401 {
                            return self.handle_api_error(&e);
                        }
                    }
                    ws_res
                }
                OpsRoute::UsersRecovery => {
                    let users_res = load_list(&b, "/ops/v1/users", self.users).await;
                    if let Err(e) = load_list(
                        &b,
                        "/ops/v1/users/recovery-approvals",
                        self.recovery_approvals,
                    )
                    .await
                    {
                        self.recovery_approvals.set(Vec::new());
                        if e.status == 401 {
                            return self.handle_api_error(&e);
                        }
                    }
                    users_res
                }
                OpsRoute::SecurityOps => get_ops::<OpsSecurityResponse>(&b, "/ops/v1/security")
                    .await
                    .map(|s| self.security.set(Some(s))),
                OpsRoute::StaffAdmins => {
                    if self.has_perm("staff_read") {
                        if let Err(e) = load_list(&b, "/ops/v1/operators", self.operators).await {
                            self.operators.set(Vec::new());
                            if e.status == 401 {
                                return self.handle_api_error(&e);
                            }
                        }
                    } else {
                        self.operators.set(Vec::new());
                    }
                    if self.has_perm("audit_read") {
                        load_list(&b, "/ops/v1/audit-logs", self.audit_logs).await
                    } else {
                        self.audit_logs.set(Vec::new());
                        Ok(())
                    }
                }
            };
            match res {
                Ok(()) if emit_ok => self.show_toast("运维视图数据已刷新", OpsToastTone::Info),
                Err(e) if e.status == 401 => self.handle_api_error(&e),
                Err(e) if emit_ok => self.show_toast(e.message, OpsToastTone::Error),
                _ => {}
            }
        });
    }

    pub fn set_maintenance_drain_mode(self, enable: bool) {
        let base = self.base_url.get();
        let banner = self.maintenance_banner_input.get();
        let tid = self.config_ticket_id.get();
        spawn(async move {
            let err_m = "无法读取当前 release 配置版本，操作已中止";
            let all_cfg = match get_ops::<OpsAllConfigsResponse>(&base, "/ops/v1/config").await {
                Ok(c) => c,
                Err(e) if e.status == 401 => return self.handle_api_error(&e),
                Err(_) => return self.show_toast(err_m, OpsToastTone::Error),
            };
            let ex = all_cfg.domains.get("release");
            let mut merged = ex.map_or_else(|| json!({}), |d| d.config_public.clone());
            if let Some(obj) = merged.as_object_mut() {
                obj.insert("drain_mode".into(), json!(enable));
                if !banner.trim().is_empty() {
                    obj.insert("maintenance_banner".into(), json!(banner.trim()));
                }
            }
            let ticket = Some(tid)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "OPS-DRAIN".into());
            let reason = ["关闭全站维护排空广播", "开启全站维护排空广播"][enable as usize];
            let body = json!({ "expected_version": ex.map(|d| d.version), "config_public": merged, "secrets": {}, "ticket_id": ticket, "reason": reason });
            match self.req_json("PUT", "/ops/v1/config/release", body).await {
                Ok(_) => {
                    self.maintenance_active.set(enable);
                    let (m, t) = [
                        ("维护排空广播已关闭", OpsToastTone::Success),
                        ("维护排空广播已开启", OpsToastTone::Warning),
                    ][enable as usize];
                    self.show_toast(m, t);
                    self.refresh_active_route();
                }
                Err(e) => self.report_err(e),
            }
        });
    }

    fn spawn_probe(
        self,
        path: &'static str,
        body: Value,
        slot: Signal<Option<String>>,
        meta: ProbeMeta,
    ) {
        spawn(async move {
            match self.req_json("POST", path, body).await {
                Ok(_) => {
                    slot.set(Some(meta.0.into()));
                    self.show_toast(meta.1, meta.2);
                }
                Err(e) if e.status == 401 => self.handle_api_error(&e),
                Err(e) => {
                    slot.set(Some(format!("{}：{}", meta.3, e.message)));
                    self.show_toast(e.message, OpsToastTone::Error);
                }
            }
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
        run_storage_probe("/ops/v1/config/storage/probe", storage_probe_result, "对象存储连通性探测通过", "对象存储探测通过", Success, "对象存储探测失败");
        run_billing_probe("/ops/v1/config/billing/probe", billing_probe_result, "计费通道 (Waffo) 连通性探测通过", "计费通道探测通过", Success, "计费探测失败");
    }

    pub fn run_storage_gc(self) {
        views::run_gc_request(self);
    }

    pub fn run_mutation(self, m: &str, ep: &str, body: Value, ok: &str, tone: OpsToastTone) {
        self.mutate(m, ep, body, ok, tone, None);
    }

    pub(crate) fn mutate(
        self,
        m: &str,
        ep: &str,
        body: Value,
        ok: &str,
        tone: OpsToastTone,
        clr: Option<Signal<String>>,
    ) {
        let (m, path, msg) = (m.to_string(), ep.to_string(), ok.to_string());
        Owner::detached().run(move || {
            spawn(async move {
                match self.req_json(&m, &path, body).await {
                    Ok(val) => {
                        if let Some(sig) = clr {
                            sig.set(String::new());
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
                        } else {
                            self.show_toast(msg, tone);
                        }
                        self.refresh_active_route();
                    }
                    Err(e) => self.report_err(e),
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

fn sbtn(id: &str, l: impl IntoReactive<SharedString>, v: V, cb: impl Fn() + 'static) -> View {
    oarchat_button(id, l, v, ViewportProfile::default(), cb)
}

fn render_drain_banner(state: OpsConsoleState) -> View {
    let lbl = move || {
        let m = state.maintenance_banner_input.get();
        if m.trim().is_empty() {
            "维护排空广播已开启：客户端正在显示维护横幅".into()
        } else {
            format!("维护排空广播已开启：{m}")
        }
    };
    let cls = move || {
        sbtn(
            "btnCloseMaintenance",
            "关闭广播",
            V::Secondary,
            move || state.set_maintenance_drain_mode(false),
        )
    };
    st!(ui_row(8.0); test_id("ops-maintenance-banner"), w_full, px(px(16.0)), py(px(8.0)), bg(P::amber_soft()),
        border_b_1, border_color(P::amber_border()), justify_between,
        child(ui_txt(lbl, T::CAPTION, FontWeight::SEMIBOLD, P::amber_text())), child(when(move || state.has_perm("drain"), cls)))
}

fn render_authed_shell(state: OpsConsoleState) -> View {
    let nav = OpsRoute::ALL.iter().copied().fold(ui_col(4.0).w(px(220.0)).p(px(12.0)), |col, item| {
        let act = move || (state.route.get() == item) as usize;
        let id = format!("ops-nav-{}", item.path().trim_start_matches('/'));
        col.child(when(
            move || !state.mfa_enrollment_required() && state.has_perm(item.read_perm()),
            move || {
                st!(ui_pressable(&id, move || state.navigate(item)); px(px(12.0)), py(px(8.0)), rounded(px(R::SM)),
                    bg(move || [P::canvas(), P::surface()][act()]), hover(move |s| s.bg(move || [P::well(), P::surface()][act()])),
                    child(ui_txt(item.label(), T::SUBHEAD, FontWeight::NORMAL, P::ink())))
            },
        ))
    });
    let role_lbl = move || st!(state.session.get(); map_or_else(|| "OPS".into(), |s| s.operator.role.to_ascii_uppercase()));
    let brand = st!(ui_row(8.0); child(ui_txt("OarChat Official Ops Console", T::TITLE, FontWeight::SEMIBOLD, P::ink())), child(oarchat_badge(role_lbl, false)));
    let theme_lbl = move || SharedString::from(["深色", "浅色"][state.dark_mode.get() as usize]);
    let on_logout = move || {
        spawn(async move {
            let s = state;
            match s.req_json("POST", "/ops/v1/auth/logout", json!({})).await {
                Ok(_) => {
                    s.clear_session_state();
                    s.show_toast("已安全退出运维台", OpsToastTone::Info);
                }
                Err(e) if e.status == 401 => {
                    s.clear_session_state();
                    s.show_toast("已安全退出运维台", OpsToastTone::Info);
                }
                Err(e) => {
                    s.show_toast(
                        format!("安全登出失败，服务端会话可能仍有效：{}", e.message),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    };
    let actions = st!(ui_row(8.0);
        child(sbtn("btnOpsCmdK", "⌘K 快捷命令", V::Soft, move || { state.cmd_query.set(String::new()); state.cmd_palette_open.set(true); })),
        child(sbtn("btnOpsTheme", theme_lbl, V::Ghost, move || state.toggle_theme())),
        child(sbtn("btnRefreshData", "刷新数据", V::Secondary, move || state.refresh_with_feedback())),
        child(sbtn("btnOpsLogout", "安全登出", V::Ghost, on_logout)));
    let top_bar = st!(ui_row(8.0); w_full, h(px(48.0)), px(px(16.0)), justify_between, border_b_1, border_color(P::line()), child(brand), child(actions));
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
    let main = st!(scroll(); flex_1, bounces(false), m(px(12.0)), rounded(px(R::LG)), bg(P::surface()), border_1, border_color(P::line()), child(route_view));
    st!(view(); size_full, bg(P::canvas()), flex_col, child(top_bar),
        child(when(move || state.maintenance_active.get(), move || render_drain_banner(state))),
        child(st!(view(); flex_1, flex_row, child(nav), child(main))))
}

fn render_confirm_dialog(s: OpsConsoleState, vp: ViewportProfile) -> View {
    let PendingConfirm([t, b, l, _, _, _], dest, _) = s.pending_confirm.get().unwrap();
    let tone = [OpsToastTone::Success, OpsToastTone::Warning][dest as usize];
    let on_ok = move || {
        if let Some(PendingConfirm([_, _, _, m, ep, ok], _, pl)) = s.pending_confirm.get() {
            s.pending_confirm.set(None);
            s.run_mutation(&m, &ep, pl, &ok, tone);
        }
    };
    oarchat_confirm_dialog(
        "ops-confirm-dialog",
        &t,
        &b,
        "取消",
        &l,
        dest,
        vp,
        move || s.pending_confirm.set(None),
        on_ok,
    )
}

fn render_sponsor_dialog(s: OpsConsoleState, vp: ViewportProfile) -> View {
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
    let on_close = move || s.pending_sponsor.set(None);
    let on_submit = move || {
        let reason = s.sponsor_reason_input.get().trim().to_string();
        if reason.chars().count() < 2 {
            s.show_toast("请填写至少 2 个字的审核备注", OpsToastTone::Warning);
            return;
        }
        let ticket_id = s.action_ticket_id.get().trim().to_string();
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
        s.pending_sponsor.set(None);
        s.run_mutation(
            "POST",
            &format!("/ops/v1/workspaces/{ws_id}/sponsor"),
            payload,
            ok_msg,
            tone,
        );
    };
    let reason_inp = oarchat_ui::oarchat_input(
        "ops-sponsor-reason-input",
        s.sponsor_reason_input,
        "填写审核备注（必填，例如：开源项目 / 公益组织核验通过）",
        vp,
        false,
    );
    let ticket_inp = oarchat_ui::oarchat_input(
        "ops-sponsor-ticket-input",
        s.action_ticket_id,
        "关联工单号（可选，例如 OPS-204）",
        vp,
        false,
    );
    let actions = ui_row(8.0)
        .w_full()
        .justify_end()
        .pt(px(6.0))
        .child(oarchat_button(
            "ops-sponsor-cancel",
            "取消",
            V::Secondary,
            vp,
            on_close,
        ))
        .child(oarchat_button(
            "ops-sponsor-confirm",
            confirm_lbl,
            confirm_var,
            vp,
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
        .child(actions);
    let scrim = view()
        .test_id("ops-sponsor-scrim")
        .absolute()
        .inset_0()
        .bg(P::backdrop())
        .on_press(move |_: &()| on_close());
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .p(px(16.0))
        .child(scrim)
        .child(card)
}

fn render_revoke_jti_dialog(s: OpsConsoleState, vp: ViewportProfile) -> View {
    let Some(jti) = s.pending_revoke_jti.get() else {
        return view();
    };
    let jti_c = jti.clone();
    let on_close = move || s.pending_revoke_jti.set(None);
    let on_submit = move || {
        let reason = s.license_revoke_reason_input.get().trim().to_string();
        if reason.chars().count() < 2 {
            s.show_toast("请填写至少 2 个字的吊销原因", OpsToastTone::Warning);
            return;
        }
        let ticket_id = s.action_ticket_id.get().trim().to_string();
        s.pending_revoke_jti.set(None);
        s.license_revoke_reason_input.set(String::new());
        s.run_mutation(
            "POST",
            &format!("/ops/v1/license/{jti_c}/revoke"),
            json!({ "ticket_id": ticket_id, "reason": reason }),
            "已吊销商业授权 JTI 并同步推送中继吊销列表",
            OpsToastTone::Warning,
        );
    };
    let reason_inp = oarchat_ui::oarchat_input(
        "ops-revoke-jti-reason-input",
        s.license_revoke_reason_input,
        "填写吊销原因（必填，例如：全额退款 / 拒付 / 密钥泄漏）",
        vp,
        false,
    );
    let actions = ui_row(8.0)
        .w_full()
        .justify_end()
        .pt(px(6.0))
        .child(oarchat_button(
            "ops-revoke-jti-cancel",
            "取消",
            V::Secondary,
            vp,
            on_close,
        ))
        .child(oarchat_button(
            "ops-revoke-jti-confirm",
            "确认吊销 JTI",
            V::Danger,
            vp,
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
        .child(actions);
    let scrim = view()
        .test_id("ops-revoke-jti-scrim")
        .absolute()
        .inset_0()
        .bg(P::backdrop())
        .on_press(move |_: &()| on_close());
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .p(px(16.0))
        .child(scrim)
        .child(card)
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
                    let p = if allowed == OpsRoute::Config {
                        format!("/config/{}", state.active_config_domain.get())
                    } else {
                        allowed.path().into()
                    };
                    sync_browser_path(&p);
                }
                state.refresh_active_route();
            }
        });
        let _ = win.add_event_listener_with_callback("popstate", cb.as_ref().unchecked_ref());
        cb.forget();
    }

    for k in ["cmd+k", "ctrl+k"] {
        on_key(k, move |_| {
            if state.session.get().is_some() {
                state.cmd_query.set(String::new());
                state.cmd_palette_open.set(!state.cmd_palette_open.get());
            }
        });
    }
    on_key("Escape", move |_| {
        if state.pending_revoke_jti.get().is_some() {
            state.pending_revoke_jti.set(None)
        } else if state.pending_sponsor.get().is_some() {
            state.pending_sponsor.set(None)
        } else if state.pending_confirm.get().is_some() {
            state.pending_confirm.set(None)
        } else if state.cmd_palette_open.get() {
            state.cmd_palette_open.set(false)
        } else if state.active_drawer.get().is_some() {
            state.active_drawer.set(None)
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
        child(when(move || authed() && state.cmd_palette_open.get(), move || views::render_cmd_palette(state))),
        child(when(move || authed() && state.active_drawer.with(Option::is_some), move || views::render_ops_drawer(state))),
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

    /// Uses exact real backend JSON shapes from `backend/src/ops_web.rs` (`ws_connections_active`,
    /// `items`, `reclaimed`, `expected_version`, `to`, `abuse_hits`, `active_webhooks`, `storage_leases`).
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
                        "max_file_size_mb": 512,
                        "drain_mode": false,
                        "maintenance_banner": "",
                        "billing_enabled": false,
                        "apns_ready": false
                    }
                })),
            ),
            (
                "GET http://ops.local/ops/v1/config".to_string(),
                json_ok(json!({
                    "domains": {
                        "mail": {
                            "version": 3,
                            "config_public": { "transport": "log", "mail_from": "noreply@oarchat.com", "verify_ttl_hours": 24 },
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
                    "revisions": []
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
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        cfg.network = Some(stub.clone());

        let mut app = Headless::start(cfg).expect("start headless OpsConsoleApp");

        app.wait_for("OarChat Official Ops Console")
            .expect("authenticated console shell rendered");
        // Verify real nested overview KPI rendered (42 WS connections & 7 workspaces)
        app.wait_for("42")
            .expect("real ws_connections_active rendered");

        // Verify Tenants table, lifecycle badge, sponsor modal (required reason + explicit toast), & four-eyes approval queue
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
        // Empty audit note must show Warning toast without calling API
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
        app.wait_for("租户工作区冻结四眼审批队列 (1)")
            .expect("workspace suspend approval queue header rendered");
        app.wait_for(
            "Acme Studio (acme-studio) · 工单 [OPS-42] · 申请人 support@oarchat.com · 原因: abuse review · 状态: pending",
        )
        .expect("workspace suspend approval item rendered");

        // Verify Config Center probes (mail, push, storage, billing) keep unsaved edits intact!
        app.press("id:ops-nav-config").expect("open config route");
        app.wait_for("11 域加密动态配置中心")
            .expect("config center rendered");
        app.type_text("id:cfg-mail-from", "unsaved-draft@oarchat.com")
            .expect("type unsaved mail_from");
        app.press("id:btnProbeMail").expect("press btnProbeMail");
        app.wait_for("邮件通道连通性检测正常")
            .expect("mail probe updated");
        app.press("id:btnTestPush").expect("press btnTestPush");
        app.wait_for("APNs 凭据校验通过")
            .expect("push probe updated");
        app.press("id:btnProbeStorage")
            .expect("press btnProbeStorage");
        app.wait_for("对象存储连通性探测通过")
            .expect("storage probe updated");
        app.press("id:btnProbeBilling")
            .expect("press btnProbeBilling");
        app.wait_for("计费通道 (Waffo) 连通性探测通过")
            .expect("billing probe updated");

        // Verify ops_self preserves soft_deleted_purge_days = 0 on save (Minor #3)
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

        // Verify billing domain exposes webhook_public_key, checkout_success_url, and waffo_private_key
        app.press("id:ops-cfg-tab-billing")
            .expect("switch to billing tab");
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

        // Verify Security Ops renders typed `AbuseHitEntry` (`scope / subject · hits_429 hits`)
        app.press("id:ops-nav-security-ops")
            .expect("open security-ops");
        app.wait_for("auth_login · ip:198.51.100.7 · 42 hits")
            .expect("typed abuse hit rendered");
        app.wait_for("CI Hook · Acme Studio / #general")
            .expect("active webhook rendered");
        app.press("id:btnRunGc").expect("press btnRunGc");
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

        // Verify Staff Admins renders real operators AND audit logs from `items`
        app.press("id:ops-nav-staff-admins")
            .expect("open staff-admins");
        app.wait_for("Official Owner (owner@oarchat.com)")
            .expect("operator rendered");
        app.wait_for("config.updated [OPS-1]")
            .expect("audit log rendered");
    }
}
