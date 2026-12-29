use anyhow::Result;
use serde_json::json;
use sqlx::SqlitePool;
use timerbox_cloud::{
    credentials,
    crypto::Keyring,
    device::{self, DeviceAuth, SnapshotTask},
    membership, membership_downgrade, membership_gifts, membership_referral as referral,
    models::TenantId,
    quota, settings,
    trial::{self, Policy},
};

async fn setup() -> Result<(tempfile::TempDir, SqlitePool, i64)> {
    let dir = tempfile::tempdir()?;
    let pool = timerbox_cloud::db::connect(&dir.path().join("trial.db")).await?;
    let now = chrono::Utc::now().timestamp();
    settings::set(&pool, membership::ENABLED, "1").await?;
    for id in 1..=3 {
        sqlx::query("INSERT INTO tenants(id,email,password_hash,created_at) VALUES(?,?, 'x',1)")
            .bind(id)
            .bind(format!("user{id}@test.com"))
            .execute(&pool)
            .await?;
        sqlx::query(
            "INSERT INTO devices(id,tenant_id,name,token_hash,created_at) VALUES(?,?,'pc',?,1)",
        )
        .bind(id)
        .bind(id)
        .bind(format!("test{id}"))
        .execute(&pool)
        .await?;
    }
    Ok((dir, pool, now))
}
async fn snapshot(pool: &SqlitePool, id: i64, cloud: bool) -> Result<()> {
    let tasks: Vec<SnapshotTask> = serde_json::from_value(
        json!([{"local_id":"step","kind":"zepp-step","name":"a","executor":if cloud{"cloud"}else{"local"},"cloud_capable":true,"schedule":{}}]),
    )?;
    device::snapshot_with_handoffs(
        pool,
        &DeviceAuth {
            tenant: TenantId(id),
            device_id: id,
            name: "pc".into(),
        },
        &tasks,
        Default::default(),
    )
    .await?;
    Ok(())
}
async fn upload(pool: &SqlitePool, keys: &Keyring, id: i64, user: &str) -> Result<()> {
    credentials::upsert(
        pool,
        keys,
        TenantId(id),
        id,
        "test",
        &credentials::CredentialInput {
            kind: "zepp-account".into(),
            subject: "default".into(),
            label: "test".into(),
            origin: String::new(),
            payload: json!({"username":user,"password":"test"}),
        },
    )
    .await?;
    Ok(())
}
#[tokio::test]
async fn activation_is_transactional_and_expiry_prevents_runs() -> Result<()> {
    let (_d, pool, now) = setup().await?;
    let keys = Keyring::random();
    let id = TenantId(1);
    assert_eq!(quota::for_tenant(&pool, id).await?.tasks, 1);
    assert!(trial::view(&pool, None, now).await?.is_none());
    trial::configure(&pool, "admin", Policy::default(), now).await?;
    assert_eq!(quota::for_tenant(&pool, id).await?, trial::free());
    assert!(!membership_gifts::grant_register_gift(&pool, id, now).await?);
    snapshot(&pool, 1, false).await?;
    assert!(snapshot(&pool, 1, true).await.is_err());
    assert_eq!(trial::report(&pool, now).await?["total"], 0);
    assert_eq!(trial::report(&pool, now).await?["today"], 0);
    upload(&pool, &keys, 1, "test-user").await?;
    upload(&pool, &keys, 2, "test-user").await?;
    assert_eq!(quota::for_tenant(&pool, id).await?.cloud_runs, 0);
    snapshot(&pool, 1, true).await?;
    assert!(snapshot(&pool, 2, true).await.is_err());
    assert!(upload(&pool, &keys, 2, "test-user").await.is_err());
    let state = trial::view(&pool, Some(id), now).await?.unwrap();
    assert_eq!(state["state"], "active");
    let lim = quota::for_tenant(&pool, id).await?;
    assert_eq!(
        (
            lim.tasks,
            lim.credentials,
            lim.cloud_runs,
            lim.ai_daily_limit
        ),
        (3, 3, 15, 10)
    );
    snapshot(&pool, 1, false).await?;
    snapshot(&pool, 1, true).await?;
    use timerbox_cloud::executor::{Trigger, trigger};
    assert!(matches!(
        trigger(&pool, id, 1, "step").await?,
        Trigger::Queued
    ));
    sqlx::query("UPDATE cloud_jobs SET status='failed',attempts=5 WHERE tenant_id=1")
        .execute(&pool)
        .await?;
    assert!(matches!(
        trigger(&pool, id, 1, "step").await?,
        Trigger::QuotaFull
    ));
    assert_eq!(trial::view(&pool, Some(id), now).await?.unwrap(), state);
    sqlx::query("UPDATE cloud_trials SET ends_at=?")
        .bind(now)
        .execute(&pool)
        .await?;
    assert_eq!(quota::for_tenant(&pool, id).await?, trial::free());
    assert!(matches!(
        trigger(&pool, id, 1, "step").await?,
        Trigger::Paused
    ));
    membership_downgrade::sync_downgrades(&pool, now).await?;
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT paused FROM tasks WHERE tenant_id=1")
            .fetch_one(&pool)
            .await?
    );
    trial::tick(&pool, now).await?;
    snapshot(&pool, 1, false).await?;
    assert!(snapshot(&pool, 1, true).await.is_err());
    Ok(())
}
#[tokio::test]
async fn transition_once_and_limited_new_slots() -> Result<()> {
    let (_d, pool, now) = setup().await?;
    snapshot(&pool, 1, true).await?;
    assert_eq!(trial::report(&pool, now).await?["affected_tasks"], 1);
    let p = Policy {
        daily_slots: 1,
        ..Default::default()
    };
    trial::configure(&pool, "admin", p.clone(), now).await?;
    trial::configure(&pool, "admin", p, now + 60).await?;
    let state = trial::view(&pool, Some(TenantId(1)), now).await?.unwrap();
    assert_eq!(state["ends_at"], now + 14 * 86400);
    let keys = Keyring::random();
    upload(&pool, &keys, 2, "test-b").await?;
    upload(&pool, &keys, 3, "test-c").await?;
    let (a, b) = tokio::join!(snapshot(&pool, 2, true), snapshot(&pool, 3, true));
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(trial::report(&pool, now).await?["total"], 1);
    assert_eq!(
        trial::view(&pool, None, now).await?.unwrap()["state"],
        "full"
    );
    let (winner, other) = if a.is_ok() { (2, 3) } else { (3, 2) };
    sqlx::query("DELETE FROM tenants WHERE id=?")
        .bind(winner)
        .execute(&pool)
        .await?;
    assert_eq!(trial::report(&pool, now).await?["today"], 1);
    assert!(upload(&pool, &keys, other, "test-fresh").await.is_err());
    trial::tick(&pool, now).await?;
    Ok(())
}
#[tokio::test]
async fn referral_requires_a_settled_purchase_and_handles_refund() -> Result<()> {
    let (_d, pool, now) = setup().await?;
    trial::configure(&pool, "admin", Policy::default(), now).await?;
    let code = referral::ensure_code(&pool, TenantId(1), now).await?;
    let id = TenantId(2);
    assert!(referral::bind_on_register(&pool, id, &code, None, now).await?);
    assert!(referral::on_device_bound(&pool, id, now).await?.is_none());
    assert!(
        referral::on_cloud_task_done(&pool, id, now)
            .await?
            .is_none()
    );
    assert!(
        referral::achieve(&pool, id, "purchase", now)
            .await?
            .is_none()
    );
    sqlx::query("INSERT INTO billing_orders(order_no,tenant_id,tier,months,list_price_cents,pay_cents,paid_cents,status,created_at,expires_at,paid_at) VALUES('trial-order',2,'starter',1,390,390,390,'paid',1,2,?)").bind(now).execute(&pool).await?;
    trial::tick(&pool, now).await?;
    trial::tick(&pool, now).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM subscriptions WHERE tenant_id=1 AND source='referral'"
        )
        .fetch_one(&pool)
        .await?,
        1
    );
    sqlx::query("INSERT INTO billing_orders(order_no,tenant_id,tier,months,list_price_cents,pay_cents,paid_cents,status,created_at,expires_at,paid_at,idem_key) VALUES('other-order',2,'starter',1,390,390,390,'refunded',1,2,?,'other')").bind(now).execute(&pool).await?;
    trial::tick(&pool, now).await?;
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT risk_status FROM membership_referrals")
            .fetch_one(&pool)
            .await?,
        "clean"
    );
    sqlx::query("UPDATE billing_orders SET status='refunded'")
        .execute(&pool)
        .await?;
    trial::tick(&pool, now).await?;
    assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT risk_status FROM membership_referrals")
            .fetch_one(&pool)
            .await?,
        "refund_review"
    );
    Ok(())
}

