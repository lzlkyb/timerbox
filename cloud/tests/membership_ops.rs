//! 第三刀验收：兑换码、赠送批次、人工关联待认领、退款登记。

mod common;

use common::*;
use timerbox_cloud::billing::{self, BillTxn};
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::membership_ops as ops;
use timerbox_cloud::models::TenantId;

struct Ctx {
    _dir: tempfile::TempDir,
    pool: SqlitePool,
}

async fn setup() -> Ctx {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::connect(&dir.path().join("ops.db")).await.unwrap();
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

#[tokio::test]
async fn code_batch_redemption_is_single_use_and_idempotent_on_retry() {
    let c = setup().await;
    let t = tenant(&c.pool, "u@example.com").await;
    let now = chrono::Utc::now().timestamp();
    let codes = ops::create_code_batch(
        &c.pool,
        ops::CodeBatch {
            operator: "admin",
            tier: Tier::Plus,
            months: 1,
            days: 0,
            count: 2,
            expires_at: now + 3600,
            note: "test",
        },
    )
    .await
    .unwrap();
    assert_eq!(codes.len(), 2);
    // 库里不存原码
    let stored: Vec<String> = sqlx::query_scalar("SELECT code_hash FROM membership_codes")
        .fetch_all(&c.pool)
        .await
        .unwrap();
    assert!(!stored.iter().any(|h| h == &codes[0]));

    // 无订阅时每次请求从当下起算，跨秒后也应各自获得完整的一个自然月。
    let before = chrono::Utc::now().timestamp();
    let preview = ops::preview_code(&c.pool, t, &codes[0]).await.unwrap();
    let again = ops::preview_code(&c.pool, t, &codes[0]).await.unwrap();
    let redeemed = ops::redeem_code(&c.pool, t, &codes[0]).await.unwrap();
    let after = chrono::Utc::now().timestamp();
    for result in [&preview, &again, &redeemed] {
        assert!(!result.already_redeemed);
        assert_eq!(result.tier, Tier::Plus);
        assert_eq!(result.months, 1);
        assert_eq!(result.days, 0);
        assert_eq!(result.current_end, None);
        assert!(result.pending_periods.is_empty());
        assert!((before..=after).contains(&result.start_at));
        assert_eq!(result.new_end, billing::add_months(result.start_at, 1));
    }
    assert_eq!(
        membership::effective_tier(&c.pool, t, now + 10)
            .await
            .unwrap(),
        Tier::Plus
    );

    // 同一用户重试同一个码：返回已成功结果（幂等，不二次加时长）
    let retry = ops::redeem_code(&c.pool, t, &codes[0]).await.unwrap();
    assert!(retry.already_redeemed);
    assert_eq!(retry.start_at, redeemed.start_at);
    assert_eq!(retry.new_end, redeemed.new_end);
    let subs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ?")
        .bind(t.0)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(subs, 1);

    // 别人用同一个码：报错
    let other = tenant(&c.pool, "o@example.com").await;
    assert!(ops::redeem_code(&c.pool, other, &codes[0]).await.is_err());

    // 过期码不能用
    let expired = ops::create_code_batch(
        &c.pool,
        ops::CodeBatch {
            operator: "admin",
            tier: Tier::Starter,
            months: 1,
            days: 0,
            count: 1,
            expires_at: now - 10,
            note: "old",
        },
    )
    .await
    .unwrap();
    let err = ops::redeem_code(&c.pool, other, &expired[0])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("过期"), "{err}");
}

#[tokio::test]
async fn code_cumulative_limit_is_365_days() {
    let c = setup().await;
    let t = tenant(&c.pool, "u@example.com").await;
    let now = chrono::Utc::now().timestamp();
    // 12 张年卡 = 360 月·天等效 360*30 天？用 12 个月 = 360 天，两张就 720 超限
    let codes = ops::create_code_batch(
        &c.pool,
        ops::CodeBatch {
            operator: "admin",
            tier: Tier::Plus,
            months: 12,
            days: 0,
            count: 2,
            expires_at: now + 3600,
            note: "big",
        },
    )
    .await
    .unwrap();
    ops::redeem_code(&c.pool, t, &codes[0]).await.unwrap();
    let err = ops::redeem_code(&c.pool, t, &codes[1])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("365"), "{err}");
}

