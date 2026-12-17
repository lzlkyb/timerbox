//! 账号页：导出自己的数据、查看审计、注销账号。
//!
//! 注销即硬删除租户行，任务、设备、凭据密文、运行记录随外键级联删除。
//! 审计里只留一条不带租户 id 的记录，证明这件事发生过。

use askama::Template;
use axum::Router;
use axum::extract::{Form, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Serialize;

use crate::audit;
use crate::state::AppState;
use crate::web::{AppError, Auth, Csrf, SimpleForm, fmt_bj, redirect_with_cookie};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/account", get(page))
        .route("/account/export", get(export))
        .route("/account/delete", post(delete_account))
}

#[derive(Template)]
#[template(path = "account.html")]
struct AccountView {
    csrf: String,
    email: String,
    is_admin: bool,
    audit: Vec<AuditRow>,
    credential_count: i64,
    task_count: i64,
    device_count: i64,
}

struct AuditRow {
    time: String,
    actor: String,
    /// 已翻译的中文动作名
    action: String,
    /// 原始动作编码，放在 title 里供排查
    code: String,
    detail: String,
}

async fn page(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
) -> Result<Response, AppError> {
    let repo = crate::repo::TenantRepo::new(&state.pool, auth.tenant);
    let counts = repo.counts().await?;
    let audit = audit::for_tenant(&state.pool, auth.tenant, 50).await?;
    let view = AccountView {
        csrf,
        email: auth.email.clone(),
        is_admin: auth.is_admin,
        audit: audit
            .iter()
            .map(|a| AuditRow {
                time: fmt_bj(a.at),
                actor: a.actor.clone(),
                action: crate::labels::action_label(&a.action),
                code: a.action.clone(),
                detail: crate::labels::audit_detail(&a.detail),
            })
            .collect(),
        credential_count: crate::credentials::count(&state.pool, auth.tenant).await?,
        task_count: counts.tasks,
        device_count: repo.devices().await?.len() as i64,
    };
    Ok(axum::response::Html(view.render()?).into_response())
}

#[derive(Serialize)]
struct Export {
    email: String,
    exported_at: i64,
    tasks: Vec<crate::models::Task>,
    runs: Vec<crate::models::Run>,
    devices: Vec<crate::models::Device>,
    /// 只有元数据：主体、标签、站点、指纹。密文与明文都不导出。
    credentials: Vec<crate::credentials::CredentialMeta>,
    audit: Vec<audit::AuditRow>,
}

async fn export(State(state): State<AppState>, auth: Auth) -> Result<Response, AppError> {
    let repo = crate::repo::TenantRepo::new(&state.pool, auth.tenant);
    let data = Export {
        email: auth.email.clone(),
        exported_at: chrono::Utc::now().timestamp(),
        tasks: repo.tasks().await?,
        runs: repo.runs(200).await?,
        devices: repo.devices().await?,
        credentials: crate::credentials::list(&state.pool, auth.tenant).await?,
        audit: audit::for_tenant(&state.pool, auth.tenant, 200).await?,
    };
    let body = serde_json::to_vec(&data)?;
    audit::record(
        &state.pool,
        Some(auth.tenant),
        &auth.email,
        "account.export",
        "导出账号数据",
    )
    .await?;
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/json; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=timerbox-account.json",
            ),
        ],
        body,
    )
        .into_response())
}

async fn delete_account(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    headers: axum::http::HeaderMap,
    Form(form): Form<SimpleForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    if auth.is_admin {
        return Ok((StatusCode::FORBIDDEN, "管理员账号不能在这里注销").into_response());
    }
    // 级联删除：sessions / devices / tasks / credentials / claims / runs / channels / notifications
    let deleted = sqlx::query("DELETE FROM tenants WHERE id = ? AND is_admin = 0")
        .bind(auth.tenant.0)
        .execute(&state.pool)
        .await?
        .rows_affected();
    if deleted == 1 {
        audit::record(
            &state.pool,
            None,
            &auth.email,
            "tenant.delete",
            &format!("租户 {} 注销并删除全部数据", auth.tenant.0),
        )
        .await?;
        tracing::info!("租户 {} 注销了账号", auth.email);
    }
    if let Some(token) = crate::auth::cookie_value(&headers, crate::auth::SESSION_COOKIE) {
        crate::auth::delete_session(&state.pool, &token).await?;
    }
    Ok(redirect_with_cookie(
        "/login",
        crate::auth::clear_cookie_header(crate::auth::SESSION_COOKIE, state.config.secure_cookies),
    ))
}
