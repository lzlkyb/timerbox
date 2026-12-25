use super::*;

/// 心跳时取走待执行命令。10 分钟没取走的按过期处理，不无限积压。
pub async fn take_commands(pool: &SqlitePool, auth: &DeviceAuth) -> Result<Vec<Command>> {
    // 绝大多数心跳没有待执行命令：先只读看一眼，没有就一条写都不做。
    // SQLite 单写者，设备多了这种空心跳每 30 秒两条 UPDATE 就是写锁排队的来源。
    let any: Option<i64> = sqlx::query_scalar(
        "SELECT 1 FROM commands WHERE tenant_id = ? AND device_id = ? AND status = 'pending' LIMIT 1",
    )
    .bind(auth.tenant.0)
    .bind(auth.device_id)
    .fetch_optional(pool)
    .await?;
    if any.is_none() {
        return Ok(Vec::new());
    }
    let now = Utc::now().timestamp();
    sqlx::query(
        "UPDATE commands SET status = 'expired' \
         WHERE tenant_id = ? AND device_id = ? AND status = 'pending' AND created_at < ?",
    )
    .bind(auth.tenant.0)
    .bind(auth.device_id)
    .bind(now - 600)
    .execute(pool)
    .await?;

    let rows = sqlx::query_as::<_, Command>(
        "UPDATE commands SET status = 'delivered', delivered_at = ? \
         WHERE tenant_id = ? AND device_id = ? AND status = 'pending' \
         RETURNING id, task_local_id, status, detail, created_at",
    )
    .bind(now)
    .bind(auth.tenant.0)
    .bind(auth.device_id)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 命令回执。重复回执不报错（桌面端网络重试是常态）。
pub async fn ack_command(
    pool: &SqlitePool,
    auth: &DeviceAuth,
    command_id: &str,
    status: &str,
    detail: &str,
) -> Result<bool> {
    if !matches!(status, "done" | "failed") {
        bail!("命令状态只能是 done 或 failed");
    }
    let detail: String = detail.chars().take(300).collect();
    let now = Utc::now().timestamp();
    let done = sqlx::query(
        "UPDATE commands SET status = ?, detail = ?, done_at = ? \
         WHERE id = ? AND tenant_id = ? AND device_id = ? AND status IN ('delivered', 'pending')",
    )
    .bind(status)
    .bind(detail)
    .bind(now)
    .bind(command_id)
    .bind(auth.tenant.0)
    .bind(auth.device_id)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// 网页「立即执行」：给某台设备排一条命令。同一任务 1 分钟内不重复排。
pub async fn enqueue(
    pool: &SqlitePool,
    tenant: TenantId,
    device_id: i64,
    task_local_id: &str,
) -> Result<bool> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (_, queued) = enqueue_in(&mut tx, tenant, device_id, task_local_id).await?;
    tx.commit().await?;
    Ok(queued)
}

/// 调用方持有写事务，避免校验任务后被新快照替换，或并发点击返回不同命令。
pub(crate) async fn enqueue_in(
    conn: &mut sqlx::SqliteConnection,
    tenant: TenantId,
    device_id: i64,
    task_local_id: &str,
) -> Result<(String, bool)> {
    let now = Utc::now().timestamp();
    // 60 秒内同一任务只排一次，不看上一条的状态：连点「立即执行」不该重复跑签到。
    let recent: Option<(String,)> = sqlx::query_as(
        "SELECT id FROM commands WHERE tenant_id = ? AND device_id = ? AND task_local_id = ? \
         AND created_at > ? ORDER BY created_at DESC LIMIT 1",
    )
    .bind(tenant.0)
    .bind(device_id)
    .bind(task_local_id)
    .bind(now - 60)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((id,)) = recent {
        return Ok((id, false));
    }
    let id = uuid_like();
    sqlx::query(
        "INSERT INTO commands (id, tenant_id, device_id, task_local_id, created_at) \
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(tenant.0)
    .bind(device_id)
    .bind(task_local_id)
    .bind(now)
    .execute(conn)
    .await?;
    Ok((id, true))
}

/// 看板上最近命令。
pub async fn recent_commands(
    pool: &SqlitePool,
    tenant: TenantId,
    limit: i64,
) -> Result<Vec<CommandRow>> {
    let rows = sqlx::query_as::<_, CommandRow>(
        "SELECT id, device_id, task_local_id, status, detail, created_at, done_at FROM commands \
         WHERE tenant_id = ? ORDER BY created_at DESC LIMIT ?",
    )
    .bind(tenant.0)
    .bind(limit.clamp(1, 100))
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 任务快照里能引用哪台设备：必须是本租户、本设备的任务。
pub async fn task_device(
    pool: &SqlitePool,
    tenant: TenantId,
    device_id: i64,
    local_id: &str,
) -> Result<Option<(String, String)>> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT executor, name FROM tasks WHERE tenant_id = ? AND device_id = ? AND local_id = ?",
    )
    .bind(tenant.0)
    .bind(device_id)
    .bind(local_id)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}
