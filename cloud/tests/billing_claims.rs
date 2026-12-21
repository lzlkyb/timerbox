//! P1/P3 验收：误付认领凭证、补差自动开通、金额规则、账号一致性、刷新/关闭/撤销与退款任务。

mod common;

use common::*;
use timerbox_cloud::billing::{self, BillTxn, MatchOutcome, Order};
use timerbox_cloud::billing_claims;
use timerbox_cloud::billing_ops;
use timerbox_cloud::membership::Tier;

struct Ctx {
    _dir: tempfile::TempDir,
    pool: SqlitePool,
}

async fn setup() -> Ctx {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::connect(&dir.path().join("claims.db")).await.unwrap();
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

/// 记一条未匹配流水（模拟用户按错误金额/整数牌价付款）。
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

async fn first_purchase_of(pool: &SqlitePool, no: &str) -> i64 {
    sqlx::query_scalar("SELECT first_purchase FROM billing_orders WHERE order_no = ?")
        .bind(no)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn sub_count(pool: &SqlitePool, tenant_id: i64, source_ref: &str) -> i64 {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ? AND source = 'purchase' AND source_ref = ?",
    )
    .bind(tenant_id)
    .bind(source_ref)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn wrong_payment_claim_then_topup_auto_settles_and_revoke_refunds() {
    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    let now = 1_800_000_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "k1", now)
        .await
        .unwrap();
    let pay = order.pay_cents;
    let wrong = pay - 3;
    let outcome = send_payment(&c.pool, wrong, now + 30, "CLM1", "payerA", now + 35).await;
    assert!(matches!(outcome, MatchOutcome::Unmatched(_)));

    let cands = billing_claims::scan_candidates(&c.pool, t, &order.order_no, now + 60)
        .await
        .unwrap();
    assert_eq!(cands.len(), 1);
    assert_eq!(cands[0].amount_cents, wrong);
    assert!(cands[0].other_account_masked.contains("***"));
    let cand_id = cands[0].candidate_id;

    let claimed =
        billing_claims::claim_payment(&c.pool, t, &order.order_no, cand_id, "CLM1", now + 70)
            .await
            .unwrap();
    assert_eq!(claimed.status, "partial");
    assert_eq!(claimed.paid_cents, wrong);
    assert_eq!(claimed.claim_count, 1);
    assert!(claimed.partial_deadline.is_some());
    let remaining = pay - wrong;
    let topup = claimed.topup_cents;
    assert!(
        topup > remaining && topup <= remaining + billing::MAX_OFFSET_CENTS,
        "补差金额应在剩余 {remaining} + 1..=99 分，实际 {topup}"
    );
    assert_ne!(topup % 100, 0, "补差金额不能凑成整数元");
    assert_eq!(
        claimed.topup_expires_at,
        Some(now + 70 + billing::TOPUP_TTL_SECS)
    );
    let unmatched_status: String = sqlx::query_scalar(
        "SELECT status FROM billing_unmatched_transactions WHERE trade_no = 'CLM1'",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(unmatched_status, "claimed");
    // 首购资格在认领部分付款时即占用，避免同一账号再下首购单
    assert_eq!(first_purchase_of(&c.pool, &order.order_no).await, 1);
    // 认领流水在支付事件里标记为 claimed（B13）
    let ev: String =
        sqlx::query_scalar("SELECT outcome FROM payment_events WHERE trade_no = 'CLM1'")
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(ev, "claimed");

    // 补差按报价金额、同一付款账号到账 → 自动结算
    let paid_outcome = send_payment(&c.pool, topup, now + 130, "TOP1", "payerA", now + 135).await;
    assert_eq!(paid_outcome, MatchOutcome::Paid(order.order_no.clone()));
    let paid = order_of(&c.pool, &order.order_no).await;
    assert_eq!(paid.status, "paid");
    assert_eq!(paid.paid_cents, wrong + topup);
    assert_eq!(paid.overpay_cents, topup - remaining);
    assert_eq!(paid.topup_cents, 0);
    assert_eq!(paid.pay_trade_no, "TOP1");
    assert_eq!(first_purchase_of(&c.pool, &order.order_no).await, 1);
    assert_eq!(sub_count(&c.pool, t.0, &order.order_no).await, 1);
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM billing_order_payments WHERE order_no = ? ORDER BY id",
    )
    .bind(&order.order_no)
    .fetch_all(&c.pool)
    .await
    .unwrap();
    assert_eq!(kinds, vec!["claim", "topup"]);
    for trade in ["CLM1", "TOP1"] {
        let ev: String =
            sqlx::query_scalar("SELECT outcome FROM payment_events WHERE trade_no = ?")
                .bind(trade)
                .fetch_one(&c.pool)
                .await
                .unwrap();
        assert_eq!(ev, "matched", "{trade}");
    }

    // 管理端一键撤销认领：登记退款、停订阅、订单置 refunded
    billing_ops::revoke_claim_order(
        &c.pool,
        "admin@example.com",
        &order.order_no,
        "核对后退回",
        now + 200,
    )
    .await
    .unwrap();
    let refunded = order_of(&c.pool, &order.order_no).await;
    assert_eq!(refunded.status, "refunded");
    let sub_status: String = sqlx::query_scalar(
        "SELECT status FROM subscriptions WHERE tenant_id = ? AND source = 'purchase' AND source_ref = ?",
    )
    .bind(t.0)
    .bind(&order.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(sub_status, "cancelled");
    let (refund_amount, refund_status, source): (i64, String, String) = sqlx::query_as(
        "SELECT amount_cents, status, source FROM billing_refunds WHERE order_no = ?",
    )
    .bind(&order.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(refund_amount, wrong + topup);
    assert_eq!(refund_status, "done");
    assert_eq!(source, "claim_revoke");
}

#[tokio::test]
async fn paying_exact_remaining_difference_settles_on_second_claim() {
    let c = setup().await;
    let t = tenant(&c.pool, "b@example.com").await;
    let now = 1_800_100_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Pro, 1, "k1", now)
        .await
        .unwrap();
    let wrong = order.pay_cents - 50;
    send_payment(&c.pool, wrong, now + 10, "CLM1", "payerB", now + 15).await;
    let partial = billing_claims::claim_payment(
        &c.pool,
        t,
        &order.order_no,
        unmatched_id(&c.pool, "CLM1").await,
        "CLM1",
        now + 40,
    )
    .await
    .unwrap();
    assert_eq!(partial.status, "partial");
    let remaining = partial.pay_cents - partial.paid_cents;
    assert_eq!(remaining, 50);
    // 用户按差额本身付款（不带补差尾差），再次认领应直接结算
    let out = send_payment(&c.pool, remaining, now + 80, "CLM2", "payerB", now + 85).await;
    assert!(matches!(out, MatchOutcome::Unmatched(_)));
    let cands = billing_claims::scan_candidates(&c.pool, t, &order.order_no, now + 90)
        .await
        .unwrap();
    assert!(cands.iter().any(|x| x.amount_cents == remaining));
    let settled = billing_claims::claim_payment(
        &c.pool,
        t,
        &order.order_no,
        unmatched_id(&c.pool, "CLM2").await,
        "CLM2",
        now + 100,
    )
    .await
    .unwrap();
    assert_eq!(settled.status, "paid");
    assert_eq!(settled.overpay_cents, 0);
    assert_eq!(settled.paid_cents, order.pay_cents);
    assert_eq!(settled.claim_count, 2);
    assert_eq!(sub_count(&c.pool, t.0, &order.order_no).await, 1);
}

#[tokio::test]
async fn overpay_within_99_cents_settles_directly_and_more_is_rejected() {
    let c = setup().await;
    let t = tenant(&c.pool, "c@example.com").await;
    let now = 1_800_200_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Starter, 1, "k1", now)
        .await
        .unwrap();
    let over = order.pay_cents + 50;
    send_payment(&c.pool, over, now + 10, "OV1", "payerC", now + 15).await;
    let cands = billing_claims::scan_candidates(&c.pool, t, &order.order_no, now + 20)
        .await
        .unwrap();
    assert_eq!(cands.len(), 1);
    let settled = billing_claims::claim_payment(
        &c.pool,
        t,
        &order.order_no,
        cands[0].candidate_id,
        "OV1",
        now + 30,
    )
    .await
    .unwrap();
    assert_eq!(settled.status, "paid");
    assert_eq!(settled.overpay_cents, 50);
    assert_eq!(settled.paid_cents, over);

    // 超过 剩余 + 0.99 元：扫描不出候选，强行认领被拒绝
    let c2 = setup().await;
    let t2 = tenant(&c2.pool, "d@example.com").await;
    let order2 = billing::create_order(&c2.pool, t2, Tier::Starter, 1, "k1", now)
        .await
        .unwrap();
    let too_much = order2.pay_cents + 100;
    send_payment(&c2.pool, too_much, now + 10, "OV2", "payerD", now + 15).await;
    let cands2 = billing_claims::scan_candidates(&c2.pool, t2, &order2.order_no, now + 20)
        .await
        .unwrap();
    assert!(cands2.is_empty());
    let err = billing_claims::claim_payment(
        &c2.pool,
        t2,
        &order2.order_no,
        unmatched_id(&c2.pool, "OV2").await,
        "OV2",
        now + 30,
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("超过"), "{err}");
    assert_eq!(order_of(&c2.pool, &order2.order_no).await.status, "pending");
}

#[tokio::test]
async fn same_payment_cannot_be_claimed_twice_and_payer_mismatch_needs_manual_settle() {
    let c = setup().await;
    let now = 1_800_300_000_i64;
    let ta = tenant(&c.pool, "e@example.com").await;
    let tb = tenant(&c.pool, "f@example.com").await;
    let oa = billing::create_order(&c.pool, ta, Tier::Plus, 1, "k1", now)
        .await
        .unwrap();
    let ob = billing::create_order(&c.pool, tb, Tier::Max, 1, "k1", now)
        .await
        .unwrap();
    let wrong = oa.pay_cents - 10;
    send_payment(&c.pool, wrong, now + 10, "CLM1", "payerX", now + 15).await;
    let cid = unmatched_id(&c.pool, "CLM1").await;
    billing_claims::claim_payment(&c.pool, ta, &oa.order_no, cid, "CLM1", now + 20)
        .await
        .unwrap();
    let err = billing_claims::claim_payment(&c.pool, tb, &ob.order_no, cid, "CLM1", now + 25)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("已处理"), "{err}");
    assert_eq!(order_of(&c.pool, &ob.order_no).await.status, "pending");

    // 补差流水来自另一个付款账号：不自动结算，转待认领
    let partial = order_of(&c.pool, &oa.order_no).await;
    assert_eq!(partial.status, "partial");
    let out = send_payment(
        &c.pool,
        partial.topup_cents,
        now + 120,
        "TOPX",
        "payerY",
        now + 125,
    )
    .await;
    assert!(matches!(out, MatchOutcome::Unmatched(_)));
    assert_eq!(order_of(&c.pool, &oa.order_no).await.status, "partial");
    let reason: String = sqlx::query_scalar(
        "SELECT reason FROM billing_unmatched_transactions WHERE trade_no = 'TOPX'",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(reason, "payer_mismatch");

    // 管理员核对后人工补齐
    billing_ops::settle_partial_manual(
        &c.pool,
        "admin@example.com",
        &oa.order_no,
        "TOPX",
        "代付已核对",
        now + 150,
    )
    .await
    .unwrap();
    let paid = order_of(&c.pool, &oa.order_no).await;
    assert_eq!(paid.status, "paid");
    assert_eq!(paid.pay_trade_no, "TOPX");
    assert_eq!(sub_count(&c.pool, ta.0, &oa.order_no).await, 1);
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT kind FROM billing_order_payments WHERE order_no = ? ORDER BY id",
    )
    .bind(&oa.order_no)
    .fetch_all(&c.pool)
    .await
    .unwrap();
    assert_eq!(kinds, vec!["claim", "manual"]);
}

