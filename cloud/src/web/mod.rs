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
use crate::repo::{self, TenantRepo};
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
mod session;

mod console;

mod api;

mod pairing;

use api::*;
use brand::*;
use console::*;
use pairing::*;
use session::*;

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/favicon.svg", get(favicon))
        .route("/login", get(login_form).post(login))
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
        .route("/api/device/pair", post(api_pair))
        .route("/api/device/snapshot", post(api_snapshot))
        .route("/api/device/heartbeat", post(api_heartbeat))
        .route("/api/device/commands/{id}", post(api_ack))
        .route("/api/device/runs", get(api_device_runs))
        .route("/admin", get(admin_page))
        .route("/admin/invite", post(admin_new_invite))
        .route("/metrics", get(metrics))
        .merge(crate::web_exec::routes())
        .merge(crate::web_notify::routes())
        .merge(crate::web_account::routes())
        .merge(crate::web_admin::routes())
        .merge(crate::web_register::routes())
        .layer(middleware::from_fn_with_state(state.clone(), csrf_guard))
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

pub(crate) fn fmt_ts(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .map(|d| {
            d.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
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
    // 探活要能反映数据库：库打不开时让编排器重启，而不是继续返回 ok
    let db_ok = sqlx::query("SELECT 1").execute(&state.pool).await.is_ok();
    let status = if db_ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        axum::Json(json!({
            "ok": db_ok,
            "service": "timerbox-cloud",
            "version": env!("CARGO_PKG_VERSION"),
        })),
    )
}

/// Prometheus 文本格式。只给聚合数字，不带邮箱、域名以外的任何业务内容。
async fn metrics(State(state): State<AppState>) -> Response {
    let text = match collect_metrics(&state.pool).await {
        Ok(t) => t,
        Err(e) => {
            tracing::error!("读取指标失败: {e:#}");
            "metrics unavailable\n".to_string()
        }
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        text,
    )
        .into_response()
}

async fn collect_metrics(pool: &sqlx::SqlitePool) -> anyhow::Result<String> {
    use std::fmt::Write as _;
    let mut out = String::new();
    let single = |sql: &'static str| {
        let pool = pool.clone();
        async move { sqlx::query_scalar::<_, i64>(sql).fetch_one(&pool).await }
    };
    for (name, sql) in [
        ("timerbox_tenants", "SELECT COUNT(*) FROM tenants"),
        ("timerbox_devices", "SELECT COUNT(*) FROM devices"),
        ("timerbox_credentials", "SELECT COUNT(*) FROM credentials"),
        ("timerbox_tasks", "SELECT COUNT(*) FROM tasks"),
    ] {
        if let Ok(n) = single(sql).await {
            let _ = writeln!(out, "{name} {n}");
        }
    }
    for (metric, table) in [("timerbox_runs", "runs")] {
        let rows: Vec<(String, i64)> = sqlx::query_as(&format!(
            "SELECT outcome AS k, COUNT(*) FROM {table} GROUP BY outcome"
        ))
        .fetch_all(pool)
        .await?;
        for (k, n) in rows {
            let _ = writeln!(out, "{metric}_total{{outcome=\"{k}\"}} {n}");
        }
    }
    for (metric, table) in [
        ("timerbox_jobs", "cloud_jobs"),
        ("timerbox_notifications", "notifications"),
    ] {
        let rows: Vec<(String, i64)> = sqlx::query_as(&format!(
            "SELECT status AS k, COUNT(*) FROM {table} GROUP BY status"
        ))
        .fetch_all(pool)
        .await?;
        for (k, n) in rows {
            let _ = writeln!(out, "{metric}{{status=\"{k}\"}} {n}");
        }
    }
    Ok(out)
}

/// 安全响应头。页面只用内联样式，所以 CSP 允许 style-src 'unsafe-inline'，其余全禁。
async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; \
             form-action 'self'; frame-ancestors 'none'; base-uri 'none'",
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
