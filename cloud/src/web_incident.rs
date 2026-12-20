//! 系统故障事件与补偿管理接口（方案 §3.12 / §8）。
//!
//! 管理员侧（均按会话 `is_admin` 校验）：
//! - `GET  /api/app/admin/service-incidents`                             事件与批次概览
//! - `POST /api/app/admin/service-incidents`                             创建故障事件
//! - `POST /api/app/admin/service-incidents/{id}/update`                 更新/恢复/关闭事件
//! - `POST /api/app/admin/service-incidents/candidates`                  受影响用户候选名单预览（不落库）
//! - `POST /api/app/admin/service-incidents/batches`                     创建补偿批次（不发放）
//! - `GET  /api/app/admin/service-incidents/batches/{id}`                批次明细（名单、失败原因、通知/未读）
//! - `POST /api/app/admin/service-incidents/batches/{id}/run`            发放批次（大范围/高金额需 confirm）
//! - `POST /api/app/admin/service-incidents/batches/{id}/retry`          只重试失败项
//! - `GET  /api/app/admin/service-incidents/batches/{id}/export`         导出结果（默认 CSV 文本；`?format=json` 返回结构化名单）
//! - `POST /api/app/admin/service-incidents/compensate`                  单用户手工补偿（必须原因 + 事件或工单）
//!
//! 用户侧：
//! - `GET  /api/app/compensations`                                       我收到的补偿记录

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
        .route(
            "/api/app/admin/service-incidents",
            get(overview).post(create),
        )
        .route("/api/app/admin/service-incidents/{id}/update", post(update))
        .route(
            "/api/app/admin/service-incidents/candidates",
            post(candidates),
        )
        .route(
            "/api/app/admin/service-incidents/batches",
            post(create_batch),
        )
        .route(
            "/api/app/admin/service-incidents/batches/{id}",
            get(batch_detail),
        )
        .route(
            "/api/app/admin/service-incidents/batches/{id}/run",
            post(run_batch),
        )
        .route(
            "/api/app/admin/service-incidents/batches/{id}/retry",
            post(retry_batch),
        )
        .route(
            "/api/app/admin/service-incidents/batches/{id}/export",
            get(export_batch),
        )
        .route(
            "/api/app/admin/service-incidents/compensate",
            post(compensate),
        )
        .route("/api/app/compensations", get(my_compensations))
}

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({"error": message}))).into_response()
}

fn forbid_non_admin(is_admin: bool) -> Option<Response> {
    if is_admin {
        None
    } else {
        Some(json_error(StatusCode::FORBIDDEN, "需要管理员权限"))
    }
}

fn bad_request(message: impl Into<String>) -> Response {
    json_error(StatusCode::BAD_REQUEST, &message.into())
}

#[derive(Deserialize)]
struct LimitQuery {
    #[serde(default)]
    limit: Option<i64>,
}

