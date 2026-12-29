//! 桌面 App 的会员与订单接口（方案 §8）。
//!
//! 路由：
//! - `GET  /api/app/membership/plans`   可见套餐列表
//! - `GET  /api/app/membership`         当前租户的会员状态与额度/用量
//! - `POST /api/app/billing/orders`     创建订单（幂等键）
//! - `GET  /api/app/billing/orders`     我的订单列表
//! - `GET  /api/app/billing/orders/{no}` 单笔订单（客户端 2–3 秒轮询）
//! - `POST /api/app/billing/orders/{no}/cancel` 关闭自己的待支付订单
//!
//! 金额一律由服务端算，客户端只提交套餐编码、周期和幂等键。

use crate::state::AppState;
use crate::web::app_api::AppAuth;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::OnceLock;

use crate::billing::{self, ORDER_COLUMNS, Order};
use crate::membership::{self, Tier};

pub(super) fn routes() -> axum::Router<AppState> {
    axum::Router::new()
        .route("/api/app/membership/plans", get(plans))
        .route("/api/app/membership", get(status))
        .route(
            "/api/app/billing/orders",
            get(list_orders).post(create_order),
        )
        .route("/api/app/billing/orders/{no}", get(get_order))
        .route("/api/app/billing/orders/{no}/cancel", post(cancel_order))
        // 误付认领与补差自动开通（P1）：扫描可认领流水 → 认领 → 刷新补差报价
        .route("/api/app/billing/orders/{no}/claim/scan", post(claim_scan))
        .route("/api/app/billing/orders/{no}/claim", post(claim_payment))
        .route(
            "/api/app/billing/orders/{no}/duplicate",
            post(claim_duplicate),
        )
        .route("/api/app/billing/orders/{no}/topup", post(refresh_topup))
        // 会员兑换码（方案 §8）：预览不占用代码，确认在事务内消费
        .route("/api/app/membership/redeem/preview", post(redeem_preview))
        .route("/api/app/membership/redeem", post(redeem))
        // 会员到期降级（方案 §5.3）：查看受影响任务与选择保留项
        .route("/api/app/membership/downgrade", get(downgrade_state))
        .route("/api/app/membership/keep", post(set_keep))
        // 用户申诉与退款申请（方案 §6.3 / §6.5）
        .route(
            "/api/app/billing/appeals",
            get(list_appeals).post(create_appeal),
        )
        .route(
            "/api/app/billing/refund-eligibility",
            get(refund_eligibility),
        )
        // 会员有效期变化明细（方案 §9.3）
        .route("/api/app/membership/history", get(membership_history))
        // 站内通知（方案 §8）
        .route("/api/app/notices", get(list_notices))
        .route("/api/app/notices/read-all", post(read_all_notices))
        .route("/api/app/notices/{id}/read", post(read_notice))
}

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({"error": message}))).into_response()
}

/// 支付宝查询配置：进程内只解析一次（环境变量没配就是 None，查账任务静默跳过）。
fn alipay_cfg() -> Option<&'static billing::AlipayConfig> {
    static CFG: OnceLock<Option<billing::AlipayConfig>> = OnceLock::new();
    CFG.get_or_init(|| match billing::AlipayConfig::from_env() {
        Ok(Some(cfg)) => match cfg.validate() {
            Ok(()) => Some(cfg),
            Err(e) => {
                tracing::error!("支付宝查账配置无效，会员支付将不可用: {e:#}");
                None
            }
        },
        Ok(None) => None,
        Err(e) => {
            tracing::error!("读取支付宝查账配置失败: {e:#}");
            None
        }
    })
    .as_ref()
}

#[derive(sqlx::FromRow)]
struct PlanRow {
    tier: String,
    display_name: String,
    subtitle: String,
    monthly_price: i64,
    max_tasks: i64,
    max_accounts: i64,
    max_devices: i64,
    daily_runs: i64,
    log_retention_days: i64,
    sort_order: i64,
}

