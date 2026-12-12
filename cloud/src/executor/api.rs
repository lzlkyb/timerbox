use super::*;

/// 网页「立即执行」：云端任务不走设备命令，直接排今天的作业。
///
/// 一定要带设备：同一账号下两台电脑可能有同名任务，只凭任务标识分不清是哪一台。
pub async fn trigger(
    pool: &SqlitePool,
    tenant: TenantId,
    device: i64,
    task_local_id: &str,
) -> Result<Trigger> {
    let task: Option<(String, String)> = sqlx::query_as(
        "SELECT kind, timezone FROM tasks \
         WHERE tenant_id = ? AND device_id = ? AND local_id = ? AND executor = 'cloud'",
    )
    .bind(tenant.0)
    .bind(device)
    .bind(task_local_id)
    .fetch_optional(pool)
    .await?;
    let Some((kind, timezone)) = task else {
        return Ok(Trigger::NotCloud);
    };
    let day = today_in(&timezone);
    if !crate::quota::cloud_runs_available(pool, tenant).await? {
        return Ok(Trigger::QuotaFull);
    }
    let existing: Option<(String, i64)> = sqlx::query_as(
        "SELECT status, attempts FROM cloud_jobs \
         WHERE tenant_id = ? AND device_id = ? AND task_local_id = ? AND business_day = ?",
    )
    .bind(tenant.0)
    .bind(device)
    .bind(task_local_id)
    .bind(&day)
    .fetch_optional(pool)
    .await?;
    let now = Utc::now().timestamp();
    match existing.as_ref().map(|(s, _)| s.as_str()) {
        Some("done") => return Ok(Trigger::AlreadyDone),
        Some("queued" | "running") => return Ok(Trigger::AlreadyQueued),
        Some(_) => {
            sqlx::query(
                "UPDATE cloud_jobs SET status = 'queued', run_at = ?, attempts = 0, detail = '', \
                 updated_at = ? \
                 WHERE tenant_id = ? AND device_id = ? AND task_local_id = ? AND business_day = ?",
            )
            .bind(now)
            .bind(now)
            .bind(tenant.0)
            .bind(device)
            .bind(task_local_id)
            .bind(&day)
            .execute(pool)
            .await?;
        }
        None => {
            sqlx::query(
                "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, \
                 business_day, status, attempts, run_at, trigger, detail, updated_at) \
                 VALUES (?, ?, ?, ?, ?, ?, 'queued', 0, ?, 'web', '', ?)",
            )
            .bind(new_id())
            .bind(tenant.0)
            .bind(device)
            .bind(task_local_id)
            .bind(&kind)
            .bind(&day)
            .bind(now)
            .bind(now)
            .execute(pool)
            .await?;
        }
    }
    Ok(Trigger::Queued)
}

pub async fn recent_jobs(pool: &SqlitePool, tenant: TenantId, limit: i64) -> Result<Vec<Job>> {
    let rows = sqlx::query_as::<_, Job>(
        "SELECT tenant_id, device_id, id, task_local_id, kind, business_day, status, attempts, \
                run_at, trigger, detail, updated_at \
         FROM cloud_jobs WHERE tenant_id = ? ORDER BY updated_at DESC LIMIT ?",
    )
    .bind(tenant.0)
    .bind(limit.clamp(1, 100))
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 后台循环。单进程、串行执行，够用且好推理；每轮失败只记日志，不影响下一轮。
pub async fn run_forever(state: Arc<crate::state::AppState>) {
    let pool = state.pool.clone();
    let keys = state.keys.clone();
    let cfg = state.config.clone();
    loop {
        match tick(&pool, &keys, &cfg).await {
            Ok(0) => {}
            Ok(n) => tracing::info!("云端执行器处理了 {n} 个作业"),
            Err(e) => tracing::error!("云端执行器这一轮失败: {e:#}"),
        }
        // 通知也每轮看一眼：没有到期的通知时只是一条空查询
        if let Err(e) = crate::notify::deliver_pending(&pool, &keys, &cfg).await {
            tracing::warn!("通知投递失败: {e:#}");
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}
