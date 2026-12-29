//! 管理员会员运营接口（方案 §8 / §10）：兑换码、赠送批次、首发赠送、待认领流水、
//! 人工关联、退款登记、会员开关，以及订单/兑换码查询。
//!
//! 权限与 [super::app_admin] 相同：每次请求按会话里的 `is_admin` 在服务端校验；
//! 所有动作复用 [crate::membership_ops] 的库函数（事务、幂等、审计都在那边）。

use super::app_api::AppAuth;
use super::*;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::json;

pub(super) fn routes() -> axum::Router<AppState> {
    axum::Router::new()
        .route(
            "/api/app/admin/membership/codes",
            get(list_codes).post(create_codes),
        )
        .route(
            "/api/app/admin/membership/codes/disable",
            post(disable_code),
        )
        .route(
            "/api/app/admin/membership/code-batches",
            get(list_code_batches),
        )
        .route(
            "/api/app/admin/membership/code-batches/{id}",
            get(code_batch_detail),
        )
        .route(
            "/api/app/admin/membership/code-batches/{id}/disable",
            post(disable_code_batch),
        )
        .route("/api/app/admin/membership/grants", post(grant_batch))
        // 单个会员权益暂停 / 恢复（方案 §5.1 / §10）：必须填原因，写审计与站内通知
        .route(
            "/api/app/admin/membership/suspend",
            post(suspend_membership),
        )
        .route(
            "/api/app/admin/membership/shadow-diffs",
            get(list_shadow_diffs),
        )
        .route("/api/app/admin/membership/launch-gift", post(launch_gift))
        .route(
            "/api/app/admin/membership/trial",
            get(trial_report).post(set_trial),
        )
        .route("/api/app/admin/membership/settings", post(set_membership))
        .route(
            "/api/app/admin/membership/usage-timezone",
            post(set_usage_timezone),
        )
        .route("/api/app/admin/billing/orders", get(list_orders))
        .route("/api/app/admin/billing/unmatched", get(list_unmatched))
        .route(
            "/api/app/admin/billing/unmatched/{id}/link",
            post(link_unmatched),
        )
        .route(
            "/api/app/admin/billing/unmatched/{id}/ignore",
            post(ignore_unmatched),
        )
        .route(
            "/api/app/admin/billing/unmatched/{id}/reopen",
            post(reopen_unmatched),
        )
        .route(
            "/api/app/admin/billing/orders/{no}/refund",
            post(record_refund),
        )
        // 误付认领管理（P1）：查看认领/补差明细、关闭部分付款单、人工补齐、一键撤销认领
        .route(
            "/api/app/admin/billing/orders/{no}/payments",
            get(order_payments),
        )
        .route(
            "/api/app/admin/billing/orders/{no}/close-partial",
            post(close_partial),
        )
        .route(
            "/api/app/admin/billing/orders/{no}/settle-partial",
            post(settle_partial),
        )
        .route(
            "/api/app/admin/billing/orders/{no}/revoke-claim",
            post(revoke_claim),
        )
        .route("/api/app/admin/billing/daily-close", get(list_daily_close))
        // 退款任务、运营任务队列与观测指标（P3-5 / P3-6）
        .route("/api/app/admin/billing/refunds", get(list_refunds))
        .route(
            "/api/app/admin/billing/refunds/{refund_no}/complete",
            post(complete_refund),
        )
        .route("/api/app/admin/billing/tasks", get(list_tasks))
        .route("/api/app/admin/billing/tasks/{id}/done", post(done_task))
        .route("/api/app/admin/billing/metrics", get(billing_metrics))
        .route("/api/app/admin/billing/appeals", get(list_appeals))
        .route(
            "/api/app/admin/billing/appeals/{id}/approve",
            post(approve_appeal),
        )
        .route(
            "/api/app/admin/billing/appeals/{id}/reject",
            post(reject_appeal),
        )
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

fn bad_request(message: impl Into<String>) -> Response {
    json_error(StatusCode::BAD_REQUEST, &message.into())
}

#[derive(Deserialize)]
struct LimitQuery {
    #[serde(default)]
    limit: Option<i64>,
    #[serde(default)]
    q: Option<String>,
}

async fn list_orders(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Query(q): Query<LimitQuery>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::membership_report::recent_orders(
        &state.pool,
        q.q.as_deref().unwrap_or(""),
        q.limit.unwrap_or(100),
    )
    .await
    {
        Ok(rows) => axum::Json(json!({"orders": rows})).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取订单失败"),
    }
}

async fn list_daily_close(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::billing_daily_close::recent(&state.pool, 30).await {
        Ok(rows) => axum::Json(json!({"closes": rows})).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取日终对账记录失败"),
    }
}

async fn list_unmatched(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Query(q): Query<LimitQuery>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::membership_report::unmatched_list(&state.pool, q.limit.unwrap_or(100)).await {
        Ok(rows) => axum::Json(json!({"unmatched": rows})).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取待认领流水失败"),
    }
}

async fn list_codes(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Query(q): Query<LimitQuery>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::membership_report::codes_list(&state.pool, q.limit.unwrap_or(200)).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取兑换码失败"),
    }
}