async fn overview(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Query(q): Query<LimitQuery>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    match crate::service_incidents::overview(&state.pool, q.limit.unwrap_or(100)).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct CreateRequest {
    title: String,
    #[serde(default)]
    scope: String,
    started_at: i64,
    #[serde(default)]
    ended_at: i64,
    #[serde(default)]
    root_cause: String,
    #[serde(default)]
    recovery_note: String,
    #[serde(default)]
    owner: String,
    #[serde(default)]
    public_note: String,
    #[serde(default)]
    internal_note: String,
}

async fn create(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<CreateRequest>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    let now = Utc::now().timestamp();
    match crate::service_incidents::create_incident(
        &state.pool,
        &auth.email,
        &req.title,
        &req.scope,
        req.started_at,
        req.ended_at,
        &req.root_cause,
        &req.recovery_note,
        &req.owner,
        &req.public_note,
        &req.internal_note,
        now,
    )
    .await
    {
        Ok(id) => axum::Json(json!({"ok": true, "id": id})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct UpdateRequest {
    #[serde(default)]
    ended_at: Option<i64>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    root_cause: Option<String>,
    #[serde(default)]
    recovery_note: Option<String>,
    #[serde(default)]
    owner: Option<String>,
    #[serde(default)]
    public_note: Option<String>,
    #[serde(default)]
    internal_note: Option<String>,
    #[serde(default)]
    close: bool,
}

async fn update(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    axum::Json(req): axum::Json<UpdateRequest>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    let now = Utc::now().timestamp();
    if req.close {
        return match crate::service_incidents::close_incident(&state.pool, &auth.email, id, now)
            .await
        {
            Ok(v) => axum::Json(v).into_response(),
            Err(e) => bad_request(e.to_string()),
        };
    }
    match crate::service_incidents::update_incident(
        &state.pool,
        &auth.email,
        id,
        req.ended_at,
        req.status.as_deref(),
        req.root_cause.as_deref(),
        req.recovery_note.as_deref(),
        req.owner.as_deref(),
        req.public_note.as_deref(),
        req.internal_note.as_deref(),
        now,
    )
    .await
    {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct CandidatesRequest {
    started_at: i64,
    #[serde(default)]
    ended_at: i64,
    #[serde(default)]
    include: Vec<String>,
    #[serde(default)]
    tenant_ids: Vec<i64>,
}

async fn candidates(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<CandidatesRequest>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    let now = Utc::now().timestamp();
    match crate::service_incidents::preview_candidates(
        &state.pool,
        req.started_at,
        req.ended_at,
        &req.include,
        &req.tenant_ids,
        now,
    )
    .await
    {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct BatchRequest {
    incident_id: i64,
    tier: String,
    #[serde(default)]
    days: i64,
    #[serde(default)]
    months: i64,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    public_note: String,
    reason: String,
    tenant_ids: Vec<i64>,
    #[serde(default)]
    policy_version: String,
}

async fn create_batch(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<BatchRequest>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    let now = Utc::now().timestamp();
    match crate::service_incidents::create_batch(
        &state.pool,
        &auth.email,
        req.incident_id,
        &req.tier,
        req.days,
        req.months,
        &req.scope,
        &req.public_note,
        &req.reason,
        &req.tenant_ids,
        &req.policy_version,
        now,
    )
    .await
    {
        Ok(batch) => axum::Json(json!({"ok": true, "batch": batch})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

async fn batch_detail(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    match crate::service_incidents::batch_detail(&state.pool, id).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct RunRequest {
    #[serde(default)]
    confirm: bool,
}

async fn run_batch(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    body: Option<axum::Json<RunRequest>>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    let confirm = body.map(|axum::Json(b)| b.confirm).unwrap_or(false);
    let now = Utc::now().timestamp();
    match crate::service_incidents::run_batch(&state.pool, &auth.email, id, confirm, now).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

async fn retry_batch(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    let now = Utc::now().timestamp();
    match crate::service_incidents::retry_batch(&state.pool, &auth.email, id, now).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct ExportQuery {
    #[serde(default)]
    format: Option<String>,
}

async fn export_batch(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    Query(q): Query<ExportQuery>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    match crate::service_incidents::export_batch_csv(&state.pool, id).await {
        Ok(csv) => {
            let format = q.format.as_deref().unwrap_or("csv");
            match format {
                "csv" => {
                    let lines = csv.lines().count().saturating_sub(1);
                    axum::Json(json!({
                        "ok": true,
                        "batch_id": id,
                        "format": "csv",
                        "rows": lines,
                        "csv": csv
                    }))
                    .into_response()
                }
                "json" => match crate::service_incidents::batch_detail(&state.pool, id).await {
                    Ok(detail) => {
                        let recipients = detail["recipients"].clone();
                        let rows = recipients.as_array().map(|a| a.len()).unwrap_or(0);
                        axum::Json(json!({
                            "ok": true,
                            "batch_id": id,
                            "format": "json",
                            "rows": rows,
                            "recipients": recipients
                        }))
                        .into_response()
                    }
                    Err(e) => bad_request(e.to_string()),
                },
                other => bad_request(format!("不支持的导出格式：{other}（仅支持 csv 或 json）")),
            }
        }
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct CompensateRequest {
    tenant_id: i64,
    tier: String,
    #[serde(default)]
    days: i64,
    #[serde(default)]
    months: i64,
    reason: String,
    #[serde(default)]
    incident_id: Option<i64>,
    #[serde(default)]
    ticket: String,
    #[serde(default)]
    public_note: String,
}

async fn compensate(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<CompensateRequest>,
) -> Response {
    if let Some(r) = forbid_non_admin(auth.is_admin) {
        return r;
    }
    let now = Utc::now().timestamp();
    match crate::service_incidents::manual_compensate(
        &state.pool,
        &auth.email,
        req.tenant_id,
        &req.tier,
        req.days,
        req.months,
        &req.reason,
        req.incident_id,
        &req.ticket,
        &req.public_note,
        now,
    )
    .await
    {
        Ok(v) => axum::Json(v).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

async fn my_compensations(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    let now = Utc::now().timestamp();
    match crate::service_incidents::my_compensations(&state.pool, auth.tenant, 50).await {
        Ok(mut v) => {
            v["now"] = json!(now);
            axum::Json(v).into_response()
        }
        Err(e) => bad_request(e.to_string()),
    }
}
