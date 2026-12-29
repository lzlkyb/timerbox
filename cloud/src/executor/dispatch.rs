use super::*;
use sqlx::FromRow;

#[derive(FromRow)]
struct Candidate {
    #[sqlx(flatten)]
    job: Job,
    slot: i64,
    scheduled_at: Option<i64>,
    origin: Option<String>,
    account_key: Option<String>,
    valid: bool,
    row_key: i64,
    timezone: Option<String>,
}

// running 随 SQLite 事务可见，跨轮和并行领取使用同一份配额。
// 分页跳过被占满的站点，避免慢站点前面的积压挡住其他站点。
pub(super) async fn claim_due(pool: &SqlitePool, limit: usize) -> Result<Vec<Job>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let now = Utc::now().timestamp();
    // 排队作业真正开始前重新核对会员资格（方案 §4.2）：到期降级后超出新额度的排队作业
    // 不启动并幂等释放预留；已经开始的作业不在此列。
    crate::usage::trim_queue_to_limit(&mut tx, now).await?;
    let trial_mode = crate::trial::enabled_in(&mut tx).await?;
    let mut caps = std::collections::HashMap::new();
    let mut busy: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT tenant_id, coalesce(worker_site,''), coalesce(worker_account,'')
         FROM cloud_jobs WHERE status='running' LIMIT 4",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut jobs = Vec::new();
    let mut cursor = (i64::MIN, 0_i64);
    while jobs.len() < limit && busy.len() < MAX_CONCURRENCY {
        let page: Vec<Candidate> = sqlx::query_as(
            "SELECT j.*, j.rowid as row_key,t.timezone, c.origin, coalesce(c.account_key,c.fingerprint) AS account_key,
                    coalesce(t.enabled AND t.paused=0 AND t.executor='cloud' AND j.kind=t.kind
                    AND j.schedule_version=t.schedule_version,0) AS valid
             FROM cloud_jobs j JOIN tenants u ON u.id=j.tenant_id AND u.status='active'
             LEFT JOIN tasks t ON t.tenant_id=j.tenant_id AND t.device_id=j.device_id AND t.local_id=j.task_local_id
             LEFT JOIN credentials c ON c.tenant_id=t.tenant_id AND c.device_id=t.device_id
               AND c.kind=CASE t.kind WHEN 'site-checkin' THEN 'newapi-token'
                 WHEN 'zepp-step' THEN 'zepp-account' ELSE replace(t.kind,'-checkin','-access') END
               AND c.subject=CASE t.kind WHEN 'site-checkin' THEN coalesce(t.connection_local_id,t.local_id)
                 WHEN 'zepp-step' THEN coalesce(nullif(t.zepp_account_id,''),'default') ELSE t.local_id END
             WHERE j.status='queued' AND j.run_at<=? AND j.device_id IS NOT NULL
               AND (j.run_at,j.rowid)>(?,?)
             ORDER BY j.run_at, j.rowid LIMIT 64",
        ).bind(now).bind(cursor.0).bind(cursor.1).fetch_all(&mut *tx).await?;
        let full = page.len() == 64;
        let mut pending = Vec::new();
        for row in page {
            let j = &row.job;
            cursor = (j.run_at, row.row_key);
            // 前一计量日排队和重试的任务也要核对权益，同一批次每租户只读一次。
            let mut trial = false;
            let mut allowed = true;
            if trial_mode {
                if let std::collections::hash_map::Entry::Vacant(e) = caps.entry(j.tenant_id) {
                    let id = crate::models::TenantId(j.tenant_id);
                    let free = crate::membership::effective_tier_in(&mut tx, id, now).await?
                        == crate::membership::Tier::Free;
                    let ok = !free
                        || crate::quota::effective_limits_in(&mut tx, id, now)
                            .await?
                            .cloud_runs
                            > 0;
                    e.insert((free, ok));
                }
                (trial, allowed) = caps[&j.tenant_id];
            }
            if !allowed
                || !row.valid
                || row.timezone.as_deref().map(today_in).as_ref() != Some(&j.business_day)
            {
                let changed = sqlx::query("UPDATE cloud_jobs SET status='failed', detail='计划已变更、暂停或过期，已跳过', updated_at=? WHERE id=? AND status='queued'")
                    .bind(now).bind(&j.id).execute(&mut *tx).await?.rows_affected();
                if changed == 1 {
                    // 从未启动的排队作业被跳过：对应额度预留幂等释放（方案 §4.1）
                    crate::usage::release(
                        &mut tx,
                        crate::models::TenantId(j.tenant_id),
                        &j.id,
                        now,
                    )
                    .await?;
                }
                tracing::warn!(
                    "作业 {} 跳过：计划已变更、暂停或过期（tenant={} task={} day={} slot={} run_at={}）",
                    j.id,
                    j.tenant_id,
                    j.task_local_id,
                    j.business_day,
                    row.slot,
                    j.run_at
                );
                continue;
            }
            let site = row
                .origin
                .as_deref()
                .and_then(|v| url::Url::parse(v).ok())
                .and_then(|v| v.host_str().map(str::to_owned))
                .unwrap_or_else(|| j.kind.clone());
            let account = row
                .account_key
                .unwrap_or_else(|| format!("{:?}:{}", j.device_id, j.task_local_id));
            pending.push((row.job, row.slot, row.scheduled_at, site, account, trial));
        }
        // 同一页有多个租户时，先给还没有运行中作业的租户分配槽位。
        pending.sort_by_key(|r| r.5);
        for round in 0..2 {
            for (job, slot, scheduled_at, site, account, trial) in &pending {
                if *trial && round > 0 {
                    continue;
                }
                if jobs.len() >= limit || busy.len() >= MAX_CONCURRENCY {
                    break;
                }
                if busy.iter().filter(|b| b.0 == job.tenant_id).count() != round
                    || busy.iter().filter(|b| b.1 == *site).count() >= 2
                    || busy
                        .iter()
                        .any(|b| b.0 == job.tenant_id && b.1 == *site && b.2 == *account)
                {
                    continue;
                }
                sqlx::query(
                    "UPDATE cloud_jobs SET status='running', attempts=attempts+1, updated_at=?,
                    started_at=?, worker_site=?, worker_account=? WHERE id=? AND status='queued'",
                )
                .bind(now)
                .bind(now)
                .bind(site)
                .bind(account)
                .bind(&job.id)
                .execute(&mut *tx)
                .await?;
                tracing::info!(
                    "领取作业 job={} tenant={} device={:?} task={} kind={} day={} slot={} trigger={} scheduled_at={:?} run_at={} now={} attempt={}",
                    job.id,
                    job.tenant_id,
                    job.device_id,
                    job.task_local_id,
                    job.kind,
                    job.business_day,
                    slot,
                    job.trigger,
                    scheduled_at,
                    job.run_at,
                    now,
                    job.attempts + 1
                );
                busy.push((job.tenant_id, site.clone(), account.clone()));
                jobs.push(job.clone());
            }
        }
        if !full {
            break;
        }
    }
    tx.commit().await?;
    Ok(jobs)
}

