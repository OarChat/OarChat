use axum::http::{HeaderValue, StatusCode as S, header::RETRY_AFTER};
use axum::{
    Json,
    response::{IntoResponse, Response},
};
use serde_json::json;

macro_rules! fwd {
    ($($v:vis fn $n:ident($($p:ident : $t:ty),*) -> $r:ty => $b:expr;)+) => {
        $($v fn $n($($p: $t),*) -> $r { $b })+
    };
}

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("unauthorized")]
    Unauthorized,
    #[error("{message}")]
    UnauthorizedWithCode { code: &'static str, message: String },
    #[error("invalid login credentials")]
    InvalidLogin,
    #[error("{message}")]
    BadRequest { code: &'static str, message: String },
    #[error("forbidden")]
    Forbidden,
    #[error("{message}")]
    ForbiddenWithCode { code: &'static str, message: String },
    #[error("not channel member")]
    NotChannelMember,
    #[error("not found")]
    NotFound,
    #[error("{message}")]
    Gone { code: &'static str, message: String },
    #[error("{message}")]
    Conflict { code: &'static str, message: String },
    #[error("payload too large")]
    PayloadTooLarge,
    #[error("rate limited")]
    RateLimited { retry_after: u64 },
    #[error("{message}")]
    ServiceUnavailable {
        code: &'static str,
        message: String,
        retry_after: u64,
    },
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl ApiError {
    pub fn unauthorized(c: &'static str, m: impl Into<String>) -> Self {
        Self::UnauthorizedWithCode {
            code: c,
            message: m.into(),
        }
    }
    pub fn bad_request(c: &'static str, m: impl Into<String>) -> Self {
        Self::BadRequest {
            code: c,
            message: m.into(),
        }
    }
    pub fn forbidden(c: &'static str, m: impl Into<String>) -> Self {
        Self::ForbiddenWithCode {
            code: c,
            message: m.into(),
        }
    }
    pub fn gone(c: &'static str, m: impl Into<String>) -> Self {
        Self::Gone {
            code: c,
            message: m.into(),
        }
    }
    pub fn conflict(c: &'static str, m: impl Into<String>) -> Self {
        Self::Conflict {
            code: c,
            message: m.into(),
        }
    }
    pub fn service_unavailable(c: &'static str, m: impl Into<String>, ra: u64) -> Self {
        Self::ServiceUnavailable {
            code: c,
            message: m.into(),
            retry_after: ra,
        }
    }
    fwd! { pub fn rate_limited(retry_after: u64) -> Self => Self::RateLimited { retry_after }; }
    pub fn code(&self) -> &'static str {
        self.meta().1
    }
    pub fn message(&self) -> String {
        match self {
            Self::UnauthorizedWithCode { message, .. }
            | Self::BadRequest { message, .. }
            | Self::ForbiddenWithCode { message, .. }
            | Self::Gone { message, .. }
            | Self::Conflict { message, .. }
            | Self::ServiceUnavailable { message, .. } => message.clone(),
            _ => self.meta().2.to_string(),
        }
    }
    fn meta(&self) -> (S, &'static str, &'static str, Option<u64>) {
        match self {
            Self::Unauthorized => (S::UNAUTHORIZED, "unauthorized", "请先登录", None),
            Self::UnauthorizedWithCode { code, .. } => (S::UNAUTHORIZED, code, "", None),
            Self::InvalidLogin => (
                S::UNAUTHORIZED,
                "login_invalid_credentials",
                "邮箱或密码不正确",
                None,
            ),
            Self::BadRequest { code, .. } => (S::BAD_REQUEST, code, "", None),
            Self::Forbidden => (S::FORBIDDEN, "forbidden", "没有访问权限", None),
            Self::ForbiddenWithCode { code, .. } => (S::FORBIDDEN, code, "", None),
            Self::NotChannelMember => (
                S::FORBIDDEN,
                "not_channel_member",
                "没有访问该频道的权限",
                None,
            ),
            Self::NotFound => (S::NOT_FOUND, "not_found", "资源不存在", None),
            Self::Gone { code, .. } => (S::GONE, code, "", None),
            Self::Conflict { code, .. } => (S::CONFLICT, code, "", None),
            Self::PayloadTooLarge => (
                S::PAYLOAD_TOO_LARGE,
                "file_too_large",
                "上传文件大小超出当前允许的上限",
                None,
            ),
            Self::RateLimited { retry_after: r } => (
                S::TOO_MANY_REQUESTS,
                "rate_limited",
                "请求过于频繁，请稍后再试",
                Some(*r),
            ),
            Self::ServiceUnavailable {
                code,
                retry_after: r,
                ..
            } => (S::SERVICE_UNAVAILABLE, code, "", Some(*r)),
            Self::Internal(_) => (S::INTERNAL_SERVER_ERROR, "internal", "服务器内部错误", None),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if let Self::Internal(error) = &self {
            tracing::error!(error = ?error, "internal error");
        }
        let (st, code, _, retry) = self.meta();
        let mut resp =
            (st, Json(json!({ "code": code, "message": self.message() }))).into_response();
        if let Some(s) = retry
            && let Ok(v) = HeaderValue::from_str(&s.to_string())
        {
            resp.headers_mut().insert(RETRY_AFTER, v);
        }
        resp
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
macro_rules! from_internal { ($($t:ty),+) => { $(impl From<$t> for ApiError { fn from(e: $t) -> Self { Self::Internal(e.into()) } })+ }; }
from_internal!(sqlx::Error, redis::RedisError);
