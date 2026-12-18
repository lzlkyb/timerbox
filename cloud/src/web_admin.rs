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
use crate::web::{AppError, Auth, Csrf, fmt_bj};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/ops", get(ops_page))
        .route("/admin/report", get(report_page))
        .route("/admin/tenant/{id}/status", post(tenant_status))
        .route("/admin/sites", post(site_limit))
        .route("/admin/rotate-keys", post(rotate_keys))
        .route("/admin/registration", post(registration))
        .route("/admin/account/password", post(change_own_password))
        .route("/admin/account/recovery", post(generate_recovery))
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
    /// 新生成的管理员恢复码，只在本次响应里显示一次。
    new_recovery: String,
    registration: String,
    /// 注册方式的中文展示名
    registration_label: String,
    sites: Vec<SiteRow>,
    /// Zepp 出站出口只读状态（id / 类型 / 脱敏目标 / 绑定账号数 / 是否冷却）
    egresses: Vec<EgressRow>,
    key_version: i64,
    audit: Vec<AuditRow>,
    message: String,
    message_is_error: bool,
}

struct SiteRow {
    site: String,
    cap: i64,
    /// 已翻译的中文状态
    status: String,
    used_today: i64,
}

struct EgressRow {
    id: String,
    /// 已翻译的中文类型：本机直连 / SOCKS5 代理 / HTTP 代理
    kind: String,
    /// 脱敏目标，不含账号密码
    summary: String,
    bound_accounts: i64,
    /// 正常 / 限流冷却中（剩余 N 分钟）
    state: String,
}

struct AuditRow {
    time: String,
    tenant: i64,
    actor: String,
    /// 已翻译的中文动作名
    action: String,
    /// 原始动作编码，放在 title 里供排查
    code: String,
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
    render_with_recovery(state, auth, csrf, message, message_is_error, String::new()).await
}

async fn render_with_recovery(
    state: &AppState,
    auth: &Auth,
    csrf: String,
    message: String,
    message_is_error: bool,
    new_recovery: String,
) -> Result<Response, AppError> {
    let data = admin::overview(state).await?;
    let view = OpsView {
        csrf,
        email: auth.email.clone(),
        new_recovery,
        registration_label: admin::mode_label(&data.registration).to_string(),
        registration: data.registration,
        sites: data
            .sites
            .into_iter()
            .map(|s| SiteRow {
                site: s.site,
                cap: s.daily_cap,
                status: crate::labels::site_status_label(&s.status),
                used_today: s.used_today,
            })
            .collect(),
        egresses: data
            .zepp_egresses
            .into_iter()
            .map(|e| EgressRow {
                id: e.id,
                kind: match e.kind.as_str() {
                    "direct" => "本机直连".to_string(),
                    "socks5" => "SOCKS5 代理".to_string(),
                    "http" => "HTTP 代理".to_string(),
                    other => other.to_string(),
                },
                summary: e.summary,
                bound_accounts: e.bound_accounts,
                state: if e.cooldown_seconds > 0 {
                    format!("限流冷却中（剩余 {} 分钟）", (e.cooldown_seconds + 59) / 60)
                } else {
                    "正常".to_string()
                },
            })
            .collect(),
        key_version: data.key_version,
        audit: data
            .audit
            .into_iter()
            .map(|a| AuditRow {
                time: fmt_bj(a.at),
                tenant: a.tenant_id.unwrap_or(0),
                actor: a.actor,
                action: crate::labels::action_label(&a.action),
                code: a.action,
                detail: crate::labels::audit_detail(&a.detail),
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

#[derive(Deserialize)]
struct OwnPasswordForm {
    #[serde(rename = "_csrf")]
    csrf: String,
    old_password: String,
    new_password: String,
}

/// 管理员改自己的密码：必须验旧密码。改完服务端已吊销所有会话，
/// 这里清掉 Cookie 回登录页，避免留一个必然失效的会话在浏览器里。
async fn change_own_password(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Form(form): Form<OwnPasswordForm>,
) -> Result<Response, AppError> {
    if let Err(r) = require_admin(&auth) {
        return Ok(r);
    }
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    match admin::change_own_password(
        &state,
        auth.tenant,
        &auth.email,
        &form.old_password,
        &form.new_password,
    )
    .await
    {
        Ok(()) => Ok(crate::web::redirect_with_cookie(
            "/login",
            crate::auth::clear_cookie_header(
                crate::auth::SESSION_COOKIE,
                state.config.secure_cookies,
            ),
        )),
        Err(OpError::Invalid(msg)) => render(&state, &auth, csrf, msg, true).await,
        Err(OpError::NotFound(msg) | OpError::Forbidden(msg)) => {
            render(&state, &auth, csrf, msg.to_string(), true).await
        }
        Err(e) => Err(AppError(e.into_anyhow())),
    }
}

/// 生成管理员恢复码。线上没有配置发信邮箱，忘记密码走这个码而不是邮件链接。
async fn generate_recovery(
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
    match admin::generate_recovery_code(&state, auth.tenant, &auth.email).await {
        Ok(code) => {
            render_with_recovery(
                &state,
                &auth,
                csrf,
                "已生成恢复码，旧码作废。请立刻抄下来。".into(),
                false,
                code,
            )
            .await
        }
        Err(OpError::Invalid(msg)) => render(&state, &auth, csrf, msg, true).await,
        Err(OpError::NotFound(msg) | OpError::Forbidden(msg)) => {
            render(&state, &auth, csrf, msg.to_string(), true).await
        }
        Err(e) => Err(AppError(e.into_anyhow())),
    }
}