#[derive(Deserialize)]
struct CreateCodesRequest {
    tier: String,
    #[serde(default)]
    months: i64,
    #[serde(default)]
    days: i64,
    #[serde(default = "default_count")]
    count: u32,
    /// 兑换截止时间（Unix 秒；0 = 长期有效）
    #[serde(default)]
    expires_at: i64,
    #[serde(default)]
    note: String,
    /// 指定用户邮箱（空 = 不限制）
    #[serde(default)]
    allowed_email: String,
    /// 每人最多兑换次数（默认 1）
    #[serde(default)]
    per_user_limit: Option<i64>,
    /// 每人经兑换码累计天数上限（默认 365，可调小）
    #[serde(default)]
    user_days_cap: Option<i64>,
}

fn default_count() -> u32 {
    1
}

/// 生成兑换码与批次：原码只在本次响应里返回一次；批次可按指定用户/次数/累计天数限制。
async fn create_codes(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<CreateCodesRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let Some(tier) = crate::membership::Tier::from_plan(req.tier.trim()) else {
        return bad_request("套餐不存在");
    };
    if req.months <= 0 && req.days <= 0 {
        return bad_request("必须指定时长（月数或天数）");
    }
    if req.months < 0 || req.days < 0 {
        return bad_request("时长不能为负");
    }
    if req.count == 0 || req.count > 500 {
        return bad_request("生成数量需在 1–500 之间");
    }
    let spec = crate::membership_ops::CodeBatch {
        operator: &auth.email,
        tier,
        months: req.months,
        days: req.days,
        count: req.count,
        expires_at: req.expires_at,
        note: req.note.trim(),
    };
    let opts = crate::membership_ops::CodeBatchOptions {
        allowed_email: req.allowed_email.trim(),
        per_user_limit: req.per_user_limit.unwrap_or(0),
        user_days_cap: req.user_days_cap.unwrap_or(365),
    };
    match crate::membership_ops::create_code_batch_with(&state.pool, spec, opts).await {
        Ok(created) => {
            let batch = crate::membership_report::code_batch_detail(&state.pool, created.batch_id)
                .await
                .ok()
                .flatten()
                .map(|v| v["batch"].clone());
            axum::Json(json!({
                "codes": created.codes,
                "count": created.codes.len(),
                "batch_id": created.batch_id,
                "batch_key": created.batch_key,
                "allowed_tenant_id": created.allowed_tenant_id,
                "batch": batch,
            }))
            .into_response()
        }
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct BatchLimitQuery {
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_code_batches(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Query(q): Query<BatchLimitQuery>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::membership_report::code_batches_list(&state.pool, q.limit.unwrap_or(50)).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取兑换码批次失败"),
    }
}

async fn code_batch_detail(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::membership_report::code_batch_detail(&state.pool, id).await {
        Ok(Some(v)) => axum::Json(v).into_response(),
        Ok(None) => bad_request("兑换码批次不存在"),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取批次详情失败"),
    }
}

#[derive(Deserialize)]
struct ShadowQuery {
    #[serde(default)]
    days: Option<i64>,
}

/// 权益计算观察模式只读汇总（方案 §11 第一阶段）：开关关闭期间记录的新旧额度差异。
async fn list_shadow_diffs(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Query(q): Query<ShadowQuery>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let now = chrono::Utc::now().timestamp();
    match crate::membership_shadow::admin_summary(&state.pool, q.days.unwrap_or(14), now).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取观察模式差异失败"),
    }
}

#[derive(Deserialize)]
struct DisableBatchRequest {
    #[serde(default)]
    note: String,
}

async fn disable_code_batch(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    axum::Json(req): axum::Json<DisableBatchRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::membership_ops::disable_code_batch(&state.pool, &auth.email, id, &req.note).await {
        Ok(n) => axum::Json(json!({"ok": true, "disabled": n})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct DisableCodeRequest {
    /// 摘要前缀（列表里的 `id`，12 位）
    id: String,
}

async fn disable_code(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<DisableCodeRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let prefix = req.id.trim();
    if prefix.len() < 8 || prefix.len() > 64 || !prefix.chars().all(|c| c.is_ascii_hexdigit()) {
        return bad_request("兑换码标识无效");
    }
    match crate::membership_ops::disable_code(&state.pool, &auth.email, prefix).await {
        Ok(n) => axum::Json(json!({"ok": true, "disabled": n})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct SuspendMembershipRequest {
    tenant_id: i64,
    /// true = 暂停会员权益，false = 恢复
    suspended: bool,
    note: String,
}

/// 管理员暂停 / 恢复单个会员权益：普通用户暂停后回落 Free，
/// 超限任务暂停并释放排队预留；恢复后按原到期时间继续生效。重复操作幂等。
async fn suspend_membership(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<SuspendMembershipRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let now = chrono::Utc::now().timestamp();
    match crate::membership_suspend::set_suspended(
        &state.pool,
        &auth.email,
        req.tenant_id,
        req.suspended,
        &req.note,
        now,
    )
    .await
    {
        Ok(out) => axum::Json(json!({
            "ok": true,
            "suspended": out.suspended,
            "changed": out.changed,
            "paused_tasks": out.paused_tasks,
            "resumed_tasks": out.resumed_tasks,
            "tier": out.tier,
            "ends_at": out.ends_at,
        }))
        .into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct GrantRequest {
    batch_key: String,
    tier: String,
    #[serde(default)]
    months: i64,
    #[serde(default)]
    days: i64,
    tenant_ids: Vec<i64>,
    reason: String,
}

/// 批量赠送/补偿（方案 §3.12）：按 `(batch_key, tenant_id)` 幂等，重跑不重复加时长。
async fn grant_batch(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<GrantRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let key = req.batch_key.trim();
    if key.is_empty() || key.len() > 80 {
        return bad_request("批次标识需在 1–80 个字符");
    }
    let Some(tier) = crate::membership::Tier::from_plan(req.tier.trim()) else {
        return bad_request("套餐不存在");
    };
    if !matches!(
        tier,
        crate::membership::Tier::Starter
            | crate::membership::Tier::Plus
            | crate::membership::Tier::Pro
            | crate::membership::Tier::Max
    ) {
        return bad_request("批量赠送只支持付费档");
    }
    if req.months <= 0 && req.days <= 0 {
        return bad_request("必须指定时长（月数或天数）");
    }
    if req.months < 0 || req.days < 0 {
        return bad_request("时长不能为负");
    }
    if req.reason.trim().is_empty() {
        return bad_request("赠送/补偿必须填写原因");
    }
    if req.tenant_ids.is_empty() || req.tenant_ids.len() > 2000 {
        return bad_request("请选择 1–2000 个租户");
    }
    let reason: String = req.reason.trim().chars().take(200).collect();
    match crate::membership_ops::grant_batch(
        &state.pool,
        crate::membership_ops::GrantBatch {
            operator: &auth.email,
            batch_key: key,
            tier,
            months: req.months,
            days: req.days,
            tenant_ids: &req.tenant_ids,
            reason: &reason,
        },
    )
    .await
    {
        Ok((ok, skipped)) => {
            axum::Json(json!({"ok": true, "granted": ok, "skipped": skipped})).into_response()
        }
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct LaunchGiftRequest {
    #[serde(default)]
    dry_run: bool,
}

/// 老用户首发赠送（1 个月 Plus）：默认先预览名单，`dry_run=false` 才真正发放；
/// 按批次幂等，重跑只跳过不重复发。
async fn launch_gift(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<LaunchGiftRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::membership_gifts::run_launch_gift(
        &state.pool,
        &auth.email,
        chrono::Utc::now().timestamp(),
        req.dry_run,
    )
    .await
    {
        Ok(result) => axum::Json(result).into_response(),
        Err(e) => {
            tracing::error!("首发赠送执行失败: {e:#}");
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "首发赠送执行失败")
        }
    }
}

#[derive(Deserialize)]
struct MembershipSettingRequest {
    enabled: bool,
}

async fn trial_report(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::trial::report(&state.pool, chrono::Utc::now().timestamp()).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(_) => bad_request("无法读取体验统计"),
    }
}
async fn set_trial(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(p): axum::Json<crate::trial::Policy>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    if let Err(e) =
        crate::trial::configure(&state.pool, &auth.email, p, chrono::Utc::now().timestamp()).await
    {
        return bad_request(e.to_string());
    }
    trial_report(State(state), AppAuth(auth)).await
}
async fn set_membership(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<MembershipSettingRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::admin::set_membership_enabled(&state, &auth.email, req.enabled).await {
        Ok(()) => {
            axum::Json(json!({"ok": true, "membership_enabled": req.enabled})).into_response()
        }
        Err(e) => super::app_admin::op_error(e),
    }
}

#[derive(Deserialize)]
struct UsageTimezoneRequest {
    timezone: String,
}

async fn set_usage_timezone(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<UsageTimezoneRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::admin::set_usage_timezone(&state, &auth.email, &req.timezone).await {
        Ok(tz) => axum::Json(json!({"ok": true, "timezone": tz})).into_response(),
        Err(e) => super::app_admin::op_error(e),
    }
}

#[derive(Deserialize)]
struct LinkRequest {
    order_no: String,
    note: String,
}

async fn link_unmatched(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    axum::Json(req): axum::Json<LinkRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let order_no = req.order_no.trim();
    if order_no.is_empty() {
        return bad_request("请填写关联的订单号");
    }
    match crate::membership_ops::link_unmatched(&state.pool, &auth.email, id, order_no, &req.note)
        .await
    {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct NoteRequest {
    note: String,
}

async fn ignore_unmatched(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    axum::Json(req): axum::Json<NoteRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::membership_ops::ignore_unmatched(&state.pool, &auth.email, id, &req.note).await {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct RefundRequest {
    amount_cents: i64,
    #[serde(default)]
    channel_refund_no: String,
    note: String,
}

#[derive(Deserialize)]
struct ReopenRequest {
    email: String,
    tier: String,
    months: i64,
    note: String,
}

async fn reopen_unmatched(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    axum::Json(req): axum::Json<ReopenRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let email = req.email.trim().to_lowercase();
    if email.is_empty() {
        return bad_request("请填写要补开的用户邮箱");
    }
    let Some(tier) = crate::membership::Tier::from_plan(req.tier.trim()) else {
        return bad_request("套餐不存在");
    };
    let tenant: Option<i64> = sqlx::query_scalar("SELECT id FROM tenants WHERE email = ?")
        .bind(&email)
        .fetch_optional(&state.pool)
        .await
        .unwrap_or(None);
    let Some(tenant) = tenant else {
        return bad_request("没有这个邮箱的账号");
    };
    match crate::membership_ops::reopen_unmatched_order(
        &state.pool,
        &auth.email,
        id,
        tenant,
        tier,
        req.months,
        &req.note,
    )
    .await
    {
        Ok(order_no) => axum::Json(json!({
            "ok": true,
            "order_no": order_no,
            "tier": tier.as_str(),
            "months": req.months,
        }))
        .into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

async fn record_refund(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(order_no): Path<String>,
    axum::Json(req): axum::Json<RefundRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::membership_ops::record_refund(
        &state.pool,
        &auth.email,
        &order_no,
        req.amount_cents,
        req.channel_refund_no.trim(),
        req.note.trim(),
    )
    .await
    {
        Ok(refund_no) => axum::Json(json!({"ok": true, "refund_no": refund_no})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

async fn order_payments(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(order_no): Path<String>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::billing_claims::order_payments(&state.pool, &order_no).await {
        Ok(rows) => axum::Json(json!({"payments": rows})).into_response(),
        Err(e) => json_error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

async fn close_partial(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(order_no): Path<String>,
    axum::Json(req): axum::Json<NoteRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let now = chrono::Utc::now().timestamp();
    match crate::billing_ops::close_partial_order(
        &state.pool,
        &auth.email,
        &order_no,
        req.note.trim(),
        now,
    )
    .await
    {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct SettlePartialRequest {
    #[serde(default)]
    trade_no: String,
    #[serde(default)]
    note: String,
}

async fn settle_partial(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(order_no): Path<String>,
    axum::Json(req): axum::Json<SettlePartialRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let now = chrono::Utc::now().timestamp();
    match crate::billing_ops::settle_partial_manual(
        &state.pool,
        &auth.email,
        &order_no,
        req.trade_no.trim(),
        req.note.trim(),
        now,
    )
    .await
    {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

async fn revoke_claim(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(order_no): Path<String>,
    axum::Json(req): axum::Json<NoteRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let now = chrono::Utc::now().timestamp();
    match crate::billing_ops::revoke_claim_order(
        &state.pool,
        &auth.email,
        &order_no,
        req.note.trim(),
        now,
    )
    .await
    {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct RefundListQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_refunds(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Query(q): Query<RefundListQuery>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::billing_ops::list_refunds(
        &state.pool,
        q.status.as_deref().unwrap_or(""),
        q.limit.unwrap_or(100),
    )
    .await
    {
        Ok(rows) => axum::Json(json!({"refunds": rows})).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取退款任务失败"),
    }
}

#[derive(Deserialize)]
struct CompleteRefundRequest {
    #[serde(default)]
    channel_refund_no: String,
    #[serde(default)]
    note: String,
}

async fn complete_refund(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(refund_no): Path<String>,
    axum::Json(req): axum::Json<CompleteRefundRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let now = chrono::Utc::now().timestamp();
    match crate::billing_ops::complete_refund_task(
        &state.pool,
        &auth.email,
        &refund_no,
        req.channel_refund_no.trim(),
        req.note.trim(),
        now,
    )
    .await
    {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct TaskListQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_tasks(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Query(q): Query<TaskListQuery>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::billing_ops::list_tasks(
        &state.pool,
        q.status.as_deref().unwrap_or(""),
        q.limit.unwrap_or(100),
    )
    .await
    {
        Ok(rows) => axum::Json(json!({"tasks": rows})).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取运营任务失败"),
    }
}

async fn done_task(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    axum::Json(req): axum::Json<NoteRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let now = chrono::Utc::now().timestamp();
    match crate::billing_ops::complete_task(&state.pool, &auth.email, id, req.note.trim(), now)
        .await
    {
        Ok(()) => axum::Json(json!({"ok": true})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

async fn billing_metrics(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let now = chrono::Utc::now().timestamp();
    match crate::billing_ops::metrics(&state.pool, now).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取支付指标失败"),
    }
}

#[derive(Deserialize)]
struct AppealListQuery {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    limit: Option<i64>,
}

async fn list_appeals(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Query(q): Query<AppealListQuery>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    match crate::billing_appeals::admin_list(
        &state.pool,
        q.status.as_deref().unwrap_or(""),
        q.limit.unwrap_or(100),
    )
    .await
    {
        Ok(rows) => axum::Json(json!({"appeals": rows})).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取申诉列表失败"),
    }
}

#[derive(Deserialize)]
struct ApproveAppealRequest {
    #[serde(default)]
    order_no: String,
    #[serde(default)]
    amount_cents: i64,
    #[serde(default)]
    channel_refund_no: String,
    /// 管理员核对到的支付宝交易号（付款申诉直接补结算时必填；空则回退申诉里用户填写的交易号）
    #[serde(default)]
    trade_no: String,
    note: String,
}

async fn approve_appeal(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    axum::Json(req): axum::Json<ApproveAppealRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let now = chrono::Utc::now().timestamp();
    match crate::billing_appeals::resolve_approve(
        &state.pool,
        &auth.email,
        id,
        req.order_no.trim(),
        req.amount_cents,
        req.channel_refund_no.trim(),
        req.trade_no.trim(),
        req.note.trim(),
        now,
    )
    .await
    {
        Ok(a) => axum::Json(json!({"ok": true, "appeal": a})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}

#[derive(Deserialize)]
struct RejectAppealRequest {
    note: String,
}

async fn reject_appeal(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
    axum::Json(req): axum::Json<RejectAppealRequest>,
) -> Response {
    if let Err(r) = require_admin(&auth) {
        return r;
    }
    let now = chrono::Utc::now().timestamp();
    match crate::billing_appeals::resolve_reject(&state.pool, &auth.email, id, req.note.trim(), now)
        .await
    {
        Ok(a) => axum::Json(json!({"ok": true, "appeal": a})).into_response(),
        Err(e) => bad_request(e.to_string()),
    }
}
