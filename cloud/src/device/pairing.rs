use super::*;

/// 配对成功后交回桌面端的东西：令牌只在这里出现一次。
pub struct Paired {
    pub auth: DeviceAuth,
    pub token: String,
    pub email: String,
}

/// 网页生成配对码：10 分钟、一次性。
pub async fn new_pairing_code(pool: &SqlitePool, tenant: TenantId) -> Result<String> {
    let code = random_token(4).to_uppercase();
    // 4 字节十六进制是 8 位，但字母表含 A-F/0-9；与邀请码不同，这里不用嘴念
    let now = Utc::now().timestamp();
    sqlx::query("INSERT INTO pairing_codes (code_hash, tenant_id, expires_at) VALUES (?, ?, ?)")
        .bind(token_hash(&code))
        .bind(tenant.0)
        .bind(now + 600)
        .execute(pool)
        .await?;
    Ok(code)
}

/// 用设备令牌换回自己的设备列表（吊销用）。
pub async fn list_devices(pool: &SqlitePool, tenant: TenantId) -> Result<Vec<Device>> {
    let rows = sqlx::query_as::<_, Device>(
        "SELECT id, name, last_seen_at, created_at FROM devices \
         WHERE tenant_id = ? ORDER BY created_at",
    )
    .bind(tenant.0)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 吊销设备。任务镜像与命令队列随外键级联清掉。
///
/// 云端只认快照、不看设备还在不在，所以这台设备托付给云端的任务要一并收干净：
/// 排着还没执行的作业作废，用到的凭据删掉密文（别的设备还有任务在用的留着）。
/// 不然桌面端已经没有令牌，这些凭据就再也删不掉，只能到看板上手动撤。
pub async fn revoke(
    pool: &SqlitePool,
    tenant: TenantId,
    device_id: i64,
    actor: &str,
) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let device: Option<(String,)> =
        sqlx::query_as("SELECT name FROM devices WHERE tenant_id = ? AND id = ?")
            .bind(tenant.0)
            .bind(device_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((name,)) = device else {
        return Ok(false);
    };
    let cloud_tasks: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT local_id, kind, connection_local_id FROM tasks \
         WHERE tenant_id = ? AND device_id = ? AND executor = 'cloud'",
    )
    .bind(tenant.0)
    .bind(device_id)
    .fetch_all(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM devices WHERE tenant_id = ? AND id = ?")
        .bind(tenant.0)
        .bind(device_id)
        .execute(&mut *tx)
        .await?;

    let mut orphaned = Vec::new();
    if !cloud_tasks.is_empty() {
        for (local_id, _, _) in &cloud_tasks {
            sqlx::query(
                "DELETE FROM cloud_jobs \
                 WHERE tenant_id = ? AND task_local_id = ? AND status = 'queued'",
            )
            .bind(tenant.0)
            .bind(local_id)
            .execute(&mut *tx)
            .await?;
        }
        let used: HashSet<(String, String)> = cloud_tasks
            .iter()
            .map(|(local_id, kind, connection)| {
                crate::credentials::key_for(kind, connection.as_deref(), local_id)
            })
            .collect();
        let remaining: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT local_id, kind, connection_local_id FROM tasks \
             WHERE tenant_id = ? AND executor = 'cloud'",
        )
        .bind(tenant.0)
        .fetch_all(&mut *tx)
        .await?;
        let still_used: HashSet<(String, String)> = remaining
            .iter()
            .map(|(local_id, kind, connection)| {
                crate::credentials::key_for(kind, connection.as_deref(), local_id)
            })
            .collect();
        let mut gone: Vec<(String, String)> = used
            .into_iter()
            .filter(|key| !still_used.contains(key))
            .collect();
        gone.sort();
        for (kind, subject) in &gone {
            sqlx::query("DELETE FROM credentials WHERE tenant_id = ? AND kind = ? AND subject = ?")
                .bind(tenant.0)
                .bind(kind)
                .bind(subject)
                .execute(&mut *tx)
                .await?;
        }
        orphaned = gone;
    }
    tx.commit().await?;

    // 审计在事务外补记：它不是秘密，记漏一行也比让吊销失败强
    for (kind, subject) in &orphaned {
        crate::audit::record(
            pool,
            Some(tenant),
            actor,
            "credential.revoke",
            &format!("{kind} {subject}"),
        )
        .await?;
    }
    crate::audit::record(
        pool,
        Some(tenant),
        actor,
        "device.revoke",
        &format!(
            "设备 {device_id}「{name}」，连带撤销凭据 {} 条",
            orphaned.len()
        ),
    )
    .await?;
    Ok(true)
}
