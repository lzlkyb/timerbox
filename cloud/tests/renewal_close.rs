//! 方案 §3.4 / §5.3 / §6.4：到期前 7 天内续费回馈 15 天、过期 30 天内续费保留配置与凭据、
//! 独立日终对账记录前一日异常。

mod common;

use common::*;
use timerbox_cloud::billing::{self, BillTxn};
use timerbox_cloud::billing_daily_close;
use timerbox_cloud::membership::{self, Tier};
use timerbox_cloud::settings;

/// 给租户加一段已支付购买订阅（可查到订单号用于回馈判断）。
async fn buy(
    pool: &SqlitePool,
    t: TenantId,
    tier: Tier,
    months: i64,
    key: &str,
    now: i64,
) -> billing::Order {
    billing::create_order(pool, t, tier, months, key, now)
        .await
        .unwrap()
}

/// 用一笔到账流水结算订单（真实路径，含续费回馈）。
async fn pay(pool: &SqlitePool, order: &billing::Order, paid_at: i64, trade: &str) {
    let pay_yuan = format!("{}.{:02}", order.pay_cents / 100, order.pay_cents % 100);
    let bj = chrono::DateTime::from_timestamp(paid_at, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let txn = BillTxn {
        account_log_id: format!("log-{trade}"),
        alipay_order_no: trade.into(),
        merchant_order_no: String::new(),
        direction: "收入".into(),
        trans_amount: pay_yuan,
        trans_dt: bj,
        other_account: "**冰(784***@qq.com)".into(),
        type_tag: "交易".into(),
    };
    assert_eq!(
        billing::process_transaction(pool, &txn, paid_at + 30)
            .await
            .unwrap(),
        billing::MatchOutcome::Paid(order.order_no.clone())
    );
}

fn bj_str(ts: i64) -> String {
    chrono::DateTime::from_timestamp(ts, 0)
        .unwrap()
        .with_timezone(&chrono_tz::Asia::Shanghai)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

#[tokio::test]
async fn renewal_within_seven_days_gets_fifteen_day_bonus_once() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    // 先买 Plus 1 个月（首单）
    let first = buy(&t.pool, t.tenant, Tier::Plus, 1, "r-1", now).await;
    pay(&t.pool, &first, now + 10, "TXRENEW1").await;
    let first_end: i64 = sqlx::query_scalar(
        "SELECT ends_at FROM subscriptions WHERE tenant_id = ? AND source = 'purchase' AND source_ref = ?",
    )
    .bind(t.tenant.0)
    .bind(&first.order_no)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(
        !sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ? AND source = 'renewal'"
        )
        .bind(t.tenant.0)
        .fetch_one(&t.pool)
        .await
        .unwrap()
        .gt(&0),
        "首单不是续费，不发回馈"
    );

    // 模拟快到期的订阅：把现有订阅的到期时间改成 5 天后
    let soon = now + 5 * 86_400;
    sqlx::query("UPDATE subscriptions SET ends_at = ? WHERE tenant_id = ?")
        .bind(soon)
        .bind(t.tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();
    let second = buy(&t.pool, t.tenant, Tier::Plus, 1, "r-2", now + 100).await;
    pay(&t.pool, &second, now + 110, "TXRENEW2").await;
    // 主权益从原到期时间顺延 1 个月，回馈 15 天再接在末尾
    let subs: Vec<(String, String, i64, i64)> = sqlx::query_as(
        "SELECT source, source_ref, starts_at, ends_at FROM subscriptions WHERE tenant_id = ? ORDER BY ends_at",
    )
    .bind(t.tenant.0)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let purchase = subs
        .iter()
        .find(|s| s.1 == second.order_no)
        .expect("主权益已入账");
    assert_eq!(purchase.2, soon);
    let bonus = subs
        .iter()
        .find(|s| s.0 == "renewal")
        .expect("到期前 7 天内续费应赠送 15 天");
    assert_eq!(bonus.1, format!("renewal:{}", second.order_no));
    assert_eq!(bonus.2, purchase.3);
    assert_eq!(bonus.3, purchase.3 + 15 * 86_400);
    assert_eq!(bonus.0, "renewal");
    // 回馈通知一条
    let notice: Option<String> =
        sqlx::query_scalar("SELECT title FROM user_notices WHERE tenant_id = ? AND dedup = ?")
            .bind(t.tenant.0)
            .bind(format!("renewal:{}", second.order_no))
            .fetch_optional(&t.pool)
            .await
            .unwrap();
    assert_eq!(notice.as_deref(), Some("续费回馈：已赠送 15 天"));
    // 同订单重复结算不会重复发
    let again = billing::process_transaction(
        &t.pool,
        &BillTxn {
            account_log_id: "log-dup".into(),
            alipay_order_no: "TXRENEW2".into(),
            merchant_order_no: String::new(),
            direction: "收入".into(),
            trans_amount: format!("{}.{:02}", second.pay_cents / 100, second.pay_cents % 100),
            trans_dt: bj_str(now + 110),
            other_account: "**冰(784***@qq.com)".into(),
            type_tag: "交易".into(),
        },
        now + 120,
    )
    .await
    .unwrap();
    assert_eq!(again, billing::MatchOutcome::Duplicate);
    let bonus_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ? AND source = 'renewal'",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(bonus_count, 1);
    let _ = first_end;
}

#[tokio::test]
async fn renewal_outside_window_or_after_expiry_has_no_bonus() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let first = buy(&t.pool, t.tenant, Tier::Starter, 1, "o-1", now).await;
    pay(&t.pool, &first, now + 10, "TXOUT1").await;
    // 距到期还有 20 天：不在 7 天窗口内，不发回馈
    sqlx::query("UPDATE subscriptions SET ends_at = ? WHERE tenant_id = ?")
        .bind(now + 20 * 86_400)
        .bind(t.tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();
    let second = buy(&t.pool, t.tenant, Tier::Starter, 1, "o-2", now + 100).await;
    pay(&t.pool, &second, now + 110, "TXOUT2").await;
    let bonus: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ? AND source = 'renewal'",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(bonus, 0, "到期 20 天前续费不回馈");

    // 已过期后再买：从到账时刻起算，不回馈
    sqlx::query("UPDATE subscriptions SET ends_at = ? WHERE tenant_id = ?")
        .bind(now - 3600)
        .bind(t.tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();
    let third = buy(&t.pool, t.tenant, Tier::Starter, 1, "o-3", now + 200).await;
    pay(&t.pool, &third, now + 210, "TXOUT3").await;
    let bonus: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM subscriptions WHERE tenant_id = ? AND source = 'renewal'",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(bonus, 0, "过期后续费不回馈");
    let start: i64 = sqlx::query_scalar(
        "SELECT starts_at FROM subscriptions WHERE tenant_id = ? AND source = 'purchase' AND source_ref = ?",
    )
    .bind(t.tenant.0)
    .bind(&third.order_no)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(start, now + 210, "过期后购买从到账时刻起算");
}

#[tokio::test]
async fn expiry_keeps_config_and_credentials_for_thirty_days_and_resumes_on_renewal() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    // 先建 2 个云端任务 + 1 条凭据（此时会员开关关闭，Free 沿用旧额度，快照不受新上限限制）
    let dev = cloud_device(&t, "zepp-step", None).await;
    let dev_id = device_id_of(&t).await;
    for i in 2..=2 {
        let mut task = snapshot_task("zepp-step", None);
        task.local_id = format!("task-{i}");
        task.name = format!("任务{i}");
        device::replace_snapshot(&t.pool, &dev, &[snapshot_task("zepp-step", None), task])
            .await
            .unwrap();
    }
    credentials::upsert(
        &t.pool,
        &t.keys,
        t.tenant,
        dev_id,
        "测试机",
        &credentials::CredentialInput {
            kind: credentials::KIND_ZEPP.into(),
            subject: executor::ZEPP_SUBJECT.into(),
            label: "zepp@example.com".into(),
            origin: String::new(),
            payload: json!({"username": "zepp@example.com", "password": "pw"}),
        },
    )
    .await
    .unwrap();
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    // 先给 Plus 订阅，然后第 10 天过期
    let mut tx = t.pool.begin().await.unwrap();
    billing::grant_subscription(
        &mut tx,
        billing::GrantSpec {
            tenant_id: t.tenant.0,
            tier: Tier::Plus,
            source: "purchase",
            source_ref: "keep-1",
            base: now - 20 * 86_400,
            days: 0,
            months: 1,
            now: now - 20 * 86_400,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let expires = now - 3600;
    sqlx::query("UPDATE subscriptions SET starts_at = ?, ends_at = ? WHERE tenant_id = ?")
        .bind(now - 40 * 86_400)
        .bind(expires)
        .bind(t.tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();
    // 后台降级核对：Free 上限 1 个任务，超出 1 个暂停，不删除
    let changed = timerbox_cloud::membership_downgrade::sync_downgrades(&t.pool, now)
        .await
        .unwrap();
    assert_eq!(changed, 1);
    let (tasks, creds, paused): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT COUNT(*) FROM tasks WHERE tenant_id = ?), \
                (SELECT COUNT(*) FROM credentials WHERE tenant_id = ?), \
                (SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND paused = 1)",
    )
    .bind(t.tenant.0)
    .bind(t.tenant.0)
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(tasks, 2, "到期不删除任务");
    assert_eq!(creds, 1, "到期不删除凭据");
    assert_eq!(paused, 1, "超出 Free 上限的任务暂停");

    // 降级状态暴露保留窗口：到期 10 天，仍在 30 天保留期内
    let st = timerbox_cloud::membership_downgrade::state(&t.pool, t.tenant, now)
        .await
        .unwrap();
    assert_eq!(st.expired_at, Some(expires));
    assert_eq!(st.keep_until, Some(expires + 30 * 86_400));
    assert!(st.within_keep_window);
    assert_eq!(st.paused_now, 1);

    // 第 31 天：超出保留窗口（状态字段反映；配置仍不会被静默删除）
    let st_late =
        timerbox_cloud::membership_downgrade::state(&t.pool, t.tenant, expires + 31 * 86_400)
            .await
            .unwrap();
    assert!(!st_late.within_keep_window);

    // 保留窗口内续费：暂停解除，配置与凭据照旧
    let order = buy(&t.pool, t.tenant, Tier::Plus, 1, "keep-renew", now).await;
    pay(&t.pool, &order, now + 100, "TXKEEP1").await;
    let paused_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE tenant_id = ? AND paused = 1")
            .bind(t.tenant.0)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(paused_after, 0, "续费后恢复暂停任务");
    let tasks_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tasks WHERE tenant_id = ?")
        .bind(t.tenant.0)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(tasks_after, 2);
    let creds_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM credentials WHERE tenant_id = ?")
            .bind(t.tenant.0)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(creds_after, 1);
}

#[tokio::test]
async fn daily_close_records_open_unmatched_and_requires_no_pending_orders() {
    let t = setup().await;
    let now = chrono::Utc::now().timestamp();
    // 没有待支付订单，也会做日终核对；一笔昨日待认领流水会被记为异常
    let (day, start, end) = billing_daily_close::previous_day_window(&t.pool, now)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO billing_unmatched_transactions \
         (channel, trade_no, amount_cents, trans_dt, reason, status, created_at, updated_at) \
         VALUES ('alipay_bill', 'TXCLOSE1', 690, '2026-12-19 08:00:00', 'amount_mismatch', 'pending', ?, ?)",
    )
    .bind(start + 60)
    .bind(start + 60)
    .execute(&t.pool)
    .await
    .unwrap();
    let due = billing_daily_close::run_if_due(&t.pool, None, end + 600)
        .await
        .unwrap()
        .expect("过零点宽限期后应生成日终记录");
    assert_eq!(due.day, day);
    assert_eq!(due.open_unmatched, 1);
    assert!(!due.alipay_checked);
    assert!(due.alerts.contains("待认领流水"), "{}", due.alerts);
    assert!(
        due.alerts.contains("未配置支付宝查账参数"),
        "{}",
        due.alerts
    );

    // 同一天再调用不重复记录
    let again = billing_daily_close::run_if_due(&t.pool, None, end + 900)
        .await
        .unwrap();
    assert!(again.is_none());
    let rows = billing_daily_close::recent(&t.pool, 5).await.unwrap();
    assert_eq!(rows.len(), 1);

    // 审计记了一条日终对账异常
    let audit: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM audit WHERE action = 'billing.daily_close'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(audit, 1);
}

#[tokio::test]
async fn admin_can_read_daily_close_records() {
    let t = setup().await;
    let admin_token = app_login_admin(&t).await;
    let res = send(
        &t.app,
        Request::builder()
            .method("GET")
            .uri("/api/app/admin/billing/daily-close")
            .header(header::AUTHORIZATION, format!("Bearer {admin_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = serde_json::from_str(&body_text(res).await).unwrap();
    assert!(body["closes"].is_array());

    // 普通用户 403
    let user_token = app_login(&t.app, "a@example.com", "password-123").await;
    let res = send(
        &t.app,
        Request::builder()
            .method("GET")
            .uri("/api/app/admin/billing/daily-close")
            .header(header::AUTHORIZATION, format!("Bearer {user_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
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
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = serde_json::from_str(&body_text(res).await).unwrap();
    body["token"].as_str().unwrap().to_string()
}

async fn app_login_admin(t: &T) -> String {
    auth::create_tenant(&t.pool, "boss@example.com", "password-123", true)
        .await
        .unwrap();
    app_login(&t.app, "boss@example.com", "password-123").await
}
