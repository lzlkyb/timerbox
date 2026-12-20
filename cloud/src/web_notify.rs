//! 通知设置页：Webhook 与 SMTP 的增删改、停用、发送测试、最近投递记录。
//!
//! SMTP 密码留空保存表示「不改」：页面上永远不回显密码。

use askama::Template;
use axum::Router;
use axum::extract::{Form, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use serde::Deserialize;

use crate::notify::{self, ChannelConfig, KIND_SMTP, KIND_WEBHOOK};
use crate::state::AppState;
use crate::web::{AppError, Auth, Csrf, SimpleForm, fmt_bj};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/notify", get(page))
        .route("/notify/{kind}", post(save))
        .route("/notify/{kind}/toggle", post(toggle))
        .route("/notify/{kind}/delete", post(remove))
        .route("/notify/{kind}/test", post(test))
}

#[derive(Template)]
#[template(path = "notify.html")]
struct NotifyView {
    csrf: String,
    email: String,
    is_admin: bool,
    webhook: ChannelConfig,
    smtp: ChannelConfig,
    channels: Vec<ChannelRow>,
    history: Vec<HistoryRow>,
    message: String,
    message_class: String,
}

struct ChannelRow {
    kind: String,
    label: String,
    enabled: bool,
    target: String,
    quiet: String,
}

struct HistoryRow {
    time: String,
    title: String,
    status: String,
    /// 中文摘要；未识别时回退原文
    error: String,
    /// 原始错误文本，折叠展示供排查
    error_raw: String,
}

fn label(kind: &str) -> &'static str {
    match kind {
        KIND_WEBHOOK => "Webhook",
        KIND_SMTP => "邮件",
        _ => "未知",
    }
}

async fn existing(state: &AppState, tenant: crate::models::TenantId, kind: &str) -> ChannelConfig {
    notify::list(&state.pool, &state.keys, tenant)
        .await
        .ok()
        .and_then(|list| list.into_iter().find(|c| c.kind == kind))
        .map(|c| c.configured)
        .unwrap_or_default()
}

async fn render(
    state: &AppState,
    auth: &Auth,
    csrf: String,
    message: String,
    message_is_error: bool,
) -> Result<Response, AppError> {
    let channels = notify::list(&state.pool, &state.keys, auth.tenant).await?;
    let history = notify::recent(&state.pool, auth.tenant, 30).await?;
    let webhook = channels
        .iter()
        .find(|c| c.kind == KIND_WEBHOOK)
        .map(|c| c.configured.clone())
        .unwrap_or_default();
    let smtp = channels
        .iter()
        .find(|c| c.kind == KIND_SMTP)
        .map(|c| c.configured.clone())
        .unwrap_or_default();
    let view = NotifyView {
        csrf,
        email: auth.email.clone(),
        is_admin: auth.is_admin,
        webhook,
        smtp,
        channels: channels
            .iter()
            .map(|c| ChannelRow {
                kind: c.kind.clone(),
                label: label(&c.kind).to_string(),
                enabled: c.enabled,
                target: c.target.clone(),
                quiet: c.quiet.clone(),
            })
            .collect(),
        history: history
            .iter()
            .map(|n| HistoryRow {
                time: fmt_bj(n.created_at),
                title: n.title.clone(),
                status: crate::labels::notify_status_label(&n.status),
                error: crate::labels::notify_error_summary(&n.last_error),
                error_raw: n.last_error.clone(),
            })
            .collect(),
        message_class: if message_is_error { "error" } else { "ok" }.into(),
        message,
    };
    Ok(axum::response::Html(view.render()?).into_response())
}

async fn page(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
) -> Result<Response, AppError> {
    render(&state, &auth, csrf, String::new(), false).await
}

#[derive(Deserialize)]
struct ChannelForm {
    #[serde(rename = "_csrf")]
    csrf: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    format: String,
    #[serde(default)]
    host: String,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    username: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    from: String,
    #[serde(default)]
    to: String,
    #[serde(default)]
    security: String,
    #[serde(default)]
    notify_success: Option<String>,
    #[serde(default)]
    quiet_start: String,
    #[serde(default)]
    quiet_end: String,
    #[serde(default)]
    timezone: String,
}

