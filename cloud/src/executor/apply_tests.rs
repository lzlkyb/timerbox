use super::*;

async fn running(pool: &SqlitePool) -> Result<Job> {
    sqlx::query("INSERT INTO tenants (id, email, password_hash, created_at) VALUES (1,'a','',0)")
        .execute(pool)
        .await?;
    Ok(sqlx::query_as(
        "INSERT INTO cloud_jobs (id, tenant_id, task_local_id, kind, business_day, status, \
         attempts, run_at, updated_at, detail) VALUES \
         ('j',1,'task','zepp-step','2026-12-15','running',2,0,0,'old') RETURNING *",
    )
    .fetch_one(pool)
    .await?)
}

fn failed() -> Verdict {
    Verdict::Failed {
        detail: "current".into(),
    }
}

async fn state(pool: &SqlitePool) -> Result<(String, String, i64, i64)> {
    Ok(sqlx::query_as(
        "SELECT status, detail, (SELECT count(*) FROM runs), \
         (SELECT count(*) FROM notifications) FROM cloud_jobs WHERE id = 'j'",
    )
    .fetch_one(pool)
    .await?)
}

#[tokio::test]
async fn rejects_stale_claim_and_duplicate_completion() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pool = crate::db::connect(&dir.path().join("claims.db")).await?;
    let keys = Keyring::new([1; 32]);
    let job = running(&pool).await?;
    let mut stale = job.clone();
    stale.attempts -= 1;
    assert!(apply(&pool, &keys, &stale, failed(), 1).await.is_err());
    assert_eq!(state(&pool).await?, ("running".into(), "old".into(), 0, 0));

    apply(&pool, &keys, &job, failed(), 2).await?;
    assert!(apply(&pool, &keys, &job, failed(), 3).await.is_err());
    assert_eq!(
        state(&pool).await?,
        ("failed".into(), "current".into(), 1, 1)
    );
    let body: String = sqlx::query_scalar("SELECT body FROM notifications")
        .fetch_one(&pool)
        .await?;
    assert!(body.contains("current"));
    Ok(())
}

#[tokio::test]
async fn sent_result_is_deduplicated_per_device() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pool = crate::db::connect(&dir.path().join("events.db")).await?;
    let keys = Keyring::new([1; 32]);
    let mut job = running(&pool).await?;
    job.device_id = Some(1);
    crate::events::after_run(&pool, &keys, &job, "failed", "first").await;
    sqlx::query("UPDATE notifications SET status = 'sent'")
        .execute(&pool)
        .await?;
    for device in [1, 2] {
        job.device_id = Some(device);
        crate::events::after_run(&pool, &keys, &job, "failed", "again").await;
    }
    let statuses: Vec<String> =
        sqlx::query_scalar("SELECT status FROM notifications ORDER BY status")
            .fetch_all(&pool)
            .await?;
    assert_eq!(statuses, ["queued", "sent"]);
    Ok(())
}

#[tokio::test]
async fn notification_failure_rolls_back_job_and_run() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pool = crate::db::connect(&dir.path().join("rollback.db")).await?;
    let keys = Keyring::new([1; 32]);
    let job = running(&pool).await?;
    sqlx::query(
        "CREATE TRIGGER reject_notification BEFORE INSERT ON notifications \
         BEGIN SELECT RAISE(ABORT, 'queue unavailable'); END",
    )
    .execute(&pool)
    .await?;
    let err = apply(&pool, &keys, &job, failed(), 1).await.unwrap_err();
    assert!(err.to_string().contains("queue unavailable"));
    assert_eq!(state(&pool).await?, ("running".into(), "old".into(), 0, 0));
    Ok(())
}

#[tokio::test]
async fn skipped_by_rule_is_done_with_record_but_no_notification() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pool = crate::db::connect(&dir.path().join("skipped.db")).await?;
    let keys = Keyring::new([1; 32]);
    let job = running(&pool).await?;
    let verdict = Verdict::SkippedByRule {
        detail: "今日目标已达成".into(),
        balance: Some(serde_json::json!({"skipped": true})),
    };
    apply(&pool, &keys, &job, verdict, 3).await?;
    let (status, detail, runs, notifications): (String, String, i64, i64) = sqlx::query_as(
        "SELECT status, detail, (SELECT count(*) FROM runs), (SELECT count(*) FROM notifications) \
         FROM cloud_jobs WHERE id = 'j'",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(status, "done", "按规则跳过不是失败");
    assert!(detail.contains("今日目标已达成"), "{detail}");
    assert_eq!(runs, 1, "留一条执行记录，用户回头能查到");
    assert_eq!(notifications, 0, "跳过是预期行为，不打扰用户");
    let outcome: String = sqlx::query_scalar("SELECT outcome FROM runs")
        .fetch_one(&pool)
        .await?;
    assert_eq!(outcome, "skipped");
    Ok(())
}

#[tokio::test]
async fn only_one_reservation_wins_the_last_slot() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pool = crate::db::connect(&dir.path().join("quota.db")).await?;
    sqlx::query("INSERT INTO site_limits (site, daily_cap) VALUES ('example.org', 1)")
        .execute(&pool)
        .await?;
    let origin = "https://example.org";
    let (a, b) = tokio::try_join!(site_guard(&pool, origin), site_guard(&pool, origin))?;
    assert!(matches!(
        (a, b),
        (None, Some(Verdict::Retry { .. })) | (Some(Verdict::Retry { .. }), None)
    ));
    sqlx::query("UPDATE site_daily_usage SET day = date('now', '-1 day')")
        .execute(&pool)
        .await?;
    assert!(site_guard(&pool, origin).await?.is_none());
    assert!(matches!(
        site_guard(&pool, origin).await?,
        Some(Verdict::Retry { .. })
    ));
    Ok(())
}