#[tokio::test]
async fn topup_refresh_changes_amount_and_close_partial_creates_refund_task() {
    let c = setup().await;
    let t = tenant(&c.pool, "g@example.com").await;
    let now = 1_800_400_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "k1", now)
        .await
        .unwrap();
    let wrong = order.pay_cents - 20;
    send_payment(&c.pool, wrong, now + 10, "CLM1", "payerG", now + 15).await;
    let partial = billing_claims::claim_payment(
        &c.pool,
        t,
        &order.order_no,
        unmatched_id(&c.pool, "CLM1").await,
        "CLM1",
        now + 20,
    )
    .await
    .unwrap();
    let old_topup = partial.topup_cents;
    // 补差金额占用 taken 集合，新订单不会分配到同一金额
    let mut conn = c.pool.acquire().await.unwrap();
    let taken = billing::taken_pay_cents(&mut conn, now + 30).await.unwrap();
    assert!(taken.contains(&old_topup));

    // 存在 partial 时禁止下新单（P3-4）
    let blocked = billing::create_order(&c.pool, t, Tier::Plus, 1, "k2", now + 30)
        .await
        .unwrap_err()
        .to_string();
    assert!(blocked.contains("待补差"), "{blocked}");

    // 报价未过期时不能刷新（B12）
    let early = billing_claims::refresh_topup(&c.pool, t, &order.order_no, now + 100)
        .await
        .unwrap_err()
        .to_string();
    assert!(early.contains("有效期内"), "{early}");

    // 报价过期后刷新，新旧金额必须不同（仍在补差截止时间内）
    let refreshed = billing_claims::refresh_topup(
        &c.pool,
        t,
        &order.order_no,
        now + 20 + billing::TOPUP_TTL_SECS + 5,
    )
    .await
    .unwrap();
    assert_ne!(refreshed.topup_cents, old_topup);
    assert_eq!(
        refreshed.topup_expires_at,
        Some(now + 20 + billing::TOPUP_TTL_SECS + 5 + billing::TOPUP_TTL_SECS)
    );

    // 超过补差截止时间后不能再扫描/刷新
    let late = now + 20 + billing::PARTIAL_CLOSE_SECS + 10;
    let scan_err = billing_claims::scan_candidates(&c.pool, t, &order.order_no, late)
        .await
        .unwrap_err()
        .to_string();
    assert!(scan_err.contains("截止"), "{scan_err}");
    let refresh_err = billing_claims::refresh_topup(&c.pool, t, &order.order_no, late)
        .await
        .unwrap_err()
        .to_string();
    assert!(refresh_err.contains("截止"), "{refresh_err}");

    // 关闭部分付款订单：转 closed_refund_due + 待退款任务，保留认领绑定、不释放为无主流水
    billing_ops::close_partial_order(
        &c.pool,
        "admin@example.com",
        &order.order_no,
        "长期未补差",
        now + 500,
    )
    .await
    .unwrap();
    let closed = order_of(&c.pool, &order.order_no).await;
    assert_eq!(closed.status, "closed_refund_due");
    assert_eq!(closed.topup_cents, 0);
    assert_eq!(first_purchase_of(&c.pool, &order.order_no).await, 0);
    let unmatched_status: String = sqlx::query_scalar(
        "SELECT status FROM billing_unmatched_transactions WHERE trade_no = 'CLM1'",
    )
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(unmatched_status, "claimed");
    let releases: Vec<Option<i64>> =
        sqlx::query_scalar("SELECT released_at FROM billing_order_payments WHERE order_no = ?")
            .bind(&order.order_no)
            .fetch_all(&c.pool)
            .await
            .unwrap();
    assert!(releases.iter().all(|r| r.is_none()));
    let (refund_no, amount, status, source): (String, i64, String, String) = sqlx::query_as(
        "SELECT refund_no, amount_cents, status, source FROM billing_refunds WHERE order_no = ?",
    )
    .bind(&order.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(amount, wrong);
    assert_eq!(status, "pending");
    assert_eq!(source, "partial_closed");

    // 完成退款任务后订单置 refunded
    billing_ops::complete_refund_task(
        &c.pool,
        "admin@example.com",
        &refund_no,
        "OFFLINE-1",
        "已线下转账",
        now + 600,
    )
    .await
    .unwrap();
    assert_eq!(order_of(&c.pool, &order.order_no).await.status, "refunded");
    let done: String = sqlx::query_scalar("SELECT status FROM billing_refunds WHERE refund_no = ?")
        .bind(&refund_no)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(done, "done");

    // 同一账号再下单仍可享受首购价
    let next = billing::create_order(&c.pool, t, Tier::Plus, 1, "k2", now + 700)
        .await
        .unwrap();
    assert_eq!(next.price_kind, "first");
}