async fn save(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Path(kind): Path<String>,
    Form(form): Form<ChannelForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    // 通知渠道门控（方案 §3.2）：Webhook 只对 Starter 及以上开放；Free 档的旧配置保留但不再新增/修改
    if kind == KIND_WEBHOOK
        && !crate::membership::webhook_allowed(&state.pool, auth.tenant)
            .await
            .unwrap_or(true)
    {
        return render(
            &state,
            &auth,
            csrf,
            "Webhook 通知需要 Starter 或更高档位，请升级会员后再配置".into(),
            true,
        )
        .await;
    }
    let old = existing(&state, auth.tenant, &kind).await;
    let mut cfg = ChannelConfig {
        url: form.url.trim().to_string(),
        format: if form.format.trim().is_empty() {
            "generic".into()
        } else {
            form.format.trim().to_string()
        },
        host: form.host.trim().to_string(),
        port: form.port.unwrap_or(0),
        username: form.username.trim().to_string(),
        // 留空表示沿用旧密码
        password: if form.password.is_empty() {
            old.password.clone()
        } else {
            form.password
        },
        from: form.from.trim().to_string(),
        to: form.to.trim().to_string(),
        security: if form.security.trim().is_empty() {
            "starttls".into()
        } else {
            form.security.trim().to_string()
        },
        notify_success: form.notify_success.as_deref() == Some("on"),
        quiet_start: form.quiet_start.trim().to_string(),
        quiet_end: form.quiet_end.trim().to_string(),
        timezone: if form.timezone.trim().is_empty() {
            "Asia/Shanghai".into()
        } else {
            form.timezone.trim().to_string()
        },
    };
    if kind == KIND_SMTP && cfg.port == 0 {
        cfg.port = match cfg.security.as_str() {
            "tls" => 465,
            "none" => 25,
            _ => 587,
        };
    }
    match notify::upsert(
        &state.pool,
        &state.keys,
        auth.tenant,
        &auth.email,
        &kind,
        &cfg,
    )
    .await
    {
        Ok(()) => Ok(Redirect::to("/notify").into_response()),
        Err(e) => render(&state, &auth, csrf, format!("保存失败：{e}"), true).await,
    }
}

async fn toggle(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Path(kind): Path<String>,
    Form(form): Form<SimpleForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    let was_enabled = notify::list(&state.pool, &state.keys, auth.tenant)
        .await?
        .iter()
        .find(|c| c.kind == kind)
        .is_some_and(|c| c.enabled);
    if kind == KIND_WEBHOOK
        && !was_enabled
        && !crate::membership::webhook_allowed(&state.pool, auth.tenant)
            .await
            .unwrap_or(true)
    {
        return render(
            &state,
            &auth,
            csrf,
            "Webhook 通知需要 Starter 或更高档位，请升级会员后再启用".into(),
            true,
        )
        .await;
    }
    notify::set_enabled(&state.pool, auth.tenant, &kind, !was_enabled).await?;
    Ok(Redirect::to("/notify").into_response())
}

async fn remove(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Path(kind): Path<String>,
    Form(form): Form<SimpleForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    notify::remove(&state.pool, auth.tenant, &kind).await?;
    Ok(Redirect::to("/notify").into_response())
}

async fn test(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Path(kind): Path<String>,
    Form(form): Form<SimpleForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    if kind == KIND_WEBHOOK
        && !crate::membership::webhook_allowed(&state.pool, auth.tenant)
            .await
            .unwrap_or(true)
    {
        return render(
            &state,
            &auth,
            csrf,
            "Webhook 通知需要 Starter 或更高档位，请升级会员后再测试".into(),
            true,
        )
        .await;
    }
    match notify::send_test(&state.pool, &state.keys, &state.config, auth.tenant, &kind).await {
        Ok(()) => {
            render(
                &state,
                &auth,
                csrf,
                "测试消息已发出，请查看收件端".into(),
                false,
            )
            .await
        }
        Err(e) => render(&state, &auth, csrf, format!("测试失败：{e}"), true).await,
    }
}
