//! 管理端运维页：注册方式、站点配额与暂停、密钥轮换、全站审计、封禁租户。
//!
//! 管理员在这里看不到任何凭据明文：只有租户、站点、动作与脱敏详情。
//! 校验与动作在 [`crate::admin`]，与桌面 App 的 JSON 管理接口共用。

use askama::Template;
use axum::Router;
use axum::extract::{Form, Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde::Deserialize;

use crate::admin::{self, OpError};
use crate::state::AppState;
use crate::web::{AppError, Auth, Csrf, fmt_ts};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/ops", get(ops_page))
        .route("/admin/report", get(report_page))
        .route("/admin/tenant/{id}/status", post(tenant_status))
        .route("/admin/sites", post(site_limit))
        .route("/admin/rotate-keys", post(rotate_keys))
        .route("/admin/registration", post(registration))
}

#[derive(Template)]
#[template(path = "admin_report.html")]
struct ReportView {
    csrf: String,
    email: String,
    filter: admin::reports::Filter,
    report: admin::reports::Report,
    previous: String,
    next: String,
}

async fn report_page(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Query(filter): Query<admin::reports::Filter>,
) -> Result<Response, AppError> {
    if let Err(response) = require_admin(&auth) {
        return Ok(response);
    }
    let filter = match filter.normalize() {
        Ok(value) => value,
        Err(message) => return Ok((StatusCode::BAD_REQUEST, message).into_response()),
    };
    let report = admin::reports::report(&state.pool, &filter).await?;
    let previous = filter.url((report.page - 1).max(1));
    let next = filter.url((report.page + 1).min(report.pages));
    let view = ReportView {
        csrf,
        email: auth.email,
        filter,
        report,
        previous,
        next,
    };
    Ok(axum::response::Html(view.render()?).into_response())
}

#[derive(Template)]
#[template(path = "admin_ops.html")]
struct OpsView {
    csrf: String,
    email: String,
    registration: String,
    sites: Vec<SiteRow>,
    key_version: i64,
    audit: Vec<AuditRow>,
    message: String,
    message_is_error: bool,
}

struct SiteRow {
    site: String,
    cap: i64,
    status: String,
    used_today: i64,
}

struct AuditRow {
    time: String,
    tenant: i64,
    actor: String,
    action: String,
    detail: String,
}

fn require_admin(auth: &Auth) -> Result<(), Response> {
    if auth.is_admin {
        Ok(())
    } else {
        Err((StatusCode::FORBIDDEN, "需要管理员权限").into_response())
    }
}

async fn render(
    state: &AppState,
    auth: &Auth,
    csrf: String,
    message: String,
    message_is_error: bool,
) -> Result<Response, AppError> {
    let data = admin::overview(state).await?;
    let view = OpsView {
        csrf,
        email: auth.email.clone(),
        registration: data.registration,
        sites: data
            .sites
            .into_iter()
            .map(|s| SiteRow {
                site: s.site,
                cap: s.daily_cap,
                status: s.status,
                used_today: s.used_today,
            })
            .collect(),
        key_version: data.key_version,
        audit: data
            .audit
            .into_iter()
            .map(|a| AuditRow {
                time: fmt_ts(a.at),
                tenant: a.tenant_id.unwrap_or(0),
                actor: a.actor,
                action: a.action,
                detail: a.detail,
            })
            .collect(),
        message,
        message_is_error,
    };
    Ok(axum::response::Html(view.render()?).into_response())
}

async fn ops_page(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
) -> Result<Response, AppError> {
    if let Err(r) = require_admin(&auth) {
        return Ok(r);
    }
    render(&state, &auth, csrf, String::new(), false).await
}

#[derive(Deserialize)]
pub(crate) struct StatusForm {
    #[serde(rename = "_csrf")]
    pub(crate) csrf: String,
    pub(crate) status: String,
}

/// 封禁/解封租户。被封的租户立刻登录不了、会话失效、设备令牌也不认。
pub(crate) async fn tenant_status(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Path(id): Path<i64>,
    Form(form): Form<StatusForm>,
) -> Result<Response, AppError> {
    if let Err(r) = require_admin(&auth) {
        return Ok(r);
    }
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    match admin::set_tenant_status(&state, &auth.email, id, &form.status).await {
        Ok(()) => Ok(Redirect::to("/admin").into_response()),
        Err(OpError::Invalid(msg)) => Ok((StatusCode::BAD_REQUEST, msg).into_response()),
        Err(OpError::NotFound(msg)) => Ok((StatusCode::NOT_FOUND, msg).into_response()),
        Err(OpError::Forbidden(msg)) => Ok((StatusCode::FORBIDDEN, msg).into_response()),
        Err(e) => Err(AppError(e.into_anyhow())),
    }
}

#[derive(Deserialize)]
struct SiteForm {
    #[serde(rename = "_csrf")]
    csrf: String,
    site: String,
    daily_cap: Option<i64>,
    status: String,
}

async fn site_limit(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Form(form): Form<SiteForm>,
) -> Result<Response, AppError> {
    if let Err(r) = require_admin(&auth) {
        return Ok(r);
    }
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    match admin::set_site_limit(
        &state,
        &auth.email,
        &form.site,
        form.daily_cap,
        &form.status,
    )
    .await
    {
        Ok(site) => {
            render(
                &state,
                &auth,
                csrf,
                format!("已更新 {} 的站点配额", site.site),
                false,
            )
            .await
        }
        Err(OpError::Invalid(msg)) => render(&state, &auth, csrf, msg, true).await,
        Err(e) => Err(AppError(e.into_anyhow())),
    }
}

async fn rotate_keys(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Form(form): Form<crate::web::SimpleForm>,
) -> Result<Response, AppError> {
    if let Err(r) = require_admin(&auth) {
        return Ok(r);
    }
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    match admin::rotate_keys(&state, &auth.email).await {
        Ok((n, version)) => {
            render(
                &state,
                &auth,
                csrf,
                format!("已把 {n} 条密文重新封装到第 {version} 版密钥"),
                false,
            )
            .await
        }
        Err(msg) => render(&state, &auth, csrf, msg, true).await,
    }
}

#[derive(Deserialize)]
struct RegistrationForm {
    #[serde(rename = "_csrf")]
    csrf: String,
    mode: String,
}

async fn registration(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Form(form): Form<RegistrationForm>,
) -> Result<Response, AppError> {
    if let Err(r) = require_admin(&auth) {
        return Ok(r);
    }
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    match admin::set_registration(&state, &auth.email, &form.mode).await {
        Ok(()) => {
            render(
                &state,
                &auth,
                csrf,
                format!("注册方式已改为「{}」", admin::mode_label(&form.mode)),
                false,
            )
            .await
        }
        Err(OpError::Invalid(msg)) => render(&state, &auth, csrf, msg, true).await,
        Err(e) => Err(AppError(e.into_anyhow())),
    }
}
