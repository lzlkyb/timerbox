//! 第二刀验收：订单创建（唯一偏移）、支付宝查账匹配、幂等结算、过期/金额不符进待认领。
//!
//! 支付宝网关用本机 axum mock：校验请求签名后返回带签名的账务明细响应，
//! 测试不访问任何真实网关。

mod common;

use common::*;
use serde_json::json;
use timerbox_cloud::billing::{self, BillTxn, MatchOutcome, Order};
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::models::TenantId;
use timerbox_cloud::settings;

struct Ctx {
    _dir: tempfile::TempDir,
    pool: SqlitePool,
}

async fn setup() -> Ctx {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::connect(&dir.path().join("b.db")).await.unwrap();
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

fn txn(amount: &str, dt: &str, no: &str) -> BillTxn {
    BillTxn {
        account_log_id: format!("log-{no}"),
        alipay_order_no: no.into(),
        merchant_order_no: String::new(),
        direction: "收入".into(),
        trans_amount: amount.into(),
        trans_dt: dt.into(),
        other_account: "**冰(784***@qq.com)".into(),
        type_tag: "交易".into(),
    }
}

#[tokio::test]
async fn order_offsets_never_collide_and_are_unique_per_open_window() {
    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    let now = 1_800_000_000_i64;
    let mut orders = Vec::new();
    let mut pays = Vec::new();
    for i in 0..5 {
        let o = billing::create_order(&c.pool, t, Tier::Plus, 1, &format!("k{i}"), now)
            .await
            .unwrap();
        // 未支付前每次下单都保留首购资格（旧待支付单被取消时释放），故 5 单都按首购价 + 偏移
        pays.push(o.pay_cents);
        orders.push(o);
    }
    assert!(
        pays[0] > 190 && pays[0] <= 190 + billing::MAX_OFFSET_CENTS,
        "首购 1.9 元加偏移，实际 {}",
        pays[0]
    );
    for p in &pays {
        assert_ne!(p % 100, 0, "应付金额不能凑成整数元（{p}）");
    }
    let later: Vec<i64> = pays[1..].to_vec();
    for p in &later {
        assert_ne!(*p, 690, "偏移不能为 0，否则按整数牌价付款会误撞订单");
    }
    let mut sorted = pays.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        pays.len(),
        "同窗口未关闭订单（含冷却中的已取消单）应付金额不能撞车"
    );

    // 幂等键：同 key 返回同一订单
    let again = billing::create_order(&c.pool, t, Tier::Plus, 1, "k0", now)
        .await
        .unwrap();
    assert_eq!(
        again.order_no,
        billing::create_order(&c.pool, t, Tier::Plus, 1, "k0", now)
            .await
            .unwrap()
            .order_no
    );
    assert_eq!(
        again.order_no,
        billing::create_order(&c.pool, t, Tier::Plus, 1, "k0", now)
            .await
            .unwrap()
            .order_no
    );

    // 真正结算过的首购单占用首购资格：把第一单标记为已支付后再下单就是常规价 + 非零偏移
    sqlx::query("UPDATE billing_orders SET status = 'paid', first_purchase = 1 WHERE order_no = ?")
        .bind(&orders[0].order_no)
        .execute(&c.pool)
        .await
        .unwrap();
    let second = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-other", now)
        .await
        .unwrap();
    assert_eq!(second.price_kind, "regular");
    assert!(second.pay_cents > 690 && second.pay_cents <= 690 + billing::MAX_OFFSET_CENTS);
}

