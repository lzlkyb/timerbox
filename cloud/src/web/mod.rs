//! 路由与页面。
//!
//! 认人：登录 / 邀请注册 / 退出。看板：任务与最近执行（M1 只有空态）。
//! 管理端：列租户、发邀请码。
//!
//! 所有页面都走 CSRF 双提交：中间件保证 `tb_csrf` Cookie 存在，表单带上同值，
//! 提交时比对。会话 Cookie 只存令牌哈希，服务端查库。

use crate::auth::{self, CSRF_COOKIE, SESSION_COOKIE};
use crate::device::{self, DeviceAuth as DeviceAuthInfo, SnapshotTask};
use crate::models::TenantId;
use crate::repo::TenantRepo;
use crate::state::AppState;
use askama::Template;
use axum::Router;
use axum::extract::{Form, FromRequestParts, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header, request::Parts};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde::{Deserialize, Serialize};
use serde_json::json;

mod payload;
mod view;

use payload::*;
use view::*;

mod brand;
pub mod client_ip;
mod session;

mod app_admin;
pub(crate) mod app_api;
mod console;
mod member;
mod membership_admin;
mod schedule;
mod workspace;

mod api;

mod metrics;

mod pairing;

use api::*;
use brand::*;
use console::*;
use metrics::*;
use pairing::*;
use session::*;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/favicon.svg", get(favicon))
        .route("/pairing-copy.js", get(pairing_copy_script))
        .route("/login", get(login_form).post(login))
        .route("/forgot", get(forgot_form).post(forgot_submit))
        .route("/logout", post(logout))
        .route("/join", get(join_form).post(join))
        .route("/", get(dashboard))
        .route("/devices", get(devices_page))
        .route("/devices/pairing", post(devices_new_code))
        .route("/devices/{id}/revoke", post(devices_revoke))
        .route("/trigger", post(trigger_task))
        .route("/api/meta", get(api_meta))
        .route("/api/me", get(api_me))
        .route("/api/tasks", get(api_tasks))
        .route("/api/runs", get(api_runs))
        .route("/assets/{file}", get(console_asset))
        .route("/assets/yue/{file}", get(yue_video))
        .merge(schedule::routes())
        .merge(member::routes())
        .merge(workspace::routes())
        .merge(app_api::routes())
        .merge(app_admin::routes())
        .merge(membership_admin::routes())
        .route("/api/device/pair", post(api_pair))
        .route("/api/device/snapshot", post(api_snapshot))
        .route("/api/device/heartbeat", post(api_heartbeat))
        .route("/api/device/tasks/{id}/trigger", post(api_device_trigger))
        .route("/api/device/commands/{id}", post(api_ack))
        .route("/api/device/runs", get(api_device_runs))
        .route("/admin", get(admin_page))
        .route("/admin.js", get(admin_script))
        .route("/admin/invite", post(admin_new_invite))
        .route("/admin/tenant/{id}/password", post(admin_password))
        .route("/metrics", get(metrics))
        .merge(crate::web_billing::routes())
        .merge(crate::web_exec::routes())
        .merge(crate::web_ai::routes())
        .merge(crate::web_notify::routes())
        .merge(crate::web_account::routes())
        .merge(crate::web_admin::routes())
        .merge(crate::web_referral::routes())
        .merge(crate::web_incident::routes())
        .merge(crate::web_register::routes())
        // 请求体上限 64 KiB。这个服务收的全是表单和小 JSON（任务快照、
        // 心跳），几十 KB 都算大的；不设上限时 axum 默认 2 MiB，
        // 明文入口开着的时候够被人塞垃圾进来。
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024))
        // 放在最外层：ClientIp 要能被后面所有 handler 读到，
        // 也要能在 csrf_guard 之前就准备好。
        .layer(middleware::from_fn(client_ip_middleware))
        .layer(middleware::from_fn_with_state(state.clone(), csrf_guard))
        // 独立计数接口不需要会话、CSRF Cookie 或客户端地址。
        .route(
            "/api/installation/activity",
            post(crate::install_activity::receive).layer(axum::extract::DefaultBodyLimit::max(512)),
        )
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

