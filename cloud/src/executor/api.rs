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
    let task: Option<(String, String, i64, String)> = sqlx::query_as(
        "SELECT kind, timezone, schedule_version, plan FROM tasks JOIN tenants ON tenants.id=tasks.tenant_id
         WHERE tenant_id=? AND device_id=? AND local_id=? AND executor='cloud' AND enabled=1 AND tenants.status='active'",
    ).bind(tenant.0).bind(device).bind(task_local_id).fetch_optional(&mut *tx).await?;
    let Some((kind, timezone, version, plan)) = task else {
        return Ok(Trigger::NotCloud);
    };
    let now = Utc::now().timestamp();
    let day = today_in(&timezone);
    let existing: Option<(String,String)>=sqlx::query_as(
        "SELECT id,status FROM cloud_jobs WHERE tenant_id=? AND device_id=? AND task_local_id=? AND business_day=?
         ORDER BY (status IN ('running','queued') AND schedule_version=?) DESC, slot DESC LIMIT 1",
    ).bind(tenant.0).bind(device).bind(task_local_id).bind(&day).bind(version).fetch_optional(&mut *tx).await?;
    if let Some((id, status)) = existing {
        match status.as_str() {
            "done" => return Ok(Trigger::AlreadyDone),
            "running" => return Ok(Trigger::AlreadyQueued),
            _ => {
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
        let (start, end) = crate::quota::day_window(&timezone, now);
        let used:i64=sqlx::query_scalar("SELECT count(*) FROM cloud_jobs WHERE tenant_id=? AND created_at>=? AND created_at<? AND trigger <> 'handoff'")
            .bind(tenant.0).bind(start).bind(end).fetch_one(&mut *tx).await?;
        if used >= crate::quota::limits(&plan).cloud_runs {
            return Ok(Trigger::QuotaFull);
        }
        sqlx::query(
            "INSERT INTO cloud_jobs (id,tenant_id,device_id,task_local_id,kind,business_day,slot,
            run_at,trigger,updated_at,created_at,schedule_version,scheduled_at)
            VALUES (?,?,?,?,?,?,-1,?,'web',?,?,?,?)",
        )
        .bind(new_id())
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