pub(crate) async fn plans(State(state): State<AppState>, AppAuth(_auth): AppAuth) -> Response {
    let rows: Vec<PlanRow> = match sqlx::query_as(
        "SELECT tier, display_name, subtitle, monthly_price, max_tasks, max_accounts, \
                max_devices, daily_runs, log_retention_days, sort_order \
         FROM membership_plans WHERE enabled = 1 AND tier IN ('free','starter','plus','pro','max') \
         ORDER BY sort_order",
    )
    .fetch_all(&state.pool)
    .await
    {
        Ok(rows) => rows,
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取套餐失败"),
    };
    let mut out = Vec::new();
    for row in rows {
        let PlanRow {
            tier,
            display_name: name,
            subtitle,
            monthly_price: monthly,
            max_tasks: tasks,
            max_accounts: accounts,
            max_devices: devices,
            daily_runs: runs,
            log_retention_days: retention,
            sort_order: order,
        } = row;
        let t = Tier::from_plan(&tier).unwrap_or(Tier::Free);
        let periods: Vec<Value> = [1_i64, 3, 6, 12]
            .into_iter()
            .filter_map(|m| {
                billing::period_price_cents(t, m).map(|cents| {
                    json!({
                        "months": m,
                        "price_cents": cents,
                        "first_price_cents": if m == 1 { billing::first_purchase_cents(t) } else { None },
                    })
                })
            })
            .collect();
        let closed = t == Tier::Free && crate::trial::enabled(&state.pool).await.unwrap_or(false);
        let feat = if closed {
            crate::trial::free()
        } else {
            t.limits()
        };
        let (tasks, accounts, runs) = if closed {
            (0, 0, 0)
        } else {
            (tasks, accounts, runs)
        };
        out.push(json!({
            "tier": tier,
            "name": name,
            "subtitle": subtitle,
            "monthly_price_cents": monthly,
            "max_tasks": tasks,
            "max_accounts": accounts,
            "max_devices": devices,
            "daily_runs": runs,
            "log_retention_days": retention,
            "webhook": feat.webhook,
            "batch_create": feat.batch_create,
            "ai_daily_limit": feat.ai_daily_limit,
            // 已废弃：人工支持不再承诺，保留字段给旧客户端读（始终 0）
            "support_hours": feat.support_hours,
            "sort_order": order,
            "periods": periods,
        }));
    }
    axum::Json(json!({"plans": out})).into_response()
}

pub(crate) async fn status(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    match status_value(&state, auth.tenant).await {
        Ok(value) => axum::Json(value).into_response(),
        Err(message) => json_error(StatusCode::INTERNAL_SERVER_ERROR, message),
    }
}

