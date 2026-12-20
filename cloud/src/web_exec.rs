//! 云端执行的网页入口：桌面端上传/撤销/回读凭据，看板上撤销凭据。
//!
//! 凭据原则上**只进不出**：上传接口只回元数据，明文不出现在响应里。唯一的例外是
//! 设备端回读自己那份（见 [`api_read`]）—— 因为上游会轮换令牌（星驰的
//! `refresh_token` 用一次就作废），任务切回本机执行时必须能把轮换后的最新值取回来，
//! 否则本机那份早已失效，用户会莫名其妙被要求重新授权。
//!
//! 这个例外被四条限制圈住：只读**本设备**的、只对**后台签到**类开放、明文不落日志、
//! 每次回读都记审计。云端自己的执行器不经过这里，直接用 `credentials::open`。

use axum::extract::{Form, Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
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
            get(api_read).delete(api_revoke),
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
        return (StatusCode::FORBIDDEN, Json(e.to_json())).into_response();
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

/// 设备回读自己那份凭据的明文。
///
/// **为什么需要它**：上游续期会轮换令牌（星驰的 `refresh_token` 一用即作废）。
/// 任务在云端跑过之后，服务器上那份是新的，本机那份已经是废的。切回本机执行时
/// 不把最新的取回来，第一次签到必然 401，用户会以为「授权丢了」。
///
/// **为什么敢开这个口子**：
/// - 只能读 `device_id` 是自己的那一条（`credentials::open` 内部按设备过滤，
///   跨设备查不到，跨租户更查不到）；
/// - 只对后台签到类凭据开放：这类凭据本来就是用户自己贴进来的，
///   而站点会话类（浏览器 Cookie）不在此列，避免扩大暴露面；
/// - 明文不写日志、不进审计详情（审计只记「谁取了哪一份」）；
/// - 每次回读都留痕。
async fn api_read(
    State(state): State<AppState>,
    DeviceAuth(dev): DeviceAuth,
    Path((kind, subject)): Path<(String, String)>,
) -> Response {
    // 只放开后台签到：这类凭据是用户手贴的令牌/密码，回读不扩大攻击面。
    // 站点会话（KIND_NEWAPI）在浏览器里养成，一旦能整份导出，等于把会话交出去。
    //
    // 注意必须用 `from_credential`：凭据的 kind 是 `xingchi-access`，
    // 而任务的 kind 是 `xingchi-checkin`。这里拿到的是**凭据** kind，
    // 用 `from_kind` 判断会把所有签到凭据挡在门外（400/403 都试过）。
    if crate::daily::Site::from_credential(&kind).is_none() {
        return json_err(
            StatusCode::FORBIDDEN,
            "只有后台签到类凭据可以回读，站点会话不支持导出",
        );
    }
    let opened = match credentials::open(
        &state.pool,
        &state.keys,
        dev.tenant,
        dev.device_id,
        &kind,
        &subject,
    )
    .await
    {
        Ok(v) => v,
        Err(_) => return json_err(StatusCode::INTERNAL_SERVER_ERROR, "服务器内部错误"),
    };
    let Some(opened) = opened else {
        // 不存在、或属于别的设备/租户：一律 404，不区分，免得探出别人的凭据是否存在
        return json_err(StatusCode::NOT_FOUND, "没有这份凭据");
    };
    // 审计只记「谁取走了哪一份」，不记内容。
    let _ = crate::audit::record(
        &state.pool,
        Some(dev.tenant),
        &dev.name,
        "credential.read",
        &format!("{kind} {subject}"),
    )
    .await;
    Json(json!({
        "kind": kind,
        "subject": subject,
        "origin": opened.origin,
        "label": opened.label,
        "payload": opened.payload,
    }))
    .into_response()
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
