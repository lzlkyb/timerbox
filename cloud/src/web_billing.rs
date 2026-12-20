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

use crate::billing::{self, Order};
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
        // 会员兑换码（方案 §8）：预览不占用代码，确认在事务内消费
        .route("/api/app/membership/redeem/preview", post(redeem_preview))
        .route("/api/app/membership/redeem", post(redeem))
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

async fn plans(State(state): State<AppState>, AppAuth(_auth): AppAuth) -> Response {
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
        let feat = t.limits();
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
            "support_hours": feat.support_hours,
            "sort_order": order,
            "periods": periods,
        }));
    }
    axum::Json(json!({"plans": out})).into_response()
}

async fn status(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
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
    let limits = membership::limits_for(tier, enabled);
    // 有效订阅：取到期最晚的一条（队列语义），拿到当前周期末端与来源
    let sub: Option<(String, i64, i64, String, String)> = sqlx::query_as(
        "SELECT tier, starts_at, ends_at, source, source_ref FROM subscriptions \
         WHERE tenant_id = ? AND status = 'active' AND ends_at > ? AND starts_at <= ? \
         ORDER BY ends_at DESC LIMIT 1",
    )
    .bind(tenant.0)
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
    let zone = "Asia/Shanghai";
    let runs_used = crate::quota::cloud_runs_used(&state.pool, tenant, zone, now)
        .await
        .unwrap_or(0);
    let (_, day_end) = crate::quota::day_window(zone, now);
    let expires = sub.as_ref().map(|s| s.2);
    let source = sub.as_ref().map(|s| s.3.clone());
    let source_ref = sub.as_ref().map(|s| s.4.clone());
    let first_used: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_orders WHERE tenant_id = ? AND price_kind = 'first' AND first_purchase = 1",
    )
    .bind(tenant.0)
    .fetch_one(&state.pool)
    .await
    .unwrap_or(0);
    Ok(json!({
        "tier": tier.as_str(),
        "name": tier.display_name(),
        "subtitle": tier.subtitle(),
        "status": if tier == Tier::Free { "free" } else { "active" },
        "current_period_end": expires,
        "subscription_tier": sub.as_ref().map(|s| s.0.clone()),
        "subscription_source": source,
        "subscription_source_ref": source_ref,
        "first_purchase_used": first_used > 0,
        "auto_renew": false,
        "membership_enabled": enabled,
        "alipay_qr": state.config.alipay_qr,
        "entitlements": {
            "cloud_tasks": limits.tasks,
            "cloud_accounts": limits.credentials,
            "devices": limits.devices,
            "daily_cloud_runs": limits.cloud_runs,
            "log_retention_days": limits.log_retention_days,
            "webhook": limits.webhook,
            "batch_create": limits.batch_create,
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
        }
    }))
}

#[derive(Deserialize)]
struct CreateOrderRequest {
    tier: String,
    months: i64,
    #[serde(default)]
    idem_key: String,
}

async fn create_order(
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
    let now = chrono::Utc::now().timestamp();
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
        "status": o.status,
        "created_at": o.created_at,
        "expires_at": o.expires_at,
        "paid_at": o.paid_at,
        "remaining_seconds": if o.status == "pending" { (o.expires_at - now).max(0) } else { 0 },
    })
}

async fn list_orders(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    let rows = match sqlx::query_as::<_, Order>(
        "SELECT order_no, tenant_id, tier, months, channel, list_price_cents, pay_cents, price_kind, \
                status, pay_trade_no, created_at, expires_at, paid_at \
         FROM billing_orders WHERE tenant_id = ? ORDER BY created_at DESC LIMIT 50",
    )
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

async fn get_order(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(no): Path<String>,
) -> Response {
    let row = match sqlx::query_as::<_, Order>(
        "SELECT order_no, tenant_id, tier, months, channel, list_price_cents, pay_cents, price_kind, \
                status, pay_trade_no, created_at, expires_at, paid_at \
         FROM billing_orders WHERE tenant_id = ? AND order_no = ?",
    )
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

async fn cancel_order(
    State(state): State<AppState>,
    AppAuth(auth): AppAuth,
    Path(no): Path<String>,
) -> Response {
    // 关闭待支付订单时一并释放首购资格：与过期关闭同规则，只有真正结算过（paid/refunded）的首购单才算用掉。
    let changed = sqlx::query(
        "UPDATE billing_orders SET status = 'cancelled', \
         first_purchase = CASE WHEN price_kind = 'first' THEN 0 ELSE first_purchase END \
         WHERE tenant_id = ? AND order_no = ? AND status = 'pending'",
    )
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

#[derive(Deserialize)]
struct RedeemRequest {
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
        "new_period_end": p.new_end,
        "already_redeemed": p.already_redeemed,
    })
}

/// 兑换码限流：按租户计失败次数（15 分钟 8 次），防脚本枚举；成功不计数。
const REDEEM_FAIL_LIMIT: u32 = 8;

async fn redeem_preview(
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

async fn redeem(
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

async fn list_notices(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
    let rows = match crate::notices::list(&state.pool, auth.tenant, 100).await {
        Ok(rows) => rows,
        Err(_) => return json_error(StatusCode::INTERNAL_SERVER_ERROR, "读取通知失败"),
    };
    let unread = rows.iter().filter(|n| n.read_at.is_none()).count();
    let list: Vec<Value> = rows.iter().map(notice_json).collect();
    axum::Json(json!({"notices": list, "unread": unread})).into_response()
}

async fn read_notice(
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

async fn read_all_notices(State(state): State<AppState>, AppAuth(auth): AppAuth) -> Response {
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
    // 到期前 7/3/1 天提醒与到期回落通知（dedup 幂等，每轮可安全重跑）
    crate::membership_notify::sync_expiry(pool, now).await?;
    let pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_orders WHERE status = 'pending' AND expires_at > ?",
    )
    .bind(now)
    .fetch_one(pool)
    .await?;
    if pending == 0 {
        return Ok(());
    }
    let Some(cfg) = alipay_cfg() else {
        tracing::warn!(pending, "有待核对订单但未配置支付宝查账参数，跳过本次查账");
        return Ok(());
    };
    let (fetched, paid, unmatched) = billing::reconcile_once(pool, cfg, now).await?;
    if fetched > 0 || paid > 0 || unmatched > 0 {
        tracing::info!(fetched, paid, unmatched, "会员查账完成");
    }
    Ok(())
}