/// 按时间和唤醒事件调度。已到期但因并发上限暂时无法领取的作业等完成事件，避免忙轮询。
async fn deadline(pool: &SqlitePool, now: i64) -> Result<Duration> {
    let next: Option<i64> = sqlx::query_scalar(
        "SELECT min(due) FROM (
            SELECT min(next_run_at) AS due FROM tasks WHERE executor='cloud' AND enabled=1 AND paused=0
              AND device_id IS NOT NULL AND next_run_at IS NOT NULL
            UNION ALL SELECT min(run_at) FROM cloud_jobs WHERE status='queued' AND run_at>?
        )",
    )
    .bind(now)
    .fetch_one(pool)
    .await?;
    let millis = next
        .unwrap_or(now + 30)
        .saturating_mul(1000)
        .saturating_sub(Utc::now().timestamp_millis());
    Ok(Duration::from_millis(millis.clamp(0, 30000) as u64))
}

pub async fn run_forever(state: Arc<crate::state::AppState>) {
    use crate::workers::Worker::Scheduler;
    let mut running = tokio::task::JoinSet::new();
    let mut reclaim_at = Instant::now();
    while !state.workers.stopping() {
        let wait: Result<Duration> = async {
            let now = Utc::now().timestamp();
            if Instant::now() >= reclaim_at {
                reclaim_stale(&state.pool).await?;
                reclaim_at = Instant::now() + Duration::from_secs(30);
            }
            let due: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE executor='cloud'
                 AND enabled=1 AND paused=0 AND device_id IS NOT NULL AND next_run_at<=?)",
            )
            .bind(now)
            .fetch_one(&state.pool)
            .await?;
            // 已有积压时，补位只消费队列，不为没有到期计划的空扫描抢写锁。
            if due {
                seed_batch(&state.pool).await?;
            }
            if !state.workers.stopping() && running.len() < MAX_CONCURRENCY {
                for job in claim_due(&state.pool, MAX_CONCURRENCY - running.len()).await? {
                    let state = state.clone();
                    running.spawn(async move {
                        execute(&state.pool, &state.keys, &state.config, job).await;
                    });
                }
            }

            deadline(&state.pool, now).await
        }
        .await;
        state.workers.record(Scheduler, wait.is_ok());
        let delay = wait.unwrap_or_else(|e| {
            tracing::error!("云端调度失败: {e:#}");
            Duration::from_secs(2)
        });
        tokio::select! {
            _ = state.workers.shutdown() => break,
            Some(result) = running.join_next(), if !running.is_empty() => {
                if let Err(e)=result { tracing::error!("执行任务异常退出: {e}"); }
            }
            _ = state.scheduler_wake.notified() => (),
            _ = tokio::time::sleep(delay) => (),
        }
    }
    // 停止领取后给已经发出的请求留出落库时间，避免重启后等待失联回收。
    while let Some(result) = running.join_next().await {
        if let Err(e) = result {
            tracing::error!("执行任务异常退出: {e}");
        }
    }
}