#[tokio::test]
async fn paid_transaction_settles_order_once_and_grants_plus() {
    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    settings::set(&c.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = 1_800_000_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "key-1", now)
        .await
        .unwrap();
    assert_eq!(order.price_kind, "first");
    let pay_yuan = format!("{}.{:02}", order.pay_cents / 100, order.pay_cents % 100);
    // 到账时间在北京时间 = now + 60 秒
    let paid_ts = now + 60;
    let bj = chrono::DateTime::from_timestamp(paid_ts, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let txn = txn(&pay_yuan, &bj, "2026121923001456151613130112");

    assert_eq!(
        billing::process_transaction(&c.pool, &txn, now + 90)
            .await
            .unwrap(),
        MatchOutcome::Paid(order.order_no.clone())
    );
    // 订单已支付、记了交易号
    let paid = order_of(&c.pool, &order.order_no).await;
    assert_eq!(paid.status, "paid");
    assert_eq!(paid.pay_trade_no, txn.alipay_order_no);
    assert!(paid.paid_at.is_some());
    // 订阅入账：Plus 一个月，从到账时刻起算
    let tier = membership::effective_tier(&c.pool, t, paid_ts + 10)
        .await
        .unwrap();
    assert_eq!(tier, Tier::Plus);
    let end: i64 = sqlx::query_scalar("SELECT ends_at FROM subscriptions WHERE tenant_id = ?")
        .bind(t.0)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(end, billing::add_months(paid_ts, 1));
    // 权益流水 + 支付事件各一条
    let events: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM membership_events WHERE tenant_id = ?")
            .bind(t.0)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(events, 1);

    // 同一交易号重复处理：不重复发放
    assert_eq!(
        billing::process_transaction(&c.pool, &txn, now + 95)
            .await
            .unwrap(),
        MatchOutcome::Duplicate
    );
    let subs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ?")
        .bind(t.0)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(subs, 1, "重复流水不能重复加订阅时长");
}

#[tokio::test]
async fn expense_leg_is_ignored_and_unmatched_money_goes_to_pending_pool() {
    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    let now = 1_800_000_000_i64;

    // 支出腿（同单另一条）直接忽略
    let mut expense = txn(
        "6.90",
        "2026-12-19 12:00:00",
        "2026121923001456151613130199",
    );
    expense.direction = "支出".into();
    assert_eq!(
        billing::process_transaction(&c.pool, &expense, now)
            .await
            .unwrap(),
        MatchOutcome::Ignored
    );

    // 没下过单的一笔真实入账 → 待认领，不当成任何订单
    let stray = txn(
        "6.90",
        "2026-12-19 12:00:00",
        "2026121923001456151613130222",
    );
    assert_eq!(
        billing::process_transaction(&c.pool, &stray, now)
            .await
            .unwrap(),
        MatchOutcome::Unmatched(stray.alipay_order_no.clone())
    );
    let (status, reason, amount): (String, String, i64) = sqlx::query_as(
        "SELECT status, reason, amount_cents FROM billing_unmatched_transactions WHERE trade_no = ?",
    )
    .bind(&stray.alipay_order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(status, "pending");
    assert_eq!(reason, "amount_mismatch");
    assert_eq!(amount, 690);

    // 过期订单之后到账（金额对得上过期单）→ 进待认领且标注 expired，不自动发放
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "key-exp", now)
        .await
        .unwrap();
    let pay_yuan = format!("{}.{:02}", order.pay_cents / 100, order.pay_cents % 100);
    // 过期 1 小时后的到账
    let late_ts = now + 3600;
    let bj = chrono::DateTime::from_timestamp(late_ts, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let late = txn(&pay_yuan, &bj, "2026121923001456151613130333");
    billing::expire_orders(&c.pool, late_ts).await.unwrap();
    assert_eq!(
        billing::process_transaction(&c.pool, &late, late_ts)
            .await
            .unwrap(),
        MatchOutcome::Unmatched(late.alipay_order_no.clone())
    );
    let status: String = sqlx::query_scalar("SELECT status FROM billing_orders WHERE order_no = ?")
        .bind(&order.order_no)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(status, "expired");
    let reason: String =
        sqlx::query_scalar("SELECT reason FROM billing_unmatched_transactions WHERE trade_no = ?")
            .bind(&late.alipay_order_no)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(reason, "expired");
    // 没被误发
    let subs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ?")
        .bind(t.0)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(subs, 0);
}

#[tokio::test]
async fn wrong_amount_does_not_settle_order_and_goes_unmatched() {
    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    let now = 1_800_000_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "key-wrong", now)
        .await
        .unwrap();
    let bj = chrono::DateTime::from_timestamp(now + 30, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    // 少了 1 分的入账
    let wrong_yuan = format!(
        "{}.{:02}",
        (order.pay_cents - 1) / 100,
        (order.pay_cents - 1) % 100
    );
    let txn = txn(&wrong_yuan, &bj, "2026121923001456151613130444");
    assert_eq!(
        billing::process_transaction(&c.pool, &txn, now + 60)
            .await
            .unwrap(),
        MatchOutcome::Unmatched(txn.alipay_order_no.clone())
    );
    let status = order_of(&c.pool, &order.order_no).await.status;
    assert_eq!(status, "pending", "金额对不上不能结算");
}

fn bj_of(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

fn pay_yuan_of(order: &Order) -> String {
    format!("{}.{:02}", order.pay_cents / 100, order.pay_cents % 100)
}

/// P0-1：同一租户连续下单只保留最新一笔待支付，旧单自动取消并释放首购资格；
/// 24 小时内超过每日上限（10 笔）拒绝新单。
#[tokio::test]
async fn new_order_cancels_previous_pending_and_daily_limit_applies() {
    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    let now = 1_800_000_000_i64;
    let first = billing::create_order(&c.pool, t, Tier::Plus, 1, "day-0", now)
        .await
        .unwrap();
    assert_eq!(first.price_kind, "first");
    let second = billing::create_order(&c.pool, t, Tier::Plus, 1, "day-1", now + 5)
        .await
        .unwrap();
    assert_eq!(order_of(&c.pool, &first.order_no).await.status, "cancelled");
    assert_eq!(second.status, "pending");
    // 取消的首购单释放首购资格，新单仍按首购价
    assert_eq!(second.price_kind, "first");
    let first_used: i64 =
        sqlx::query_scalar("SELECT first_purchase FROM billing_orders WHERE order_no = ?")
            .bind(&first.order_no)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(first_used, 0, "取消的首购单不能占用首购资格");

    // 24 小时窗口内累计 10 笔后，第 11 笔被拒绝；窗口滑过后可重新下单
    for i in 2..billing::DAILY_ORDER_LIMIT {
        billing::create_order(&c.pool, t, Tier::Plus, 1, &format!("day-{i}"), now + i)
            .await
            .unwrap();
    }
    let err = billing::create_order(
        &c.pool,
        t,
        Tier::Plus,
        1,
        "day-over",
        now + billing::DAILY_ORDER_LIMIT,
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("上限"), "{err}");
    billing::create_order(
        &c.pool,
        t,
        Tier::Plus,
        1,
        "next-window",
        now + billing::DAILY_ORDER_WINDOW_SECS + 1,
    )
    .await
    .unwrap();
}

/// P0-2：订单过期或取消后 60 秒内，原应付金额仍被占用，新订单不会复用同一金额。
#[tokio::test]
async fn expired_or_cancelled_order_amount_stays_cooled_down() {
    async fn taken(pool: &SqlitePool, ts: i64) -> Vec<i64> {
        let mut tx = pool.begin().await.unwrap();
        let v = billing::taken_pay_cents(&mut tx, ts).await.unwrap();
        tx.commit().await.unwrap();
        v
    }
    let c = setup().await;
    let a = tenant(&c.pool, "a@example.com").await;
    let now = 1_800_000_000_i64;
    let old = billing::create_order(&c.pool, a, Tier::Plus, 1, "cool-old", now)
        .await
        .unwrap();
    billing::expire_orders(&c.pool, old.expires_at)
        .await
        .unwrap();
    assert_eq!(order_of(&c.pool, &old.order_no).await.status, "expired");

    // 过期后 5 秒：旧金额仍被占用，新租户下单不会拿到同一金额
    let within = old.expires_at + 5;
    assert!(taken(&c.pool, within).await.contains(&old.pay_cents));
    for i in 0..30 {
        let t = tenant(&c.pool, &format!("u{i}@example.com")).await;
        let o = billing::create_order(&c.pool, t, Tier::Plus, 1, &format!("k{i}"), within)
            .await
            .unwrap();
        assert_ne!(o.pay_cents, old.pay_cents, "冷却期内不能复用旧单金额");
    }

    // 过期 61 秒后旧金额释放
    let after = old.expires_at + billing::AMOUNT_COOLDOWN_SECS + 1;
    assert!(!taken(&c.pool, after).await.contains(&old.pay_cents));

    // 被取消的订单在冷却期内同样占用金额
    let c1 = billing::create_order(&c.pool, a, Tier::Plus, 1, "cool-a1", after)
        .await
        .unwrap();
    let c2 = billing::create_order(&c.pool, a, Tier::Plus, 1, "cool-a2", after)
        .await
        .unwrap();
    assert_eq!(order_of(&c.pool, &c1.order_no).await.status, "cancelled");
    assert_ne!(c1.pay_cents, c2.pay_cents);
    assert!(taken(&c.pool, after).await.contains(&c1.pay_cents));
}

/// P0-3：配置收款类型白名单后，非白名单收入（如转账）不参与匹配，只进待认领；
/// 白名单内的正常收款流水仍自动结算。
#[tokio::test]
async fn non_whitelisted_income_does_not_settle_any_order() {
    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    let now = 1_800_000_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "key-type", now)
        .await
        .unwrap();
    let wl = billing::match_type_whitelist_from("收款码");
    let mut transfer = txn(
        &pay_yuan_of(&order),
        &bj_of(now + 30),
        "2026121923001456151613130661",
    );
    transfer.type_tag = "转账".into();
    assert_eq!(
        billing::process_transaction_with(&c.pool, &transfer, now + 60, &wl)
            .await
            .unwrap(),
        MatchOutcome::Unmatched(transfer.alipay_order_no.clone())
    );
    assert_eq!(order_of(&c.pool, &order.order_no).await.status, "pending");
    let reason: String =
        sqlx::query_scalar("SELECT reason FROM billing_unmatched_transactions WHERE trade_no = ?")
            .bind(&transfer.alipay_order_no)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(reason, "non_qr_income");

    // 白名单内的收款流水正常结算
    let mut ok = txn(
        &pay_yuan_of(&order),
        &bj_of(now + 40),
        "2026121923001456151613130662",
    );
    ok.type_tag = "收款码".into();
    assert_eq!(
        billing::process_transaction_with(&c.pool, &ok, now + 70, &wl)
            .await
            .unwrap(),
        MatchOutcome::Paid(order.order_no.clone())
    );
}

/// P0-4：付款时间在有效期内、但订单已过期且查账晚到时，在过期后 15 分钟宽限内仍自动结算；
/// 超过宽限或付款本身晚于过期的都不结算。
#[tokio::test]
async fn late_discovered_payment_within_validity_settles_during_grace_only() {
    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    settings::set(&c.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = 1_800_000_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "grace-1", now)
        .await
        .unwrap();
    let paid_ts = order.expires_at - 2; // 有效期内付款
    // 订单已被定时任务置为过期
    billing::expire_orders(&c.pool, order.expires_at + 1)
        .await
        .unwrap();
    assert_eq!(order_of(&c.pool, &order.order_no).await.status, "expired");
    let bill = txn(
        &pay_yuan_of(&order),
        &bj_of(paid_ts),
        "2026121923001456151613130771",
    );
    let found_at = order.expires_at + 300; // 过期 5 分钟后才查到
    assert_eq!(
        billing::process_transaction(&c.pool, &bill, found_at)
            .await
            .unwrap(),
        MatchOutcome::Paid(order.order_no.clone())
    );
    let paid = order_of(&c.pool, &order.order_no).await;
    assert_eq!(paid.status, "paid");
    assert_eq!(paid.paid_at, Some(paid_ts));
    // 首购资格在过期时被清零，补结算后恢复
    let first_purchase: i64 =
        sqlx::query_scalar("SELECT first_purchase FROM billing_orders WHERE order_no = ?")
            .bind(&order.order_no)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(first_purchase, 1);
    // 订阅从到账时刻起算
    let tier = membership::effective_tier(&c.pool, t, paid_ts + 10)
        .await
        .unwrap();
    assert_eq!(tier, Tier::Plus);

    // P3-2：过期后 2 小时才查到，只要到账时间在有效期内，7 天内仍自动结算
    let t2 = tenant(&c.pool, "b@example.com").await;
    let order2 = billing::create_order(&c.pool, t2, Tier::Plus, 1, "grace-2", now)
        .await
        .unwrap();
    billing::expire_orders(&c.pool, order2.expires_at + 1)
        .await
        .unwrap();
    let txn2 = txn(
        &pay_yuan_of(&order2),
        &bj_of(order2.expires_at - 2),
        "2026121923001456151613130772",
    );
    let found_late = order2.expires_at + 2 * 3600;
    assert_eq!(
        billing::process_transaction(&c.pool, &txn2, found_late)
            .await
            .unwrap(),
        MatchOutcome::Paid(order2.order_no.clone())
    );

    // 超过 7 天回溯上限才查到：不再自动结算
    let t3 = tenant(&c.pool, "c@example.com").await;
    let order3 = billing::create_order(&c.pool, t3, Tier::Plus, 1, "grace-3", now)
        .await
        .unwrap();
    billing::expire_orders(&c.pool, order3.expires_at + 1)
        .await
        .unwrap();
    let txn3 = txn(
        &pay_yuan_of(&order3),
        &bj_of(order3.expires_at - 2),
        "2026121923001456151613130773",
    );
    let too_late = order3.expires_at + billing::LATE_MATCH_MAX_AGE_SECS + 1;
    assert_eq!(
        billing::process_transaction(&c.pool, &txn3, too_late)
            .await
            .unwrap(),
        MatchOutcome::Unmatched(txn3.alipay_order_no.clone())
    );
    assert_eq!(order_of(&c.pool, &order3.order_no).await.status, "expired");
}

/// 用户按整数牌价付款：偏移池永不为 0，任何待支付订单都不会是这个金额，只能进待认领。
#[tokio::test]
async fn integer_price_payment_never_matches_any_order() {
    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    let now = 1_800_000_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "key-round", now)
        .await
        .unwrap();
    assert_eq!(order.list_price_cents, 190);
    assert!(
        order.pay_cents > order.list_price_cents,
        "偏移不能为 0：{}",
        order.pay_cents
    );
    // 另一笔待支付订单也占不到整数牌价（例如 6.90 或 7.00）；用另一个租户，避免取消本租户的待支付单
    let other_tenant = tenant(&c.pool, "b@example.com").await;
    let other = billing::create_order(&c.pool, other_tenant, Tier::Plus, 1, "key-round-2", now)
        .await
        .unwrap();
    assert_ne!(other.pay_cents, 690);
    assert_ne!(other.pay_cents % 100, 0);
    // 按整数牌价 1.90 元付款：不命中订单，进待认领，订单保持 pending
    let round = txn("1.90", &bj_of(now + 30), "2026121923001456151613130445");
    assert_eq!(
        billing::process_transaction(&c.pool, &round, now + 60)
            .await
            .unwrap(),
        MatchOutcome::Unmatched(round.alipay_order_no.clone())
    );
    assert_eq!(order_of(&c.pool, &order.order_no).await.status, "pending");
}

/// 订单过期后到账（即使在旧的 30 分钟宽限内、订单状态还没被定时任务改为 expired）也不自动结算。
#[tokio::test]
async fn payment_after_expiry_is_not_matched_without_grace() {
    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    let now = 1_800_000_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "key-exp2", now)
        .await
        .unwrap();
    assert_eq!(order.expires_at, now + billing::ORDER_TTL_SECS);
    // 到账时间 = 过期后 60 秒（旧实现有 1800 秒宽限会命中）
    let late_ts = order.expires_at + 60;
    let late = txn(
        &pay_yuan_of(&order),
        &bj_of(late_ts),
        "2026121923001456151613130446",
    );
    assert_eq!(
        billing::process_transaction(&c.pool, &late, late_ts)
            .await
            .unwrap(),
        MatchOutcome::Unmatched(late.alipay_order_no.clone())
    );
    assert_eq!(
        order_of(&c.pool, &order.order_no).await.status,
        "pending",
        "过期后到账不能自动结算"
    );
}