// ---------- 错误 ----------

pub(crate) struct AppError(pub(crate) anyhow::Error);

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        // 细节只进日志，不返回给浏览器（可能带库结构或路径）
        tracing::error!("请求处理失败: {:#}", self.0);
        (StatusCode::INTERNAL_SERVER_ERROR, "服务器内部错误").into_response()
    }
}

impl<E> From<E> for AppError
where
    E: Into<anyhow::Error>,
{
    fn from(e: E) -> Self {
        Self(e.into())
    }
}

// ---------- CSRF ----------

/// 客户端 IP：由 [`client_ip_middleware`] 提前算好放进请求扩展。
///
/// 为什么不在这里直接读 `ConnectInfo`：`ConnectInfo<SocketAddr>` 只在
/// **handler 参数**位置能被提取，在 `FromRequestParts` 里通过
/// `parts.extensions.get()` 拿不到（中间件链上它还没被插入）。
/// 所以改由中间件统一算出结果，这里只做读取。
#[derive(Clone, Copy, Debug)]
pub(crate) struct ClientIp(pub(crate) Option<std::net::IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let ip = parts.extensions.get::<ClientIp>().and_then(|c| c.0);
        Ok(ClientIp(ip))
    }
}

/// 把客户端 IP 解析好放进请求扩展，供 [`ClientIp`] 读取。
pub(crate) async fn client_ip_middleware(mut req: Request, next: Next) -> Response {
    let peer = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0);
    let ip = client_ip::client_ip(peer, req.headers());
    req.extensions_mut().insert(ClientIp(ip));
    next.run(req).await
}

/// 这次请求是不是走的明文 http。
///
/// 判据是 `X-Forwarded-Proto`（Caddy 反代时会设），而不是配置里的
/// `public_url`：配置可能写错或忘记改，而这里看的是**这一请求的真实情况**。
/// 拿不到该头时退回连接本身是否 TLS —— 两个都没有就按明文算（宁可多警告）。
#[derive(Clone, Copy, Debug)]
pub(crate) struct IsInsecure(pub(crate) bool);

impl<S: Send + Sync> FromRequestParts<S> for IsInsecure {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let proto = parts
            .headers
            .get("x-forwarded-proto")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.split(',').next().unwrap_or(v).trim().to_ascii_lowercase());
        let insecure = match proto.as_deref() {
            Some("https") => false,
            Some("http") => true,
            // 没有该头：看连接是否 TLS（axum 没有直接暴露，用 Uri scheme 兜底）
            _ => parts.uri.scheme_str() != Some("https"),
        };
        Ok(IsInsecure(insecure))
    }
}

#[derive(Clone)]
pub(crate) struct Csrf(pub(crate) String);

impl<S: Send + Sync> FromRequestParts<S> for Csrf {
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts
            .extensions
            .get::<Csrf>()
            .cloned()
            .ok_or(StatusCode::INTERNAL_SERVER_ERROR)
    }
}

async fn csrf_guard(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let existing = auth::cookie_value(req.headers(), CSRF_COOKIE);
    let token = existing.clone().unwrap_or_else(|| auth::random_token(16));
    req.extensions_mut().insert(Csrf(token.clone()));
    let mut res = next.run(req).await;
    if existing.is_none()
        && let Ok(v) = HeaderValue::from_str(&auth::cookie_header(
            CSRF_COOKIE,
            &token,
            86_400,
            state.config.secure_cookies,
        ))
    {
        res.headers_mut().append(header::SET_COOKIE, v);
    }
    res
}

// ---------- 会话 ----------

pub(crate) struct Auth {
    pub tenant: TenantId,
    pub email: String,
    pub is_admin: bool,
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let Some(token) = auth::cookie_value(&parts.headers, SESSION_COOKIE) else {
            return Err(Redirect::to("/login").into_response());
        };
        let row = auth::session(&state.pool, &token)
            .await
            .map_err(|e| AppError(e).into_response())?;
        let Some(s) = row else {
            return Err(Redirect::to("/login").into_response());
        };
        Ok(Auth {
            tenant: TenantId(s.tenant_id),
            email: s.email,
            is_admin: s.is_admin,
        })
    }
}

