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
    let now = Utc::now().timestamp();
    if !crate::quota::cloud_runs_available(pool, tenant, &timezone, now).await? {
        return Ok(Trigger::QuotaFull);
    }
    // 一天里可能有多条作业（每个时间点一条），手动触发只认最近那条：
    // 已经有就复用，不再叠加一条。
    let existing: Option<(String, String)> = sqlx::query_as(
        "SELECT id, status FROM cloud_jobs \
         WHERE tenant_id = ? AND device_id = ? AND task_local_id = ? AND business_day = ? \
         ORDER BY slot DESC LIMIT 1",
    )
    .bind(tenant.0)
    .bind(device)
    .bind(task_local_id)
    .bind(&day)
    .fetch_optional(pool)
    .await?;
    match existing {
        Some((id, status)) => match status.as_str() {
            "done" => return Ok(Trigger::AlreadyDone),
            "queued" | "running" => return Ok(Trigger::AlreadyQueued),
            _ => {
                // 不清零 attempts：手动触发只是额外给一次机会，累计次数仍然生效，
                // 否则每点一次又获得 MAX_ATTEMPTS 次后台自动重试（原来 attempts = 0）。
                sqlx::query(
                    "UPDATE cloud_jobs SET status = 'queued', run_at = ?, detail = '', \
                     updated_at = ? WHERE id = ?",
                )
                .bind(now)
                .bind(now)
                .bind(&id)
                .execute(pool)
                .await?;
            }
        },
        None => {
            sqlx::query(
                "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, \
                 business_day, slot, status, attempts, run_at, trigger, detail, updated_at, created_at) \
                 VALUES (?, ?, ?, ?, ?, ?, -1, 'queued', 0, ?, 'web', '', ?, ?)",
            )
            .bind(new_id())
            .bind(tenant.0)
            .bind(device)
            .bind(task_local_id)
            .bind(&kind)
            .bind(&day)
            .bind(now)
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
