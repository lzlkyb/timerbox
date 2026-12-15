use super::*;
use crate::{credentials::CredentialInput, daily::Site, device, state::AppState};
use axum::{
    Json, Router,
    routing::{get, post},
};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

/// 每站两个槽；两站并行。把耗时放在状态回查，测试不会请求真实服务。
async fn burst(count: usize, delay: Duration) -> Result<Duration> {
    let dir = tempfile::tempdir()?;
    let mut cfg = crate::config::for_tests(dir.path().join("db"), dir.path().join("key"));
    let pool = crate::db::connect(&cfg.db).await?;
    let keys = Keyring::new([3; 32]);
    let mut app = Router::new();
    let peak = Arc::new(AtomicUsize::new(0));
    let total = Arc::new(AtomicUsize::new(0));
    let mut site_peaks = vec![];
    for site in [Site::Workbuddy, Site::Xingchi] {
        let local = Arc::new(AtomicUsize::new(0));
        let site_peak = Arc::new(AtomicUsize::new(0));
        site_peaks.push(site_peak.clone());
        let (peak, total) = (peak.clone(), total.clone());
        let handle = move || {
            let (p, t, l, s) = (
                peak.clone(),
                total.clone(),
                local.clone(),
                site_peak.clone(),
            );
            async move {
                p.fetch_max(t.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                s.fetch_max(l.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                tokio::time::sleep(delay).await;
                l.fetch_sub(1, Ordering::SeqCst);
                t.fetch_sub(1, Ordering::SeqCst);
                Json(
                    json!({"code":0,"data":{"active":true,"today_checked_in":true,"enabled":true,"claimed_today":true}}),
                )
            }
        };
        app = match site {
            Site::Workbuddy => app.route("/v2/billing/meter/checkin-activity-status", post(handle)),
            Site::Xingchi => app.route("/api/v1/user/checkin", get(handle)),
        };
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    cfg.daily_mock = Some(format!("http://{}", listener.local_addr()?));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    for n in 0..4 {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO tenants(email,password_hash,created_at) VALUES (?, 'x',0) RETURNING id",
        )
        .bind(format!("test{n}"))
        .fetch_one(&pool)
        .await?;
        let tenant = TenantId(id);
        let code = device::new_pairing_code(&pool, tenant).await?;
        let dev = device::pair(&pool, &code, "test").await?.unwrap().auth;
        let mut tasks = vec![];
        for i in (n..count).step_by(4) {
            let site = if i % 2 == 0 {
                Site::Workbuddy
            } else {
                Site::Xingchi
            };
            let input = CredentialInput {
                kind: site.credential().into(),
                subject: format!("job-{i}"),
                label: "test".into(),
                origin: site.origin().into(),
                payload: json!({"token":format!("mock-{i}")}),
            };
            credentials::upsert(&pool, &keys, tenant, dev.device_id, "test", &input).await?;
            tasks.push(device::SnapshotTask {
                local_id: input.subject,
                kind: site.kind().into(),
                name: "test".into(),
                executor: "cloud".into(),
                enabled: true,
                schedule: json!({"times":["00:00"]}),
                template_id: None,
                connection_local_id: None,
                cloud_capable: true,
                updated_at: 0,
                timezone: "Asia/Shanghai".into(),
            });
        }
        device::replace_snapshot(&pool, &dev, &tasks).await?;
    }
    let state = Arc::new(AppState::new(pool.clone(), keys, cfg));
    let start = Instant::now();
    let runner = tokio::spawn(run_forever(state));
    let elapsed = tokio::time::timeout(
        Duration::from_secs(10) + delay * (count as u32 / 4),
        async {
            loop {
                let done: i64 =
                    sqlx::query_scalar("SELECT count(*) FROM cloud_jobs WHERE status='done'")
                        .fetch_one(&pool)
                        .await
                        .unwrap();
                if done == count as i64 {
                    break start.elapsed();
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        },
    )
    .await;
    runner.abort();
    server.abort();
    let elapsed = elapsed?;
    assert!(peak.load(Ordering::SeqCst) <= 4);
    for p in site_peaks {
        assert!(p.load(Ordering::SeqCst) <= 2);
    }
    println!(
        "{count} jobs in {elapsed:?}, peak {}",
        peak.load(Ordering::SeqCst)
    );
    Ok(elapsed)
}

#[tokio::test]
async fn refill_without_waiting_for_poll() -> Result<()> {
    burst(100, Duration::from_millis(35)).await?;
    Ok(())
}

#[tokio::test]
#[ignore = "容量验收，约 50 秒"]
async fn hundred_jobs_two_seconds() -> Result<()> {
    assert!(burst(100, Duration::from_secs(2)).await? < Duration::from_secs(60));
    Ok(())
}

#[tokio::test]
async fn concurrent_claims_skip_busy_accounts_and_fence_old_schedules() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let pool = crate::db::connect(&dir.path().join("db")).await?;
    sqlx::raw_sql("INSERT INTO tenants (email,password_hash,created_at) VALUES ('t','x',0);
        INSERT INTO devices (tenant_id,name,token_hash,created_at) VALUES (1,'d','x',0);
        WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<68)
        INSERT INTO tasks(tenant_id,device_id,local_id,kind,name,schedule_json,executor,connection_local_id,created_at,updated_at)
        SELECT 1,1,i,'site-checkin','test','{}','cloud',CASE WHEN i<=65 THEN 'same' ELSE i END,0,0 FROM ids;
        INSERT INTO credentials(tenant_id,device_id,kind,subject,ciphertext,fingerprint,origin,created_at)
        SELECT DISTINCT 1,1,'newapi-token',connection_local_id,x'01',connection_local_id,'https://example.org',0 FROM tasks;")
        .execute(&pool).await?;
    sqlx::query("INSERT INTO cloud_jobs(id,tenant_id,device_id,task_local_id,kind,business_day,run_at,updated_at)
        SELECT local_id,1,1,local_id,kind,?,1,1 FROM tasks ORDER BY id")
        .bind(today_in("Asia/Shanghai")).execute(&pool).await?;
    sqlx::query("UPDATE tasks SET enabled=0 WHERE local_id='66'")
        .execute(&pool)
        .await?;
    let (a, b) = tokio::try_join!(claim_due(&pool, 4), claim_due(&pool, 4))?;
    let mut ids: Vec<_> = a.iter().chain(&b).map(|job| job.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, ["1", "67"]);
    let stale: i64 = sqlx::query_scalar("SELECT count(*) FROM cloud_jobs WHERE id='66'")
        .fetch_one(&pool)
        .await?;
    assert_eq!(stale, 0);
    Ok(())
}