#[tokio::test]
async fn claim_requires_trade_no_credential_and_does_not_leak_full_trade_no() {
    let c = setup().await;
    let t = tenant(&c.pool, "sec@example.com").await;
    let now = 1_800_500_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "k1", now)
        .await
        .unwrap();
    let trade = "2026122122001400000000123456";
    let wrong = order.pay_cents - 5;
    send_payment(&c.pool, wrong, now + 10, trade, "victimA", now + 15).await;
    let cands = billing_claims::scan_candidates(&c.pool, t, &order.order_no, now + 20)
        .await
        .unwrap();
    assert_eq!(cands.len(), 1);
    // 扫描结果序列化后不得包含完整交易号
    let json = serde_json::to_string(&cands).unwrap();
    assert!(!json.contains(trade), "scan leaked trade_no: {json}");
    let cid = cands[0].candidate_id;

    // 空凭证、过短凭证、错误凭证一律拒绝
    let empty = billing_claims::claim_payment(&c.pool, t, &order.order_no, cid, "", now + 30)
        .await
        .unwrap_err()
        .to_string();
    assert!(empty.contains("交易号"), "{empty}");
    let short = billing_claims::claim_payment(&c.pool, t, &order.order_no, cid, "1234", now + 30)
        .await
        .unwrap_err()
        .to_string();
    assert!(short.contains("8 位"), "{short}");
    let wrong_tail =
        billing_claims::claim_payment(&c.pool, t, &order.order_no, cid, "00000000", now + 30)
            .await
            .unwrap_err()
            .to_string();
    assert!(wrong_tail.contains("不一致"), "{wrong_tail}");
    assert_eq!(order_of(&c.pool, &order.order_no).await.status, "pending");

    // 正确后 8 位凭证可通过
    let claimed = billing_claims::claim_payment(
        &c.pool,
        t,
        &order.order_no,
        cid,
        &trade[trade.len() - 8..],
        now + 40,
    )
    .await
    .unwrap();
    assert_eq!(claimed.status, "partial");
    assert_eq!(claimed.paid_cents, wrong);
}

