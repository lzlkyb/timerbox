//! 桌面 App 的管理员接口：与网页管理端共用 [`crate::admin`] 的校验和动作，
//! 只把结果换成 JSON。每次请求都在服务端按会话里的 `is_admin` 校验，客户端
//! 传来的身份字段一律不采信。

use super::app_api::AppAuth;
use super::*;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::json;

pub(super) fn routes() -> axum::Router<AppState> {
    axum::Router::new()
        .route("/api/app/admin/overview", get(overview))
        .route("/api/app/admin/invites", post(create_invite))
        .route("/api/app/admin/tenants/{id}/status", post(tenant_status))
        .route(
            "/api/app/admin/tenants/{id}/password",
            post(set_user_password),
        )
        .route("/api/app/admin/account/password", post(change_own_password))
        .route("/api/app/admin/registration", post(set_registration))
        .route("/api/app/admin/sites", post(set_site))
        .route("/api/app/admin/rotate-keys", post(rotate_keys))
}

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({"error": message}))).into_response()
}

fn require_admin(auth: &Auth) -> Result<(), Response> {
    if auth.is_admin {
        Ok(())
    } else {
        Err(json_error(StatusCode::FORBIDDEN, "需要管理员权限"))
    }
}

pub(super) fn op_error(err: crate::admin::OpError) -> Response {
    match err {
        crate::admin::OpError::Invalid(msg) => json_error(StatusCode::BAD_REQUEST, &msg),
        crate::admin::OpError::NotFound(msg) => json_error(StatusCode::NOT_FOUND, msg),
        crate::admin::OpError::Forbidden(msg) => json_error(StatusCode::FORBIDDEN, msg),
        crate::admin::OpError::Internal(e) => {
            tracing::error!("管理操作失败: {e:#}");
            json_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "管理操作失败，请稍后再试",
            )
        }
    }
}

async fn overview(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::admin::overview(&state).await {
        Ok(data) => {
            // 在原有 JSON 上追加中文 label，不改已有字段，旧桌面客户端不受影响。
            let mut value = match serde_json::to_value(&data) {
                Ok(value) => value,
                Err(e) => {
                    tracing::error!("序列化管理概览失败: {e:#}");
                    return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取管理信息失败");
                }
            };
            value["registration_label"] = json!(crate::admin::mode_label(&data.registration));
            for tenant in value["tenants"].as_array_mut().into_iter().flatten() {
                let status = tenant["status"].as_str().unwrap_or_default();
                tenant["status_label"] = json!(crate::labels::tenant_status_label(status));
                let source = tenant["source"].as_str().unwrap_or_default();
                tenant["source_label"] = json!(crate::labels::register_source_label(source));
            }
            for site in value["sites"].as_array_mut().into_iter().flatten() {
                let status = site["status"].as_str().unwrap_or_default();
                site["status_label"] = json!(crate::labels::site_status_label(status));
            }
            for worker in value["workers"].as_array_mut().into_iter().flatten() {
                let name = worker["name"].as_str().unwrap_or_default();
                worker["label"] = json!(crate::labels::worker_label(name));
            }
            for row in value["audit"].as_array_mut().into_iter().flatten() {
                let action = row["action"].as_str().unwrap_or_default().to_string();
                let detail = row["detail"].as_str().unwrap_or_default().to_string();
                row["action_label"] = json!(crate::labels::action_label(&action));
                row["detail_label"] = json!(crate::labels::audit_detail(&detail));
            }
            axum::Json(value).into_response()
        }
        Err(e) => {
            tracing::error!("读取管理概览失败: {e:#}");
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取管理信息失败")
        }
    }
}

async fn create_invite(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::admin::create_invite(&state, auth.tenant).await {
        Ok(invite) => {
            tracing::info!("管理员 {} 生成了邀请码", auth.email);
            axum::Json(invite).into_response()
        }
        Err(e) => {
            tracing::error!("生成邀请码失败: {e:#}");
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "生成邀请码失败")
        }
    }
}

#[derive(Deserialize)]
struct TenantStatusRequest {
    status: String,
}

async fn tenant_status(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    axum::Json(req): axum::Json<TenantStatusRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::admin::set_tenant_status(&state, &auth.email, id, &req.status).await {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => op_error(e),
    }
}

#[derive(Deserialize)]
struct PasswordRequest {
    mode: String,
    #[serde(default)]
    password: String,
}

/// 管理员给普通用户改密/重置。`temporary_password` 只在 reset 模式有值，
/// 且只在这一次响应里出现；set 模式为 null。
async fn set_user_password(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    axum::Json(req): axum::Json<PasswordRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::admin::set_user_password(&state, &auth.email, id, &req.mode, &req.password).await {
        Ok(temporary_password) => {
            axum::Json(json!({"ok": true, "temporary_password": temporary_password}))
                .into_response()
        }
        Err(e) => op_error(e),
    }
}

#[derive(Deserialize)]
struct OwnPasswordRequest {
    old_password: String,
    new_password: String,
}

/// 管理员改自己的密码。改完服务端已吊销会话，前端应清掉本地 token 重新登录。
async fn change_own_password(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<OwnPasswordRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::admin::change_own_password(
        &state,
        auth.tenant,
        &auth.email,
        &req.old_password,
        &req.new_password,
    )
    .await
    {
        Ok(()) => axum::Json(json!({"ok": true, "session_expired": true})).into_response(),
        Err(e) => op_error(e),
    }
}

#[derive(Deserialize)]
struct RegistrationRequest {
    mode: String,
}

async fn set_registration(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<RegistrationRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::admin::set_registration(&state, &auth.email, &req.mode).await {
        Ok(()) => axum::Json(json!({"ok": true, "mode": req.mode})).into_response(),
        Err(e) => op_error(e),
    }
}

#[derive(Deserialize)]
struct SiteRequest {
    site: String,
    #[serde(default)]
    daily_cap: Option<i64>,
    status: String,
}

async fn set_site(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<SiteRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::admin::set_site_limit(&state, &auth.email, &req.site, req.daily_cap, &req.status)
        .await
    {
        Ok(site) => axum::Json(json!({"ok": true, "site": site})).into_response(),
        Err(e) => op_error(e),
    }
}

async fn rotate_keys(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::admin::rotate_keys(&state, &auth.email).await {
        Ok((rotated, key_version)) => axum::Json(json!({
            "ok": true,
            "rotated": rotated,
            "key_version": key_version,
        }))
        .into_response(),
        Err(message) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}