#[tokio::test]
async fn grant_batch_is_idempotent_per_batch_and_tenant() {
    let c = setup().await;
    let a = tenant(&c.pool, "a@example.com").await;
    let b = tenant(&c.pool, "b@example.com").await;
    let now = chrono::Utc::now().timestamp();
    let (ok, skip) = ops::grant_batch(
        &c.pool,
        ops::GrantBatch {
            operator: "admin",
            batch_key: "launch_gift_2026",
            tier: Tier::Plus,
            months: 1,
            days: 0,
            tenant_ids: &[a.0, b.0],
            reason: "上线首发送 1 个月 Plus",
        },
    )
    .await
    .unwrap();
    assert_eq!((ok, skip), (2, 0));
    assert_eq!(
        membership::effective_tier(&c.pool, a, now + 10)
            .await
            .unwrap(),
        Tier::Plus
    );
    // 重跑同一批次：全部跳过，不重复加时长
    let (ok, skip) = ops::grant_batch(
        &c.pool,
        ops::GrantBatch {
            operator: "admin",
            batch_key: "launch_gift_2026",
            tier: Tier::Plus,
            months: 1,
            days: 0,
            tenant_ids: &[a.0, b.0],
            reason: "重跑",
        },
    )
    .await
    .unwrap();
    assert_eq!((ok, skip), (0, 2));
    let subs: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ?")
        .bind(a.0)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(subs, 1);
    // 新批次可以再发，时长顺延
    let (ok, _) = ops::grant_batch(
        &c.pool,
        ops::GrantBatch {
            operator: "admin",
            batch_key: "incident_2026_12",
            tier: Tier::Plus,
            months: 0,
            days: 3,
            tenant_ids: &[a.0],
            reason: "补偿 3 天",
        },
    )
    .await
    .unwrap();
    assert_eq!(ok, 1);
    let end: i64 = sqlx::query_scalar(
        "SELECT MAX(ends_at) FROM subscriptions WHERE tenant_id = ? AND status = 'active'",
    )
    .bind(a.0)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    let first_end: i64 = sqlx::query_scalar(
        "SELECT ends_at FROM subscriptions WHERE tenant_id = ? AND source_ref LIKE 'launch_gift_2026:%'",
    )
    .bind(a.0)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(end, first_end + 3 * 86_400, "同套餐应顺延而不是并行");
}

#[tokio::test]
async fn unmatched_link_requires_reason_and_matching_amount_and_settles() {
    let c = setup().await;
    let t = tenant(&c.pool, "u@example.com").await;
    let now = chrono::Utc::now().timestamp();
    // 建一张已过期订单，模拟「过期后到账」进待认领
    let order = billing::create_order(&c.pool, t, Tier::Starter, 1, "k-link", now - 7200)
        .await
        .unwrap();
    let pay_yuan = format!("{}.{:02}", order.pay_cents / 100, order.pay_cents % 100);
    let bj = chrono::DateTime::from_timestamp(now - 10, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let txn = BillTxn {
        account_log_id: "log-link".into(),
        alipay_order_no: "2026121923001456151613130777".into(),
        merchant_order_no: String::new(),
        direction: "收入".into(),
        trans_amount: pay_yuan,
        trans_dt: bj,
        other_account: "**冰(784***@qq.com)".into(),
        type_tag: "交易".into(),
    };
    billing::expire_orders(&c.pool, now).await.unwrap();
    let outcome = billing::process_transaction(&c.pool, &txn, now)
        .await
        .unwrap();
    assert!(matches!(outcome, billing::MatchOutcome::Unmatched(_)));
    let (id,): (i64,) =
        sqlx::query_as("SELECT id FROM billing_unmatched_transactions WHERE trade_no = ?")
            .bind(&txn.alipay_order_no)
            .fetch_one(&c.pool)
            .await
            .unwrap();

    // 不填原因：拒绝
    assert!(
        ops::link_unmatched(&c.pool, "admin", id, &order.order_no, "")
            .await
            .is_err()
    );
    // 金额不符订单：拒绝
    let other_order = billing::create_order(&c.pool, t, Tier::Plus, 12, "k-other", now)
        .await
        .unwrap();
    let err = ops::link_unmatched(&c.pool, "admin", id, &other_order.order_no, "人工核对")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("金额"), "{err}");

    // 正确关联：订单变 paid、订阅入账、流水 state=linked、记审计
    ops::link_unmatched(
        &c.pool,
        "admin",
        id,
        &order.order_no,
        "用户申诉，人工核对后补单",
    )
    .await
    .unwrap();
    let (status, trade): (String, String) =
        sqlx::query_as("SELECT status, pay_trade_no FROM billing_orders WHERE order_no = ?")
            .bind(&order.order_no)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(status, "paid");
    assert_eq!(trade, txn.alipay_order_no);
    let (ustatus, note): (String, String) =
        sqlx::query_as("SELECT status, note FROM billing_unmatched_transactions WHERE id = ?")
            .bind(id)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(ustatus, "linked");
    assert!(note.contains("人工核对"));
    assert_eq!(
        membership::effective_tier(&c.pool, t, now + 10)
            .await
            .unwrap(),
        Tier::Starter
    );
    // 同一条流水不能再关联一次
    assert!(
        ops::link_unmatched(&c.pool, "admin", id, &order.order_no, "再来一次")
            .await
            .is_err()
    );
    // P0-5：过期首购单经人工关联补结算后必须恢复占用首购资格，下一单不能再按首购价
    let first_purchase: i64 =
        sqlx::query_scalar("SELECT first_purchase FROM billing_orders WHERE order_no = ?")
            .bind(&order.order_no)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(first_purchase, 1, "补结算的首购单必须占用首购资格");
    let next = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-next", now)
        .await
        .unwrap();
    assert_eq!(next.price_kind, "regular");
}

