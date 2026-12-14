use super::*;

/// 桌面端推上来的任务镜像。只含展示与调度需要的信息，没有凭据。
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotTask {
    pub local_id: String,
    pub kind: String,
    pub name: String,
    #[serde(default)]
    pub executor: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    pub schedule: serde_json::Value,
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub connection_local_id: Option<String>,
    #[serde(default)]
    pub cloud_capable: bool,
    #[serde(default)]
    pub updated_at: i64,
    /// 任务时区（IANA 名），云端按它算业务日与到点时间
    #[serde(default = "default_tz")]
    pub timezone: String,
}

pub(super) fn default_tz() -> String {
    "Asia/Shanghai".into()
}

pub(super) fn yes() -> bool {
    true
}

/// 整份替换某台设备的任务镜像：按 `updated_at` 单调 upsert，快照里没有的删掉。
/// 返回写入后的任务数。
pub async fn replace_snapshot(
    pool: &SqlitePool,
    auth: &DeviceAuth,
    tasks: &[SnapshotTask],
) -> Result<usize> {
    if tasks.len() > 100 {
        bail!("单台设备的任务最多 100 个");
    }
    crate::quota::check_tasks(pool, auth.tenant, auth.device_id, tasks.len() as i64).await?;
    let now = Utc::now().timestamp();
    let mut tx = pool.begin().await?;

    let existing: Vec<(String,)> =
        sqlx::query_as("SELECT local_id FROM tasks WHERE tenant_id = ? AND device_id = ?")
            .bind(auth.tenant.0)
            .bind(auth.device_id)
            .fetch_all(&mut *tx)
            .await?;

    for t in tasks {
        validate_task(t)?;
        let schedule_json = serde_json::to_string(&t.schedule)?;
        let tz = parse_timezone(&t.timezone);
        let executor = if t.executor.is_empty() {
            "local"
        } else {
            t.executor.as_str()
        };
        sqlx::query(
            "INSERT INTO tasks (tenant_id, device_id, local_id, kind, name, schedule_json, \
             executor, enabled, template_id, connection_local_id, cloud_capable, timezone, \
             created_at, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(tenant_id, device_id, local_id) DO UPDATE SET \
               kind = excluded.kind, name = excluded.name, schedule_json = excluded.schedule_json, \
               executor = excluded.executor, enabled = excluded.enabled, \
               template_id = excluded.template_id, connection_local_id = excluded.connection_local_id, \
               cloud_capable = excluded.cloud_capable, timezone = excluded.timezone, \
               updated_at = excluded.updated_at \
             WHERE excluded.updated_at >= tasks.updated_at",
        )
        .bind(auth.tenant.0)
        .bind(auth.device_id)
        .bind(&t.local_id)
        .bind(&t.kind)
        .bind(&t.name)
        .bind(schedule_json)
        .bind(executor)
        .bind(t.enabled)
        .bind(&t.template_id)
        .bind(&t.connection_local_id)
        .bind(t.cloud_capable)
        .bind(&tz)
        .bind(now)
        .bind(if t.updated_at == 0 { now } else { t.updated_at })
        .execute(&mut *tx)
        .await?;
    }

    let keep: std::collections::HashSet<&str> = tasks.iter().map(|t| t.local_id.as_str()).collect();
    for (local_id,) in &existing {
        if !keep.contains(local_id.as_str()) {
            sqlx::query("DELETE FROM tasks WHERE tenant_id = ? AND device_id = ? AND local_id = ?")
                .bind(auth.tenant.0)
                .bind(auth.device_id)
                .bind(local_id)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok(tasks.len())
}

/// 只认 IANA 时区名；写错了退回北京时间，不让一个拼写错误把整份快照拒掉。
pub(super) fn parse_timezone(tz: &str) -> String {
    if tz.parse::<chrono_tz::Tz>().is_ok() {
        tz.to_string()
    } else {
        "Asia/Shanghai".into()
    }
}

pub(super) fn validate_task(t: &SnapshotTask) -> Result<()> {
    if t.local_id.is_empty() || t.local_id.len() > 120 {
        bail!("任务标识不合法");
    }
    if !matches!(t.kind.as_str(), "zepp-step" | "site-checkin")
        && crate::daily::Site::from_kind(&t.kind).is_none()
    {
        bail!("不支持的任务类型: {}", t.kind);
    }
    if t.name.trim().is_empty() || t.name.chars().count() > 80 {
        bail!("任务名不合法");
    }
    if !matches!(t.executor.as_str(), "" | "local" | "cloud") {
        bail!("执行位置只能是 local 或 cloud");
    }
    if t.executor == "cloud" && !t.cloud_capable {
        bail!("任务「{}」不能由云端执行", t.name);
    }
    if !t.schedule.is_object() {
        bail!("时间表格式不对");
    }
    Ok(())
}
