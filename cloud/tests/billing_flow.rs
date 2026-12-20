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
                price_version, status, pay_trade_no, created_at, expires_at, paid_at \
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
    let mut pays = Vec::new();
    for i in 0..5 {
        let o = billing::create_order(&c.pool, t, Tier::Plus, 1, &format!("k{i}"), now)
            .await
            .unwrap();
        // 首单月付走首购价 190 分；首单之后的其他单走常规价
        pays.push(o.pay_cents);
    }
    // 第一单是首购价 + 偏移，后四单是同价 + 不同偏移：互不相同
    assert_eq!(pays[0] / 100, 1, "首购 1.9 元");
    let later: Vec<i64> = pays[1..].to_vec();
    let mut sorted = later.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        later.len(),
        "同窗口未关闭订单应付金额不能撞车"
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

    // 首购资格用掉后，第二单起价格回到常规价（690 分）附近
    let second = billing::create_order(&c.pool, t, Tier::Plus, 1, "k-other", now)
        .await
        .unwrap();
    assert_eq!(second.price_kind, "regular");
    assert!(second.pay_cents >= 690 && second.pay_cents < 790);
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
    // 再跑一次：已结算，不再有 pending 订单，不发新请求
    let (fetched2, paid2, unmatched2) = billing::reconcile_once(&c.pool, &cfg, now + 90)
        .await
        .unwrap();
    assert_eq!((fetched2, paid2, unmatched2), (0, 0, 0));
    assert_eq!(seen.lock().unwrap().len(), 1, "没有待核对订单就不该再查账");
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
