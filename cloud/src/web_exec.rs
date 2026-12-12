//! 云端执行的网页入口：桌面端上传/撤销凭据，看板上撤销凭据。
//!
//! 凭据只进不出：上传接口只回元数据，明文永远不出现在任何响应里。

use axum::extract::{Form, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::json;

use crate::credentials::{self, CredentialInput};
use crate::executor;
use crate::quota;
use crate::state::AppState;
use crate::web::{AppError, Auth, Csrf, DeviceAuth};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/device/credentials", get(api_list).post(api_upsert))
        .route(
            "/api/device/credentials/{kind}/{subject}",
            delete(api_revoke),
        )
        .route("/credentials/{kind}/{subject}/revoke", post(web_revoke))
}

fn json_err(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}

async fn api_upsert(
    State(state): State<AppState>,
    DeviceAuth(dev): DeviceAuth,
    Json(input): Json<CredentialInput>,
) -> Response {
    if let Err(e) = credentials::validate(&input) {
        return json_err(StatusCode::BAD_REQUEST, &e.to_string());
    }
    // 地址先过一遍解析与内网检查，再落库；免得存下一个云端根本不会去访问的地址
    if !input.origin.trim().is_empty()
        && let Err(e) =
            executor::check_origin(&input.origin, state.config.allow_private_sites).await
    {
        return json_err(StatusCode::BAD_REQUEST, &format!("站点地址不可用：{e}"));
    }
    let exists = credentials::exists(
        &state.pool,
        dev.tenant,
        dev.device_id,
        &input.kind,
        input.subject.trim(),
    )
    .await
    .unwrap_or(false);
    if let Err(e) = quota::check_credentials(&state.pool, dev.tenant, i64::from(!exists)).await {
        return json_err(StatusCode::FORBIDDEN, &e.to_string());
    }
    match credentials::upsert(
        &state.pool,
        &state.keys,
        dev.tenant,
        dev.device_id,
        &dev.name,
        &input,
    )
    .await
    {
        Ok(meta) => Json(meta).into_response(),
        Err(e) => json_err(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

async fn api_list(State(state): State<AppState>, DeviceAuth(dev): DeviceAuth) -> Response {
    // 只列自己的：另一台电脑的凭据与它无关
    match credentials::list_for_device(&state.pool, dev.tenant, dev.device_id).await {
        Ok(list) => Json(list).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "服务器内部错误"),
    }
}

async fn api_revoke(
    State(state): State<AppState>,
    DeviceAuth(dev): DeviceAuth,
    Path((kind, subject)): Path<(String, String)>,
) -> Response {
    match credentials::revoke(
        &state.pool,
        dev.tenant,
        Some(dev.device_id),
        &dev.name,
        &kind,
        &subject,
    )
    .await
    {
        Ok(deleted) => Json(json!({ "ok": deleted })).into_response(),
        Err(_) => json_err(StatusCode::INTERNAL_SERVER_ERROR, "服务器内部错误"),
    }
}

/// 看板上撤销一份凭据：同一份主体可能两台电脑都有（Zepp 的主体固定），
/// 所以必须带上设备，不能按租户一把删。
#[derive(serde::Deserialize)]
struct RevokeForm {
    #[serde(rename = "_csrf")]
    csrf: String,
    device: i64,
}

async fn web_revoke(
    State(state): State<AppState>,
    Csrf(csrf): Csrf,
    auth: Auth,
    Path((kind, subject)): Path<(String, String)>,
    Form(form): Form<RevokeForm>,
) -> Result<Response, AppError> {
    if form.csrf != csrf {
        return Ok((StatusCode::BAD_REQUEST, "页面已过期，请刷新后重试").into_response());
    }
    credentials::revoke(
        &state.pool,
        auth.tenant,
        Some(form.device),
        &auth.email,
        &kind,
        &subject,
    )
    .await?;
    Ok(axum::response::Redirect::to("/").into_response())
}
