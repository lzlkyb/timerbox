use sqlx::SqlitePool;
use timerbox_cloud::{auth, device};
use timerbox_cloud::{
    billing, db,
    membership::{self, Tier},
    membership_downgrade as down, membership_gifts as gifts, membership_notify as notify,
    membership_ops as ops, membership_referral as referral, membership_suspend as pause,
    models::TenantId,
    settings,
};
const DAY: i64 = 86400;
async fn account(p: &SqlitePool, email: &str) -> TenantId {
    TenantId(sqlx::query_scalar("INSERT INTO tenants(email,password_hash,plan,created_at) VALUES (?,'x','free',0) RETURNING id").bind(email).fetch_one(p).await.unwrap())
}

async fn tasks(p: &SqlitePool, t: TenantId, n: i64) {
    for i in 0..n {
        sqlx::query("INSERT INTO tasks (tenant_id,local_id,kind,name,schedule_json,executor,created_at,updated_at) VALUES (?,?,'zepp-step',?,'{}','cloud',0,0)").bind(t.0).bind(i.to_string()).bind(i.to_string()).execute(p).await.unwrap();
    }
}

async fn active(p: &SqlitePool, t: TenantId) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM tasks WHERE tenant_id=? AND paused=0 AND executor='cloud'",
    )
    .bind(t.0)
    .fetch_one(p)
    .await
    .unwrap()
}

async fn purchase(p: &SqlitePool, t: TenantId, now: i64, months: i64) -> billing::Order {
    let o = billing::create_order(p, t, Tier::Plus, months, "first-order", now)
        .await
        .unwrap();
    let mut conn = p.acquire().await.unwrap();
    sqlx::query(
        "UPDATE billing_orders SET status='paid',paid_at=?,paid_cents=pay_cents WHERE order_no=?",
    )
    .bind(now)
    .bind(&o.order_no)
    .execute(&mut *conn)
    .await
    .unwrap();
    billing::grant_order_purchase(&mut conn, &o, now, now)
        .await
        .unwrap();
    o
}

async fn reward(p: &SqlitePool, t: TenantId, now: i64, email: &str) -> i64 {
    let code = referral::ensure_code(p, t, now).await.unwrap();
    let b = account(p, email).await;
    assert!(
        referral::bind_on_register(p, b, &code, None, now)
            .await
            .unwrap()
    );
    referral::on_device_bound(p, b, now + 60).await.unwrap();
    sqlx::query_scalar(
        "SELECT id FROM membership_referrals WHERE invitee_id=? AND reward_status='granted'",
    )
    .bind(b.0)
    .fetch_one(p)
    .await
    .unwrap()
}

async fn setup() -> anyhow::Result<(tempfile::TempDir, SqlitePool, i64)> {
    let dir = tempfile::tempdir()?;
    let pool = db::connect(&dir.path().join("member.db")).await?;
    settings::set(&pool, membership::ENABLED, "1").await?;
    Ok((dir, pool, chrono::Utc::now().timestamp()))
}

#[tokio::test]
async fn refund_cannot_be_restored() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "refund@mail.test").await;
    let order = purchase(p, t, now - 100, 1).await;
    pause::set_suspended(p, "operator", t.0, true, "review", now).await?;
    ops::record_refund(
        p,
        "operator",
        &order.order_no,
        order.pay_cents,
        "",
        "review",
    )
    .await?;
    pause::set_suspended(p, "operator", t.0, false, "review", now + 1).await?;
    assert_eq!(membership::effective_tier(p, t, now + 2).await?, Tier::Free);
    Ok(())
}

#[tokio::test]
async fn refund_reconciles_before_next_snapshot() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "refund2@mail.test").await;
    let order = purchase(p, t, now - 100, 1).await;
    tasks(p, t, 3).await;
    ops::record_refund(
        p,
        "operator",
        &order.order_no,
        order.pay_cents,
        "",
        "review",
    )
    .await?;
    assert_eq!(active(p, t).await, 1);
    Ok(())
}

