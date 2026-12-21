//! P3 验收：按到账时间统一匹配（含取消单/迟到）、补差短路回归、重复付款转续费/退款、
//! 退款权益重算、日终失败重试与漏天补跑、运营任务队列。

mod common;

use common::*;
use serde_json::json;
use timerbox_cloud::billing::{self, BillTxn, MatchOutcome, Order};
use timerbox_cloud::billing_claims;
use timerbox_cloud::billing_daily_close;
use timerbox_cloud::billing_ops;
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::membership_ops;

struct Ctx {
    _dir: tempfile::TempDir,
    pool: SqlitePool,
}

async fn setup() -> Ctx {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::connect(&dir.path().join("auto.db")).await.unwrap();
    Ctx { _dir: dir, pool }
}

async fn tenant(pool: &SqlitePool, email: &str) -> TenantId {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO tenants (email,password_hash,plan,created_at) VALUES (?, 'x', 'free', 0) RETURNING id",
    )
    .bind(email)
    .fetch_one(pool)
    .await
    .unwrap();
    TenantId(id)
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

async fn send_payment(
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

async fn sub_count(pool: &SqlitePool, tenant_id: i64) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ? AND status = 'active'",
    )
    .bind(tenant_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn cancelled_order_payment_within_validity_auto_settles() {
    let c = setup().await;
    let t = tenant(&c.pool, "cx@example.com").await;
    let now = 1_800_000_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-cancel", now)
        .await
        .unwrap();
    // 用户取消/被新单关闭后仍按旧码付款（付款时间在原有效期内）→ 自动结算
    sqlx::query(
        "UPDATE billing_orders SET status = 'cancelled', closed_at = ?, close_reason = 'user_cancel' \
         WHERE order_no = ?",
    )
    .bind(now + 5)
    .bind(&order.order_no)
    .execute(&c.pool)
    .await
    .unwrap();
    let out = send_payment(
        &c.pool,
        order.pay_cents,
        now + 30,
        "2026122122001400000000CAN1",
        "payer",
        now + 60,
    )
    .await;
    assert_eq!(out, MatchOutcome::Paid(order.order_no.clone()));
    let paid = order_of(&c.pool, &order.order_no).await;
    assert_eq!(paid.status, "paid");
    assert_eq!(paid.paid_cents, order.pay_cents);
    assert_eq!(paid.paid_at, Some(now + 30));
}

#[tokio::test]
async fn link_unmatched_uses_real_paid_at_and_writes_paid_cents() {
    let c = setup().await;
    let t = tenant(&c.pool, "lu@example.com").await;
    let now = 1_800_000_100_i64;
    let order = billing::create_order(&c.pool, t, Tier::Starter, 1, "k-link", now)
        .await
        .unwrap();
    let trans_dt = bj(now + 20);
    sqlx::query(
        "INSERT INTO billing_unmatched_transactions \
         (channel, trade_no, amount_cents, trans_dt, other_account, reason, status, created_at, updated_at) \
         VALUES ('alipay_bill', 'LINKD1', ?, ?, 'payer', 'amount_mismatch', 'pending', ?, ?)",
    )
    .bind(order.pay_cents)
    .bind(&trans_dt)
    .bind(now + 25)
    .bind(now + 25)
    .execute(&c.pool)
    .await
    .unwrap();
    let id = unmatched_id(&c.pool, "LINKD1").await;
    membership_ops::link_unmatched(&c.pool, "admin", id, &order.order_no, "人工核对")
        .await
        .unwrap();
    let paid = order_of(&c.pool, &order.order_no).await;
    assert_eq!(paid.status, "paid");
    assert_eq!(paid.paid_cents, order.pay_cents);
    assert_eq!(paid.paid_at, Some(now + 20), "应使用真实到账时间");
    let (starts_at,): (i64,) = sqlx::query_as(
        "SELECT starts_at FROM subscriptions WHERE tenant_id = ? AND source_ref = ?",
    )
    .bind(t.0)
    .bind(&order.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(starts_at, now + 20);
}

/// 回归 B5：旧 partial 的补差报价已过期，新订单复用了同一金额；新订单付款必须正常结算。
#[tokio::test]
async fn expired_topup_amount_does_not_block_new_order_payment() {
    let c = setup().await;
    let ta = tenant(&c.pool, "ta@example.com").await;
    let tb = tenant(&c.pool, "tb@example.com").await;
    let now = 1_800_001_000_i64;
    let oa = billing::create_order(&c.pool, ta, Tier::Plus, 1, "k-a", now)
        .await
        .unwrap();
    let wrong = oa.pay_cents - 10;
    send_payment(&c.pool, wrong, now + 10, "COLLA", "payerA", now + 15).await;
    let partial = billing_claims::claim_payment(
        &c.pool,
        ta,
        &oa.order_no,
        unmatched_id(&c.pool, "COLLA").await,
        "COLLA",
        now + 20,
    )
    .await
    .unwrap();
    assert_eq!(partial.status, "partial");
    let old_topup = partial.topup_cents;

    // 报价 24 小时后过期（仍在 72 小时补差截止内），金额可被新订单复用
    let later = now + 20 + billing::TOPUP_TTL_SECS + 100;
    let ob = billing::create_order(&c.pool, tb, Tier::Starter, 1, "k-b", later)
        .await
        .unwrap();
    sqlx::query("UPDATE billing_orders SET pay_cents = ?, list_price_cents = ? WHERE order_no = ?")
        .bind(old_topup)
        .bind(old_topup)
        .bind(&ob.order_no)
        .execute(&c.pool)
        .await
        .unwrap();
    let out = send_payment(&c.pool, old_topup, later + 10, "PAYB", "payerB", later + 20).await;
    assert_eq!(
        out,
        MatchOutcome::Paid(ob.order_no.clone()),
        "旧过期补差金额不能短路新订单匹配"
    );
    assert_eq!(order_of(&c.pool, &ob.order_no).await.status, "paid");
    assert_eq!(order_of(&c.pool, &oa.order_no).await.status, "partial");
}

#[tokio::test]
async fn duplicate_payment_can_renew_or_refund_and_first_purchase_can_only_refund() {
    let c = setup().await;
    let t = tenant(&c.pool, "dup@example.com").await;
    let now = 1_800_002_000_i64;
    // 第一单用掉首购；第二单是常规价，重复付款金额可覆盖续费牌价
    let first = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-1", now)
        .await
        .unwrap();
    assert_eq!(
        send_payment(
            &c.pool,
            first.pay_cents,
            now + 10,
            "PAYF",
            "payer",
            now + 15
        )
        .await,
        MatchOutcome::Paid(first.order_no.clone())
    );
    let second = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-2", now + 100)
        .await
        .unwrap();
    assert_eq!(second.price_kind, "regular");
    assert_eq!(
        send_payment(
            &c.pool,
            second.pay_cents,
            now + 110,
            "PAY2",
            "payer",
            now + 115
        )
        .await,
        MatchOutcome::Paid(second.order_no.clone())
    );
    assert_eq!(sub_count(&c.pool, t.0).await, 2);

    // 重复付款：同金额再来一笔 → 待认领且 reason = duplicate
    let dup_trade = "2026122122001400000000DUP2";
    let out = send_payment(
        &c.pool,
        second.pay_cents,
        now + 130,
        dup_trade,
        "payer",
        now + 135,
    )
    .await;
    assert!(matches!(out, MatchOutcome::Unmatched(_)));
    let reason: String =
        sqlx::query_scalar("SELECT reason FROM billing_unmatched_transactions WHERE trade_no = ?")
            .bind(dup_trade)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(reason, "duplicate");

    let cands = billing_claims::scan_candidates(&c.pool, t, &second.order_no, now + 140)
        .await
        .unwrap();
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].amount_cents, second.pay_cents);
    let json = serde_json::to_string(&cands).unwrap();
    assert!(!json.contains(dup_trade), "scan leaked trade_no: {json}");

    // 转续费：新建一张同套餐同周期续费订单并发放权益
    let renewed = billing_claims::claim_duplicate_payment(
        &c.pool,
        t,
        &second.order_no,
        cands[0].candidate_id,
        &dup_trade[dup_trade.len() - 8..],
        "renew",
        now + 150,
    )
    .await
    .unwrap();
    assert_eq!(renewed.status, "paid");
    assert_eq!(renewed.pay_cents, second.pay_cents);
    assert_eq!(renewed.price_kind, "regular");
    assert_eq!(renewed.paid_cents, second.pay_cents);
    assert_ne!(renewed.order_no, second.order_no);
    assert_eq!(sub_count(&c.pool, t.0).await, 3);

    // 第二笔重复付款：选择申请退款 → 待退款任务 → 完成后原订单仍 paid、权益不变
    let dup2 = "2026122122001400000000DUP3";
    send_payment(
        &c.pool,
        second.pay_cents,
        now + 160,
        dup2,
        "payer",
        now + 165,
    )
    .await;
    let cands2 = billing_claims::scan_candidates(&c.pool, t, &second.order_no, now + 170)
        .await
        .unwrap();
    assert_eq!(cands2.len(), 1);
    assert_eq!(cands2[0].amount_cents, second.pay_cents);
    billing_claims::claim_duplicate_payment(
        &c.pool,
        t,
        &second.order_no,
        cands2[0].candidate_id,
        dup2,
        "refund",
        now + 180,
    )
    .await
    .unwrap();
    let (refund_no, amount, status, source): (String, i64, String, String) = sqlx::query_as(
        "SELECT refund_no, amount_cents, status, source FROM billing_refunds WHERE trade_no = ?",
    )
    .bind(dup2)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(amount, second.pay_cents);
    assert_eq!(status, "pending");
    assert_eq!(source, "duplicate");
    billing_ops::complete_refund_task(&c.pool, "admin", &refund_no, "OFF-DUP", "已转账", now + 220)
        .await
        .unwrap();
    assert_eq!(order_of(&c.pool, &second.order_no).await.status, "paid");
    assert_eq!(sub_count(&c.pool, t.0).await, 3);

    // 首购特价单的重复付款金额不足以续费，只能申请退款
    let t2 = tenant(&c.pool, "dup2@example.com").await;
    let promo = billing::create_order(&c.pool, t2, Tier::Plus, 1, "k-p", now)
        .await
        .unwrap();
    assert_eq!(promo.price_kind, "first");
    send_payment(
        &c.pool,
        promo.pay_cents,
        now + 10,
        "PAYP",
        "payer",
        now + 15,
    )
    .await;
    let dup_p = "2026122122001400000000DUP4";
    send_payment(&c.pool, promo.pay_cents, now + 20, dup_p, "payer", now + 25).await;
    let cands3 = billing_claims::scan_candidates(&c.pool, t2, &promo.order_no, now + 30)
        .await
        .unwrap();
    assert_eq!(cands3.len(), 1);
    let err = billing_claims::claim_duplicate_payment(
        &c.pool,
        t2,
        &promo.order_no,
        cands3[0].candidate_id,
        dup_p,
        "renew",
        now + 40,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("不符"), "{err}");
    billing_claims::claim_duplicate_payment(
        &c.pool,
        t2,
        &promo.order_no,
        cands3[0].candidate_id,
        dup_p,
        "refund",
        now + 50,
    )
    .await
    .unwrap();
    let pending: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_refunds WHERE order_no = ? AND source = 'duplicate' AND status = 'pending'",
    )
    .bind(&promo.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(pending, 1);
}

