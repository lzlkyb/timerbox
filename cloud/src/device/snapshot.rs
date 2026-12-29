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
    /// 刷步任务绑定的本机账号稳定 ID；旧客户端/旧任务缺省为空，落到 default 凭据
    #[serde(default)]
    pub zepp_account_id: Option<String>,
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
    snapshot_with_handoffs(pool, auth, tasks, Handoffs::new()).await?;
    Ok(tasks.len())
}

pub type Handoffs = std::collections::BTreeMap<String, Handoff>;

#[derive(Clone, Deserialize, Serialize)]
pub struct Handoff {
    id: String,
    version: i64,
    cloud: bool,
    pending: bool,
    last: Marker,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    claim_day: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Marker {
    date: String,
    slot: String,
}

/// 已下线站点的后台签到任务类型：云端不再执行它们。
/// 旧版桌面端仍可能把这类任务推上来；见 `docs/已下线站点.md`。
pub fn is_retired_kind(kind: &str) -> bool {
    matches!(kind, "jianzhile-checkin")
}

#[derive(sqlx::FromRow)]
struct PreviousTask {
    local_id: String,
    kind: String,
    timezone: String,
    schedule_json: String,
    web_source_schedule: Option<String>,
}

// 顺序和重复项不改变调度，旧客户端的空星期也表示每天。
pub(crate) fn schedule_timing(schedule: &serde_json::Value) -> (Vec<u32>, Vec<u64>) {
    let mut times: Vec<_> = schedule["times"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|value| {
            let (h, m) = value.as_str()?.trim().split_once(':')?;
            let (h, m) = (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?);
            (h < 24 && m < 60).then(|| h * 60 + m)
        })
        .collect();
    times.sort_unstable();
    times.dedup();
    let mut days: Vec<_> = schedule["weekdays"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_u64())
        .collect();
    days.sort_unstable();
    days.dedup();
    if days.is_empty() {
        days.extend(0..7);
    }
    (times, days)
}

fn merge_schedule(
    t: &SnapshotTask,
    tz: &str,
    previous: Option<&PreviousTask>,
) -> Result<(String, Option<String>)> {
    let incoming = serde_json::to_string(&t.schedule)?;
    if let Some(prev) = previous
        && t.executor == "cloud"
        && t.kind == prev.kind
        && tz == prev.timezone
        && let Some(source) = &prev.web_source_schedule
        && (source == &incoming
            || schedule_timing(&serde_json::from_str(source)?) == schedule_timing(&t.schedule))
    {
        // 网页只拥有时点和星期。恢复跟随时也要拿到最新的随机延迟等客户端字段。
        let web: serde_json::Value = serde_json::from_str(&prev.schedule_json)?;
        let mut effective = t.schedule.clone();
        effective["times"] = web["times"].clone();
        effective["weekdays"] = web["weekdays"].clone();
        return Ok((serde_json::to_string(&effective)?, Some(incoming)));
    }
    Ok((incoming, None))
}

pub async fn snapshot_with_handoffs(
    pool: &SqlitePool,
    auth: &DeviceAuth,
    tasks: &[SnapshotTask],
    mut handoffs: Handoffs,
) -> Result<Handoffs> {
    // 已下线站点（简直了）的后台签到任务：旧版桌面端还会把它们推上来。
    // 直接拒收整份快照会连累同一台设备上的其它任务，所以在这里静默丢弃
    // 这些任务及其交接数据。云端不再执行它们，任务行会随本轮快照删除。
    let dropped: Vec<&str> = tasks
        .iter()
        .filter(|t| is_retired_kind(&t.kind))
        .map(|t| t.local_id.as_str())
        .collect();
    if !dropped.is_empty() {
        tracing::warn!("快照忽略已下线任务类型的任务: {dropped:?}");
    }
    let tasks: Vec<&SnapshotTask> = tasks.iter().filter(|t| !is_retired_kind(&t.kind)).collect();
    for id in &dropped {
        handoffs.remove(*id);
    }
    if tasks.len() > 100 {
        bail!("单台设备的任务最多 100 个");
    }
    let now = Utc::now().timestamp();
    // 与执行器领取使用同一个写事务边界，先停止新领取再检查在途作业。
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    // 两台设备同时上传时，后取得写锁的一方必须看见前一份快照占用的名额。
    let cloud_count = tasks.iter().filter(|task| task.executor == "cloud").count() as i64;
    if let Err(e) =
        crate::quota::check_tasks(&mut tx, auth.tenant, auth.device_id, cloud_count).await
    {
        // 结构化配额错误：调用方（HTTP 层）按 code 返回 JSON；内部调用按文案处理。
        return Err(anyhow::Error::new(e));
    }
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT local_id, receipt FROM device_handoffs WHERE tenant_id=? AND device_id=?",
    )
    .bind(auth.tenant.0)
    .bind(auth.device_id)
    .fetch_all(&mut *tx)
    .await?;
    let mut saved = Handoffs::new();
    for (id, receipt) in rows {
        saved.insert(id, serde_json::from_str(&receipt)?);
    }
    if handoffs
        .keys()
        .any(|id| !tasks.iter().any(|t| t.local_id == *id))
    {
        bail!("交接任务缺失");
    }
    let mut seen = std::collections::HashSet::new();