#[tokio::test]
async fn partial_auto_closes_after_deadline_and_creates_refund_task() {
    let c = setup().await;
    let t = tenant(&c.pool, "life@example.com").await;
    let now = 1_800_600_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "k1", now)
        .await
        .unwrap();
    let wrong = order.pay_cents - 30;
    send_payment(&c.pool, wrong, now + 10, "CLM9", "payerL", now + 15).await;
    let partial = billing_claims::claim_payment(
        &c.pool,
        t,
        &order.order_no,
        unmatched_id(&c.pool, "CLM9").await,
        "CLM9",
        now + 20,
    )
    .await
    .unwrap();
    assert_eq!(partial.status, "partial");
    let deadline = partial.partial_deadline.unwrap();
    assert_eq!(deadline, now + 20 + billing::PARTIAL_CLOSE_SECS);

    // 截止前 23 小时：不关闭，发送一次到期提醒
    let closed = billing_ops::sync_partial_lifecycle(&c.pool, deadline - 23 * 3600)
        .await
        .unwrap();
    assert_eq!(closed, 0);
    assert_eq!(order_of(&c.pool, &order.order_no).await.status, "partial");
    let reminded: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM user_notices WHERE tenant_id = ? AND dedup LIKE 'partial-remind:%'",
    )
    .bind(t.0)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(reminded, 1);

    // 到截止时间：自动关闭为 closed_refund_due，保留认领绑定并生成待退款任务
    let closed = billing_ops::sync_partial_lifecycle(&c.pool, deadline)
        .await
        .unwrap();
    assert_eq!(closed, 1);
    let after = order_of(&c.pool, &order.order_no).await;
    assert_eq!(after.status, "closed_refund_due");
    assert_eq!(after.topup_cents, 0);
    let (amount, status, source): (i64, String, String) = sqlx::query_as(
        "SELECT amount_cents, status, source FROM billing_refunds WHERE order_no = ?",
    )
    .bind(&order.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(amount, wrong);
    assert_eq!(status, "pending");
    assert_eq!(source, "partial_closed");
}