#[tokio::test]
async fn refund_revokes_entitlement_and_recalculates_stacked_subscriptions() {
    let c = setup().await;
    let t = tenant(&c.pool, "rev@example.com").await;
    // record_refund 内部取真实当前时间，这里以真实时间附近为基准，退款发生在 A 有效期内
    let now = chrono::Utc::now().timestamp() - 120;
    let a = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-a", now)
        .await
        .unwrap();
    send_payment(&c.pool, a.pay_cents, now + 10, "REVA", "payer", now + 15).await;
    let (a_start, a_end): (i64, i64) = sqlx::query_as(
        "SELECT starts_at, ends_at FROM subscriptions WHERE tenant_id = ? AND source_ref = ?",
    )
    .bind(t.0)
    .bind(&a.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert!(a_start < a_end);
    let b = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-b", now + 20)
        .await
        .unwrap();
    send_payment(&c.pool, b.pay_cents, now + 30, "REVB", "payer", now + 35).await;
    let (b_start_before, b_end_before): (i64, i64) = sqlx::query_as(
        "SELECT starts_at, ends_at FROM subscriptions WHERE tenant_id = ? AND source_ref = ?",
    )
    .bind(t.0)
    .bind(&b.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(b_start_before, a_end, "订单 B 紧接订单 A 叠加");
    let b_dur = b_end_before - b_start_before;
    assert!(b_end_before > a_end);

    // 退款订单 A：撤销 A 的订阅，剩余 B 从退款时刻起保留自身时长重排
    let before_refund = chrono::Utc::now().timestamp();
    let refund_no = membership_ops::record_refund(
        &c.pool,
        "admin",
        &a.order_no,
        a.pay_cents,
        "OFF-A",
        "用户退款",
    )
    .await
    .unwrap();
    assert!(!refund_no.is_empty());
    assert_eq!(order_of(&c.pool, &a.order_no).await.status, "refunded");
    let a_status: String = sqlx::query_scalar(
        "SELECT status FROM subscriptions WHERE tenant_id = ? AND source_ref = ?",
    )
    .bind(t.0)
    .bind(&a.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(a_status, "cancelled");
    let (b_start_after, b_end_after): (i64, i64) = sqlx::query_as(
        "SELECT starts_at, ends_at FROM subscriptions WHERE tenant_id = ? AND source_ref = ?",
    )
    .bind(t.0)
    .bind(&b.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert!(
        b_start_after >= before_refund && b_start_after <= before_refund + 5,
        "剩余订阅应从退款时刻起算：{b_start_after} vs {before_refund}"
    );
    assert_eq!(
        b_end_after - b_start_after,
        b_dur,
        "订单 B 保留自身购买时长，不因 A/B 自然月天数不同被多扣"
    );
    assert_eq!(
        membership::effective_tier(&c.pool, t, b_start_after + 1)
            .await
            .unwrap(),
        Tier::Plus,
        "订单 B 仍在有效期内"
    );

    // 多付（认领直接结算）订单的退款上限按实付，而不是原应付
    let t2 = tenant(&c.pool, "rev2@example.com").await;
    let o = billing::create_order(&c.pool, t2, Tier::Starter, 1, "k-o", now)
        .await
        .unwrap();
    let over = o.pay_cents + 40;
    send_payment(&c.pool, over, now + 10, "OVER1", "payer", now + 15).await;
    let cands = billing_claims::scan_candidates(&c.pool, t2, &o.order_no, now + 20)
        .await
        .unwrap();
    billing_claims::claim_payment(
        &c.pool,
        t2,
        &o.order_no,
        cands[0].candidate_id,
        "OVER1",
        now + 30,
    )
    .await
    .unwrap();
    let paid = order_of(&c.pool, &o.order_no).await;
    assert_eq!(paid.paid_cents, over);
    assert_eq!(billing::refundable_cents(&paid), over);
    let too_much = membership_ops::record_refund(&c.pool, "admin", &o.order_no, over + 1, "", "x")
        .await
        .unwrap_err()
        .to_string();
    assert!(too_much.contains("实付"), "{too_much}");
    membership_ops::record_refund(&c.pool, "admin", &o.order_no, over, "", "多付退款")
        .await
        .unwrap();
    let refunded_amount: i64 =
        sqlx::query_scalar("SELECT amount_cents FROM billing_refunds WHERE order_no = ?")
            .bind(&o.order_no)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(refunded_amount, over);
}

#[tokio::test]
async fn daily_close_retries_failed_day_and_backfills_missing_days() {
    let c = setup().await;
    let now = chrono::Utc::now().timestamp();
    let a = billing::testkit::test_alipay("");
    let private = a.private.clone();
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let hits2 = hits.clone();
    let app = Router::new().route(
        "/gateway.do",
        get(move || {
            let private = private.clone();
            let hits = hits2.clone();
            async move {
                hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let node = json!({
                    "code": "10000",
                    "msg": "Success",
                    "total_size": "0",
                    "detail_list": []
                });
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
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let mut cfg = a.cfg;
    cfg.gateway = format!("http://{addr}/gateway.do");

    // 昨日：失败记录（第 1 次）；前日：缺失；再前日：已完成
    let (yday, y_start, y_end) = billing_daily_close::previous_day_window(&c.pool, now)
        .await
        .unwrap();
    let (day_before, d1_start, _) = billing_daily_close::previous_day_window(&c.pool, y_start - 1)
        .await
        .unwrap();
    let (day_ok, _, _) = billing_daily_close::previous_day_window(&c.pool, d1_start - 1)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO billing_daily_closes \
         (day, checked_at, fetched, paid, unmatched, pending_orders, unsettled_paid, open_unmatched, \
          alipay_checked, alerts, attempts, status, created_at) \
         VALUES (?, ?, 0, 0, 0, 0, 0, 0, 0, '支付宝日终查账失败（第 1 次）：timeout', 1, 'failed', ?)",
    )
    .bind(&yday)
    .bind(now - 1800)
    .bind(now - 1800)
    .execute(&c.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO billing_daily_closes \
         (day, checked_at, fetched, paid, unmatched, pending_orders, unsettled_paid, open_unmatched, \
          alipay_checked, alerts, attempts, status, created_at) \
         VALUES (?, ?, 0, 0, 0, 0, 0, 0, 1, '', 1, 'done', ?)",
    )
    .bind(&day_ok)
    .bind(now - 3 * 86_400)
    .bind(now - 3 * 86_400)
    .execute(&c.pool)
    .await
    .unwrap();

    let last = billing_daily_close::run_if_due(&c.pool, Some(&cfg), y_end + 600)
        .await
        .unwrap()
        .expect("应重试/补跑");
    assert_eq!(last.day, yday);
    assert_eq!(last.status, "done");
    assert_eq!(last.attempts, 2);
    let rows = billing_daily_close::recent(&c.pool, 10).await.unwrap();
    let days: Vec<String> = rows.iter().map(|r| r.day.clone()).collect();
    assert_eq!(days.len(), 3);
    assert!(days.contains(&day_before), "缺失日应自动补跑：{days:?}");
    assert!(days.iter().all(|d| d != "__none__"));
    let filled = rows.iter().find(|r| r.day == day_before).unwrap();
    assert_eq!(filled.status, "done");
    assert_eq!(filled.attempts, 1);
    assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);
    drop(server);
}

#[tokio::test]
async fn ops_tasks_track_unresolved_items_and_auto_resolve() {
    let c = setup().await;
    let now = 1_800_004_000_i64;
    let t = tenant(&c.pool, "ops@example.com").await;
    // 一笔超过 10 分钟仍 pending 的待认领
    sqlx::query(
        "INSERT INTO billing_unmatched_transactions \
         (channel, trade_no, amount_cents, trans_dt, reason, status, created_at, updated_at) \
         VALUES ('alipay_bill', 'OPS1', 690, ?, 'amount_mismatch', 'pending', ?, ?)",
    )
    .bind(bj(now - 1000))
    .bind(now - 1000)
    .bind(now - 1000)
    .execute(&c.pool)
    .await
    .unwrap();
    // 一笔部分付款
    sqlx::query(
        "INSERT INTO billing_orders (order_no, tenant_id, tier, months, channel, list_price_cents, \
         pay_cents, price_kind, first_purchase, status, idem_key, created_at, expires_at, paid_cents, \
         topup_cents, partial_deadline) \
         VALUES ('TBOPSPART', ?, 'plus', 1, 'alipay_bill', 690, 693, 'regular', 0, 'partial', 'ops1', ?, ?, 300, 396, ?)",
    )
    .bind(t.0)
    .bind(now - 1000)
    .bind(now - 400)
    .bind(now + 3600)
    .execute(&c.pool)
    .await
    .unwrap();
    // 一笔待退款任务
    sqlx::query(
        "INSERT INTO billing_refunds \
         (refund_no, order_no, tenant_id, amount_cents, status, note, source, created_at, updated_at) \
         VALUES ('RFOPS1', 'TBOPSPART', ?, 300, 'pending', '待打款', 'partial_closed', ?, ?)",
    )
    .bind(t.0)
    .bind(now - 500)
    .bind(now - 500)
    .execute(&c.pool)
    .await
    .unwrap();
    // 一个失败的日终
    sqlx::query(
        "INSERT INTO billing_daily_closes \
         (day, checked_at, fetched, paid, unmatched, pending_orders, unsettled_paid, open_unmatched, \
          alipay_checked, alerts, attempts, status, created_at) \
         VALUES ('2026-12-20', ?, 0,0,0,0,0,0,0,'查询失败',1,'failed',?)",
    )
    .bind(now - 4000)
    .bind(now - 4000)
    .execute(&c.pool)
    .await
    .unwrap();

    billing_ops::sync_tasks(&c.pool, now).await.unwrap();
    // 重复同步不重复建任务
    billing_ops::sync_tasks(&c.pool, now + 30).await.unwrap();
    let tasks = billing_ops::list_tasks(&c.pool, "open", 50).await.unwrap();
    assert_eq!(
        tasks.len(),
        4,
        "{:?}",
        tasks.iter().map(|x| &x.kind).collect::<Vec<_>>()
    );
    let kinds: Vec<&str> = tasks.iter().map(|x| x.kind.as_str()).collect();
    for expected in ["unmatched", "partial", "refund", "daily_close"] {
        assert!(kinds.contains(&expected), "缺少任务 {expected}: {kinds:?}");
    }
    let refund_task = tasks.iter().find(|x| x.kind == "refund").unwrap();
    assert_eq!(refund_task.priority, 1);

    // 人工标记完成任务
    billing_ops::complete_task(&c.pool, "admin", refund_task.id, "已线下退款", now + 60)
        .await
        .unwrap();
    let pending_refund_tasks: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM billing_ops_tasks WHERE kind = 'refund' AND status = 'open'",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(pending_refund_tasks, 0);

    // 待认领流水被处理后，任务自动关闭
    sqlx::query(
        "UPDATE billing_unmatched_transactions SET status = 'ignored' WHERE trade_no = 'OPS1'",
    )
    .execute(&c.pool)
    .await
    .unwrap();
    billing_ops::sync_tasks(&c.pool, now + 90).await.unwrap();
    let unmatched_task_status: String = sqlx::query_scalar(
        "SELECT status FROM billing_ops_tasks WHERE kind = 'unmatched' AND ref_no = 'OPS1'",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(unmatched_task_status, "auto_resolved");

    let m = billing_ops::metrics(&c.pool, now + 90).await.unwrap();
    assert_eq!(m["unmatched_pending"], 0);
    assert_eq!(m["partial_open"], 1);
    assert_eq!(m["refunds_pending"], 1);
    assert_eq!(m["daily_close_failed"], 1);
    assert_eq!(m["refunds_pending_amount_cents"], 300);
}
