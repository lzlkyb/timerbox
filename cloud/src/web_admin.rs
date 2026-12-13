//! 管理端运维页：注册方式、站点配额与暂停、密钥轮换、全站审计、封禁租户。
//!
//! 管理员在这里看不到任何凭据明文：只有租户、站点、动作与脱敏详情。

use askama::Template;
use axum::Router;
use axum::extract::{Form, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde::Deserialize;

use crate::audit;
use crate::state::AppState;
use crate::web::{AppError, Auth, Csrf, fmt_ts};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/admin/ops", get(ops_page))
        .route("/admin/tenant/{id}/status", post(tenant_status))
        .route("/admin/sites", post(site_limit))
        .route("/admin/rotate-keys", post(rotate_keys))
        .route("/admin/registration", post(registration))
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
    let registration =
        crate::settings::registration_mode(&state.pool, &state.config.registration_default).await?;
    let day_start = chrono::Utc::now()
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .map(|d| d.and_utc().timestamp())
        .unwrap_or(0);
    // 有配额记录的站点 + 今天实际被访问过的站点，取并集
    let limits: Vec<(String, i64, String)> =
        sqlx::query_as("SELECT site, daily_cap, status FROM site_limits ORDER BY site")
            .fetch_all(&state.pool)
            .await?;
    let usage: Vec<(String, i64)> = sqlx::query_as(
        "SELECT site, COUNT(*) FROM runs WHERE site IS NOT NULL AND created_at >= ? GROUP BY site",
    )
    .bind(day_start)
    .fetch_all(&state.pool)
    .await?;
    let mut sites: Vec<SiteRow> = limits
        .into_iter()
        .map(|(site, cap, status)| SiteRow {
            used_today: usage
                .iter()
                .find(|(s, _)| *s == site)
                .map(|(_, n)| *n)
                .unwrap_or(0),
            site,
            cap,
            status,
        })
        .collect();
    for (site, used) in usage {
        if !sites.iter().any(|s| s.site == site) {
            sites.push(SiteRow {
                site,
                cap: 200,
                status: "open".into(),
                used_today: used,
            });
        }
    }
    sites.sort_by_key(|s| std::cmp::Reverse(s.used_today));
    let audit = audit::recent(&state.pool, 60).await?;
    let view = OpsView {
        csrf,
        email: auth.email.clone(),
        registration,
        sites,
        key_version: crate::settings::current_key_version(&state.pool).await?,
        audit: audit
            .iter()
            .map(|a| AuditRow {
                time: fmt_ts(a.at),
                tenant: a.tenant_id.unwrap_or(0),
                actor: a.actor.clone(),
                action: a.action.clone(),
                detail: a.detail.clone(),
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
    if !matches!(form.status.as_str(), "active" | "disabled") {
        return Ok((StatusCode::BAD_REQUEST, "状态不对").into_response());
    }
    let target_admin: Option<(bool,)> = sqlx::query_as("SELECT is_admin FROM tenants WHERE id = ?")
        .bind(id)
        .fetch_optional(&state.pool)
        .await?;
    let Some((is_admin,)) = target_admin else {
        return Ok((StatusCode::NOT_FOUND, "没有这个租户").into_response());
    };
    if is_admin {
        return Ok((StatusCode::FORBIDDEN, "不能封禁管理员").into_response());
    }
    sqlx::query("UPDATE tenants SET status = ? WHERE id = ?")
        .bind(&form.status)
        .bind(id)
        .execute(&state.pool)
        .await?;
    // 封禁时把现有会话一并清掉
    sqlx::query("DELETE FROM sessions WHERE tenant_id = ?")
        .bind(id)
        .execute(&state.pool)
        .await?;
    audit::record(
        &state.pool,
        None,
        &auth.email,
        "tenant.status",
        &format!("租户 {id} → {}", form.status),
    )
    .await?;
    Ok(Redirect::to("/admin").into_response())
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
    let site = form.site.trim().to_lowercase();
    if site.is_empty() || site.len() > 253 || !site.contains('.') {
        return render(&state, &auth, csrf, "站点域名不对".into(), true).await;
    }
    if !matches!(form.status.as_str(), "open" | "paused") {
        return render(&state, &auth, csrf, "站点状态不对".into(), true).await;
    }
    let cap = form.daily_cap.unwrap_or(200).clamp(1, 100_000);
    sqlx::query(
        "INSERT INTO site_limits (site, daily_cap, status, note) VALUES (?, ?, ?, '') \
         ON CONFLICT(site) DO UPDATE SET daily_cap = excluded.daily_cap, status = excluded.status",
    )
    .bind(&site)
    .bind(cap)
    .bind(&form.status)
    .execute(&state.pool)
    .await?;
    audit::record(
        &state.pool,
        None,
        &auth.email,
        "site.limit",
        &format!("{site} 每日上限 {cap}，{}", form.status),
    )
    .await?;
    render(
        &state,
        &auth,
        csrf,
        format!("已更新 {site} 的站点配额"),
        false,
    )
    .await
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
    let (msg, message_is_error) = match crate::rotation::rotate(&state.pool, &state.keys).await {
        Ok((n, version)) => {
            audit::record(
                &state.pool,
                None,
                &auth.email,
                "keys.rotate",
                &format!("重包 {n} 条密文到第 {version} 版"),
            )
            .await?;
            (
                format!("已把 {n} 条密文重新封装到第 {version} 版密钥"),
                false,
            )
        }
        Err(e) => {
            tracing::error!("密钥轮换中止: {e:#}");
            if let Err(audit_error) = audit::record(
                &state.pool,
                None,
                &auth.email,
                "keys.rotate.failed",
                "密钥轮换中止",
            )
            .await
            {
                tracing::error!("记录密钥轮换失败审计也失败: {audit_error:#}");
            }
            (format!("轮换中止（已换过的行仍然可用）：{e}"), true)
        }
    };
    render(&state, &auth, csrf, msg, message_is_error).await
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
    if !matches!(form.mode.as_str(), "invite" | "open" | "closed") {
        return render(&state, &auth, csrf, "注册方式不对".into(), true).await;
    }
    if form.mode == "open" && state.config.smtp.is_none() {
        return render(
            &state,
            &auth,
            csrf,
            "开放注册需要先配置系统发信邮箱（TIMERBOX_SMTP_URL 与 TIMERBOX_SMTP_FROM）".into(),
            true,
        )
        .await;
    }
    crate::settings::set(&state.pool, crate::settings::REGISTRATION, &form.mode).await?;
    audit::record(
        &state.pool,
        None,
        &auth.email,
        "registration.mode",
        &format!("注册方式 → {}", form.mode),
    )
    .await?;
    render(
        &state,
        &auth,
        csrf,
        format!("注册方式已改为「{}」", mode_label(&form.mode)),
        false,
    )
    .await
}

pub(crate) fn mode_label(mode: &str) -> &'static str {
    match mode {
        "open" => "开放注册",
        "closed" => "关闭注册",
        _ => "邀请制",
    }
}