/// 补差付款时即使没有任何待支付订单，后台查账也会因为 partial 订单而继续查询并自动结算。
#[tokio::test]
async fn reconcile_once_queries_and_settles_when_only_partial_order_exists() {
    let c = setup().await;
    let t = tenant(&c.pool, "h@example.com").await;
    let now = chrono::Utc::now().timestamp();
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "k1", now)
        .await
        .unwrap();
    let wrong = order.pay_cents - 25;
    send_payment(&c.pool, wrong, now + 5, "CLM1", "payerR", now + 10).await;
    let partial = billing_claims::claim_payment(
        &c.pool,
        t,
        &order.order_no,
        unmatched_id(&c.pool, "CLM1").await,
        "CLM1",
        now + 15,
    )
    .await
    .unwrap();
    assert_eq!(partial.status, "partial");
    let topup = partial.topup_cents;

    let a = billing::testkit::test_alipay("");
    let private = a.private.clone();
    let pay_yuan = yuan(topup);
    let trans_dt = bj(now + 60);
    let app = Router::new().route(
        "/gateway.do",
        get(
            move |axum::extract::Query(q): axum::extract::Query<
                std::collections::HashMap<String, String>,
            >| {
                let private = private.clone();
                let pay_yuan = pay_yuan.clone();
                let trans_dt = trans_dt.clone();
                let _ = &q;
                async move {
                    assert_eq!(
                        q.get("method").map(String::as_str),
                        Some("alipay.data.bill.accountlog.query")
                    );
                    let node = json!({
                        "code": "10000",
                        "msg": "Success",
                        "total_size": "1",
                        "detail_list": [{
                            "account_log_id": "log-top",
                            "alipay_order_no": "TOPR",
                            "merchant_order_no": "",
                            "direction": "收入",
                            "trans_amount": pay_yuan,
                            "trans_dt": trans_dt,
                            "other_account": "payerR",
                            "type": "交易"
                        }]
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
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let mut cfg = a.cfg;
    cfg.gateway = format!("http://{addr}/gateway.do");
    let (fetched, paid, unmatched) = billing::reconcile_once(&c.pool, &cfg, now + 90)
        .await
        .unwrap();
    assert_eq!((fetched, paid, unmatched), (1, 1, 0));
    assert_eq!(order_of(&c.pool, &order.order_no).await.status, "paid");
    drop(server);
}