    let existing: Vec<PreviousTask> =
        sqlx::query_as("SELECT local_id, kind, timezone, schedule_json, web_source_schedule FROM tasks WHERE tenant_id = ? AND device_id = ?")
            .bind(auth.tenant.0)
            .bind(auth.device_id)
            .fetch_all(&mut *tx)
            .await?;

    for t in &tasks {
        validate_task(t)?;
        if !seen.insert(&t.local_id) {
            bail!("任务标识重复");
        }
        let old = saved.get(&t.local_id);
        let mut switching = false;
        if let Some(h) = handoffs.get_mut(&t.local_id) {
            if h.id.is_empty()
                || h.id.len() > 64
                || h.version < 1
                || h.cloud != (t.executor == "cloud")
            {
                bail!("交接数据无效");
            }
            if let Some(prev) = old {
                if h.version == prev.version && h.id == prev.id && h.cloud == prev.cloud {
                    *h = prev.clone();
                } else if !h.pending || prev.pending || h.version <= prev.version || h.id == prev.id
                {
                    bail!("交接版本冲突");
                }
            }
            switching = h.pending;
        } else if old.is_some_and(|h| h.cloud || h.pending || t.executor == "cloud") {
            bail!("缺少执行位置版本");
        }
        let tz = parse_timezone(&t.timezone);
        let previous = existing.iter().find(|row| row.local_id == t.local_id);
        let (schedule_json, source) = merge_schedule(t, &tz, previous)?;
        let zepp_account_id = t.zepp_account_id.as_deref().unwrap_or("").trim();
        let executor = if t.executor.is_empty() {
            "local"
        } else {
            t.executor.as_str()
        };
        sqlx::query(
            "INSERT INTO tasks (tenant_id, device_id, local_id, kind, name, schedule_json, \
             executor, enabled, template_id, connection_local_id, cloud_capable, timezone, \
             zepp_account_id, created_at, updated_at, web_source_schedule) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
             ON CONFLICT(tenant_id, device_id, local_id) DO UPDATE SET \
               kind = excluded.kind, name = excluded.name, schedule_json = excluded.schedule_json, \
               executor = excluded.executor, enabled = excluded.enabled, \
               template_id = excluded.template_id, connection_local_id = excluded.connection_local_id, \
               cloud_capable = excluded.cloud_capable, timezone = excluded.timezone, \
               zepp_account_id = excluded.zepp_account_id, \
               web_source_schedule = excluded.web_source_schedule, \
               updated_at = excluded.updated_at \
             WHERE excluded.updated_at >= tasks.updated_at OR ?",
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
        .bind(zepp_account_id)
        .bind(now)
        .bind(if t.updated_at == 0 { now } else { t.updated_at })
        .bind(source)
        .bind(switching)
        .execute(&mut *tx)
        .await?;
        if let Some(h) = handoffs.get_mut(&t.local_id)
            && (switching || old.is_none())
        {
            settle(&mut tx, auth, t, h, now).await?;
            sqlx::query("INSERT OR REPLACE INTO device_handoffs (tenant_id,device_id,local_id,receipt) VALUES(?,?,?,?)")
                .bind(auth.tenant.0).bind(auth.device_id).bind(&t.local_id).bind(serde_json::to_string(h)?).execute(&mut *tx).await?;
        }
    }

    let keep: std::collections::HashSet<&str> = tasks.iter().map(|t| t.local_id.as_str()).collect();
    for PreviousTask { local_id, .. } in &existing {
        if !keep.contains(local_id.as_str()) {
            sqlx::query("DELETE FROM tasks WHERE tenant_id = ? AND device_id = ? AND local_id = ?")
                .bind(auth.tenant.0)
                .bind(auth.device_id)
                .bind(local_id)
                .execute(&mut *tx)
                .await?;
        }
    }
    if cloud_count > 0 {
        crate::trial::activate(&mut tx, auth.tenant, auth.device_id, now).await?;
    }
    // 会员到期/降级后额度不足：超出的云端任务由服务端暂停（保留项优先，不删除配置）
    crate::membership_downgrade::reconcile_tasks_in(&mut tx, auth.tenant, now).await?;
    tx.commit().await?;
    Ok(handoffs)
}

async fn settle(
    db: &mut sqlx::SqliteConnection,
    auth: &DeviceAuth,
    t: &SnapshotTask,
    h: &mut Handoff,
    now: i64,
) -> Result<()> {
    use chrono::Timelike;
    let running: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cloud_jobs WHERE tenant_id=? AND device_id=? AND task_local_id=? AND status='running')")
        .bind(auth.tenant.0).bind(auth.device_id).bind(&t.local_id).fetch_one(&mut *db).await?;
    if running {
        if h.cloud {
            bail!("旧云端作业尚未结束");
        }
        h.pending = true;
        return Ok(());
    }
    // 时点标记不能覆盖手动执行和发出后断线。交接时还要同步同一账号的领取登记。
    let site = crate::daily::Site::AgentrouterClaim;
    if t.kind == site.kind() {
        let account:Option<String> = sqlx::query_scalar("SELECT account_key FROM credentials WHERE tenant_id=? AND device_id=? AND kind=? AND subject=?")
            .bind(auth.tenant.0).bind(auth.device_id).bind(site.credential()).bind(&t.local_id).fetch_optional(&mut *db).await?;
        let day = crate::daily::today();
        if h.cloud && h.claim_day.as_ref() == Some(&day) {
            let account = account
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("领取授权已撤销"))?;
            sqlx::query("INSERT OR IGNORE INTO claims (tenant_id,site,account,item,day,state,updated_at) VALUES(?,?,?,'daily',?,'uncertain',?)")
                .bind(auth.tenant.0).bind(site.origin()).bind(account).bind(&day).bind(now).execute(&mut *db).await?;
        } else if !h.cloud {
            // 已撤权时无法定位原账号，保守地让本机当天只复查。
            let attempted = account.is_none() || sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM claims WHERE tenant_id=? AND site=? AND account=? AND item='daily' AND day=?)")
                .bind(auth.tenant.0).bind(site.origin()).bind(account).bind(&day).fetch_one(&mut *db).await?;
            h.claim_day = attempted.then_some(day);
        }
    }
    // 未发出的排队作业不占时点，已尝试过的重试保留为待核实。
    // 被删掉的排队作业尚未开始执行，对应额度预留幂等释放（方案 §4.1）。
    let dropped: Vec<(String,)> = sqlx::query_as(
        "SELECT id FROM cloud_jobs WHERE tenant_id=? AND device_id=? AND task_local_id=? AND status='queued' AND attempts=0 AND started_at IS NULL",
    )
    .bind(auth.tenant.0)
    .bind(auth.device_id)
    .bind(&t.local_id)
    .fetch_all(&mut *db)
    .await?;
    sqlx::query("DELETE FROM cloud_jobs WHERE tenant_id=? AND device_id=? AND task_local_id=? AND status='queued' AND attempts=0 AND started_at IS NULL")
        .bind(auth.tenant.0).bind(auth.device_id).bind(&t.local_id).execute(&mut *db).await?;
    for (job_id,) in dropped {
        crate::usage::release(db, auth.tenant, &job_id, now).await?;
    }
    sqlx::query("UPDATE cloud_jobs SET status='uncertain', updated_at=? WHERE tenant_id=? AND device_id=? AND task_local_id=? AND status='queued'")
        .bind(now).bind(auth.tenant.0).bind(auth.device_id).bind(&t.local_id).execute(&mut *db).await?;
    if h.cloud && !h.last.date.is_empty() {
        chrono::NaiveDate::parse_from_str(&h.last.date, "%F")?;
        let at = chrono::NaiveTime::parse_from_str(&h.last.slot, "%H:%M")?;
        // 只占原始时点。按交接时间保留，配额按 trigger 排除。
        sqlx::query("INSERT OR IGNORE INTO cloud_jobs
            (id,tenant_id,device_id,task_local_id,kind,business_day,slot,status,run_at,trigger,updated_at,created_at)
            VALUES(lower(hex(randomblob(16))),?,?,?,?,?,?,'done',?,'handoff',?,?)")
            .bind(auth.tenant.0)
            .bind(auth.device_id)
            .bind(&t.local_id)
            .bind(&t.kind)
            .bind(&h.last.date)
            .bind(i64::from(at.hour()*60+at.minute()))
            .bind(now).bind(now).bind(now)
            .execute(&mut *db).await?;
    }
    let last: Option<(String,i64)> = sqlx::query_as("SELECT business_day,slot FROM cloud_jobs WHERE tenant_id=? AND device_id=? AND task_local_id=? AND slot>=0 AND status IN ('done','failed','needs_auth','uncertain') ORDER BY business_day DESC, slot DESC LIMIT 1")
        .bind(auth.tenant.0).bind(auth.device_id).bind(&t.local_id).fetch_optional(&mut *db).await?;
    if let Some((date, m)) = last {
        let slot = format!("{:02}:{:02}", m / 60, m % 60);
        if (&date, &slot) > (&h.last.date, &h.last.slot) {
            h.last = Marker { date, slot };
        }
    }
    h.pending = false;
    Ok(())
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
    if let Some(account) = t.zepp_account_id.as_deref() {
        let account = account.trim();
        if !account.is_empty() {
            if t.kind != "zepp-step" {
                bail!("只有刷步任务可以绑定账号");
            }
            if account.len() > 120
                || !account
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                bail!("任务绑定的账号标识不合法");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn handoff_drains_running_and_replays_exact_receipt() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let pool = crate::db::connect(&dir.path().join("handoff.db")).await?;
        sqlx::query("INSERT INTO tenants(id,email,password_hash,created_at) VALUES(1,'a','x',1)")
            .execute(&pool)
            .await?;
        sqlx::query("INSERT INTO devices(id,tenant_id,name,token_hash,created_at) VALUES(1,1,'pc','test',1)").execute(&pool).await?;
        let auth = DeviceAuth {
            tenant: TenantId(1),
            device_id: 1,
            name: "pc".into(),
        };
        let mut tasks: Vec<SnapshotTask> = serde_json::from_value(
            json!([{"local_id":"a","kind":"zepp-step","name":"a","executor":"cloud","cloud_capable":true,"schedule":{}}]),
        )?;
        let up: Handoffs = serde_json::from_value(
            json!({"a":{"id":"up","version":1,"pending":true,"cloud":true,"last":{"date":"2026-12-15","slot":"08:00"}}}),
        )?;
        snapshot_with_handoffs(&pool, &auth, &tasks, up.clone()).await?;
        let slot: i64 = sqlx::query_scalar("SELECT slot FROM cloud_jobs WHERE trigger='handoff' AND created_at = updated_at AND created_at > 0")
            .fetch_one(&pool)
            .await?;
        assert_eq!(slot, 480);
        assert_eq!(
            crate::quota::cloud_runs_used(&pool, auth.tenant, Utc::now().timestamp()).await?,
            0
        );
        sqlx::query("INSERT INTO cloud_jobs(id,tenant_id,device_id,task_local_id,kind,business_day,slot,status,run_at,updated_at) VALUES('job',1,1,'a','zepp-step','2026-12-15',600,'running',1,1)").execute(&pool).await?;
        tasks[0].executor = "local".into();
        let down: Handoffs = serde_json::from_value(
            json!({"a":{"id":"down","version":2,"pending":true,"cloud":false,"last":{"date":"","slot":""}}}),
        )?;
        assert!(snapshot_with_handoffs(&pool, &auth, &tasks, down.clone()).await?["a"].pending);
        let owner: String = sqlx::query_scalar("SELECT executor FROM tasks")
            .fetch_one(&pool)
            .await?;
        assert_eq!(owner, "local");
        sqlx::query("UPDATE cloud_jobs SET status='done' WHERE id='job'")
            .execute(&pool)
            .await?;
        for _ in 0..2 {
            let ack = snapshot_with_handoffs(&pool, &auth, &tasks, down.clone()).await?;
            assert!(!ack["a"].pending);
            assert_eq!(ack["a"].last.slot, "10:00");
        }
        replace_snapshot(&pool, &auth, &[]).await?;
        tasks[0].executor = "cloud".into();
        assert!(
            snapshot_with_handoffs(&pool, &auth, &tasks, up)
                .await
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn zepp_account_id_is_validated() {
        let mut task: SnapshotTask = serde_json::from_value(json!({
            "local_id": "zepp-1",
            "kind": "zepp-step",
            "name": "刷步",
            "schedule": {},
            "zepp_account_id": "acc-1_B"
        }))
        .unwrap();
        validate_task(&task).unwrap();
        task.zepp_account_id = Some("bad id!".into());
        assert!(validate_task(&task).is_err());
        task.zepp_account_id = Some("acc-1".into());
        task.kind = "site-checkin".into();
        assert!(validate_task(&task).is_err());
        let legacy: SnapshotTask = serde_json::from_value(json!({
            "local_id": "zepp-2",
            "kind": "zepp-step",
            "name": "刷步",
            "schedule": {}
        }))
        .unwrap();
        assert_eq!(legacy.zepp_account_id, None);
        validate_task(&legacy).unwrap();
    }

    /// 已下线站点（简直了）的任务：旧桌面端推上来时不能连累整份快照，
    /// 云端丢下它、结束它的交接，并随本轮快照把它从云端任务表删掉；
    /// 同一份快照里的其它任务照常写入。
    #[tokio::test]
    async fn retired_kind_is_ignored_without_rejecting_snapshot() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let pool = crate::db::connect(&dir.path().join("retired.db")).await?;
        sqlx::query("INSERT INTO tenants(id,email,password_hash,created_at) VALUES(1,'a','x',1)")
            .execute(&pool)
            .await?;
        sqlx::query(
            "INSERT INTO devices(id,tenant_id,name,token_hash,created_at) VALUES(1,1,'pc','t',1)",
        )
        .execute(&pool)
        .await?;
        let auth = DeviceAuth {
            tenant: crate::models::TenantId(1),
            device_id: 1,
            name: "pc".into(),
        };
        let zepp: SnapshotTask = serde_json::from_value(json!({
            "local_id": "zepp-1", "kind": "zepp-step", "name": "刷步", "schedule": {}
        }))?;
        let retired: SnapshotTask = serde_json::from_value(json!({
            "local_id": "old-jz", "kind": "jianzhile-checkin", "name": "简直了", "schedule": {}
        }))?;
        assert!(is_retired_kind("jianzhile-checkin"));
        assert!(!is_retired_kind("workbuddy-checkin"));
        // 单独校验仍会拒收未知类型，避免把「已下线」放宽成「什么都收」。
        assert!(validate_task(&retired).is_err());

        replace_snapshot(&pool, &auth, std::slice::from_ref(&zepp)).await?;
        // 带一条指向已下线任务的交接数据，模拟旧客户端刚切云端就升级/下线的情形。
        let handoffs: Handoffs = serde_json::from_value(json!({
            "old-jz": {"id":"h1","version":1,"pending":true,"cloud":true,"last":{"date":"","slot":""}}
        }))?;
        snapshot_with_handoffs(&pool, &auth, &[zepp.clone(), retired.clone()], handoffs).await?;
        let kept: Vec<(String,)> =
            sqlx::query_as("SELECT local_id FROM tasks WHERE tenant_id=1 AND device_id=1")
                .fetch_all(&pool)
                .await?;
        assert_eq!(kept, vec![("zepp-1".to_string(),)]);
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM device_handoffs")
            .fetch_one(&pool)
            .await?;
        assert_eq!(left, 0);
        Ok(())
    }
}
