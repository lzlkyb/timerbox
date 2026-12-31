use super::*;
use serde_json::json;

async fn setup(schedule: Value, count: i64) -> Result<SqlitePool> {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await?;
    crate::db::run_migrations(&pool).await?;
    sqlx::raw_sql(
        "INSERT INTO tenants (email,password_hash,plan,created_at) VALUES ('test','x','free',0);
         INSERT INTO devices (tenant_id,name,token_hash,created_at) VALUES (1,'dev','x',0);",
    )
    .execute(&pool)
    .await?;
    sqlx::query(
        "WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n < ?) \
         INSERT INTO tasks (tenant_id,device_id,local_id,kind,name,executor,schedule_json,created_at,updated_at) \
         SELECT 1,1,n,'zepp-step','task','cloud',?,0,0 FROM ids",
    ).bind(count).bind(schedule.to_string()).execute(&pool).await?;
    Ok(pool)
}

fn at(hour: u32, minute: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 14, hour, minute, 0).unwrap()
}

async fn next(pool: &SqlitePool) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT next_run_at FROM tasks WHERE id = 1")
        .fetch_one(pool)
        .await
}

#[tokio::test]
async fn catch_up_only_latest_local_slot_and_advance_taken_slot() -> Result<()> {
    let pool = setup(
        json!({"times":["09:00","00:20","00:00","00:20"],"weekdays":[2]}),
        1,
    )
    .await?;
    // UTC 周一，北京已是周二。
    let now = at(16, 30);
    assert_eq!(seed_at(&pool, now).await?, 1);
    sqlx::query("UPDATE tasks SET next_run_at = 0")
        .execute(&pool)
        .await?;
    assert_eq!(seed_at(&pool, now).await?, 1);
    let jobs: Vec<(String, i64, i64)> =
        sqlx::query_as("SELECT business_day,slot,scheduled_at FROM cloud_jobs")
            .fetch_all(&pool)
            .await?;
    assert_eq!(jobs, [("2026-12-15".into(), 20, at(16, 20).timestamp())]);
    assert_eq!(next(&pool).await?, at(1, 0).timestamp() + 86400);
    Ok(())
}

#[tokio::test]
async fn resuming_releases_only_unattempted_slots() -> Result<()> {
    let pool = setup(json!({"times":["08:00"]}), 2).await?;
    let now = at(1, 0);
    seed_at(&pool, now).await?;
    sqlx::raw_sql(
        "UPDATE cloud_jobs SET attempts=1, started_at=1 WHERE task_local_id='2';
        UPDATE tasks SET enabled=0;
        UPDATE tasks SET enabled=1;",
    )
    .execute(&pool)
    .await?;
    seed_at(&pool, now).await?;
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT task_local_id,schedule_version,attempts FROM cloud_jobs ORDER BY task_local_id",
    )
    .fetch_all(&pool)
    .await?;
    assert_eq!(rows, [("1".into(), 3, 0), ("2".into(), 1, 1)]);
    Ok(())
}

#[tokio::test]
async fn manual_covers_elapsed_slot_only() -> Result<()> {
    let pool = setup(json!({"times":["08:00","10:00"]}), 1).await?;
    sqlx::query("INSERT INTO cloud_jobs (id,tenant_id,device_id,task_local_id,kind,business_day,trigger,created_at,updated_at,run_at) \
                 VALUES ('m',1,1,'1','zepp-step','2026-12-14','web',?,0,0)")
        .bind(at(1,0).timestamp()).execute(&pool).await?;
    seed_at(&pool, at(1, 1)).await?;
    assert_eq!(next(&pool).await?, at(2, 0).timestamp());
    seed_at(&pool, at(2, 0)).await?;
    let jobs: Vec<i64> = sqlx::query_scalar("SELECT slot FROM cloud_jobs ORDER BY slot")
        .fetch_all(&pool)
        .await?;
    assert_eq!(jobs, [-1, 600]);
    Ok(())
}