/// 会员状态、额度与用量（`GET /api/app/membership` 的响应体）。
/// `/api/app/dashboard` 也内嵌同一个结构（方案 §8 的可选字段），两处口径必须一致。
pub(crate) async fn status_value(
    state: &AppState,
    tenant: crate::models::TenantId,
) -> Result<Value, &'static str> {
    let now = chrono::Utc::now().timestamp();
    let tier = membership::effective_tier(&state.pool, tenant, now)
        .await
        .map_err(|_| "读取会员状态失败")?;
    let enabled = membership::enabled(&state.pool).await.unwrap_or(false);
    let limits = crate::quota::for_tenant(&state.pool, tenant)
        .await
        .map_err(|_| "读取会员额度失败")?;
    let trial = crate::trial::view(&state.pool, Some(tenant), now)
        .await
        .map_err(|_| "读取体验状态失败")?;
    // 期限和来源必须属于实际生效的订阅，不能给管理员永久档附上普通订阅的到期日。
    let sub: Option<(String, i64, i64, String, String)> = sqlx::query_as(
        "SELECT tier, starts_at, ends_at, source, source_ref FROM subscriptions \
         WHERE tenant_id = ? AND tier = ? AND tier IN ('starter','plus','pro','max') \
           AND status = 'active' AND ends_at > ? AND starts_at <= ? \
         ORDER BY ends_at DESC LIMIT 1",
    )
    .bind(tenant.0)
    .bind(tier.as_str())
    .bind(now)
    .bind(now)
    .fetch_optional(&state.pool)
    .await
    .map_err(|_| "读取订阅失败")?;
    // 用量：任务 / 账号 / 设备 / 今日执行
    let tasks: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND executor = 'cloud'")
            .bind(tenant.0)
            .fetch_one(&state.pool)
            .await
            .unwrap_or(0);
    let accounts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credentials WHERE tenant_id = ?")
        .bind(tenant.0)
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);
    let devices: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM devices WHERE tenant_id = ?")
        .bind(tenant.0)
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);
    // 每日执行按租户统一计量时区结算（方案 §4.2），返回下一窗口起点 reset_at
    let win = crate::usage::window(&state.pool, now).await.ok();
    let zone = win
        .as_ref()
        .map(|w| w.timezone.clone())
        .unwrap_or_else(|| crate::usage::DEFAULT_TIMEZONE.to_string());
    let runs_used = crate::quota::cloud_runs_used(&state.pool, tenant, now)
        .await
        .unwrap_or(0);
    let day_end = win.as_ref().map(|w| w.end).unwrap_or(now);
    let expires = sub.as_ref().map(|s| s.2);
    let source = sub.as_ref().map(|s| s.3.clone());
    let source_ref = sub.as_ref().map(|s| s.4.clone());
    let first_used = {
        let mut conn = state.pool.acquire().await.map_err(|_| "读取首购资格失败")?;
        billing::first_purchase_used(&mut conn, tenant)
            .await
            .map_err(|_| "读取首购资格失败")?
    };
    // 累计成果（方案 §9.3）：今日云端完成数、累计成功数、托管任务数、连续正常运行天数
    let achievements = crate::membership_achievements::for_tenant(&state.pool, tenant, now)
        .await
        .ok();
    // 注册赠礼（方案 §3.8）：是否拿到过来自注册批次的赠送，以及对应有效期
    let register_gift =
        crate::membership_gifts::register_gift_value(&state.pool, tenant, now).await;
    // 管理员暂停说明（方案 §5.1 / §10）：只读管理员暂停的订阅，展示原因与剩余有效期
    let suspended_rows: Vec<(String, i64, String)> = sqlx::query_as(
        "SELECT tier, ends_at, suspend_note FROM subscriptions \
         WHERE tenant_id = ? AND status = 'suspended' AND suspended_by_admin = 1 AND ends_at > ? \
             AND tier IN ('starter','plus','pro','max') \
         ORDER BY ends_at DESC",
    )
    .bind(tenant.0)
    .bind(now)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| "读取暂停状态失败")?;
    let suspended = !suspended_rows.is_empty();
    let suspended_until = suspended_rows.first().map(|s| s.1);
    let suspended_note = suspended_rows
        .iter()
        .map(|s| s.2.trim())
        .find(|s| !s.is_empty())
        .map(|s| s.to_string());
    let suspended_tier = suspended_rows
        .iter()
        .filter_map(|s| Tier::from_plan(&s.0))
        .max_by_key(|t| t.rank())
        .map(|t| t.as_str().to_string());
    // 队列区间（方案 §3.13）：当前与待生效段分开展示，页面据此显示「待生效 Plus 区间」
    let period_rows: Vec<(String, i64, i64, String)> = sqlx::query_as(
        "SELECT tier, starts_at, ends_at, source FROM subscriptions \
         WHERE tenant_id = ? AND status = 'active' AND ends_at > ? ORDER BY starts_at ASC, id ASC",
    )
    .bind(tenant.0)
    .bind(now)
    .fetch_all(&state.pool)
    .await
    .map_err(|_| "读取订阅区间失败")?;
    let periods: Vec<Value> = period_rows
        .into_iter()
        .filter_map(|(tier_s, starts_at, ends_at, source)| {
            let t = Tier::from_subscription(&tier_s)?;
            Some(json!({
                "tier": tier_s,
                "tier_name": t.display_name(),
                "starts_at": starts_at,
                "ends_at": ends_at,
                "source": source,
                "pending": starts_at > now,
            }))
        })
        .collect();
    Ok(json!({
        "tier": tier.as_str(),
        "name": tier.display_name(),
        "subtitle": tier.subtitle(),
        "status": if tier == Tier::Free { "free" } else { "active" },
        "suspended": suspended,
        "suspended_tier": suspended_tier,
        "suspended_until": suspended_until,
        "suspended_note": suspended_note,
        "current_period_end": expires,
        "periods": periods,
        "subscription_tier": sub.as_ref().map(|s| s.0.clone()),
        "subscription_source": source,
        "subscription_source_ref": source_ref,
        "first_purchase_used": first_used,
        "auto_renew": false,
        "membership_enabled": enabled,
        "trial":trial,
        "alipay_qr": state.config.alipay_qr,
        "entitlements": {
            "cloud_tasks": limits.tasks,
            "cloud_accounts": limits.credentials,
            "devices": limits.devices,
            "daily_cloud_runs": limits.cloud_runs,
            "log_retention_days": limits.log_retention_days,
            "webhook": limits.webhook,
            "batch_create": limits.batch_create,
            "ai_daily_limit": limits.ai_daily_limit,
            "support_hours": limits.support_hours,
        },
        "usage": {
            "cloud_tasks": tasks,
            "cloud_accounts": accounts,
            "devices": devices,
            "daily_cloud_runs": {
                "used": runs_used,
                "limit": limits.cloud_runs,
                "timezone": zone,
                "reset_at": day_end,
            }
        },
        "achievements": achievements,
        "register_gift": register_gift,
    }))
}

/// 会员有效期变化明细（`GET /api/app/membership/history`）。
pub(crate) async fn membership_history(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
) -> Response {
    match crate::membership_history::events_for_tenant(&state.pool, auth.tenant, 50).await {
        Ok(v) => axum::Json(v).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取有效期明细失败"),
    }
}