#[tokio::test]
async fn queued_downgrade_applies_lower_limit() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "step@mail.test").await;
    tasks(p, t, 8).await;
    sqlx::query("INSERT INTO subscriptions (tenant_id,tier,source,source_ref,starts_at,ends_at) VALUES (?,'max','purchase','a',?,?),(?,'starter','code','b',?,?)").bind(t.0).bind(now-500).bind(now).bind(t.0).bind(now).bind(now+DAY*14).execute(p).await?;
    let before = down::state(p, t, now - 1).await?;
    assert_eq!(before.expiry_tier, "starter");
    assert_eq!(before.expiry_will_pause, 3);
    assert_eq!(down::sync_downgrades(p, now).await?, 3);
    assert_eq!(active(p, t).await, 5);
    assert_eq!(down::sync_downgrades(p, now + 1).await?, 0);
    assert_eq!(down::state(p, t, now + 1).await?.expired_at, None);
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id,tier,source,source_ref,starts_at,ends_at) \
                 VALUES (?,'plus','code','c',?,?)",
    )
    .bind(t.0)
    .bind(now + DAY * 14)
    .bind(now + DAY * 20)
    .execute(p)
    .await?;
    down::sync_downgrades(p, now + DAY * 14).await?;
    assert_eq!(active(p, t).await, 8);
    Ok(())
}

#[tokio::test]
async fn annual_purchase_uses_first_offer_eligibility() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "promo@mail.test").await;
    purchase(p, t, now - 100, 12).await;
    let next = billing::create_order(p, t, Tier::Plus, 1, "after-year", now).await?;
    assert_eq!(next.price_kind, "regular");
    Ok(())
}

#[tokio::test]
async fn gift_status_follows_suspension() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "gift@mail.test").await;
    assert!(gifts::grant_register_gift(p, t, now).await?);
    pause::set_suspended(p, "operator", t.0, true, "review", now).await?;
    let gift = gifts::register_gift_value(p, t, now + 1).await.unwrap();
    assert_eq!(gift["active"], false);
    assert_eq!(gift["suspended"], true);
    pause::set_suspended(p, "operator", t.0, false, "resume", now + 2).await?;
    let gift = gifts::register_gift_value(p, t, now + 3).await.unwrap();
    assert_eq!(gift["active"], true);
    assert_eq!(gift["suspended"], false);
    Ok(())
}

#[tokio::test]
async fn permanent_member_gets_no_free_fallback_notice() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "admin@mail.test").await;
    sqlx::query("UPDATE tenants SET is_admin=1 WHERE id=?")
        .bind(t.0)
        .execute(p)
        .await?;
    sqlx::query(
        "INSERT INTO subscriptions(tenant_id,tier,starts_at,ends_at) VALUES (?,'plus',?,?)",
    )
    .bind(t.0)
    .bind(now - DAY)
    .bind(now - 1)
    .execute(p)
    .await?;
    notify::sync_expiry(p, now - 3600).await?;
    down::sync_downgrades(p, now).await?;
    assert_eq!(down::state(p, t, now).await?.expired_at, None);
    notify::sync_expiry(p, now).await?;
    let notes: Vec<String> = sqlx::query_scalar("SELECT title FROM user_notices WHERE tenant_id=?")
        .bind(t.0)
        .fetch_all(p)
        .await?;
    assert!(notes.is_empty(), "{notes:?}");
    Ok(())
}

#[tokio::test]
async fn revoking_queued_days_excludes_wait_time() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "queued@mail.test").await;
    purchase(p, t, now - 100, 1).await;
    let r = reward(p, t, now, "buddy1@mail.test").await;
    let result = referral::admin_revoke(p, "operator", r, "review", now + 100).await?;
    assert_eq!(result["revoked_days"], 7);
    Ok(())
}

#[tokio::test]
async fn revoked_reward_cannot_be_restored() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "revoked@mail.test").await;
    let r = reward(p, t, now, "buddy2@mail.test").await;
    pause::set_suspended(p, "operator", t.0, true, "review", now + 101).await?;
    referral::admin_revoke(p, "operator", r, "review", now + 102).await?;
    pause::set_suspended(p, "operator", t.0, false, "review", now + 103).await?;
    assert_eq!(
        membership::effective_tier(p, t, now + 104).await?,
        Tier::Free
    );
    Ok(())
}

#[tokio::test]
async fn invited_signup_gets_registration_gift() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "admin@mail.test").await;
    sqlx::query("UPDATE tenants SET is_admin=1 WHERE id=?")
        .bind(t.0)
        .execute(p)
        .await?;
    let invite = auth::create_invite(p, t, 7).await?;
    let joined =
        auth::join_with_invite(p, &invite, "new@mail.test", "sample-joined-account").await?;
    assert_eq!(
        membership::effective_tier(p, joined, now + 5).await?,
        Tier::Starter
    );
    Ok(())
}