#[tokio::test]
async fn pause_only_stops_new_trials_and_notice_is_sent_once() -> Result<()> {
    let (_d, pool, now) = setup().await?;
    let keys = Keyring::random();
    trial::configure(&pool, "admin", Policy::default(), now).await?;
    upload(&pool, &keys, 1, "user-a").await?;
    snapshot(&pool, 1, true).await?;
    let before = trial::view(&pool, Some(TenantId(1)), now).await?.unwrap();
    trial::configure(
        &pool,
        "admin",
        Policy {
            open: false,
            days: 1,
            ..Default::default()
        },
        now,
    )
    .await?;
    assert_eq!(
        trial::view(&pool, Some(TenantId(1)), now).await?.unwrap(),
        before
    );
    assert_eq!(
        trial::view(&pool, Some(TenantId(2)), now).await?.unwrap()["state"],
        "unavailable"
    );
    assert!(upload(&pool, &keys, 2, "user-b").await.is_err());
    let end = before["ends_at"].as_i64().unwrap();
    for ts in [end - 86400, end - 1, end, end + 60] {
        trial::tick(&pool, ts).await?;
    }
    let notices = timerbox_cloud::notices::list(&pool, TenantId(1), 10).await?;
    assert_eq!(notices.len(), 2);
    assert!(notices.iter().any(|n| n.title.contains("24 小时")));
    Ok(())
}

