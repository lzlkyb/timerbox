use super::*;
use crate::{credentials::CredentialInput, daily::Site, device, state::AppState};
use axum::{
    Json, Router,
    routing::{get, post},
};
use serde_json::json;
use std::sync::atomic::{AtomicUsize, Ordering};

struct MockLoad {
    state: Arc<AppState>,
    server: tokio::task::JoinHandle<()>,
    peak: Arc<AtomicUsize>,
    site_peaks: Vec<Arc<AtomicUsize>>,
}

/// 每站两个槽；两站并行。把耗时放在状态回查，测试不会请求真实服务。
async fn mock_load(
    dir: &tempfile::TempDir,
    count: usize,
    delay: Duration,
    schedule: Value,
) -> Result<MockLoad> {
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
            Site::Workbuddy | Site::WorkbuddyAi => {
                app.route("/v2/billing/meter/checkin-activity-status", post(handle))
            }
            Site::Agentrouter | Site::AgentrouterClaim => unreachable!(),
            Site::Xingchi => app.route("/api/v1/user/checkin", get(handle)),
            Site::Minimax | Site::Modelscope => unreachable!(),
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
        // 压测任务量超过免费额度，显式创建限时订阅，不依赖旧库默认套餐。
        sqlx::query(
            "INSERT INTO subscriptions(tenant_id,tier,source,starts_at,ends_at) \
             VALUES (?, 'max', 'grant', unixepoch()-60, unixepoch()+86400)",
        )
        .bind(id)
        .execute(&pool)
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
                schedule: schedule.clone(),
                template_id: None,
                connection_local_id: None,
                cloud_capable: true,
                updated_at: 0,
                timezone: "Asia/Shanghai".into(),
                zepp_account_id: None,
            });
        }
        device::replace_snapshot(&pool, &dev, &tasks).await?;
    }
    Ok(MockLoad {
        state: Arc::new(AppState::new(pool, keys, cfg)),
        server,
        peak,
        site_peaks,
    })
}