// ---------- 模板 ----------

pub(crate) fn notice(message: impl Into<String>) -> Response {
    let view = NoticeView {
        message: message.into(),
        back: "/".into(),
    };
    match view.render() {
        Ok(html) => Html(html).into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "服务器内部错误").into_response(),
    }
}

// ---------- 工具 ----------

/// 面向用户的时间展示：北京时间（UTC+8）并标明，与执行详情里的时间戳同一口径
/// （见 `crate::执行读数::sample_time`）。管理端页面、报表和统计都走这一套。
pub(crate) fn fmt_bj(ts: i64) -> String {
    crate::bjtime::fmt(ts)
}

pub(crate) fn redirect_with_cookie(location: &str, cookie: String) -> Response {
    let mut res = Redirect::to(location).into_response();
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        res.headers_mut().append(header::SET_COOKIE, v);
    }
    res
}

// ---------- 健康检查 ----------

async fn healthz(State(state): State<AppState>) -> impl IntoResponse {
    let ok = state.workers.healthy()
        && matches!(
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                sqlx::query("SELECT 1").execute(&state.pool)
            )
            .await,
            Ok(Ok(_))
        );
    let status = if ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        axum::Json(json!({
            "ok": ok,
            "service": "timerbox-cloud",
            "version": env!("CARGO_PKG_VERSION"),
        })),
    )
}

// `/metrics` 的实现搬到 `metrics.rs`：它要读配置里的口令、做定长比对，
// 放在这里会让本文件越过 400 行。

/// 安全响应头。样式随模板内联，脚本和工作台请求限于同源。
async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'unsafe-inline'; img-src 'self' data:; \
             media-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
        ),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    res
}

async fn registration_open(state: &AppState) -> bool {
    crate::settings::registration_mode(&state.pool, &state.config.registration_default)
        .await
        .is_ok_and(|m| m == "open")
}

// ---------- 登录 / 退出 ----------

#[derive(Deserialize)]
struct LoginForm {
    email: String,
    password: String,
    #[serde(rename = "_csrf")]
    csrf: String,
}

#[derive(Deserialize)]
pub(crate) struct SimpleForm {
    #[serde(rename = "_csrf")]
    pub(crate) csrf: String,
}

#[derive(Deserialize)]
struct JoinQuery {
    code: Option<String>,
}

#[derive(Deserialize)]
struct JoinForm {
    code: String,
    email: String,
    password: String,
    /// 再次输入密码，防止接受邀请时手滑输错。不回显、不落库。
    #[serde(default)]
    password_confirm: String,
    #[serde(rename = "_csrf")]
    csrf: String,
}

/// 设备令牌鉴权：`Authorization: Bearer <token>`。
///
/// 鉴权不过一律回 JSON：桌面端只读 `error` 字段，纯文本在它那边只会显示成
/// 「云端返回 HTTP 401」，用户看不出是这台电脑被吊销了。
pub struct DeviceAuth(pub DeviceAuthInfo);

impl FromRequestParts<AppState> for DeviceAuth {
    type Rejection = Response;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|t| !t.is_empty());
        let Some(token) = token else {
            return Err(device_unauthorized("缺少设备令牌"));
        };
        match device::authenticate(&state.pool, token).await {
            Ok(Some(auth)) => Ok(DeviceAuth(auth)),
            Ok(None) => Err(device_unauthorized("设备令牌无效或已吊销")),
            Err(e) => {
                tracing::error!("设备鉴权失败: {e:#}");
                Err((StatusCode::INTERNAL_SERVER_ERROR, "服务器内部错误").into_response())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fmt_bj_shows_beijing_time_with_label() {
        let ts = chrono::DateTime::parse_from_rfc3339("2026-12-17T00:36:00Z")
            .unwrap()
            .timestamp();
        assert_eq!(fmt_bj(ts), "2026-12-17 08:36 北京时间");
    }
}
