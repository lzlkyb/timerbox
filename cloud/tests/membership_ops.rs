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

    // 预览不占用代码：重复预览结果一致，码仍可用
    let preview = ops::preview_code(&c.pool, t, &codes[0]).await.unwrap();
    assert_eq!(preview.tier, Tier::Plus);
    assert_eq!(preview.months, 1);
    assert!(!preview.already_redeemed);
    assert!(preview.new_end > now);
    let again = ops::preview_code(&c.pool, t, &codes[0]).await.unwrap();
    assert_eq!(preview, again);
    let redeemed = ops::redeem_code(&c.pool, t, &codes[0]).await.unwrap();
    assert!(!redeemed.already_redeemed);
    assert_eq!(redeemed.tier, preview.tier);
    assert_eq!(redeemed.months, preview.months);
    assert_eq!(redeemed.new_end, preview.new_end, "实际到账应与预览一致");
    assert_eq!(redeemed.new_end, preview.new_end);
    let (tier, months, end) = (redeemed.tier, redeemed.months, redeemed.new_end);
    assert_eq!(tier, Tier::Plus);
    assert_eq!(months, 1);
    assert!(end > now);
    assert_eq!(
        membership::effective_tier(&c.pool, t, now + 10)
            .await
            .unwrap(),
        Tier::Plus
    );

    // 同一用户重试同一个码：返回已成功结果（幂等，不二次加时长）
    let retry = ops::redeem_code(&c.pool, t, &codes[0]).await.unwrap();
    assert!(retry.already_redeemed);
    assert_eq!(retry.new_end, end);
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