#[derive(Deserialize)]
pub(crate) struct CreateOrderRequest {
    tier: String,
    months: i64,
    #[serde(default)]
    idem_key: String,
}

pub(crate) async fn create_order(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<CreateOrderRequest>,
) -> Response {
    let Some(tier) = Tier::from_plan(req.tier.trim()) else {
        return json_error(StatusCode::BAD_REQUEST, "套餐不存在");
    };
    if !matches!(tier, Tier::Starter | Tier::Plus | Tier::Pro | Tier::Max) {
        return json_error(StatusCode::BAD_REQUEST, "该套餐不支持购买");
    }
    if !matches!(req.months, 1 | 3 | 6 | 12) {
        return json_error(StatusCode::BAD_REQUEST, "不支持的购买周期");
    }
    let idem = if req.idem_key.trim().is_empty() {
        // 未带幂等键：用随机串兜底（客户端应每次点击生成一次）
        crate::auth::random_token(12)
    } else {
        req.idem_key.trim().to_string()
    };
    if idem.len() > 80 {
        return json_error(StatusCode::BAD_REQUEST, "幂等键过长");
    }
    // 下单接口限流（P0-1）：每租户每分钟最多 3 笔新订单；同一幂等键的重放不占配额。
    let now = chrono::Utc::now().timestamp();
    let replay: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_orders WHERE tenant_id = ? AND idem_key = ?",
    )
    .bind(auth.tenant.0)
    .bind(&idem)
    .fetch_one(&state.pool)
    .await
    .unwrap_or(0);
    if replay == 0 && !state.order_limiter.allow(&auth.tenant.0.to_string(), now) {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "下单过于频繁，请稍后再试");
    }
    match billing::create_order(&state.pool, auth.tenant, tier, req.months, &idem, now).await {
        Ok(order) => {
            let _ = crate::audit::record(
                &state.pool,
                Some(auth.tenant),
                &auth.email,
                "billing.order.create",
                &format!(
                    "{} {} 个月 {} 分",
                    order.order_no, order.months, order.pay_cents
                ),
            )
            .await;
            axum::Json(order_json(&order)).into_response()
        }
        Err(e) => {
            let msg = e.to_string();
            crate::audit::record(
                &state.pool,
                Some(auth.tenant),
                &auth.email,
                "billing.order.failed",
                &msg.chars().take(200).collect::<String>(),
            )
            .await
            .ok();
            json_error(StatusCode::BAD_REQUEST, &msg)
        }
    }
}

fn order_json(o: &Order) -> Value {
    let tier = Tier::from_plan(&o.tier).unwrap_or(Tier::Free);
    let now = chrono::Utc::now().timestamp();
    let remaining_cents = match o.status.as_str() {
        "pending" | "expired" | "cancelled" => (o.pay_cents - o.paid_cents).max(0),
        "partial" => (o.pay_cents - o.paid_cents).max(0),
        _ => 0,
    };
    let topup_remaining_seconds = if o.status == "partial" {
        o.topup_expires_at.map(|t| (t - now).max(0)).unwrap_or(0)
    } else {
        0
    };
    let partial_deadline = o
        .partial_deadline
        .unwrap_or(o.created_at + billing::PARTIAL_CLOSE_SECS);
    let partial_remaining_seconds = if o.status == "partial" {
        (partial_deadline - now).max(0)
    } else {
        0
    };
    let claim_base = if o.status == "paid" {
        o.paid_at.unwrap_or(o.expires_at)
    } else {
        o.expires_at
    };
    json!({
        "order_no": o.order_no,
        "tier": o.tier,
        "tier_name": tier.display_name(),
        "tier_subtitle": tier.subtitle(),
        "months": o.months,
        "channel": o.channel,
        "list_price_cents": o.list_price_cents,
        "pay_cents": o.pay_cents,
        "price_kind": o.price_kind,
        "price_version": o.price_version,
        "status": o.status,
        "created_at": o.created_at,
        "expires_at": o.expires_at,
        "paid_at": o.paid_at,
        "remaining_seconds": if o.status == "pending" { (o.expires_at - now).max(0) } else { 0 },
        "paid_cents": o.paid_cents,
        "remaining_cents": remaining_cents,
        "topup_cents": o.topup_cents,
        "topup_issued_at": o.topup_issued_at,
        "topup_expires_at": o.topup_expires_at,
        "topup_remaining_seconds": topup_remaining_seconds,
        "partial_deadline": if o.status == "partial" { Some(partial_deadline) } else { None },
        "partial_remaining_seconds": partial_remaining_seconds,
        "overpay_cents": o.overpay_cents,
        "claim_count": o.claim_count,
        "claim_window_ends_at": claim_base + billing::CLAIM_WINDOW_SECS,
    })
}

