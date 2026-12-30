//! P3 全场景验收：HTTP 端到端认领/补差/重复付款/退款/任务/指标、认领边界与限流、
//! 手工兜底与申诉交易号优先级、补差账号降级与过期竞态、日终补结算/失败重试/分页不完整、
//! 续费回馈撤销与叠加订阅重算。

mod common;

use common::*;
use serde_json::json;
use timerbox_cloud::billing::{self, BillTxn, GrantSpec, MatchOutcome, Order};
use timerbox_cloud::billing_appeals::{self, NewAppeal};
use timerbox_cloud::billing_claims;
use timerbox_cloud::billing_daily_close;
use timerbox_cloud::billing_ops;
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::membership_ops;

// ---------- 通用辅助 ----------

async fn body_json(res: Response<Body>) -> Value {
    let text = body_text(res).await;
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("不是合法 JSON: {text}"))
}

fn api(method: &str, uri: &str, token: &str, body: Option<Value>) -> Request<Body> {
    let b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    match body {
        Some(v) => b
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    }
}

async fn app_login(app: &Router, email: &str, password: &str) -> String {
    let res = send(
        app,
        Request::builder()
            .method("POST")
            .uri("/api/app/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"email": email, "password": password}).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK, "登录失败 {email}");
    body_json(res).await["token"].as_str().unwrap().to_string()
}

async fn setup_tenant(t: &T, email: &str) -> (i64, String) {
    let id = auth::create_tenant(&t.pool, email, "password-123", false)
        .await
        .unwrap();
    let token = app_login(&t.app, email, "password-123").await;
    (id.0, token)
}

async fn setup_admin(t: &T, email: &str) -> String {
    let _ = auth::create_tenant(&t.pool, email, "password-123", true)
        .await
        .unwrap();
    app_login(&t.app, email, "password-123").await
}

fn bj(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

fn yuan(cents: i64) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

fn txn(amount_cents: i64, ts: i64, trade: &str, other_account: &str) -> BillTxn {
    BillTxn {
        account_log_id: format!("log-{trade}"),
        alipay_order_no: trade.into(),
        merchant_order_no: String::new(),
        direction: "收入".into(),
        trans_amount: yuan(amount_cents),
        trans_dt: bj(ts),
        other_account: other_account.into(),
        type_tag: "交易".into(),
    }
}

async fn order_of(pool: &SqlitePool, no: &str) -> Order {
    sqlx::query_as::<_, Order>(
        "SELECT order_no, tenant_id, tier, months, channel, list_price_cents, pay_cents, price_kind, \
                price_version, status, pay_trade_no, created_at, expires_at, paid_at, \
                paid_cents, topup_cents, topup_issued_at, topup_expires_at, overpay_cents, claim_count, \
                partial_deadline, closed_at \
         FROM billing_orders WHERE order_no = ?",
    )
    .bind(no)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 直接走匹配器记一条流水（显式空白名单，避免受环境变量影响）。
async fn pay(
    pool: &SqlitePool,
    amount_cents: i64,
    ts: i64,
    trade: &str,
    other_account: &str,
    now: i64,
) -> MatchOutcome {
    let t = txn(amount_cents, ts, trade, other_account);
    billing::process_transaction_with(pool, &t, now, &[])
        .await
        .unwrap()
}

async fn unmatched_id(pool: &SqlitePool, trade: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM billing_unmatched_transactions WHERE trade_no = ?")
        .bind(trade)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn unmatched_status(pool: &SqlitePool, trade: &str) -> (String, String) {
    sqlx::query_as(
        "SELECT status, linked_order_no FROM billing_unmatched_transactions WHERE trade_no = ?",
    )
    .bind(trade)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn seed_tenant(pool: &SqlitePool, email: &str) -> TenantId {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO tenants (email,password_hash,plan,created_at) VALUES (?, 'x', 'free', 0) RETURNING id",
    )
    .bind(email)
    .fetch_one(pool)
    .await
    .unwrap();
    TenantId(id)
}

async fn seed_order(pool: &SqlitePool, t: TenantId, key: &str, now: i64) -> Order {
    billing::create_order(pool, t, Tier::Plus, 1, key, now)
        .await
        .unwrap()
}

// ---------- 1. HTTP 端到端：误付认领 → 补差 → 自动开通 ----------

#[tokio::test]
async fn scenario_http_end_to_end_claim_topup_to_paid() {
    let t = setup().await;
    let (_uid, token) = setup_tenant(&t, "e2e@example.com").await;

    // 下单：首购 Plus 月付（190 分 + 偏移）
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token,
            Some(json!({"tier": "plus", "months": 1, "idem_key": "e2e-1"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let order = body_json(res).await;
    let no = order["order_no"].as_str().unwrap().to_string();
    let pay_amt = order["pay_cents"].as_i64().unwrap();
    assert_eq!(order["status"], "pending");
    assert_eq!(order["remaining_cents"], pay_amt);
    let expires_at = order["expires_at"].as_i64().unwrap();
    assert_eq!(order["claim_window_ends_at"], expires_at + 7 * 86_400);

    // 用户少付 20 分：进入待认领
    let wrong = pay_amt - 20;
    let pay_ts = chrono::Utc::now().timestamp();
    let out = pay(
        &t.pool,
        wrong,
        pay_ts,
        "E2E-TRADE-0001",
        "payerHttp",
        pay_ts,
    )
    .await;
    assert!(matches!(out, MatchOutcome::Unmatched(_)), "{out:?}");

    // 扫描：不泄露完整交易号，只返回 candidate_id 与脱敏账号
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no}/claim/scan"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let text = body_text(res).await;
    assert!(
        !text.contains("E2E-TRADE-0001"),
        "扫描泄露了完整交易号: {text}"
    );
    let scanned: Value = serde_json::from_str(&text).unwrap();
    let cands = scanned["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 1);
    let cid = cands[0]["candidate_id"].as_i64().unwrap();
    assert_eq!(cands[0]["amount_cents"], wrong);
    assert!(
        cands[0].get("trade_no").is_none(),
        "候选不应含 trade_no 字段"
    );
    assert_eq!(cands[0]["other_account_masked"], "pa***tp");

    // 凭证校验：空 / 过短 / 错误 8 位都拒绝
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no}/claim"),
            &token,
            Some(json!({"candidate_id": cid, "trade_no": ""})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("交易号")
    );
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no}/claim"),
            &token,
            Some(json!({"candidate_id": cid, "trade_no": "1234"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("8 位")
    );
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no}/claim"),
            &token,
            Some(json!({"candidate_id": cid, "trade_no": "00000000"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("不一致")
    );

    // 正确后 8 位（用兼容字段 trade_no_tail 提交）→ 转 partial
    let tail = &"E2E-TRADE-0001"["E2E-TRADE-0001".len() - 8..];
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no}/claim"),
            &token,
            Some(json!({"candidate_id": cid, "trade_no_tail": tail})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let partial = body_json(res).await;
    assert_eq!(partial["status"], "partial");
    assert_eq!(partial["paid_cents"], wrong);
    assert_eq!(partial["remaining_cents"], pay_amt - wrong);
    let topup = partial["topup_cents"].as_i64().unwrap();
    assert!(
        topup > pay_amt - wrong && topup <= pay_amt - wrong + 99,
        "{topup}"
    );
    assert_ne!(topup % 100, 0, "补差金额不能凑成整数元");
    assert!(partial["partial_deadline"].as_i64().is_some());
    assert!(partial["partial_remaining_seconds"].as_i64().unwrap() > 0);
    assert_eq!(
        partial["claim_window_ends_at"].as_i64().unwrap(),
        expires_at + 7 * 86_400
    );

    // 报价未过期不能刷新（B12）
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no}/topup"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("有效期内")
    );

    // 存在 partial 时禁止下新单（P3-4）
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token,
            Some(json!({"tier": "plus", "months": 1, "idem_key": "e2e-2"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("待补差")
    );

    // 用户按补差金额、同一付款账号付款 → 自动开通
    let topup_ts = chrono::Utc::now().timestamp();
    let out = pay(
        &t.pool,
        topup,
        topup_ts,
        "E2E-TRADE-0002",
        "payerHttp",
        topup_ts,
    )
    .await;
    assert_eq!(out, MatchOutcome::Paid(no.clone()));

    // 轮询订单：已支付、实付累计、多付、窗口从到账起 7 天
    let res = send(
        &t.app,
        api(
            "GET",
            &format!("/api/app/billing/orders/{no}"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let paid = body_json(res).await;
    assert_eq!(paid["status"], "paid");
    assert_eq!(paid["paid_cents"], wrong + topup);
    assert_eq!(paid["overpay_cents"], wrong + topup - pay_amt);
    assert_eq!(paid["remaining_cents"], 0);
    assert!(paid["partial_deadline"].is_null());
    assert_eq!(paid["partial_remaining_seconds"], 0);
    assert_eq!(paid["topup_cents"], 0);
    let paid_at = paid["paid_at"].as_i64().unwrap();
    assert_eq!(
        paid["claim_window_ends_at"].as_i64().unwrap(),
        paid_at + 7 * 86_400
    );

    // 会员状态变为 Plus
    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["tier"], "plus");

    // 通知：部分付款提醒 + 开通成功
    let res = send(&t.app, api("GET", "/api/app/notices", &token, None)).await;
    let notices = body_json(res).await;
    let list = notices["notices"].as_array().unwrap();
    assert!(
        list.iter()
            .any(|n| n["title"].as_str().unwrap_or("").contains("已认领部分付款")),
        "缺少部分付款提醒: {list:?}"
    );
    assert!(
        list.iter()
            .any(|n| n["title"].as_str().unwrap_or("").contains("已开通")),
        "缺少开通通知: {list:?}"
    );

    // 支付事件与认领明细收口
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM billing_order_payments WHERE order_no = ? ORDER BY id",
    )
    .bind(&no)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(kinds, vec!["claim", "topup"]);
    for trade in ["E2E-TRADE-0001", "E2E-TRADE-0002"] {
        let ev: String =
            sqlx::query_scalar("SELECT outcome FROM payment_events WHERE trade_no = ?")
                .bind(trade)
                .fetch_one(&t.pool)
                .await
                .unwrap();
        assert_eq!(ev, "matched", "{trade}");
    }
}

// ---------- 2. HTTP 端到端：重复付款（转续费 / 申请退款）+ 管理端退款/任务/指标/权限 ----------

#[tokio::test]
async fn scenario_http_duplicate_payment_renew_refund_and_admin_ops() {
    let t = setup().await;
    let (_uid, token) = setup_tenant(&t, "dup-http@example.com").await;
    let admin = setup_admin(&t, "dup-admin@example.com").await;

    // 订单 1：首购特价
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token,
            Some(json!({"tier": "plus", "months": 1, "idem_key": "d-1"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let o1 = body_json(res).await;
    let no1 = o1["order_no"].as_str().unwrap().to_string();
    let pay1 = o1["pay_cents"].as_i64().unwrap();
    assert_eq!(o1["price_kind"], "first");
    let ts = chrono::Utc::now().timestamp();
    assert_eq!(
        pay(&t.pool, pay1, ts, "DUPH-PAY-0001", "payer", ts).await,
        MatchOutcome::Paid(no1.clone())
    );

    // 订单 2：常规价（首购已用）
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token,
            Some(json!({"tier": "plus", "months": 1, "idem_key": "d-2"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let o2 = body_json(res).await;
    let no2 = o2["order_no"].as_str().unwrap().to_string();
    let pay2 = o2["pay_cents"].as_i64().unwrap();
    assert_eq!(o2["price_kind"], "regular");
    let ts = chrono::Utc::now().timestamp();
    assert_eq!(
        pay(&t.pool, pay2, ts, "DUPH-PAY-0002", "payer", ts).await,
        MatchOutcome::Paid(no2.clone())
    );

    // 重复付款第 1 笔（同金额）→ 待认领 reason=duplicate
    let ts = chrono::Utc::now().timestamp();
    let out = pay(&t.pool, pay2, ts, "DUPH-DUP-0001", "payer", ts).await;
    assert!(matches!(out, MatchOutcome::Unmatched(_)), "{out:?}");
    let (_, reason): (String, String) = sqlx::query_as(
        "SELECT status, reason FROM billing_unmatched_transactions WHERE trade_no = 'DUPH-DUP-0001'",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(reason, "duplicate");

    // 已支付订单扫描重复付款候选
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no2}/claim/scan"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let text = body_text(res).await;
    assert!(!text.contains("DUPH-DUP-0001"), "扫描泄露交易号: {text}");
    let scanned: Value = serde_json::from_str(&text).unwrap();
    let cands = scanned["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 1);
    let cid = cands[0]["candidate_id"].as_i64().unwrap();
    assert_eq!(cands[0]["amount_cents"], pay2);

    // 非法动作 / 错误凭证
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no2}/duplicate"),
            &token,
            Some(json!({"candidate_id": cid, "trade_no": "DUPH-DUP-0001", "action": "oops"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("请选择处理方式")
    );
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no2}/duplicate"),
            &token,
            Some(json!({"candidate_id": cid, "trade_no": "00000000", "action": "renew"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("不一致")
    );

    // 转续费
    let tail1 = &"DUPH-DUP-0001"["DUPH-DUP-0001".len() - 8..];
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no2}/duplicate"),
            &token,
            Some(json!({"candidate_id": cid, "trade_no_tail": tail1, "action": "renew"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let renewed = body_json(res).await;
    assert_eq!(renewed["status"], "paid");
    assert_eq!(renewed["pay_cents"], pay2);
    assert_eq!(renewed["paid_cents"], pay2);
    assert_eq!(renewed["price_kind"], "regular");
    let renewed_no = renewed["order_no"].as_str().unwrap().to_string();
    assert_ne!(renewed_no, no2);

    // 重复付款第 2 笔 → 申请退款 → 待退款任务
    let ts = chrono::Utc::now().timestamp();
    let out = pay(&t.pool, pay2, ts, "DUPH-DUP-0002", "payer", ts).await;
    assert!(matches!(out, MatchOutcome::Unmatched(_)), "{out:?}");
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no2}/claim/scan"),
            &token,
            None,
        ),
    )
    .await;
    let scanned = body_json(res).await;
    let cands = scanned["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 1);
    let cid = cands[0]["candidate_id"].as_i64().unwrap();
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no2}/duplicate"),
            &token,
            Some(json!({"candidate_id": cid, "trade_no": "DUPH-DUP-0002", "action": "refund"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["status"], "paid", "原订单保持已支付");

    // 管理端退款列表与权限
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/billing/refunds?status=pending",
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/billing/refunds?status=pending",
            &admin,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let pending = body_json(res).await;
    let list = pending["refunds"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    let refund_no = list[0]["refund_no"].as_str().unwrap().to_string();
    assert_eq!(list[0]["source"], "duplicate");
    assert_eq!(list[0]["order_no"], no2);
    assert_eq!(list[0]["amount_cents"], pay2);

    // 非管理员不能完成退款 / 看任务 / 看指标
    for (method, uri, body) in [
        (
            "POST",
            format!("/api/app/admin/billing/refunds/{refund_no}/complete").as_str(),
            Some(json!({"channel_refund_no": "X", "note": "x"})),
        ),
        ("GET", "/api/app/admin/billing/tasks", None),
        ("GET", "/api/app/admin/billing/metrics", None),
    ] {
        let res = send(&t.app, api(method, uri, &token, body)).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{method} {uri}");
    }

    // 管理员完成线下打款
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/billing/refunds/{refund_no}/complete"),
            &admin,
            Some(json!({"channel_refund_no": "OFF-DUP-1", "note": "已线下转账"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    // 重复完成报错
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/billing/refunds/{refund_no}/complete"),
            &admin,
            Some(json!({"channel_refund_no": "OFF-DUP-1", "note": "再来一次"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(order_of(&t.pool, &no2).await.status, "paid");
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/billing/refunds?status=done",
            &admin,
            None,
        ),
    )
    .await;
    let done = body_json(res).await;
    assert_eq!(done["refunds"].as_array().unwrap().len(), 1);

    // 首购特价单的重复付款：转续费被拒，只能退款
    let ts = chrono::Utc::now().timestamp();
    let out = pay(&t.pool, pay1, ts, "DUPH-DUP-0003", "payer", ts).await;
    assert!(matches!(out, MatchOutcome::Unmatched(_)), "{out:?}");
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no1}/claim/scan"),
            &token,
            None,
        ),
    )
    .await;
    let scanned = body_json(res).await;
    let cands = scanned["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 1);
    let cid = cands[0]["candidate_id"].as_i64().unwrap();
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no1}/duplicate"),
            &token,
            Some(json!({"candidate_id": cid, "trade_no": "DUPH-DUP-0003", "action": "renew"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("不符")
    );
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no1}/duplicate"),
            &token,
            Some(json!({"candidate_id": cid, "trade_no": "DUPH-DUP-0003", "action": "refund"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(order_of(&t.pool, &no1).await.status, "paid");
    let pending_refund_no: String = sqlx::query_scalar(
        "SELECT refund_no FROM billing_refunds WHERE order_no = ? AND status = 'pending'",
    )
    .bind(&no1)
    .fetch_one(&t.pool)
    .await
    .unwrap();

    // 运营任务：同步后应出现待打款退款任务（优先级 1），可人工标记完成
    billing_ops::sync_tasks(&t.pool, chrono::Utc::now().timestamp())
        .await
        .unwrap();
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/billing/tasks?status=open",
            &admin,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let tasks = body_json(res).await;
    let open = tasks["tasks"].as_array().unwrap();
    let refund_task = open
        .iter()
        .find(|x| x["kind"] == "refund" && x["ref_no"] == pending_refund_no)
        .unwrap_or_else(|| panic!("缺少退款任务: {open:?}"));
    assert_eq!(refund_task["priority"], 1);
    let task_id = refund_task["id"].as_i64().unwrap();
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/billing/tasks/{task_id}/done"),
            &admin,
            Some(json!({"note": "已核对"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = send(
        &t.app,
        api(
            "GET",
            "/api/app/admin/billing/tasks?status=open",
            &admin,
            None,
        ),
    )
    .await;
    assert!(body_json(res).await["tasks"].as_array().unwrap().is_empty());

    // 观测指标
    let res = send(
        &t.app,
        api("GET", "/api/app/admin/billing/metrics", &admin, None),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let m = body_json(res).await;
    assert_eq!(m["refunds_pending"], 1);
    assert_eq!(m["refunds_pending_amount_cents"], pay1);
    assert!(m["paid_orders_24h"].as_i64().unwrap() >= 3, "{m}");
    assert_eq!(m["partial_open"], 0);
    assert_eq!(m["daily_close_failed"], 0);

    // 管理端订单/待认领列表包含 P3 新字段
    let res = send(
        &t.app,
        api("GET", "/api/app/admin/billing/orders", &admin, None),
    )
    .await;
    let orders = body_json(res).await;
    let row = orders["orders"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["order_no"] == no2)
        .unwrap();
    assert!(row.get("partial_deadline").is_some());
    assert!(row.get("closed_at").is_some());
    assert_eq!(row["close_reason"], "");
    let res = send(
        &t.app,
        api("GET", "/api/app/admin/billing/unmatched", &admin, None),
    )
    .await;
    let unmatched = body_json(res).await;
    let u = unmatched["unmatched"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["trade_no"] == "DUPH-DUP-0002")
        .unwrap();
    assert!(u.get("resolved_by").is_some());
    assert_eq!(u["status"], "linked");
}

// ---------- 3. 认领边界：取消/过期可认领、7 天时限、partial 截止、状态拒绝、认领次数上限 ----------

#[tokio::test]
async fn scenario_claim_boundaries_and_state_guards() {
    let c = setup_mem().await;
    let now = 1_800_700_000_i64;

    // 3.1 取消订单可认领（少付 → partial）
    let t1 = seed_tenant(&c.pool, "b-cancel@example.com").await;
    let o1 = seed_order(&c.pool, t1, "k-c", now).await;
    sqlx::query(
        "UPDATE billing_orders SET status = 'cancelled', closed_at = ?, close_reason = 'user_cancel' \
         WHERE order_no = ?",
    )
    .bind(now + 5)
    .bind(&o1.order_no)
    .execute(&c.pool)
    .await
    .unwrap();
    let wrong1 = o1.pay_cents - 15;
    assert!(matches!(
        pay(&c.pool, wrong1, now + 10, "BC1", "p", now + 15).await,
        MatchOutcome::Unmatched(_)
    ));
    let cands = billing_claims::scan_candidates(&c.pool, t1, &o1.order_no, now + 60)
        .await
        .unwrap();
    assert_eq!(cands.len(), 1);
    let claimed = billing_claims::claim_payment(
        &c.pool,
        t1,
        &o1.order_no,
        cands[0].candidate_id,
        "BC1",
        now + 70,
    )
    .await
    .unwrap();
    assert_eq!(claimed.status, "partial");
    assert_eq!(claimed.paid_cents, wrong1);

    // 3.2 过期订单在 7 天内仍可认领
    let t2 = seed_tenant(&c.pool, "b-expired@example.com").await;
    let o2 = seed_order(&c.pool, t2, "k-e", now).await;
    billing::expire_orders(&c.pool, now + 601).await.unwrap();
    assert_eq!(order_of(&c.pool, &o2.order_no).await.status, "expired");
    let wrong2 = o2.pay_cents - 10;
    assert!(matches!(
        pay(&c.pool, wrong2, now + 300, "BE1", "p", now + 605).await,
        MatchOutcome::Unmatched(_)
    ));
    let scan_at = now + 2 * 86_400;
    let cands = billing_claims::scan_candidates(&c.pool, t2, &o2.order_no, scan_at)
        .await
        .unwrap();
    assert_eq!(cands.len(), 1);
    let claimed2 = billing_claims::claim_payment(
        &c.pool,
        t2,
        &o2.order_no,
        cands[0].candidate_id,
        "BE1",
        scan_at + 10,
    )
    .await
    .unwrap();
    assert_eq!(claimed2.status, "partial");

    // 3.3 超过订单过期后 7 天：扫描与认领都拒绝（用未认领的过期单，避免命中 partial 截止时间）
    let t2b = seed_tenant(&c.pool, "b-expired2@example.com").await;
    let o2b = seed_order(&c.pool, t2b, "k-e2", now).await;
    billing::expire_orders(&c.pool, now + 601).await.unwrap();
    let late = o2b.expires_at + billing::CLAIM_WINDOW_SECS + 1;
    let err = billing_claims::scan_candidates(&c.pool, t2b, &o2b.order_no, late)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("认领时限"), "{err}");
    let cid_late = unmatched_id(&c.pool, "BE1").await;
    let err = billing_claims::claim_payment(&c.pool, t2b, &o2b.order_no, cid_late, "BE1", late)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("认领时限"), "{err}");

    // 3.4 到账时间超过 7 天：即使订单级窗口未过也不能再认领 / 扫不出候选
    // 各场景复用同一到账时间，隔离随机尾款，避免少付金额恰好命中前面的订单。
    let c = setup_mem().await;
    let t3 = seed_tenant(&c.pool, "b-paiddate@example.com").await;
    let o3 = seed_order(&c.pool, t3, "k-p", now).await;
    let wrong3 = o3.pay_cents - 10;
    assert!(matches!(
        pay(&c.pool, wrong3, now - 20, "BE2", "p", now + 5).await,
        MatchOutcome::Unmatched(_)
    ));
    let paid_ts = now - 20;
    let scan_at = paid_ts + billing::CLAIM_WINDOW_SECS + 100;
    assert!(scan_at < o3.expires_at + billing::CLAIM_WINDOW_SECS);
    let cands = billing_claims::scan_candidates(&c.pool, t3, &o3.order_no, scan_at)
        .await
        .unwrap();
    assert!(cands.is_empty(), "超过到账 7 天不应再返回候选");
    let cid3 = unmatched_id(&c.pool, "BE2").await;
    let err = billing_claims::claim_payment(&c.pool, t3, &o3.order_no, cid3, "BE2", scan_at)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("7 天"), "{err}");

    // 3.5 超过部分付款补差截止时间：扫描与认领都拒绝
    let c = setup_mem().await;
    let t4 = seed_tenant(&c.pool, "b-deadline@example.com").await;
    let o4 = seed_order(&c.pool, t4, "k-d", now).await;
    let wrong4 = o4.pay_cents - 10;
    assert!(matches!(
        pay(&c.pool, wrong4, now + 10, "BD1", "p", now + 15).await,
        MatchOutcome::Unmatched(_)
    ));
    let cid4 = unmatched_id(&c.pool, "BD1").await;
    let partial4 = billing_claims::claim_payment(&c.pool, t4, &o4.order_no, cid4, "BD1", now + 20)
        .await
        .unwrap();
    let deadline = partial4.partial_deadline.unwrap();
    let err = billing_claims::scan_candidates(&c.pool, t4, &o4.order_no, deadline + 1)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("截止"), "{err}");
    let err = billing_claims::claim_payment(&c.pool, t4, &o4.order_no, cid4, "BD1", deadline + 1)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("截止"), "{err}");

    // 3.6 paid / refunded / closed_refund_due 状态拒绝认领
    let t5 = seed_tenant(&c.pool, "b-states@example.com").await;
    let o5 = seed_order(&c.pool, t5, "k-s1", now).await;
    assert_eq!(
        pay(&c.pool, o5.pay_cents, now + 10, "BS1", "p", now + 15).await,
        MatchOutcome::Paid(o5.order_no.clone())
    );
    // 同一交易号重复处理 → Duplicate
    let dup_txn = txn(o5.pay_cents, now + 10, "BS1", "p");
    assert_eq!(
        billing::process_transaction_with(&c.pool, &dup_txn, now + 20, &[])
            .await
            .unwrap(),
        MatchOutcome::Duplicate
    );
    let err = billing_claims::claim_payment(&c.pool, t5, &o5.order_no, 1, "", now + 30)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("重复付款"), "{err}");

    let o6 = seed_order(&c.pool, t5, "k-s2", now).await;
    sqlx::query("UPDATE billing_orders SET status = 'refunded' WHERE order_no = ?")
        .bind(&o6.order_no)
        .execute(&c.pool)
        .await
        .unwrap();
    let err = billing_claims::claim_payment(&c.pool, t5, &o6.order_no, 1, "", now + 30)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("不能认领"), "{err}");

    let o7 = seed_order(&c.pool, t5, "k-s3", now).await;
    sqlx::query("UPDATE billing_orders SET status = 'closed_refund_due' WHERE order_no = ?")
        .bind(&o7.order_no)
        .execute(&c.pool)
        .await
        .unwrap();
    let err = billing_claims::claim_payment(&c.pool, t5, &o7.order_no, 1, "", now + 30)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("不能认领"), "{err}");

    // 跨租户不能扫描别人订单
    let other = seed_tenant(&c.pool, "b-other@example.com").await;
    let err = billing_claims::scan_candidates(&c.pool, other, &o4.order_no, now + 60)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("订单不存在"), "{err}");

    // 3.7 单订单最多认领 3 次
    let c = setup_mem().await;
    let t6 = seed_tenant(&c.pool, "b-max@example.com").await;
    let o8 = seed_order(&c.pool, t6, "k-m", now).await;
    let mut ts = now + 10;
    let mut amount = o8.pay_cents - 30;
    let mut expect_paid = 0_i64;
    for i in 0..3 {
        let trade = format!("BM{}", i + 1);
        assert!(matches!(
            pay(&c.pool, amount, ts, &trade, "p", ts + 5).await,
            MatchOutcome::Unmatched(_)
        ));
        let cid = unmatched_id(&c.pool, &trade).await;
        let p = billing_claims::claim_payment(&c.pool, t6, &o8.order_no, cid, &trade, ts + 10)
            .await
            .unwrap();
        expect_paid += amount;
        assert_eq!(p.status, "partial");
        assert_eq!(p.paid_cents, expect_paid);
        assert_eq!(p.claim_count, i + 1);
        ts += 20;
        amount = 10;
    }
    assert!(matches!(
        pay(&c.pool, 5, ts, "BM4", "p", ts + 5).await,
        MatchOutcome::Unmatched(_)
    ));
    let err = billing_claims::claim_payment(&c.pool, t6, &o8.order_no, 99, "BM4", ts + 10)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("上限"), "{err}");
    assert_eq!(order_of(&c.pool, &o8.order_no).await.status, "partial");
}

// ---------- 4. 认领失败限流、成功清零（HTTP） ----------

#[tokio::test]
async fn scenario_claim_failure_limiter_and_success_clears() {
    let t = setup().await;

    // 4.1 连续 10 次失败后第 11 次 429
    let (_u1, token1) = setup_tenant(&t, "lim1@example.com").await;
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token1,
            Some(json!({"tier": "plus", "months": 1, "idem_key": "lim-1"})),
        ),
    )
    .await;
    let o = body_json(res).await;
    let no = o["order_no"].as_str().unwrap().to_string();
    let pay_cents = o["pay_cents"].as_i64().unwrap();
    let ts = chrono::Utc::now().timestamp();
    assert!(matches!(
        pay(&t.pool, pay_cents - 5, ts, "LIM-TRADE-0001", "p", ts).await,
        MatchOutcome::Unmatched(_)
    ));
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no}/claim/scan"),
            &token1,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let cid = body_json(res).await["candidates"][0]["candidate_id"]
        .as_i64()
        .unwrap();
    for i in 0..10 {
        let res = send(
            &t.app,
            api(
                "POST",
                &format!("/api/app/billing/orders/{no}/claim"),
                &token1,
                Some(json!({"candidate_id": cid, "trade_no": "00000000"})),
            ),
        )
        .await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "第 {i} 次失败");
    }
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no}/claim"),
            &token1,
            Some(json!({"candidate_id": cid, "trade_no": "00000000"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("失败次数过多")
    );
    assert_eq!(order_of(&t.pool, &no).await.status, "pending");

    // 4.2 成功认领清零失败计数：9 次失败 → 1 次成功 → 再 2 次失败仍是 400 而非 429
    // 避免第二笔转账的测试金额碰巧命中第一笔订单的随机尾数。
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no}/cancel"),
            &token1,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let (_u2, token2) = setup_tenant(&t, "lim2@example.com").await;
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token2,
            Some(json!({"tier": "plus", "months": 1, "idem_key": "lim-2"})),
        ),
    )
    .await;
    let o2 = body_json(res).await;
    let no2 = o2["order_no"].as_str().unwrap().to_string();
    let pay2 = o2["pay_cents"].as_i64().unwrap();
    let ts = chrono::Utc::now().timestamp();
    assert!(matches!(
        pay(&t.pool, pay2 - 5, ts, "LIM-TRADE-0002", "p", ts).await,
        MatchOutcome::Unmatched(_)
    ));
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no2}/claim/scan"),
            &token2,
            None,
        ),
    )
    .await;
    let cid2 = body_json(res).await["candidates"][0]["candidate_id"]
        .as_i64()
        .unwrap();
    for _ in 0..9 {
        let res = send(
            &t.app,
            api(
                "POST",
                &format!("/api/app/billing/orders/{no2}/claim"),
                &token2,
                Some(json!({"candidate_id": cid2, "trade_no": "00000000"})),
            ),
        )
        .await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }
    let tail = &"LIM-TRADE-0002"["LIM-TRADE-0002".len() - 8..];
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no2}/claim"),
            &token2,
            Some(json!({"candidate_id": cid2, "trade_no": tail})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["status"], "partial");
    for i in 0..2 {
        let res = send(
            &t.app,
            api(
                "POST",
                &format!("/api/app/billing/orders/{no2}/claim"),
                &token2,
                Some(json!({"candidate_id": cid2, "trade_no": "00000000"})),
            ),
        )
        .await;
        assert_eq!(
            res.status(),
            StatusCode::BAD_REQUEST,
            "清零后第 {} 次失败不应被封: {}",
            i + 1,
            body_text(res).await
        );
    }
}

// ---------- 5. 扫描失败限流成功清零（B17，HTTP） ----------

#[tokio::test]
async fn scenario_scan_failure_counter_cleared_on_success() {
    let t = setup().await;
    let (_u, token) = setup_tenant(&t, "scan-lim@example.com").await;
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/billing/orders",
            &token,
            Some(json!({"tier": "plus", "months": 1, "idem_key": "s-1"})),
        ),
    )
    .await;
    let no = body_json(res).await["order_no"]
        .as_str()
        .unwrap()
        .to_string();

    // 连续 9 次扫描不存在的订单：400，不封
    for i in 0..9 {
        let res = send(
            &t.app,
            api(
                "POST",
                "/api/app/billing/orders/NOPE000/claim/scan",
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "第 {i} 次");
    }
    // 成功扫描一次 → 清空计数
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/billing/orders/{no}/claim/scan"),
            &token,
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    // 再 9 次失败仍应是 400（若未清零会在第 10 次后 429）
    for i in 0..9 {
        let res = send(
            &t.app,
            api(
                "POST",
                "/api/app/billing/orders/NOPE000/claim/scan",
                &token,
                None,
            ),
        )
        .await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST, "清零后第 {i} 次");
    }
}

// ---------- 6. 手工兜底：link_unmatched 状态白名单 + reopen_unmatched_order ----------

#[tokio::test]
async fn scenario_manual_link_state_whitelist_and_reopen_order() {
    let c = setup_mem().await;
    let now = 1_800_000_100_i64;
    let t = seed_tenant(&c.pool, "manual@example.com").await;

    let o_paid = seed_order(&c.pool, t, "k-mp", now).await;
    let o_partial = seed_order(&c.pool, t, "k-mpa", now).await;
    let o_refunded = seed_order(&c.pool, t, "k-mr", now).await;
    let o_closed = seed_order(&c.pool, t, "k-mc", now).await;
    // 取消单放在独立租户上，避免前面已支付订单的订阅影响 starts_at 断言
    let t_link = seed_tenant(&c.pool, "manual-link@example.com").await;
    let o_cancel = seed_order(&c.pool, t_link, "k-mx", now).await;
    assert_eq!(
        pay(&c.pool, o_paid.pay_cents, now + 10, "MPAY", "p", now + 15).await,
        MatchOutcome::Paid(o_paid.order_no.clone())
    );
    for (order, status) in [
        (&o_partial, "partial"),
        (&o_refunded, "refunded"),
        (&o_closed, "closed_refund_due"),
        (&o_cancel, "cancelled"),
    ] {
        sqlx::query("UPDATE billing_orders SET status = ? WHERE order_no = ?")
            .bind(status)
            .bind(&order.order_no)
            .execute(&c.pool)
            .await
            .unwrap();
    }
    sqlx::query(
        "UPDATE billing_orders SET closed_at = ?, close_reason = 'user_cancel' WHERE order_no = ?",
    )
    .bind(now + 5)
    .bind(&o_cancel.order_no)
    .execute(&c.pool)
    .await
    .unwrap();

    let trans_dt = bj(now + 30);
    for (trade, order) in [
        ("ML-1", &o_paid),
        ("ML-2", &o_partial),
        ("ML-3", &o_refunded),
        ("ML-4", &o_closed),
        ("ML-5", &o_cancel),
    ] {
        sqlx::query(
            "INSERT INTO billing_unmatched_transactions \
             (channel, trade_no, amount_cents, trans_dt, other_account, reason, status, created_at, updated_at) \
             VALUES ('alipay_bill', ?, ?, ?, 'p', 'amount_mismatch', 'pending', ?, ?)",
        )
        .bind(trade)
        .bind(order.pay_cents)
        .bind(&trans_dt)
        .bind(now + 31)
        .bind(now + 31)
        .execute(&c.pool)
        .await
        .unwrap();
    }

    // 已付 / 部分付款 / 已退款 / 待退款 一律拒绝
    let err = membership_ops::link_unmatched(
        &c.pool,
        "admin",
        unmatched_id(&c.pool, "ML-1").await,
        &o_paid.order_no,
        "x",
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("已支付"), "{err}");
    let err = membership_ops::link_unmatched(
        &c.pool,
        "admin",
        unmatched_id(&c.pool, "ML-2").await,
        &o_partial.order_no,
        "x",
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("人工补齐"), "{err}");
    for (trade, order) in [("ML-3", &o_refunded), ("ML-4", &o_closed)] {
        let err = membership_ops::link_unmatched(
            &c.pool,
            "admin",
            unmatched_id(&c.pool, trade).await,
            &order.order_no,
            "x",
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("已退款或已关闭待退款"), "{err}");
    }
    assert_eq!(unmatched_status(&c.pool, "ML-1").await.0, "pending");

    // 取消订单可人工关联：写真实 paid_at 与 paid_cents
    membership_ops::link_unmatched(
        &c.pool,
        "admin",
        unmatched_id(&c.pool, "ML-5").await,
        &o_cancel.order_no,
        "用户申诉取消单",
    )
    .await
    .unwrap();
    let paid = order_of(&c.pool, &o_cancel.order_no).await;
    assert_eq!(paid.status, "paid");
    assert_eq!(paid.paid_cents, o_cancel.pay_cents);
    assert_eq!(paid.paid_at, Some(now + 30));
    assert_eq!(paid.pay_trade_no, "ML-5");
    let (ustatus, resolved_by, linked): (String, String, String) =
        sqlx::query_as(
            "SELECT status, resolved_by, linked_order_no FROM billing_unmatched_transactions WHERE trade_no = 'ML-5'",
        )
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(ustatus, "linked");
    assert_eq!(resolved_by, "admin");
    assert_eq!(linked, o_cancel.order_no);
    let (starts_at,): (i64,) = sqlx::query_as(
        "SELECT starts_at FROM subscriptions WHERE tenant_id = ? AND source_ref = ?",
    )
    .bind(t_link.0)
    .bind(&o_cancel.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(starts_at, now + 30, "订阅从真实到账时间起算");

    // 补开订单：paid_cents / paid_at / 首购资格恢复
    let t2 = seed_tenant(&c.pool, "reopen@example.com").await;
    let reopen_dt = bj(now + 5);
    sqlx::query(
        "INSERT INTO billing_unmatched_transactions \
         (channel, trade_no, amount_cents, trans_dt, other_account, reason, status, created_at, updated_at) \
         VALUES ('alipay_bill', 'RPO1', 150, ?, '', 'amount_mismatch', 'pending', ?, ?)",
    )
    .bind(&reopen_dt)
    .bind(now + 20)
    .bind(now + 20)
    .execute(&c.pool)
    .await
    .unwrap();
    let rid = unmatched_id(&c.pool, "RPO1").await;
    let new_no = membership_ops::reopen_unmatched_order(
        &c.pool,
        "admin",
        rid,
        t2.0,
        Tier::Starter,
        1,
        "补开订单",
    )
    .await
    .unwrap();
    let ro = order_of(&c.pool, &new_no).await;
    assert_eq!(ro.status, "paid");
    assert_eq!(ro.paid_cents, 150);
    assert_eq!(ro.pay_cents, 150);
    assert_eq!(ro.paid_at, Some(now + 5));
    assert_eq!(ro.price_kind, "first");
    let (ustatus, resolved_by): (String, String) = sqlx::query_as(
        "SELECT status, resolved_by FROM billing_unmatched_transactions WHERE id = ?",
    )
    .bind(rid)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(ustatus, "linked");
    assert_eq!(resolved_by, "admin");
    let err = membership_ops::reopen_unmatched_order(
        &c.pool,
        "admin",
        rid,
        t2.0,
        Tier::Starter,
        1,
        "重复补开",
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("已处理"), "{err}");
    // 补开的首购单占用首购资格
    let next = billing::create_order(&c.pool, t2, Tier::Starter, 1, "k-next", now + 100)
        .await
        .unwrap();
    assert_eq!(next.price_kind, "regular");
}

// ---------- 7. 申诉：管理员交易号优先、伪造拒绝、退款按实付（含多付） ----------

#[tokio::test]
async fn scenario_appeal_admin_trade_no_priority_and_refund_uses_paid_cents() {
    let c = setup_mem().await;
    let now = 1_800_800_000_i64;

    // 7.1 用户申诉填的是别人的待认领交易号；管理员传入核对后的交易号 → 必须用管理员的
    let t1 = seed_tenant(&c.pool, "ap1@example.com").await;
    let o1 = billing::create_order(&c.pool, t1, Tier::Plus, 1, "k-a1", now)
        .await
        .unwrap();
    let paid_ts = o1.expires_at + 60;
    assert!(matches!(
        pay(&c.pool, o1.pay_cents, paid_ts, "APX", "payer", paid_ts + 10).await,
        MatchOutcome::Unmatched(_)
    ));
    // 另一笔无关待认领流水（用户申诉里误填了它）
    assert!(matches!(
        pay(&c.pool, 500, now + 20, "APY", "other", now + 25).await,
        MatchOutcome::Unmatched(_)
    ));
    let appeal = billing_appeals::submit(
        &c.pool,
        t1,
        NewAppeal {
            kind: "not_credited",
            order_no: &o1.order_no,
            trade_no: "APY",
            paid_at: "",
            reason: "付了没到账",
        },
        now + 100,
    )
    .await
    .unwrap();
    let done = billing_appeals::resolve_approve(
        &c.pool,
        "admin",
        appeal.id,
        &o1.order_no,
        0,
        "",
        "APX",
        "核对后补单",
        now + 200,
    )
    .await
    .unwrap();
    assert_eq!(done.status, "resolved");
    let paid = order_of(&c.pool, &o1.order_no).await;
    assert_eq!(paid.status, "paid");
    assert_eq!(paid.pay_trade_no, "APX");
    assert_eq!(paid.paid_cents, o1.pay_cents);
    assert_eq!(paid.paid_at, Some(paid_ts));
    assert_eq!(unmatched_status(&c.pool, "APX").await.0, "linked");
    assert_eq!(
        unmatched_status(&c.pool, "APY").await.0,
        "pending",
        "用户误填的交易号不能被关联"
    );

    // 7.2 付款申诉回退到用户交易号时，伪造交易号必须拒绝，订单与申诉状态不变
    let t3 = seed_tenant(&c.pool, "ap3@example.com").await;
    let o3 = billing::create_order(&c.pool, t3, Tier::Starter, 1, "k-a3", now)
        .await
        .unwrap();
    let a3 = billing_appeals::submit(
        &c.pool,
        t3,
        NewAppeal {
            kind: "not_credited",
            order_no: &o3.order_no,
            trade_no: "FORGED-0001",
            paid_at: "",
            reason: "核对",
        },
        now + 100,
    )
    .await
    .unwrap();
    let err = billing_appeals::resolve_approve(
        &c.pool,
        "admin",
        a3.id,
        &o3.order_no,
        0,
        "",
        "",
        "核对",
        now + 300,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("不在账务"), "{err}");
    assert_eq!(order_of(&c.pool, &o3.order_no).await.status, "pending");
    let a3_status: String = sqlx::query_scalar("SELECT status FROM billing_appeals WHERE id = ?")
        .bind(a3.id)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(a3_status, "pending");

    // 7.3 多付订单的退款申请按实付 paid_cents 全额退，并撤销权益
    let t2 = seed_tenant(&c.pool, "ap2@example.com").await;
    let o2 = billing::create_order(&c.pool, t2, Tier::Plus, 1, "k-a2", now)
        .await
        .unwrap();
    let over = o2.pay_cents + 40;
    assert!(matches!(
        pay(&c.pool, over, now + 10, "APOV", "payer2", now + 15).await,
        MatchOutcome::Unmatched(_)
    ));
    let cands = billing_claims::scan_candidates(&c.pool, t2, &o2.order_no, now + 20)
        .await
        .unwrap();
    let settled = billing_claims::claim_payment(
        &c.pool,
        t2,
        &o2.order_no,
        cands[0].candidate_id,
        "APOV",
        now + 30,
    )
    .await
    .unwrap();
    assert_eq!(settled.status, "paid");
    assert_eq!(settled.paid_cents, over);
    assert_eq!(settled.overpay_cents, 40);
    let a2 = billing_appeals::submit(
        &c.pool,
        t2,
        NewAppeal {
            kind: "refund_request",
            order_no: &o2.order_no,
            trade_no: "",
            paid_at: "",
            reason: "不需要了",
        },
        now + 40,
    )
    .await
    .unwrap();
    let done2 = billing_appeals::resolve_approve(
        &c.pool,
        "admin",
        a2.id,
        "",
        0,
        "",
        "",
        "同意退款",
        now + 50,
    )
    .await
    .unwrap();
    assert_eq!(done2.status, "resolved");
    assert!(!done2.refund_no.is_empty());
    assert_eq!(order_of(&c.pool, &o2.order_no).await.status, "refunded");
    let (amount, status, source, trade_no): (i64, String, String, String) = sqlx::query_as(
        "SELECT amount_cents, status, source, trade_no FROM billing_refunds WHERE refund_no = ?",
    )
    .bind(&done2.refund_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(amount, over, "退款金额应含多付的 40 分");
    assert_eq!(status, "done");
    assert_eq!(source, "manual");
    assert_eq!(trade_no, "APOV");
    let sub_status: String = sqlx::query_scalar(
        "SELECT status FROM subscriptions WHERE tenant_id = ? AND source_ref = ?",
    )
    .bind(t2.0)
    .bind(&o2.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(sub_status, "cancelled");
    let events: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM membership_events WHERE tenant_id = ? AND kind = 'refund'",
    )
    .bind(t2.0)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(events, 1);
}

// ---------- 8. 补差账号降级、账号不一致、报价过期竞态、超时报价后的人工/自助兜底 ----------

async fn open_partial(
    pool: &SqlitePool,
    t: TenantId,
    now: i64,
    key: &str,
    trade: &str,
    payer: &str,
    delta: i64,
) -> (Order, i64) {
    let o = seed_order(pool, t, key, now).await;
    let wrong = o.pay_cents - delta;
    let out = pay(pool, wrong, now + 10, trade, payer, now + 15).await;
    assert!(
        matches!(out, MatchOutcome::Unmatched(_)),
        "应为待认领: {out:?}"
    );
    let cid = unmatched_id(pool, trade).await;
    let p = billing_claims::claim_payment(pool, t, &o.order_no, cid, trade, now + 20)
        .await
        .unwrap();
    assert_eq!(p.status, "partial");
    (p, wrong)
}

#[tokio::test]
async fn scenario_topup_payer_degrade_mismatch_refresh_race_and_windows() {
    let c = setup_mem().await;
    let now = 1_800_500_000_i64;

    // 8.1 认领流水与补差流水付款账号都为空 → 降级为唯一金额 + 时间窗自动结算（B10）
    let t1 = seed_tenant(&c.pool, "dg1@example.com").await;
    let (p1, wrong1) = open_partial(&c.pool, t1, now, "k1", "DG1", "", 10).await;
    let topup1 = p1.topup_cents;
    assert_eq!(
        pay(&c.pool, topup1, now + 30, "DGT1", "", now + 35).await,
        MatchOutcome::Paid(p1.order_no.clone())
    );
    let o = order_of(&c.pool, &p1.order_no).await;
    assert_eq!(o.status, "paid");
    assert_eq!(o.paid_cents, wrong1 + topup1);
    assert_eq!(o.pay_trade_no, "DGT1");

    // 8.2 补差流水账号为空、认领账号非空 → 降级自动结算
    let t2 = seed_tenant(&c.pool, "dg2@example.com").await;
    let (p2, _) = open_partial(&c.pool, t2, now, "k2", "DG2", "payerD", 10).await;
    assert_eq!(
        pay(&c.pool, p2.topup_cents, now + 30, "DGT2", "", now + 35).await,
        MatchOutcome::Paid(p2.order_no.clone())
    );

    // 8.3 认领账号为空、补差流水有账号 → 降级自动结算
    let t3 = seed_tenant(&c.pool, "dg3@example.com").await;
    let (p3, _) = open_partial(&c.pool, t3, now, "k3", "DG3", "", 10).await;
    assert_eq!(
        pay(
            &c.pool,
            p3.topup_cents,
            now + 30,
            "DGT3",
            "stranger",
            now + 35
        )
        .await,
        MatchOutcome::Paid(p3.order_no.clone())
    );

    // 8.4 两边账号都非空且不一致 → 不自动结算，转待认领 payer_mismatch
    let t4 = seed_tenant(&c.pool, "dg4@example.com").await;
    let (p4, _) = open_partial(&c.pool, t4, now, "k4", "DG4", "payerA", 10).await;
    let out = pay(
        &c.pool,
        p4.topup_cents,
        now + 30,
        "DGT4",
        "payerB",
        now + 35,
    )
    .await;
    assert!(matches!(out, MatchOutcome::Unmatched(_)));
    let (reason,): (String,) =
        sqlx::query_as("SELECT reason FROM billing_unmatched_transactions WHERE trade_no = 'DGT4'")
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(reason, "payer_mismatch");
    assert_eq!(order_of(&c.pool, &p4.order_no).await.status, "partial");

    // 8.5 报价过期后刷新（B12）：旧金额在途付款不误结算也不挡新报价，新金额可自动结算
    let t5 = seed_tenant(&c.pool, "dg5@example.com").await;
    let (p5, wrong5) = open_partial(&c.pool, t5, now, "k5", "DG5", "payerE", 10).await;
    let old_topup = p5.topup_cents;
    let t_ref = now + 20 + billing::TOPUP_TTL_SECS + 5;
    let refreshed = billing_claims::refresh_topup(&c.pool, t5, &p5.order_no, t_ref)
        .await
        .unwrap();
    assert_ne!(refreshed.topup_cents, old_topup);
    assert_eq!(
        refreshed.topup_expires_at,
        Some(t_ref + billing::TOPUP_TTL_SECS)
    );
    // 旧报价金额在刷新后到账：不命中新报价，保持待补差
    let out = pay(
        &c.pool,
        old_topup,
        t_ref + 10,
        "DGT5OLD",
        "payerE",
        t_ref + 20,
    )
    .await;
    assert!(matches!(out, MatchOutcome::Unmatched(_)), "{out:?}");
    assert_eq!(order_of(&c.pool, &p5.order_no).await.status, "partial");
    // 按新报价付款 → 自动结算
    assert_eq!(
        pay(
            &c.pool,
            refreshed.topup_cents,
            t_ref + 30,
            "DGT5NEW",
            "payerE",
            t_ref + 40
        )
        .await,
        MatchOutcome::Paid(p5.order_no.clone())
    );
    let o5 = order_of(&c.pool, &p5.order_no).await;
    assert_eq!(o5.paid_cents, wrong5 + refreshed.topup_cents);
    assert_eq!(o5.overpay_cents, o5.paid_cents - o5.pay_cents);

    // 8.6 报价过期后到账（仍在补差截止内）：不自动结算 → 管理员人工补齐
    let t6 = seed_tenant(&c.pool, "dg6@example.com").await;
    let (p6, _) = open_partial(&c.pool, t6, now, "k6", "DG6", "payerF", 10).await;
    let ts_late = now + 20 + billing::TOPUP_TTL_SECS + 100;
    let out = pay(
        &c.pool,
        p6.topup_cents,
        ts_late,
        "DGT6",
        "payerF",
        ts_late + 10,
    )
    .await;
    assert!(matches!(out, MatchOutcome::Unmatched(_)), "{out:?}");
    let (reason,): (String,) =
        sqlx::query_as("SELECT reason FROM billing_unmatched_transactions WHERE trade_no = 'DGT6'")
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(reason, "amount_mismatch");
    assert_eq!(order_of(&c.pool, &p6.order_no).await.status, "partial");
    billing_ops::settle_partial_manual(
        &c.pool,
        "admin@example.com",
        &p6.order_no,
        "DGT6",
        "报价过期后到账核对",
        ts_late + 50,
    )
    .await
    .unwrap();
    let o6 = order_of(&c.pool, &p6.order_no).await;
    assert_eq!(o6.status, "paid");
    assert_eq!(o6.pay_trade_no, "DGT6");
    assert_eq!(o6.paid_at, Some(ts_late));
    assert_eq!(unmatched_status(&c.pool, "DGT6").await.0, "linked");

    // 8.7 报价过期后到账：用户扫描 partial 订单再次认领可自助直接结算
    let t7 = seed_tenant(&c.pool, "dg7@example.com").await;
    let (p7, _) = open_partial(&c.pool, t7, now, "k7", "DG7", "payerG", 10).await;
    let remaining7 = p7.pay_cents - p7.paid_cents;
    let ts_late7 = now + 20 + billing::TOPUP_TTL_SECS + 100;
    let out = pay(
        &c.pool,
        p7.topup_cents,
        ts_late7,
        "DGT7",
        "payerG",
        ts_late7 + 10,
    )
    .await;
    assert!(matches!(out, MatchOutcome::Unmatched(_)), "{out:?}");
    let cands = billing_claims::scan_candidates(&c.pool, t7, &p7.order_no, ts_late7 + 20)
        .await
        .unwrap();
    // 待认领池是全局的：其他租户遗留的同额流水也会出现在候选里，按本笔金额+时间定位
    let hit = cands
        .iter()
        .find(|c| c.amount_cents == p7.topup_cents && c.paid_at == ts_late7)
        .unwrap_or_else(|| panic!("未找到 DGT7 对应候选: {cands:?}"));
    let settled7 = billing_claims::claim_payment(
        &c.pool,
        t7,
        &p7.order_no,
        hit.candidate_id,
        "DGT7",
        ts_late7 + 30,
    )
    .await
    .unwrap();
    assert_eq!(settled7.status, "paid");
    assert_eq!(settled7.overpay_cents, p7.topup_cents - remaining7);
    assert_eq!(settled7.claim_count, 2);
}

// ---------- 9. 日终：前一日漏单自动补结算（真实签名流程） ----------

async fn spawn_bill_gateway(private: rsa::RsaPrivateKey, node: Value) -> String {
    let app = Router::new().route(
        "/gateway.do",
        get(move || {
            let private = private.clone();
            let node = node.clone();
            async move {
                let body = billing::testkit::sign_response(
                    &private,
                    "alipay_data_bill_accountlog_query_response",
                    &node,
                );
                axum::http::Response::builder()
                    .status(200)
                    .header("content-type", "application/json")
                    .body(axum::body::Body::from(body))
                    .unwrap()
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}/gateway.do")
}

#[tokio::test]
async fn scenario_daily_close_settles_yesterday_missed_payment() {
    let c = setup_mem().await;
    let real_now = chrono::Utc::now().timestamp();
    let (yday, y_start, y_end) = billing_daily_close::previous_day_window(&c.pool, real_now)
        .await
        .unwrap();
    let t = seed_tenant(&c.pool, "dc-e2e@example.com").await;
    // 昨日中午下单，付款发生在有效期内（+30 秒），但当时没查到，留到日终
    let order_now = y_start + 3600;
    let o = billing::create_order(&c.pool, t, Tier::Starter, 1, "k-dc", order_now)
        .await
        .unwrap();
    let pay_ts = order_now + 30;
    assert!(pay_ts <= o.expires_at);

    let a = billing::testkit::test_alipay("");
    let node = json!({
        "code": "10000",
        "msg": "Success",
        "total_size": "1",
        "detail_list": [{
            "account_log_id": "log-dc-1",
            "alipay_order_no": "DCE2E-0001",
            "merchant_order_no": "",
            "direction": "收入",
            "trans_amount": yuan(o.pay_cents),
            "trans_dt": bj(pay_ts),
            "other_account": "**冰(784***@qq.com)",
            "type": "交易"
        }]
    });
    let gateway = spawn_bill_gateway(a.private, node).await;
    let mut cfg = a.cfg;
    cfg.gateway = gateway;

    let run_at = y_end + billing_daily_close::GRACE_SECS + 10;
    let last = billing_daily_close::run_if_due(&c.pool, Some(&cfg), run_at)
        .await
        .unwrap()
        .expect("应执行昨日日终");
    assert_eq!(last.day, yday);
    assert_eq!(last.status, "done");
    assert_eq!(last.attempts, 1);
    assert_eq!(last.fetched, 1);
    assert_eq!(last.paid, 1, "前一日有效期内漏单应自动补结算");
    assert_eq!(last.unmatched, 0);
    assert_eq!(last.alerts, "");

    let paid = order_of(&c.pool, &o.order_no).await;
    assert_eq!(paid.status, "paid");
    assert_eq!(paid.paid_at, Some(pay_ts));
    assert_eq!(paid.paid_cents, o.pay_cents);
    assert_eq!(paid.pay_trade_no, "DCE2E-0001");
    let (starts_at,): (i64,) = sqlx::query_as(
        "SELECT starts_at FROM subscriptions WHERE tenant_id = ? AND source_ref = ?",
    )
    .bind(t.0)
    .bind(&o.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(starts_at, pay_ts, "权益从真实到账时间起算");
    let ev: String =
        sqlx::query_scalar("SELECT outcome FROM payment_events WHERE trade_no = 'DCE2E-0001'")
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(ev, "matched");
    // 同一天再次调度不应重复查账
    let again = billing_daily_close::run_if_due(&c.pool, Some(&cfg), run_at + 30)
        .await
        .unwrap();
    assert!(again.is_none(), "已完成日期不再重跑");

    // 未配置支付宝查账参数：记录 skipped，不重试
    let c2 = setup_mem().await;
    let (d2, s2, e2) = billing_daily_close::previous_day_window(&c2.pool, real_now)
        .await
        .unwrap();
    let skipped = billing_daily_close::run_for_day(&c2.pool, None, &d2, s2, e2, real_now)
        .await
        .unwrap();
    assert_eq!(skipped.status, "skipped");
    assert_eq!(skipped.attempts, 1);
    assert!(!skipped.alipay_checked);
    assert!(skipped.alerts.contains("未配置"));
    let due =
        billing_daily_close::run_if_due(&c2.pool, None, e2 + billing_daily_close::GRACE_SECS + 10)
            .await
            .unwrap();
    assert!(due.is_none(), "跳过日不算待重试");
}

// ---------- 10. 日终失败重试 → 运营任务创建与自动关闭 ----------

#[tokio::test]
async fn scenario_daily_close_failure_retry_and_task_lifecycle() {
    let c = setup_mem().await;
    let real_now = chrono::Utc::now().timestamp();
    let (yday, _y_start, y_end) = billing_daily_close::previous_day_window(&c.pool, real_now)
        .await
        .unwrap();
    let a = billing::testkit::test_alipay("");

    let fail_node = json!({
        "code": "40004",
        "msg": "Business Failed",
        "sub_msg": "timeout"
    });
    let fail_url = spawn_bill_gateway(a.private.clone(), fail_node).await;
    let mut fail_cfg = a.cfg.clone();
    fail_cfg.gateway = fail_url;

    let first = billing_daily_close::run_if_due(
        &c.pool,
        Some(&fail_cfg),
        y_end + billing_daily_close::GRACE_SECS + 10,
    )
    .await
    .unwrap()
    .expect("应记录失败");
    assert_eq!(first.day, yday);
    assert_eq!(first.status, "failed");
    assert_eq!(first.attempts, 1);
    assert!(!first.alipay_checked);
    assert!(first.alerts.contains("失败"), "{}", first.alerts);
    assert!(first.alerts.contains("40004"), "{}", first.alerts);

    // 失败日派生运营任务（优先级 1）
    billing_ops::sync_tasks(&c.pool, real_now).await.unwrap();
    let tasks = billing_ops::list_tasks(&c.pool, "open", 50).await.unwrap();
    let task = tasks
        .iter()
        .find(|x| x.kind == "daily_close" && x.ref_no == yday)
        .unwrap_or_else(|| panic!("缺少日终失败任务: {tasks:?}"));
    assert_eq!(task.priority, 1);
    let m = billing_ops::metrics(&c.pool, real_now).await.unwrap();
    assert_eq!(m["daily_close_failed"], 1);

    // 下一次调度自动重试：成功后天终任务自动关闭
    let ok_node = json!({
        "code": "10000",
        "msg": "Success",
        "total_size": "0",
        "detail_list": []
    });
    let ok_url = spawn_bill_gateway(a.private.clone(), ok_node).await;
    let mut ok_cfg = a.cfg.clone();
    ok_cfg.gateway = ok_url;
    let second = billing_daily_close::run_if_due(
        &c.pool,
        Some(&ok_cfg),
        y_end + billing_daily_close::GRACE_SECS + 120,
    )
    .await
    .unwrap()
    .expect("应重试失败日");
    assert_eq!(second.day, yday);
    assert_eq!(second.status, "done");
    assert_eq!(second.attempts, 2, "失败重试累计次数");
    assert!(second.alipay_checked);
    assert_eq!(second.alerts, "");

    billing_ops::sync_tasks(&c.pool, real_now + 1)
        .await
        .unwrap();
    let resolved: String = sqlx::query_scalar(
        "SELECT status FROM billing_ops_tasks WHERE kind = 'daily_close' AND ref_no = ?",
    )
    .bind(&yday)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(resolved, "auto_resolved");
    let m2 = billing_ops::metrics(&c.pool, real_now + 1).await.unwrap();
    assert_eq!(m2["daily_close_failed"], 0);
    assert_eq!(m2["tasks_open"], 0);
}

// ---------- 11. 账务明细分页不完整必须报错且不落任何状态（B16） ----------

#[tokio::test]
async fn scenario_incomplete_account_log_is_rejected_without_side_effects() {
    let c = setup_mem().await;
    let real_now = chrono::Utc::now().timestamp();
    let t = seed_tenant(&c.pool, "inc@example.com").await;
    let o = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-inc", real_now)
        .await
        .unwrap();
    let a = billing::testkit::test_alipay("");
    let node = json!({
        "code": "10000",
        "msg": "Success",
        "total_size": "2",
        "detail_list": [{
            "account_log_id": "log-inc-1",
            "alipay_order_no": "INC-0001",
            "merchant_order_no": "",
            "direction": "收入",
            "trans_amount": yuan(o.pay_cents),
            "trans_dt": bj(real_now + 2),
            "other_account": "payer",
            "type": "交易"
        }]
    });
    let gateway = spawn_bill_gateway(a.private, node).await;
    let mut cfg = a.cfg;
    cfg.gateway = gateway;
    let err = billing::reconcile_once(&c.pool, &cfg, real_now + 30)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("账务明细不完整"), "{err}");
    assert_eq!(order_of(&c.pool, &o.order_no).await.status, "pending");
    let events: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM payment_events")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(events, 0, "不完整账务不得写入任何支付事件");
    let unmatched: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM billing_unmatched_transactions")
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(unmatched, 0);
}

// ---------- 12. 退款撤销含续费回馈的订阅并保留剩余有效订阅 ----------

#[tokio::test]
async fn scenario_refund_revokes_renewal_bonus_and_keeps_other_subscription() {
    let c = setup_mem().await;
    let now = chrono::Utc::now().timestamp();
    let t = seed_tenant(&c.pool, "bonus@example.com").await;

    // 先给一个 2 天后到期的有效订阅，使下一单落在「到期前 7 天内」触发 15 天续费回馈
    let (g_start, g_end) = {
        let mut conn = c.pool.acquire().await.unwrap();
        billing::grant_subscription(
            &mut conn,
            GrantSpec {
                tenant_id: t.0,
                tier: Tier::Plus,
                source: "grant",
                source_ref: "g-near",
                base: 0,
                days: 2,
                months: 0,
                now,
            },
        )
        .await
        .unwrap()
    };
    assert!(g_end > g_start);

    let o = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-bonus", now)
        .await
        .unwrap();
    let pay_ts = now + 5;
    assert_eq!(
        pay(
            &c.pool,
            o.pay_cents,
            pay_ts,
            "BONUS-0001",
            "payer",
            pay_ts + 5
        )
        .await,
        MatchOutcome::Paid(o.order_no.clone())
    );
    // 订单 O 产生 purchase + renewal 回馈两段订阅
    let purchase: Option<(String, i64, i64)> = sqlx::query_as(
        "SELECT status, starts_at, ends_at FROM subscriptions \
         WHERE tenant_id = ? AND source = 'purchase' AND source_ref = ?",
    )
    .bind(t.0)
    .bind(&o.order_no)
    .fetch_optional(&c.pool)
    .await
    .unwrap();
    let (p_status, p_start, p_end) = purchase.expect("应发放购买订阅");
    assert_eq!(p_status, "active");
    assert_eq!(p_start, g_end, "购买订阅接在原有效期后");
    let bonus: Option<(String, i64, i64)> = sqlx::query_as(
        "SELECT status, starts_at, ends_at FROM subscriptions \
         WHERE tenant_id = ? AND source = 'renewal' AND source_ref = ?",
    )
    .bind(t.0)
    .bind(format!("renewal:{}", o.order_no))
    .fetch_optional(&c.pool)
    .await
    .unwrap();
    let (b_status, b_start, b_end) = bonus.expect("到期前 7 天内续费应发放回馈订阅");
    assert_eq!(b_status, "active");
    assert_eq!(b_start, p_end);
    assert_eq!(b_end, p_end + 15 * 86_400);

    // 退款：购买订阅与续费回馈一并取消；无关的 grant 订阅保留有效
    let refund_no = membership_ops::record_refund(
        &c.pool,
        "admin",
        &o.order_no,
        o.pay_cents,
        "OFF-BONUS",
        "退续费单",
    )
    .await
    .unwrap();
    assert!(!refund_no.is_empty());
    assert_eq!(order_of(&c.pool, &o.order_no).await.status, "refunded");
    let p_after: String = sqlx::query_scalar(
        "SELECT status FROM subscriptions WHERE tenant_id = ? AND source = 'purchase' AND source_ref = ?",
    )
    .bind(t.0)
    .bind(&o.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(p_after, "cancelled");
    let b_after: String = sqlx::query_scalar(
        "SELECT status FROM subscriptions WHERE tenant_id = ? AND source = 'renewal' AND source_ref = ?",
    )
    .bind(t.0)
    .bind(format!("renewal:{}", o.order_no))
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(b_after, "cancelled", "续费回馈订阅必须一并撤销");
    let (g_status, g_end_after): (String, i64) = sqlx::query_as(
        "SELECT status, ends_at FROM subscriptions WHERE tenant_id = ? AND source = 'grant' AND source_ref = 'g-near'",
    )
    .bind(t.0)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(g_status, "active", "无关的有效订阅不受影响");
    assert_eq!(g_end_after, g_end, "剩余订阅保留原有到期时间");

    // 退款后仅剩原 grant 订阅，结束后降为 Free
    let now2 = chrono::Utc::now().timestamp();
    assert_eq!(
        membership::effective_tier(&c.pool, t, now2).await.unwrap(),
        Tier::Plus,
        "剩余 grant 订阅仍有效"
    );
    assert_eq!(
        membership::effective_tier(&c.pool, t, g_end + 1)
            .await
            .unwrap(),
        Tier::Free,
        "被撤销的购买与回馈时长不应残留"
    );
}

async fn setup_mem() -> Ctx {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::connect(&dir.path().join("scenarios.db")).await.unwrap();
    Ctx { _dir: dir, pool }
}

struct Ctx {
    _dir: tempfile::TempDir,
    pool: SqlitePool,
}