#[tokio::test]
async fn local_mirrors_do_not_use_cloud_slots() -> anyhow::Result<()> {
    let (_dir, ref p, _now) = setup().await?;
    let joined = account(p, "free@mail.test").await;
    let code = device::new_pairing_code(p, joined).await?;
    let dev = device::pair(p, &code, "test").await?.unwrap().auth;
    let snapshot: Vec<device::SnapshotTask> = serde_json::from_value(
        serde_json::json!([{"local_id":"l","name":"local","executor":"local","kind":"zepp-step","schedule":{}},{"local_id":"c","name":"cloud","executor":"cloud","kind":"zepp-step","cloud_capable":true,"schedule":{}}]),
    )?;
    device::replace_snapshot(p, &dev, &snapshot).await?;
    let mut extra = snapshot.clone();
    extra[0].executor = "cloud".into();
    extra[0].cloud_capable = true;
    assert!(device::replace_snapshot(p, &dev, &extra).await.is_err());
    Ok(())
}

#[tokio::test]
async fn registration_and_launch_gifts_do_not_stack() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "new2@mail.test").await;
    sqlx::query("UPDATE tenants SET created_at=? WHERE id=?")
        .bind(now)
        .bind(t.0)
        .execute(p)
        .await?;
    assert!(gifts::grant_register_gift(p, t, now).await?);
    gifts::run_launch_gift(p, "operator", now + 300, false).await?;
    let grants: Vec<(String, String)> =
        sqlx::query_as("SELECT batch_key,tier FROM membership_grants WHERE tenant_id=?")
            .bind(t.0)
            .fetch_all(p)
            .await?;
    assert_eq!(
        grants,
        [(gifts::REGISTER_BATCH.to_owned(), "starter".to_owned())]
    );
    Ok(())
}

#[tokio::test]
async fn legacy_row_does_not_delay_purchase() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "old@mail.test").await;
    sqlx::query("INSERT INTO subscriptions(tenant_id,tier,source,starts_at,ends_at) VALUES (?,'legacy_invite','legacy',?,?)").bind(t.0).bind(now-200).bind(now+DAY*120).execute(p).await?;
    purchase(p, t, now, 1).await;
    let start: i64 = sqlx::query_scalar(
        "SELECT starts_at FROM subscriptions WHERE tenant_id=? AND source='purchase'",
    )
    .bind(t.0)
    .fetch_one(p)
    .await?;
    assert_eq!(start, now);
    assert_eq!(
        membership::effective_tier(p, t, now + 60).await?,
        Tier::Plus
    );
    Ok(())
}

#[tokio::test]
async fn same_local_id_on_two_devices_is_two_tasks() -> anyhow::Result<()> {
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "devices@mail.test").await;
    for device in [1, 2] {
        sqlx::query(
            "INSERT INTO devices (id, tenant_id, name, token_hash, created_at) VALUES (?,?,?, ?,0)",
        )
        .bind(device)
        .bind(t.0)
        .bind(format!("PC{device}"))
        .bind(format!("test{device}"))
        .execute(p)
        .await?;
        sqlx::query("INSERT INTO tasks (tenant_id,device_id,local_id,kind,name,schedule_json,executor,created_at,updated_at) \
                     VALUES (?,?,'same','zepp-step','same','{}','cloud',0,0)")
            .bind(t.0).bind(device).execute(p).await?;
    }
    assert_eq!(down::sync_downgrades(p, now).await?, 1);
    assert_eq!(active(p, t).await, 1);
    assert_eq!(down::state(p, t, now).await?.will_pause, 1);
    Ok(())
}

#[tokio::test]
async fn revocation_does_not_delay_new_active_purchase_behind_suspended_gift() -> anyhow::Result<()>
{
    let (_dir, ref p, now) = setup().await?;
    let t = account(p, "suspended@mail.test").await;
    assert!(gifts::grant_register_gift(p, t, now).await?);
    let r = reward(p, t, now, "referred@mail.test").await;
    pause::set_suspended(p, "operator", t.0, true, "review", now + 100).await?;
    purchase(p, t, now + 101, 1).await;
    referral::admin_revoke(p, "operator", r, "review", now + 102).await?;
    assert_eq!(
        membership::effective_tier(p, t, now + 103).await?,
        Tier::Plus
    );
    let adjustment: i64 = sqlx::query_scalar(
        "SELECT days FROM membership_events WHERE tenant_id=? AND kind='adjust' AND reason LIKE '撤销推荐奖励%' ORDER BY id DESC LIMIT 1",
    ).bind(t.0).fetch_one(p).await?;
    assert_eq!(adjustment, -7);
    Ok(())
}