/// 误付认领限流：每租户每小时 20 次（扫描/认领/刷新共用），失败扫描另有 10 次额度。
const CLAIM_SCAN_FAIL_LIMIT: u32 = 10;

fn claim_rate_limited(state: &AppState, tenant_id: i64, now: i64) -> bool {
    !state
        .claim_limiter
        .allow(&format!("claim:{tenant_id}"), now)
}

async fn claim_scan(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(no): Path<String>,
) -> Response {
    let now = chrono::Utc::now().timestamp();
    let scan_key = format!("claim-scan:{}", auth.tenant.0);
    if !state
        .login_failures
        .allowed_with(&scan_key, CLAIM_SCAN_FAIL_LIMIT)
    {
        return json_error(
            StatusCode::TOO_MANY_REQUESTS,
            "查询过于频繁，请稍后再试或提交申诉",
        );
    }
    if claim_rate_limited(&state, auth.tenant.0, now) {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "操作过于频繁，请稍后再试");
    }
    match crate::billing_claims::scan_candidates(&state.pool, auth.tenant, &no, now).await {
        Ok(candidates) => {
            // 扫描成功清空失败计数（B17），避免正常用户反复查看订单被累计封禁
            state.login_failures.clear(&scan_key);
            axum::Json(json!({
                "order_no": no,
                "candidates": candidates,
            }))
            .into_response()
        }
        Err(e) => {
            state.login_failures.note_failure(&scan_key);
            json_error(StatusCode::BAD_REQUEST, &e.to_string())
        }
    }
}

#[derive(Deserialize)]
struct ClaimRequest {
    /// 扫描返回的候选 id（P3-1 起必填）
    #[serde(default)]
    candidate_id: i64,
    /// 用户从支付宝账单填写的交易号：完整交易号或后 8 位
    #[serde(default)]
    trade_no: String,
    /// 兼容字段：与 trade_no 同义
    #[serde(default)]
    trade_no_tail: String,
}

fn claim_credential(req: &ClaimRequest) -> &str {
    if req.trade_no_tail.trim().is_empty() {
        req.trade_no.trim()
    } else {
        req.trade_no_tail.trim()
    }
}

async fn claim_payment(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(no): Path<String>,
    axum::Json(req): axum::Json<ClaimRequest>,
) -> Response {
    let now = chrono::Utc::now().timestamp();
    let fail_key = format!("claim-fail:{}", auth.tenant.0);
    if !state
        .login_failures
        .allowed_with(&fail_key, CLAIM_SCAN_FAIL_LIMIT)
    {
        return json_error(
            StatusCode::TOO_MANY_REQUESTS,
            "认领失败次数过多，请稍后再试或提交申诉",
        );
    }
    if claim_rate_limited(&state, auth.tenant.0, now) {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "操作过于频繁，请稍后再试");
    }
    match crate::billing_claims::claim_payment(
        &state.pool,
        auth.tenant,
        &no,
        req.candidate_id,
        claim_credential(&req),
        now,
    )
    .await
    {
        Ok(order) => {
            state.login_failures.clear(&fail_key);
            axum::Json(order_json(&order)).into_response()
        }
        Err(e) => {
            state.login_failures.note_failure(&fail_key);
            json_error(StatusCode::BAD_REQUEST, &e.to_string())
        }
    }
}

#[derive(Deserialize)]
struct DuplicateRequest {
    #[serde(default)]
    candidate_id: i64,
    #[serde(default)]
    trade_no: String,
    #[serde(default)]
    trade_no_tail: String,
    #[serde(default)]
    action: String,
}

/// 重复付款处理（P3-3）：转同档续费或申请退款。
async fn claim_duplicate(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(no): Path<String>,
    axum::Json(req): axum::Json<DuplicateRequest>,
) -> Response {
    let now = chrono::Utc::now().timestamp();
    let fail_key = format!("claim-fail:{}", auth.tenant.0);
    if !state
        .login_failures
        .allowed_with(&fail_key, CLAIM_SCAN_FAIL_LIMIT)
    {
        return json_error(
            StatusCode::TOO_MANY_REQUESTS,
            "操作失败次数过多，请稍后再试或提交申诉",
        );
    }
    if claim_rate_limited(&state, auth.tenant.0, now) {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "操作过于频繁，请稍后再试");
    }
    let cred = if req.trade_no_tail.trim().is_empty() {
        req.trade_no.trim()
    } else {
        req.trade_no_tail.trim()
    };
    match crate::billing_claims::claim_duplicate_payment(
        &state.pool,
        auth.tenant,
        &no,
        req.candidate_id,
        cred,
        req.action.trim(),
        now,
    )
    .await
    {
        Ok(order) => {
            state.login_failures.clear(&fail_key);
            axum::Json(order_json(&order)).into_response()
        }
        Err(e) => {
            state.login_failures.note_failure(&fail_key);
            json_error(StatusCode::BAD_REQUEST, &e.to_string())
        }
    }
}

