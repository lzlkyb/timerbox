//! 老用户推荐奖励接口（方案 §3.11 / §8 / §10）。
//!
//! 用户侧：
//! - `GET  /api/app/referrals`             推荐码/链接、进度统计、规则与关系记录
//! - `POST /api/app/referrals/code`        生成（或读取）自己的推荐码
//! - `POST /api/app/referrals/appeal`      被限制参与时提交申诉（管理员复核）
//!
//! 管理员侧（均 `require_admin`）：
//! - `GET  /api/app/admin/referrals`               推荐运营视图（统计、规则、关系、风控名单）
//! - `POST /api/app/admin/referrals/rule`          调整每月上限与奖励天数（只影响之后新关系）
//! - `POST /api/app/admin/referrals/{id}/revoke`   撤销某条关系的奖励并限制邀请人参与
//! - `POST /api/app/admin/referrals/flag`          限制/解除某账号参与推荐活动

use crate::state::AppState;
use crate::web::app_api::AppAuth;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::Utc;
use serde::Deserialize;
use serde_json::json;

pub(super) fn routes() -> axum::Router<AppState> {
    axum::Router::new()
        .route("/api/app/referrals", get(my_referrals))
        .route("/api/app/referrals/code", post(ensure_code))
        .route("/api/app/referrals/appeal", post(appeal))
        .route("/api/app/admin/referrals", get(admin_overview))
        .route("/api/app/admin/referrals/rule", post(admin_rule))
        .route("/api/app/admin/referrals/{id}/revoke", post(admin_revoke))
        .route("/api/app/admin/referrals/flag", post(admin_flag))
        .route("/api/app/admin/referrals/unflag", post(admin_unflag))
}

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({"error": message}))).into_response()
}

fn bad_request(message: impl Into<String>) -> Response {
    json_error(StatusCode::BAD_REQUEST, &message.into())
}

fn forbid_non_admin(is_admin: bool) -> Option<Response> {
    if is_admin {
        None
    } else {
        Some(json_error(StatusCode::FORBIDDEN, "需要管理员权限"))
    }
}

pub(crate) async fn my_referrals(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
) -> Response {
    let now = Utc::now().timestamp();
    match crate::membership_referral::summary(
        &state.pool,
        auth.tenant,
        &state.config.public_url,
        now,
    )
    .await
    {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

pub(crate) async fn ensure_code(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    let now = Utc::now().timestamp();
    match crate::membership_referral::ensure_code(&state.pool, auth.tenant, now).await {
        Ok(code) => match crate::membership_referral::summary(
            &state.pool,
            auth.tenant,
            &state.config.public_url,
            now,
        )
        .await
        {
            Ok(mut v) => {
                v["ok"] = json!(true);
                v["code"] = json!(code);
                axum::Json(v).into_response()
            }
            Err(e) => bad_request(e.to_string()),
        },
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct AppealRequest {
    #[serde(default)]
    note: String,
}

async fn appeal(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<AppealRequest>,
) -> Response {
    let now = Utc::now().timestamp();
    match crate::membership_referral::submit_appeal(
        &state.pool,
        auth.tenant,
        &auth.email,
        &req.note,
        now,
    )
    .await
    {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct LimitQuery {
    #[serde(default)]
    limit: Option<i64>,
}

async fn admin_overview(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Query(q): Query<LimitQuery>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    match crate::membership_referral::admin_overview(&state.pool, q.limit.unwrap_or(200)).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct RuleRequest {
    monthly_limit: i64,
    reward_days: i64,
}

async fn admin_rule(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<RuleRequest>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    match crate::membership_referral::admin_set_rule(
        &state.pool,
        &auth.email,
        req.monthly_limit,
        req.reward_days,
    )
    .await
    {
        Ok(rule) => axum::Json(json!({
            "ok": true,
            "rule": {
                "version": rule.version,
                "tier": rule.tier.as_str(),
                "days": rule.days,
                "monthly_limit": rule.monthly_limit,
            }
        }))
        .into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct NoteRequest {
    note: String,
}

async fn admin_revoke(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    axum::Json(req): axum::Json<NoteRequest>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    let now = Utc::now().timestamp();
    match crate::membership_referral::admin_revoke(&state.pool, &auth.email, id, &req.note, now)
        .await
    {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct FlagRequest {
    tenant_id: i64,
    reason: String,
}

async fn admin_flag(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<FlagRequest>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    let now = Utc::now().timestamp();
    match crate::membership_referral::admin_flag(
        &state.pool,
        &auth.email,
        req.tenant_id,
        true,
        &req.reason,
        now,
    )
    .await
    {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

async fn admin_unflag(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<FlagRequest>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    let now = Utc::now().timestamp();
    match crate::membership_referral::admin_flag(
        &state.pool,
        &auth.email,
        req.tenant_id,
        false,
        &req.reason,
        now,
    )
    .await
    {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}