async fn burst(count: usize, delay: Duration) -> Result<Duration> {
    let dir = tempfile::tempdir()?;
    let MockLoad {
        state,
        server,
        peak,
        site_peaks,
    } = mock_load(&dir, count, delay, json!({"times":["00:00"]})).await?;
    let pool = state.pool.clone();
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

const SOAK_BATCH: i64 = 16;

async fn soak_batches(load: &MockLoad, duration: Duration, interval: Duration) -> Result<()> {
    let pool = &load.state.pool;
    let pid = std::process::id();
    let mut batches = 0_i64;
    let mut last_row = 0_i64;
    let mut max_wait = 0;
    let mut max_drain = 0;
    let mut peak_queued = 0;
    let start = Instant::now();
    println!(
        "soak start pid={pid} duration_s={} interval_s={} batch_size={SOAK_BATCH}",
        duration.as_secs(),
        interval.as_secs()
    );
    while start.elapsed() < duration || batches == 0 {
        // 旧日作业过零点会被执行器主动跳过，给最后一批留出完整的排空窗口。
        let now = Utc::now().timestamp();
        let remaining = 86400 - (now + 8 * 3600).rem_euclid(86400);
        if remaining <= 31 {
            tokio::time::sleep(Duration::from_secs(remaining as u64)).await;
            continue;
        }
        batches += 1;
        let batch = Instant::now();
        // 秒级重复投放需要独立时点。只合成待领取行，保留历史作业和实际计划版本。
        let inserted = sqlx::query(
            "INSERT INTO cloud_jobs(id,tenant_id,device_id,task_local_id,kind,business_day,
                slot,schedule_version,scheduled_at,run_at,created_at,updated_at)
             SELECT hex(randomblob(16)),tenant_id,device_id,local_id,kind,?1,
                ?2,schedule_version,?3,?3,?3,?3 FROM tasks ORDER BY id",
        )
        .bind(crate::daily::today())
        .bind(1440 + batches)
        .bind(now)
        .execute(pool)
        .await?;
        anyhow::ensure!(inserted.rows_affected() == SOAK_BATCH as u64);
        load.state.scheduler_wake.notify_one();
        let mut wait_ms = None;
        let mut queued_peak = 0;
        loop {
            // 仅观察本批，避免七天内采样成本随历史行数增长。
            let (queued, running, done, attempts): (i64, i64, i64, i64) = sqlx::query_as(
                "SELECT count(*) FILTER (WHERE status='queued'),
                        count(*) FILTER (WHERE status='running'),
                        count(*) FILTER (WHERE status='done'),coalesce(sum(attempts),0)
                 FROM cloud_jobs WHERE rowid > ?",
            )
            .bind(last_row)
            .fetch_one(pool)
            .await?;
            queued_peak = queued_peak.max(queued);
            let ms = batch.elapsed().as_millis();
            if queued == 0 {
                wait_ms.get_or_insert(ms);
            }
            let failed = SOAK_BATCH - queued - running - done;
            if failed != 0 || ms >= 30_000 || done == SOAK_BATCH {
                let wait = wait_ms.unwrap_or(ms);
                println!(
                    "soak batch pid={pid} n={batches} elapsed_s={} done={done} failed={failed} queued={queued} running={running} attempts={attempts} queued_peak={queued_peak} wait_ms={wait} drain_ms={ms}",
                    start.elapsed().as_secs()
                );
                anyhow::ensure!(
                    done == SOAK_BATCH && attempts == SOAK_BATCH && ms < 30_000,
                    "第 {batches} 批未一次成功或排空超时"
                );
                max_wait = max_wait.max(wait);
                max_drain = max_drain.max(ms);
                peak_queued = peak_queued.max(queued_peak);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        last_row = inserted.last_insert_rowid();
        let pause = interval.saturating_sub(batch.elapsed());
        tokio::time::sleep(pause.min(duration.saturating_sub(start.elapsed()))).await;
    }
    let (jobs, done, runs): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*),count(*) FILTER (WHERE status='done'),(SELECT count(*) FROM runs)
         FROM cloud_jobs",
    )
    .fetch_one(pool)
    .await?;
    let peak = load.peak.load(Ordering::SeqCst);
    let sites: Vec<_> = load
        .site_peaks
        .iter()
        .map(|p| p.load(Ordering::SeqCst))
        .collect();
    println!(
        "soak final pid={pid} elapsed_s={} batches={batches} jobs={jobs} done={done} runs={runs} queued_peak={peak_queued} max_wait_ms={max_wait} max_drain_ms={max_drain} http_peak={peak} site_peaks={sites:?}",
        start.elapsed().as_secs()
    );
    anyhow::ensure!(jobs == batches * SOAK_BATCH && done == jobs && runs == jobs);
    anyhow::ensure!(peak <= MAX_CONCURRENCY && sites.iter().all(|p| (1..=2).contains(p)));
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "单进程本地长跑，见 ops/稳定性测试.md"]
async fn local_soak() -> Result<()> {
    let seconds = std::env::var("TIMERBOX_SOAK_SECONDS")
        .unwrap_or_else(|_| "10".into())
        .parse::<u64>()?;
    let interval = std::env::var("TIMERBOX_SOAK_INTERVAL")
        .unwrap_or_else(|_| "2".into())
        .parse::<u64>()?;
    anyhow::ensure!(seconds > 0 && interval > 0, "时长和间隔必须为正秒数");
    let dir = tempfile::tempdir()?;
    let load = mock_load(
        &dir,
        SOAK_BATCH as usize,
        Duration::from_millis(120),
        json!({"times":[]}),
    )
    .await?;
    // 只提高临时库里两站的日配额，仍经过站点计数与并发控制。
    for site in [Site::Workbuddy, Site::Xingchi] {
        sqlx::query("INSERT INTO site_limits(site,daily_cap) VALUES (?,1000000)")
            .bind(site.origin().trim_start_matches("https://"))
            .execute(&load.state.pool)
            .await?;
    }
    let mut runner = tokio::spawn(run_forever(load.state.clone()));
    let result = tokio::select! {
        result = soak_batches(&load, Duration::from_secs(seconds), Duration::from_secs(interval)) => result,
        exit = &mut runner => Err(anyhow::anyhow!("调度提前退出 {exit:?}")),
    };
    runner.abort();
    load.server.abort();
    load.state.pool.close().await;
    result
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