#[tokio::test]
async fn persisted_delay_survives_snapshot_and_flows_into_job() -> Result<()> {
    let pool = setup(json!({"times":["09:00","09:10"],"jitter_mins":30}), 1).await?;
    sqlx::query("UPDATE tasks SET connection_local_id = 'new'")
        .execute(&pool)
        .await?;
    seed_at(&pool, at(0, 30)).await?;
    let fire = next(&pool).await?;
    assert!((at(1, 0).timestamp()..at(1, 10).timestamp()).contains(&fire));
    sqlx::query("UPDATE tasks SET schedule_json = schedule_json, name = 'rename'")
        .execute(&pool)
        .await?;
    assert_eq!(seed_at(&pool, at(0, 59)).await?, 0);
    assert_eq!(next(&pool).await?, fire);
    seed_at(&pool, DateTime::from_timestamp(fire, 0).unwrap()).await?;
    let job: (i64, i64, i64) =
        sqlx::query_as("SELECT slot,scheduled_at,schedule_version FROM cloud_jobs")
            .fetch_one(&pool)
            .await?;
    assert_eq!(job, (540, fire, 2));
    sqlx::query("UPDATE tasks SET timezone = 'UTC'")
        .execute(&pool)
        .await?;
    assert_eq!(next(&pool).await?, 0);
    Ok(())
}

#[tokio::test]
async fn quota_reset_restores_later_slots_on_the_same_task_day() -> Result<()> {
    // 北京午夜是 UTC 16:00。第 30 个任务用完额度，第 31 个已无额度。
    let pool = setup(json!({"times":["15:00","15:30","16:00","17:00"]}), 31).await?;
    sqlx::query("UPDATE tasks SET timezone='UTC'")
        .execute(&pool)
        .await?;
    seed_at(&pool, at(15, 0)).await?;
    let last_two: Vec<i64> = sqlx::query_scalar("SELECT next_run_at FROM tasks WHERE id>=30")
        .fetch_all(&pool)
        .await?;
    assert_eq!(last_two, [at(16, 0).timestamp(); 2]);
    seed_at(&pool, at(16, 0)).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM cloud_jobs WHERE slot=960")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 30);
    Ok(())
}

#[tokio::test]
async fn bounded_batches_respect_quota_and_skip_rest_of_local_day() -> Result<()> {
    let pool = setup(json!({"times":["00:00","10:00"]}), 65).await?;
    let now = at(1, 0);
    assert_eq!(seed_at(&pool, now).await?, 64);
    assert_eq!(seed_at(&pool, now).await?, 1);
    assert_eq!(seed_at(&pool, now).await?, 0);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM cloud_jobs")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 30);
    let last: i64 = sqlx::query_scalar("SELECT next_run_at FROM tasks WHERE id=65")
        .fetch_one(&pool)
        .await?;
    assert_eq!(last, at(16, 0).timestamp());
    Ok(())
}

#[tokio::test]
async fn failed_advance_rolls_back_job_and_quota() -> Result<()> {
    let pool = setup(json!({"times":["00:00"]}), 1).await?;
    sqlx::query(
        "CREATE TRIGGER fail_advance BEFORE UPDATE OF next_run_at ON tasks
         BEGIN SELECT RAISE(ABORT, 'test rollback'); END",
    )
    .execute(&pool)
    .await?;
    assert!(seed_at(&pool, at(1, 0)).await.is_err());
    assert_eq!(next(&pool).await?, 0);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM cloud_jobs")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 0);
    Ok(())
}

#[test]
fn spring_gap_skips_missing_time_and_fall_fold_uses_first_occurrence() {
    let tz = chrono_tz::America::New_York;
    let spring = NaiveDate::from_ymd_opt(2026, 3, 8).unwrap();
    assert!(slots(spring, tz, &[150]).is_empty());
    let fall = NaiveDate::from_ymd_opt(2026, 11, 1).unwrap();
    assert_eq!(
        slots(fall, tz, &[90])[0].at,
        Utc.with_ymd_and_hms(2026, 11, 1, 5, 30, 0)
            .unwrap()
            .timestamp()
    );
}

#[tokio::test]
async fn recovering_entitlement_skips_paused_slots_and_keeps_future_runs() -> Result<()> {
    let pool = setup(json!({"times":["08:00","10:00"]}), 1).await?;
    sqlx::query("UPDATE tasks SET paused=1, paused_at=1")
        .execute(&pool)
        .await?;
    let now = at(1, 0);
    crate::membership_downgrade::resume_if_covered(
        &pool,
        crate::models::TenantId(1),
        now.timestamp(),
    )
    .await?;
    seed_at(&pool, now).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM cloud_jobs")
            .fetch_one(&pool)
            .await?,
        0
    );
    assert_eq!(next(&pool).await?, at(2, 0).timestamp());
    seed_at(&pool, at(2, 0)).await?;
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT slot FROM cloud_jobs")
            .fetch_all(&pool)
            .await?,
        [600]
    );
    Ok(())
}