async fn refresh_topup(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(no): Path<String>,
) -> Response {
    let now = chrono::Utc::now().timestamp();
    if claim_rate_limited(&state, auth.tenant.0, now) {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "操作过于频繁，请稍后再试");
    }
    match crate::billing_claims::refresh_topup(&state.pool, auth.tenant, &no, now).await {
        Ok(order) => axum::Json(order_json(&order)).into_response(),
        Err(e) => json_error(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

pub(crate) async fn list_orders(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    let rows = match sqlx::query_as::<_, Order>(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders WHERE tenant_id = ? ORDER BY created_at DESC LIMIT 50"
    ))
    .bind(auth.tenant.0)
    .fetch_all(&state.pool)
    .await
    {
        Ok(rows) => rows,
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取订单失败"),
    };
    let list: Vec<Value> = rows.iter().map(order_json).collect();
    axum::Json(json!({"orders": list})).into_response()
}

pub(crate) async fn get_order(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(no): Path<String>,
) -> Response {
    let row = match sqlx::query_as::<_, Order>(&format!(
        "SELECT {ORDER_COLUMNS} FROM billing_orders WHERE tenant_id = ? AND order_no = ?"
    ))
    .bind(auth.tenant.0)
    .bind(&no)
    .fetch_optional(&state.pool)
    .await
    {
        Ok(Some(row)) => row,
        Ok(None) => return json_error(StatusCode::NOT_FOUND, "订单不存在"),
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取订单失败"),
    };
    axum::Json(order_json(&row)).into_response()
}

pub(crate) async fn cancel_order(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(no): Path<String>,
) -> Response {
    // 关闭待支付订单时一并释放首购资格：与过期关闭同规则，只有真正结算过（paid/refunded）的首购单才算用掉。
    let now = chrono::Utc::now().timestamp();
    let changed = sqlx::query(
        "UPDATE billing_orders SET status = 'cancelled', closed_at = ?, close_reason = 'user_cancel', \
         first_purchase = CASE WHEN price_kind = 'first' THEN 0 ELSE first_purchase END \
         WHERE tenant_id = ? AND order_no = ? AND status = 'pending'",
    )
    .bind(now)
    .bind(auth.tenant.0)
    .bind(&no)
    .execute(&state.pool)
    .await
    .map(|r| r.rows_affected())
    .unwrap_or(0);
    if changed == 0 {
        return json_error(StatusCode::BAD_REQUEST, "订单不存在或状态已变更");
    }
    let _ = crate::audit::record(
        &state.pool,
        Some(auth.tenant),
        &auth.email,
        "billing.order.cancel",
        &format!("关闭待支付订单 {no}"),
    )
    .await;
    axum::Json(json!({"ok": true})).into_response()
}

async fn list_appeals(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    match crate::billing_appeals::list_for_tenant(&state.pool, auth.tenant, 50).await {
        Ok(list) => axum::Json(json!({"appeals": list})).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取申诉记录失败"),
    }
}

#[derive(Deserialize)]
struct AppealRequest {
    kind: String,
    #[serde(default)]
    order_no: String,
    #[serde(default)]
    trade_no: String,
    #[serde(default)]
    paid_at: String,
    #[serde(default)]
    reason: String,
}

async fn create_appeal(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<AppealRequest>,
) -> Response {
    let now = chrono::Utc::now().timestamp();
    match crate::billing_appeals::submit(
        &state.pool,
        auth.tenant,
        crate::billing_appeals::NewAppeal {
            kind: &req.kind,
            order_no: &req.order_no,
            trade_no: &req.trade_no,
            paid_at: &req.paid_at,
            reason: &req.reason,
        },
        now,
    )
    .await
    {
        Ok(a) => axum::Json(json!({"ok": true, "appeal": a})).into_response(),
        Err(e) => json_error(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

#[derive(Deserialize)]
struct EligibilityQuery {
    order_no: String,
}

/// 订单退款资格预检（不创建申诉）：前端据此提示是否符合 7 天未使用条件。
async fn refund_eligibility(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::extract::Query(q): axum::extract::Query<EligibilityQuery>,
) -> Response {
    let now = chrono::Utc::now().timestamp();
    match crate::billing_appeals::refund_eligibility(
        &state.pool,
        auth.tenant,
        q.order_no.trim(),
        now,
    )
    .await
    {
        Ok((eligible, reason)) => {
            axum::Json(json!({"eligible": eligible, "reason": reason})).into_response()
        }
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "检查退款资格失败"),
    }
}

/// 当前会员到期降级状态：受影响任务、保留项与额度（方案 §5.3）。
async fn downgrade_state(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    match crate::membership_downgrade::state(
        &state.pool,
        auth.tenant,
        chrono::Utc::now().timestamp(),
    )
    .await
    {
        Ok(st) => axum::Json(st).into_response(),
        Err(e) => {
            tracing::warn!("读取降级状态失败: {e:#}");
            json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取到期降级状态失败")
        }
    }
}

#[derive(Deserialize)]
struct KeepRequest {
    local_ids: Vec<String>,
}

/// 到期前选择保留的云端任务（额度内继续执行；其余到期后暂停）。
async fn set_keep(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<KeepRequest>,
) -> Response {
    let now = chrono::Utc::now().timestamp();
    match crate::membership_downgrade::set_keep(&state.pool, auth.tenant, &req.local_ids, now).await
    {
        Ok((kept, paused)) => {
            let st = crate::membership_downgrade::state(&state.pool, auth.tenant, now)
                .await
                .ok();
            axum::Json(json!({
                "ok": true,
                "kept": kept,
                "paused": paused,
                "state": st,
            }))
            .into_response()
        }
        Err(e) => json_error(StatusCode::BAD_REQUEST, &e.to_string()),
    }
}

#[derive(Deserialize)]
pub(crate) struct RedeemRequest {
    code: String,
}

fn preview_json(p: &crate::membership_ops::RedeemPreview) -> Value {
    let tier = p.tier;
    json!({
        "tier": tier.as_str(),
        "name": tier.display_name(),
        "subtitle": tier.subtitle(),
        "months": p.months,
        "days": p.days,
        "add_days": p.add_days(),
        "current_period_end": p.current_end,
        "start_at": p.start_at,
        "new_period_end": p.new_end,
        "pending_periods": p.pending_periods,
        "already_redeemed": p.already_redeemed,
    })
}

/// 兑换码限流：按租户计失败次数（15 分钟 8 次），防脚本枚举；成功不计数。
const REDEEM_FAIL_LIMIT: u32 = 8;

pub(crate) async fn redeem_preview(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<RedeemRequest>,
) -> Response {
    let key = format!("redeem:{}", auth.tenant.0);
    if !state.login_failures.allowed_with(&key, REDEEM_FAIL_LIMIT) {
        return json_error(
            StatusCode::TOO_MANY_REQUESTS,
            "兑换码尝试次数过多，请 15 分钟后再试",
        );
    }
    let code = req.code.trim().to_string();
    if code.is_empty() || code.len() > 64 {
        return json_error(StatusCode::BAD_REQUEST, "请输入兑换码");
    }
    match crate::membership_ops::preview_code(&state.pool, auth.tenant, &code).await {
        Ok(p) => axum::Json(preview_json(&p)).into_response(),
        Err(e) => {
            state.login_failures.note_failure(&key);
            json_error(StatusCode::BAD_REQUEST, &e.to_string())
        }
    }
}

pub(crate) async fn redeem(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    axum::Json(req): axum::Json<RedeemRequest>,
) -> Response {
    let key = format!("redeem:{}", auth.tenant.0);
    if !state.login_failures.allowed_with(&key, REDEEM_FAIL_LIMIT) {
        return json_error(
            StatusCode::TOO_MANY_REQUESTS,
            "兑换码尝试次数过多，请 15 分钟后再试",
        );
    }
    let code = req.code.trim().to_string();
    if code.is_empty() || code.len() > 64 {
        return json_error(StatusCode::BAD_REQUEST, "请输入兑换码");
    }
    match crate::membership_ops::redeem_code(&state.pool, auth.tenant, &code).await {
        Ok(p) => {
            if !p.already_redeemed {
                if let Err(e) = crate::membership_downgrade::resume_if_covered(
                    &state.pool,
                    auth.tenant,
                    chrono::Utc::now().timestamp(),
                )
                .await
                {
                    tracing::warn!("兑换后恢复暂停任务失败: {e:#}");
                }
                let _ = crate::membership_notify::code_redeemed(
                    &state.pool,
                    auth.tenant.0,
                    p.tier,
                    p.months,
                    p.days,
                    p.new_end,
                    chrono::Utc::now().timestamp(),
                )
                .await;
            }
            axum::Json(preview_json(&p)).into_response()
        }
        Err(e) => {
            state.login_failures.note_failure(&key);
            json_error(StatusCode::BAD_REQUEST, &e.to_string())
        }
    }
}

fn notice_json(row: &crate::notices::NoticeRow) -> Value {
    json!({
        "id": row.id,
        "kind": row.kind,
        "title": row.title,
        "body": row.body,
        "created_at": row.created_at,
        "read_at": row.read_at,
    })
}

pub(crate) async fn list_notices(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
) -> Response {
    let rows = match crate::notices::list(&state.pool, auth.tenant, 100).await {
        Ok(rows) => rows,
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取通知失败"),
    };
    let unread = rows.iter().filter(|n| n.read_at.is_none()).count();
    let list: Vec<Value> = rows.iter().map(notice_json).collect();
    axum::Json(json!({"notices": list, "unread": unread})).into_response()
}

pub(crate) async fn read_notice(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(id): Path<i64>,
) -> Response {
    let now = chrono::Utc::now().timestamp();
    match crate::notices::mark_read(&state.pool, auth.tenant, id, now).await {
        Ok(changed) => {
            // 已是已读也返回 ok（幂等）；别人的通知不会出现在自己的列表里
            let counts = crate::notices::counts(&state.pool, auth.tenant.0)
                .await
                .unwrap_or_default();
            axum::Json(json!({"ok": true, "changed": changed, "unread": counts.unread}))
                .into_response()
        }
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "更新通知失败"),
    }
}

pub(crate) async fn read_all_notices(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
) -> Response {
    let now = chrono::Utc::now().timestamp();
    match crate::notices::mark_all_read(&state.pool, auth.tenant, now).await {
        Ok(n) => axum::Json(json!({"ok": true, "changed": n, "unread": 0})).into_response(),
        Err(_) => json_error(StatusCode::INTERNAL_SERVER_ERROR, "更新通知失败"),
    }
}

/// 后台查账循环：每 30 秒扫一次（只在有 pending 订单时访问支付宝网关）。
pub async fn run_forever(state: std::sync::Arc<AppState>) {
    let pool = state.pool.clone();
    let mut ticker = tokio::time::interval(std::time::Duration::from_secs(30));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            biased;
            _ = state.workers.shutdown() => break,
            _ = ticker.tick() => {}
        }
        let result = run_once(&pool).await;
        state
            .workers
            .record(crate::workers::Worker::Billing, result.is_ok());
        if let Err(e) = result {
            tracing::warn!("会员查账失败: {e:#}");
        }
    }
}

