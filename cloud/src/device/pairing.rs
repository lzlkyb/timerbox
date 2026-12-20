use super::*;

/// 配对成功后交回桌面端的东西：令牌只在这里出现一次。
pub struct Paired {
    pub auth: DeviceAuth,
    pub token: String,
    pub email: String,
}

/// 用 App 的有效个人会话直接登记当前设备，省去网页生成一次性配对码的来回切换。
pub async fn register(pool: &SqlitePool, tenant: TenantId, device_name: &str) -> Result<Paired> {
    let name = clean_device_name(device_name)?;
    // 套餐设备上限（方案 §3.2）：超限时返回结构化错误，由 HTTP 层转成 403 JSON
    if let Err(e) = crate::quota::check_devices(pool, tenant, 1).await {
        return Err(anyhow::Error::new(e));
    }
    let now = Utc::now().timestamp();
    let token = random_token(32);
    let inserted = sqlx::query(
        "INSERT INTO devices (tenant_id, name, token_hash, created_at) VALUES (?, ?, ?, ?)",
    )
    .bind(tenant.0)
    .bind(&name)
    .bind(token_hash(&token))
    .bind(now)
    .execute(pool)
    .await?;
    let email: (String,) =
        sqlx::query_as("SELECT email FROM tenants WHERE id = ? AND status = 'active'")
            .bind(tenant.0)
            .fetch_one(pool)
            .await?;
    Ok(Paired {
        auth: DeviceAuth {
            tenant,
            device_id: inserted.last_insert_rowid(),
            name,
        },
        token,
        email: email.0,
    })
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

    // 这台设备专用的凭据：先查出来只为了审计里说清楚删了哪几份，
    // 实际删除随 devices 的外键级联走（0006 起凭据带 device_id）。
    let mut orphaned: Vec<(String, String)> = sqlx::query_as(
        "SELECT kind, subject FROM credentials WHERE tenant_id = ? AND device_id = ?",
    )
    .bind(tenant.0)
    .bind(device_id)
    .fetch_all(&mut *tx)
    .await?;
    orphaned.sort();

    // 排着没跑的作业也作废：它跟着设备走，别的设备的同名任务不受影响
    for (local_id, _, _) in &cloud_tasks {
        sqlx::query(
            "DELETE FROM cloud_jobs WHERE tenant_id = ? AND device_id = ? AND task_local_id = ? \
             AND status = 'queued'",
        )
        .bind(tenant.0)
        .bind(device_id)
        .bind(local_id)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query("DELETE FROM devices WHERE tenant_id = ? AND id = ?")
        .bind(tenant.0)
        .bind(device_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    // 审计在事务外补记：它不是秘密，记漏一行也比让吊销失败强
    for (kind, subject) in &orphaned {
        crate::audit::record(
            pool,
            Some(tenant),
            actor,
            "credential.revoke",
            &format!("{} {subject}", crate::labels::credential_label(kind)),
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
