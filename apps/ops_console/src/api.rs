//! Typed same-origin HTTP client for `/ops/v1/*` with automatic CSRF injection.

use nsh_core::platform::{HttpCache, HttpRequest};
use nsh_core::prelude::fetch;
pub use oarchat_protocol::ops::*;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;

pub type BootstrapStatus = OpsBootstrapStatus;
pub type OperatorInfo = OpsOperatorDto;
pub type OperatorSession = OpsSessionResponse;
pub type StorageGcOutcome = OpsStorageGcOutcome;

pub fn same_origin_base_url() -> String {
    #[cfg(target_arch = "wasm32")]
    if let Some(o) = web_sys::window().and_then(|w| w.location().origin().ok()) {
        return o.trim_end_matches('/').to_string();
    }
    "http://ops.local".into()
}

pub fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpsApiError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

fn api_err(st: u16, c: impl Into<String>, m: impl Into<String>) -> OpsApiError {
    OpsApiError {
        status: st,
        code: c.into(),
        message: m.into(),
    }
}
fn fmt_err(st: u16, c: &str, pfx: &str, e: impl std::fmt::Display) -> OpsApiError {
    api_err(st, c, format!("{pfx}：{e}"))
}

impl std::fmt::Display for OpsApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Deserialize)]
struct ErrorEnvelope {
    code: Option<String>,
    message: Option<String>,
    error: Option<String>,
}

pub async fn ops_request_json(
    base: &str,
    m: &str,
    path: &str,
    csrf: Option<&str>,
    body: Option<&Value>,
) -> Result<Value, OpsApiError> {
    let url = format!("{}{path}", base.trim_end_matches('/'));
    let mut req = HttpRequest::new(m, url).header("accept", "application/json");
    req = req.cache(HttpCache::NoStore);
    if matches!(m, "POST" | "PUT" | "PATCH" | "DELETE") {
        req = req.header("content-type", "application/json");
        if let Some(c) = csrf.filter(|s| !s.is_empty()) {
            req = req.header("x-csrf-token", c);
        }
    }
    if let Some(p) = body {
        req = req.body(
            serde_json::to_vec(p)
                .map_err(|e| fmt_err(0, "serialize_error", "请求序列化失败", e))?,
        );
    }
    let resp = fetch(req)
        .await
        .map_err(|e| fmt_err(0, "network_error", "网络请求失败", e))?;
    let (st, txt) = (resp.status(), resp.text());
    if !resp.ok() {
        let (ec, em) = serde_json::from_str::<ErrorEnvelope>(&txt)
            .ok()
            .map_or((None, None), |e| (e.code, e.message.or(e.error)));
        let code = ec.unwrap_or_else(|| format!("http_{st}"));
        let msg = em
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("运维接口返回错误 (HTTP {st})"));
        return Err(api_err(st, code, msg));
    }
    if txt.trim().is_empty() {
        Ok(Value::Null)
    } else {
        serde_json::from_str(&txt).map_err(|e| fmt_err(st, "decode_error", "响应解析失败", e))
    }
}

pub async fn ops_request_typed<Req: Serialize, Resp: DeserializeOwned>(
    base: &str,
    m: &str,
    path: &str,
    csrf: Option<&str>,
    body: Option<&Req>,
) -> Result<Resp, OpsApiError> {
    let vb = match body {
        Some(b) => Some(
            serde_json::to_value(b)
                .map_err(|e| fmt_err(0, "serialize_error", "请求序列化失败", e))?,
        ),
        None => None,
    };
    let val = ops_request_json(base, m, path, csrf, vb.as_ref()).await?;
    serde_json::from_value(val).map_err(|e| fmt_err(500, "decode_error", "响应结构解析失败", e))
}

pub const CONFIG_DOMAINS: [(&str, &str); 11] = [
    ("mail", "邮件投递 (Resend / Webhook / Log)"),
    ("auth", "认证与 JWT 密钥轮换"),
    ("oauth", "OAuth 第三方登录 (Google / Apple / OIDC)"),
    ("push", "推送通知 (APNs / 中继 / VAPID / UnifiedPush)"),
    ("storage", "对象存储与媒体策略"),
    ("messaging", "消息与会话限制"),
    ("plans", "套餐配额模板"),
    ("billing", "账单与 Waffo 订阅"),
    ("ratelimit", "全局限流与 IP 黑白名单"),
    ("release", "版本发布、功能开关与维护排空"),
    ("ops_self", "后台安全、审计保留与清理策略"),
];

pub struct ConfigDomainMeta {
    pub key: &'static str,
    pub title: &'static str,
    pub desc: &'static str,
}

pub const CONFIG_DOMAIN_GROUPS: [(&str, &[&str]); 4] = [
    ("基础设施", &["mail", "storage", "push"]),
    ("身份与风控", &["auth", "oauth", "ratelimit"]),
    ("业务与商业化", &["messaging", "plans", "billing"]),
    ("发布与治理", &["release", "ops_self"]),
];

pub fn config_domain_meta(key: &str) -> ConfigDomainMeta {
    match key {
        "mail" => ConfigDomainMeta {
            key: "mail",
            title: "邮件投递",
            desc: "配置验证邮件、密码重置与账户救援发信通道",
        },
        "storage" => ConfigDomainMeta {
            key: "storage",
            title: "对象存储",
            desc: "管理附件、图片与大文件上传后端（Local / R2 / S3）",
        },
        "push" => ConfigDomainMeta {
            key: "push",
            title: "推送通知",
            desc: "ID-Only 推送中继、免费浏览器 VAPID / UnifiedPush 与直连 APNs",
        },
        "auth" => ConfigDomainMeta {
            key: "auth",
            title: "认证与 JWT",
            desc: "注册开关、密码策略、会话有效期与无感 JWT 密钥轮换",
        },
        "oauth" => ConfigDomainMeta {
            key: "oauth",
            title: "第三方登录",
            desc: "Google OAuth 2.0 生产登录接入与回调凭据",
        },
        "ratelimit" => ConfigDomainMeta {
            key: "ratelimit",
            title: "限流与防护",
            desc: "全局 API、上传与登录频率上限，防刷与防爆破阈值",
        },
        "messaging" => ConfigDomainMeta {
            key: "messaging",
            title: "消息与会话",
            desc: "单条消息长度上限、附件数量与实时在线心跳 TTL",
        },
        "plans" => ConfigDomainMeta {
            key: "plans",
            title: "套餐配额模板",
            desc: "Cloud Free / Team / Business 默认存储与宽限期规则",
        },
        "billing" => ConfigDomainMeta {
            key: "billing",
            title: "账单与订阅",
            desc: "Waffo 生产订阅接入、商品目录映射与 Webhook 验签公钥",
        },
        "release" => ConfigDomainMeta {
            key: "release",
            title: "发布与维护排空",
            desc: "客户端最低协议版本、最新版本推送与全站维护横幅广播",
        },
        _ => ConfigDomainMeta {
            key: "ops_self",
            title: "后台安全与清理",
            desc: "四眼审批开关、运维会话 TTL、审计日志与软删保留天数",
        },
    }
}