async fn run_once(pool: &sqlx::SqlitePool) -> anyhow::Result<()> {
    let now = chrono::Utc::now().timestamp();
    billing::expire_orders(pool, now).await?;
    // 部分付款到期自动关闭/提醒（P3-4）与运营任务队列同步（P3-6）
    if let Err(e) = crate::billing_ops::sync_partial_lifecycle(pool, now).await {
        tracing::warn!("部分付款生命周期处理失败: {e:#}");
    }
    // 到期/降级后超限的云端任务暂停（保留项优先；幂等，每轮可安全重跑）
    if let Err(e) = crate::membership_downgrade::sync_downgrades(pool, now).await {
        tracing::warn!("会员到期降级核对失败: {e:#}");
    }
    if let Err(e) = crate::trial::tick(pool, now).await {
        tracing::warn!("云端体验巡检失败: {e:#}");
    }
    // 到期前 7/3/1 天提醒与到期回落通知（dedup 幂等，每轮可安全重跑）
    crate::membership_notify::sync_expiry(pool, now).await?;
    if let Err(e) = crate::billing_ops::sync_tasks(pool, now).await {
        tracing::warn!("支付运营任务同步失败: {e:#}");
    }
    let cfg = alipay_cfg();
    // 独立日终对账（方案 §6.4 / P3-2）：过了零点宽限期后核对前一日；失败会自动重试、漏天自动补跑
    if let Err(e) = crate::billing_daily_close::run_if_due(pool, cfg, now).await {
        tracing::warn!("日终对账失败: {e:#}");
    }
    // 活跃窗口（近 24 小时有下单/到账，或有部分付款订单）内持续查账（P3-2）
    let active = billing::needs_reconcile(pool, now).await?;
    if !active {
        return Ok(());
    }
    let Some(cfg) = cfg else {
        tracing::warn!("有活跃订单但未配置支付宝查账参数，跳过本次查账");
        return Ok(());
    };
    let (fetched, paid, unmatched) = billing::reconcile_once(pool, cfg, now).await?;
    if fetched > 0 || paid > 0 || unmatched > 0 {
        tracing::info!(fetched, paid, unmatched, "会员查账完成");
    }
    Ok(())
}