#[tokio::test]
async fn deleting_account_preserves_claims_until_retention_ends() -> Result<()> {
    let (_d, pool, now) = setup().await?;
    let keys = Keyring::random();
    trial::configure(&pool, "admin", Policy::default(), now).await?;
    upload(&pool, &keys, 1, "user-a").await?;
    snapshot(&pool, 1, true).await?;
    sqlx::query("DELETE FROM tenants WHERE id=1")
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE tenants SET email='user1@test.com' WHERE id=2")
        .execute(&pool)
        .await?;
    assert!(upload(&pool, &keys, 2, "user-b").await.is_err());
    assert!(upload(&pool, &keys, 3, "USER-A").await.is_err());
    trial::tick(&pool, now + 181 * 86400).await?;
    upload(&pool, &keys, 2, "user-a").await?;
    Ok(())
}

mod device_common;

#[tokio::test]
async fn quota_preview_never_persists_a_snapshot_or_starts_a_trial() -> Result<()> {
    let t = device_common::setup().await;
    let now = chrono::Utc::now().timestamp();
    settings::set(&t.pool, membership::ENABLED, "1").await?;
    trial::configure(&t.pool, "admin", Policy::default(), now).await?;
    let (_, token) = device_common::pair(&t, "demo").await;
    let mut req = device_common::snapshot(
        json!([{"local_id":"demo","name":"demo","kind":"zepp-step","executor":"cloud","cloud_capable":true,"schedule":{}}]),
    );
    req.headers_mut()
        .insert("x-timerbox-quota-preview", "1".parse()?);
    let res = device_common::send_device(&t, &token, req).await;
    assert_eq!(res.status(), device_common::StatusCode::NO_CONTENT);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM tasks")
            .fetch_one(&t.pool)
            .await?,
        0
    );
    assert_eq!(trial::report(&t.pool, now).await?["today"], 0);
    Ok(())
}