/// P0-5：申诉直接补结算必须带可核对的支付宝交易号；空交易号或重复使用的交易号都拒绝，
/// 首购单补结算后恢复占用首购资格并写入支付事件。
#[tokio::test]
async fn appeal_settlement_requires_unused_verifiable_trade_no() {
    let c = setup().await;
    let t = tenant(&c.pool, "u@example.com").await;
    let now = chrono::Utc::now().timestamp();
    let order = billing::create_order(&c.pool, t, Tier::Starter, 1, "k-appeal", now)
        .await
        .unwrap();
    let err = ops::settle_appeal_order(&c.pool, "admin", &order.order_no, "  ", "人工核对")
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("交易号"), "{err}");
    // 订单保持待支付，未发放订阅
    let status: String = sqlx::query_scalar("SELECT status FROM billing_orders WHERE order_no = ?")
        .bind(&order.order_no)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(status, "pending");

    // 伪造交易号不在账务记录里：拒绝（P3-5）
    let forged = ops::settle_appeal_order(
        &c.pool,
        "admin",
        &order.order_no,
        "FAKE-TRADE-000",
        "伪造交易号",
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(forged.contains("不在账务"), "{forged}");
    // 预置已核对的账务流水（支付事件）供补单校验
    sqlx::query(
        "INSERT INTO payment_events (channel, trade_no, amount_cents, paid_at, outcome, created_at) \
         VALUES ('alipay_bill', 'REAL-TRADE-001', ?, '', 'unmatched', ?)",
    )
    .bind(order.pay_cents)
    .bind(now)
    .execute(&c.pool)
    .await
    .unwrap();
    ops::settle_appeal_order(
        &c.pool,
        "admin",
        &order.order_no,
        "REAL-TRADE-001",
        "人工核对到账",
    )
    .await
    .unwrap();
    let (status, trade, first): (String, String, i64) = sqlx::query_as(
        "SELECT status, pay_trade_no, first_purchase FROM billing_orders WHERE order_no = ?",
    )
    .bind(&order.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(status, "paid");
    assert_eq!(trade, "REAL-TRADE-001");
    assert_eq!(first, 1);
    let ev: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM payment_events WHERE trade_no = 'REAL-TRADE-001' AND outcome = 'matched' AND order_no = ?",
    )
    .bind(&order.order_no)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(ev, 1);

    // 同一交易号不能再给另一张订单使用
    let t2 = tenant(&c.pool, "v@example.com").await;
    let order2 = billing::create_order(&c.pool, t2, Tier::Starter, 1, "k-appeal2", now)
        .await
        .unwrap();
    let err = ops::settle_appeal_order(
        &c.pool,
        "admin",
        &order2.order_no,
        "REAL-TRADE-001",
        "重复使用",
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(err.contains("交易号"), "{err}");
}

#[tokio::test]
async fn refund_records_once_and_keeps_first_purchase_used() {
    let c = setup().await;
    let t = tenant(&c.pool, "u@example.com").await;
    let now = chrono::Utc::now().timestamp();
    let order = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-refund", now)
        .await
        .unwrap();
    assert_eq!(order.price_kind, "first");
    let pay_yuan = format!("{}.{:02}", order.pay_cents / 100, order.pay_cents % 100);
    let bj = chrono::DateTime::from_timestamp(now + 30, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let txn = BillTxn {
        account_log_id: "log-r".into(),
        alipay_order_no: "2026121923001456151613130888".into(),
        merchant_order_no: String::new(),
        direction: "收入".into(),
        trans_amount: pay_yuan,
        trans_dt: bj,
        other_account: "**冰(784***@qq.com)".into(),
        type_tag: "交易".into(),
    };
    billing::process_transaction(&c.pool, &txn, now + 60)
        .await
        .unwrap();

    // 超额退款：拒绝
    assert!(
        ops::record_refund(
            &c.pool,
            "admin",
            &order.order_no,
            order.pay_cents + 1,
            "",
            "x"
        )
        .await
        .is_err()
    );
    // 正常登记
    let refund_no = ops::record_refund(
        &c.pool,
        "admin",
        &order.order_no,
        order.pay_cents,
        "ALI20261219001",
        "7 天内未使用，全额退",
    )
    .await
    .unwrap();
    assert!(refund_no.starts_with("RF"));
    let status: String = sqlx::query_scalar("SELECT status FROM billing_orders WHERE order_no = ?")
        .bind(&order.order_no)
        .fetch_one(&c.pool)
        .await
        .unwrap();
    assert_eq!(status, "refunded");
    // 同订单不能重复登记退款
    assert!(
        ops::record_refund(&c.pool, "admin", &order.order_no, 100, "", "重复")
            .await
            .is_err()
    );
    // 退款后首购资格不恢复：下一单仍是常规价
    let next = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-after-refund", now + 100)
        .await
        .unwrap();
    assert_eq!(next.price_kind, "regular");
    // 权益流水里有退款记录
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM membership_events WHERE tenant_id = ? AND kind = 'refund'",
    )
    .bind(t.0)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(n, 1);
}

#[tokio::test]
async fn code_batch_restrictions_batch_admin_and_natural_days() {
    let c = setup().await;
    let a = tenant(&c.pool, "a@example.com").await;
    let b = tenant(&c.pool, "b@example.com").await;

    // 1) 指定用户 + 每人限兑 1 次 + 批次备注与停用
    let created = ops::create_code_batch_with(
        &c.pool,
        ops::CodeBatch {
            operator: "admin",
            tier: Tier::Plus,
            months: 1,
            days: 0,
            count: 3,
            expires_at: 0,
            note: "VIP 专用",
        },
        ops::CodeBatchOptions {
            allowed_email: "B@Example.com",
            per_user_limit: 1,
            user_days_cap: 365,
        },
    )
    .await
    .unwrap();
    assert_eq!(created.allowed_tenant_id, Some(b.0));
    assert_eq!(created.codes.len(), 3);
    let stored_batch: String =
        sqlx::query_scalar("SELECT batch FROM membership_codes WHERE batch_id = ? LIMIT 1")
            .bind(created.batch_id)
            .fetch_one(&c.pool)
            .await
            .unwrap();
    assert_eq!(stored_batch, created.batch_key);

    // A 不是指定用户：预览与兑换均拒绝
    let err = ops::preview_code(&c.pool, a, &created.codes[0])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("仅限指定用户"), "{err}");
    let err = ops::redeem_code(&c.pool, a, &created.codes[0])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("仅限指定用户"), "{err}");

    // B 兑换第一张成功，并记录自然日天数
    ops::redeem_code(&c.pool, b, &created.codes[0])
        .await
        .unwrap();
    let (days_col, natural): (i64, i64) = sqlx::query_as(
        "SELECT days, natural_days FROM membership_code_redemptions WHERE tenant_id = ? ORDER BY id DESC LIMIT 1",
    )
    .bind(b.0)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(days_col, 30, "旧列按月数×30 保持原语义");
    assert!((28..=31).contains(&natural), "自然月实际天数 {natural}");

    // 同批次第二张：每人限兑 1 次拦截（可读提示），预览同口径
    let err = ops::redeem_code(&c.pool, b, &created.codes[1])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("每人最多兑换 1 次"), "{err}");
    let err = ops::preview_code(&c.pool, b, &created.codes[1])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("每人最多兑换 1 次"), "{err}");

    // 批次列表与详情：统计、备注、指定用户、兑换记录，不含原码
    let list = timerbox_cloud::membership_report::code_batches_list(&c.pool, 20)
        .await
        .unwrap();
    let row = list["batches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == created.batch_id)
        .unwrap()
        .clone();
    assert_eq!(row["used"], 1);
    assert_eq!(row["unused"], 2);
    assert_eq!(row["allowed_email"], "b@example.com");
    assert_eq!(row["note"], "VIP 专用");
    let detail = timerbox_cloud::membership_report::code_batch_detail(&c.pool, created.batch_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(detail["redemptions"].as_array().unwrap().len(), 1);
    assert_eq!(detail["redemptions"][0]["email"], "b@example.com");
    assert_eq!(detail["codes"].as_array().unwrap().len(), 3);
    assert!(!detail.to_string().contains(&created.codes[0]));

    // 停用批次：未兑换的码被停用，已兑换权益不受影响；重复停用幂等
    let n = ops::disable_code_batch(&c.pool, "admin", created.batch_id, "活动结束")
        .await
        .unwrap();
    assert_eq!(n, 2);
    assert_eq!(
        ops::disable_code_batch(&c.pool, "admin", created.batch_id, "")
            .await
            .unwrap(),
        0
    );
    let err = ops::redeem_code(&c.pool, b, &created.codes[1])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("停用"), "{err}");
    let now = chrono::Utc::now().timestamp();
    assert_eq!(
        membership::effective_tier(&c.pool, b, now + 60)
            .await
            .unwrap(),
        Tier::Plus
    );

    // 2) 批次设置更小的累计天数上限（15 天）+ 每人可兑 2 次
    let limited = ops::create_code_batch_with(
        &c.pool,
        ops::CodeBatch {
            operator: "admin",
            tier: Tier::Starter,
            months: 0,
            days: 10,
            count: 2,
            expires_at: 0,
            note: "小上限",
        },
        ops::CodeBatchOptions {
            allowed_email: "",
            per_user_limit: 2,
            user_days_cap: 15,
        },
    )
    .await
    .unwrap();
    ops::redeem_code(&c.pool, a, &limited.codes[0])
        .await
        .unwrap();
    let err = ops::redeem_code(&c.pool, a, &limited.codes[1])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("不能超过 15 天"), "{err}");
    assert!(err.contains("最多还能兑换 5 天"), "{err}");
    let err = ops::preview_code(&c.pool, a, &limited.codes[1])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("不能超过 15 天"), "{err}");

    // 超过通用 365 天的批次上限被拒
    let bad = ops::create_code_batch_with(
        &c.pool,
        ops::CodeBatch {
            operator: "admin",
            tier: Tier::Starter,
            months: 1,
            days: 0,
            count: 1,
            expires_at: 0,
            note: "",
        },
        ops::CodeBatchOptions {
            allowed_email: "",
            per_user_limit: 1,
            user_days_cap: 400,
        },
    )
    .await;
    assert!(bad.is_err());
}

