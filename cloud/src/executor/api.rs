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
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let task: Option<(String, String, i64, bool)> = sqlx::query_as(
        "SELECT kind, timezone, schedule_version, paused FROM tasks JOIN tenants ON tenants.id=tasks.tenant_id
         WHERE tenant_id=? AND device_id=? AND local_id=? AND executor='cloud' AND enabled=1 AND tenants.status='active'",
    ).bind(tenant.0).bind(device).bind(task_local_id).fetch_optional(&mut *tx).await?;
    let Some((kind, timezone, version, paused)) = task else {
        return Ok(Trigger::NotCloud);
    };
    let now = Utc::now().timestamp();
    let limit = crate::quota::effective_limits_in(&mut tx, tenant, now)
        .await?
        .cloud_runs;
    if paused || limit == 0 {
        // 到期降级暂停中：不排作业、不占额度；续费或选择保留项后解除
        return Ok(Trigger::Paused);
    }
    let day = today_in(&timezone);
    let existing: Option<(String,String,i64)>=sqlx::query_as(
        "SELECT id,status,attempts FROM cloud_jobs WHERE tenant_id=? AND device_id=? AND task_local_id=? AND business_day=?
         ORDER BY (status IN ('running','queued') AND schedule_version=?) DESC, slot DESC LIMIT 1",
    ).bind(tenant.0).bind(device).bind(task_local_id).bind(&day).bind(version).fetch_optional(&mut *tx).await?;
    if let Some((id, status, attempts)) = existing {
        match status.as_str() {
            "done" => return Ok(Trigger::AlreadyDone),
            "running" => return Ok(Trigger::AlreadyQueued),
            _ => {
                // 体验账号重复点击同一条失败作业也受自动重试上限约束。
                if attempts >= MAX_ATTEMPTS
                    && crate::trial::enabled_in(&mut tx).await?
                    && crate::membership::effective_tier_in(&mut tx, tenant, now).await?
                        == crate::membership::Tier::Free
                {
                    return Ok(Trigger::QuotaFull);
                }
                // 并发点击不能重置退避和尝试次数。旧版本已失效的排队作业可由用户重新发起。
                let changed=sqlx::query("UPDATE cloud_jobs SET status='queued',run_at=?,detail='',updated_at=?,
                    schedule_version=?, scheduled_at=?, kind=? WHERE id=? AND (status<>'queued' OR schedule_version<>?)")
                    .bind(now).bind(now).bind(version).bind(now).bind(&kind).bind(id).bind(version)
                    .execute(&mut *tx).await?.rows_affected();
                if changed == 0 {
                    return Ok(Trigger::AlreadyQueued);
                }
            }
        }
    } else {
        // 额度按租户统一计量时区核算（方案 §4.2），与任务自己的调度时区无关
        let win = crate::usage::window_in(&mut tx, now).await?;
        let used = crate::usage::used_in(&mut tx, tenant, &win).await?;
        if used >= limit {
            return Ok(Trigger::QuotaFull);
        }
        let job_id = new_id();
        sqlx::query(
            "INSERT INTO cloud_jobs (id,tenant_id,device_id,task_local_id,kind,business_day,slot,
            run_at,trigger,updated_at,created_at,schedule_version,scheduled_at)
            VALUES (?,?,?,?,?,?,-1,?,'web',?,?,?,?)",
        )
        .bind(&job_id)
        .bind(tenant.0)
        .bind(device)
        .bind(task_local_id)
        .bind(kind)
        .bind(day)
        .bind(now)
        .bind(now)
        .bind(now)
        .bind(version)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        // 预留与作业创建在同一事务里完成，唯一约束防重复预留
        crate::usage::reserve(&mut tx, tenant, &job_id, &win, now).await?;
    }
    tx.commit().await?;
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