/// 到账时间比下单早 60 秒：旧 120 秒容差会命中，新 30 秒容差不命中。
#[tokio::test]
async fn payment_earlier_than_lookback_is_not_matched() {
    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    let now = 1_800_000_000_i64;
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "key-early", now)
        .await
        .unwrap();
    let early_ts = now - 60;
    let early = txn(
        &pay_yuan_of(&order),
        &bj_of(early_ts),
        "2026121923001456151613130447",
    );
    assert_eq!(
        billing::process_transaction(&c.pool, &early, now + 60)
            .await
            .unwrap(),
        MatchOutcome::Unmatched(early.alipay_order_no.clone())
    );
    assert_eq!(order_of(&c.pool, &order.order_no).await.status, "pending");
}

/// 用真实签名流程对 mock 网关拉一次账务明细，并走完整 reconcile_once。
#[tokio::test]
async fn reconcile_once_fetches_signed_bill_and_settles() {
    use std::sync::{Arc, Mutex};

    let c = setup().await;
    let t = tenant(&c.pool, "a@example.com").await;
    let now = chrono::Utc::now().timestamp();
    let order = billing::create_order(&c.pool, t, Tier::Starter, 1, "key-recon", now)
        .await
        .unwrap();
    let pay_yuan = format!("{}.{:02}", order.pay_cents / 100, order.pay_cents % 100);

    // mock 网关：校验请求带 sign 与 biz_content，返回带签名的账务明细
    let a = billing::testkit::test_alipay("");
    let private = a.private.clone();
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    let app = Router::new().route(
        "/gateway.do",
        get({
            let seen = seen2.clone();
            move |axum::extract::Query(q): axum::extract::Query<
                std::collections::HashMap<String, String>,
            >| {
                let private = private.clone();
                let seen = seen.clone();
                let pay_yuan = pay_yuan.clone();
                async move {
                    {
                        let mut g = seen.lock().unwrap();
                        g.push(q.get("method").cloned().unwrap_or_default());
                    }
                    let bj = chrono::DateTime::from_timestamp(now + 30, 0)
                        .unwrap()
                        .with_timezone(&chrono_tz::Asia::Shanghai)
                        .format("%Y-%m-%d %H:%M:%S")
                        .to_string();
                    let node = json!({
                        "code": "10000",
                        "msg": "Success",
                        "total_size": "1",
                        "detail_list": [{
                            "account_log_id": "log-1",
                            "alipay_order_no": "2026121923001456151613130555",
                            "merchant_order_no": "47976800724512944756153",
                            "direction": "收入",
                            "trans_amount": pay_yuan,
                            "trans_dt": bj,
                            "other_account": "**冰(784***@qq.com)",
                            "type": "交易"
                        }]
                    });
                    let body = sign_response_for_tests(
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

    let (fetched, paid, unmatched) = billing::reconcile_once(&c.pool, &cfg, now + 60)
        .await
        .unwrap();
    assert_eq!(fetched, 1);
    assert_eq!(paid, 1, "金额对上的入账应自动结算");
    assert_eq!(unmatched, 0);
    let status = order_of(&c.pool, &order.order_no).await.status;
    assert_eq!(status, "paid");
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        ["alipay.data.bill.accountlog.query"]
    );
    // 24 小时活跃窗口内仍会继续查账（用来及时发现重复付款），但已处理流水不会重复结算
    let (fetched2, paid2, unmatched2) = billing::reconcile_once(&c.pool, &cfg, now + 90)
        .await
        .unwrap();
    assert_eq!((fetched2, paid2, unmatched2), (1, 0, 0));
    assert_eq!(seen.lock().unwrap().len(), 2);
    // 超过 24 小时活跃窗口且没有部分付款订单：不再查账
    let (fetched3, paid3, unmatched3) = billing::reconcile_once(&c.pool, &cfg, now + 25 * 3600)
        .await
        .unwrap();
    assert_eq!((fetched3, paid3, unmatched3), (0, 0, 0));
    assert_eq!(seen.lock().unwrap().len(), 2, "超出活跃窗口就不该再查账");
    drop(server);
}

/// 测试辅助：用 rsa 签名构造网关响应（与 billing::testkit 同一实现）。
fn sign_response_for_tests(
    private: &rsa::RsaPrivateKey,
    response_key: &str,
    node: &serde_json::Value,
) -> String {
    use rsa::signature::{SignatureEncoding, Signer};
    let frag = serde_json::to_string(node).unwrap();
    let key = rsa::pkcs1v15::SigningKey::<sha2::Sha256>::new(private.clone());
    let sig = key.sign(frag.as_bytes());
    let b64 = {
        use base64::Engine;
        base64::engine::general_purpose::STANDARD.encode(sig.to_bytes())
    };
    format!("{{\"{response_key}\":{frag},\"sign\":\"{b64}\"}}")
}