#[tokio::test]
async fn batch_days_cap_is_scoped_to_its_own_batch() {
    let c = setup().await;
    let t = tenant(&c.pool, "scope@example.com").await;
    let batch = |note: &'static str| ops::CodeBatch {
        operator: "admin",
        tier: Tier::Starter,
        months: 0,
        days: 10,
        count: 2,
        expires_at: 0,
        note,
    };
    let opts = || ops::CodeBatchOptions {
        allowed_email: "",
        per_user_limit: 2,
        user_days_cap: 15,
    };
    let first = ops::create_code_batch_with(&c.pool, batch("A"), opts())
        .await
        .unwrap();
    ops::redeem_code(&c.pool, t, &first.codes[0]).await.unwrap();
    // 同一批次第二张仍受本批次 15 天上限约束
    let err = ops::redeem_code(&c.pool, t, &first.codes[1])
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("本批次") && err.contains("15"), "{err}");

    // 另一批次有独立的 15 天额度：A 批次用掉的 10 天不占用 B 批次
    let second = ops::create_code_batch_with(&c.pool, batch("B"), opts())
        .await
        .unwrap();
    ops::redeem_code(&c.pool, t, &second.codes[0])
        .await
        .unwrap();
    let used: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(natural_days), 0) FROM membership_code_redemptions WHERE tenant_id = ?",
    )
    .bind(t.0)
    .fetch_one(&c.pool)
    .await
    .unwrap();
    assert_eq!(used, 20, "两批各 10 天都成功入账");
}
