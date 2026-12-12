use super::*;

/// 给所有「已到点」的云端任务补上今天的作业。任务表里没有的、停用的都不建；
/// 租户被封的也不建 —— 封禁要即时生效，不能等到它解封那天才停。
pub(super) async fn seed_due_jobs(pool: &SqlitePool) -> Result<()> {
    let rows: Vec<(i64, Option<i64>, String, String, String, String)> = sqlx::query_as(
        "SELECT tenant_id, device_id, local_id, kind, schedule_json, timezone FROM tasks \
         WHERE executor = 'cloud' AND enabled = 1 AND device_id IS NOT NULL \
           AND tenant_id IN (SELECT id FROM tenants WHERE status = 'active')",
    )
    .fetch_all(pool)
    .await?;
    let now = Utc::now().timestamp();
    for (tenant_id, device_id, local_id, kind, schedule_json, timezone) in rows {
        // 迁移前没有归属的镜像不再执行：分不清是哪台电脑的任务
        let Some(device_id) = device_id else {
            continue;
        };
        let Ok(schedule) = serde_json::from_str::<Value>(&schedule_json) else {
            continue;
        };
        let tz: Tz = timezone.parse().unwrap_or(chrono_tz::Asia::Shanghai);
        let local = Utc::now().with_timezone(&tz);
        let weekdays: Vec<u64> = schedule["weekdays"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_u64()).collect())
            .unwrap_or_default();
        if !weekdays.is_empty()
            && !weekdays.contains(&(u64::from(local.weekday().num_days_from_sunday())))
        {
            continue;
        }
        let Some(first) = first_time_minutes(&schedule) else {
            continue;
        };
        if local.hour() * 60 + local.minute() < first {
            continue;
        }
        let day = local.date_naive().to_string();
        // 套餐里每天的云端执行次数有限额，到了就不再新建作业
        if !crate::quota::cloud_runs_available(pool, TenantId(tenant_id)).await? {
            continue;
        }
        sqlx::query(
            "INSERT OR IGNORE INTO cloud_jobs \
             (id, tenant_id, device_id, task_local_id, kind, business_day, status, attempts, run_at, \
              trigger, detail, updated_at) \
             VALUES (?, ?, ?, ?, ?, ?, 'queued', 0, ?, 'schedule', '', ?)",
        )
        .bind(new_id())
        .bind(tenant_id)
        .bind(device_id)
        .bind(&local_id)
        .bind(&kind)
        .bind(&day)
        .bind(now)
        .bind(now)
        .execute(pool)
        .await?;
    }
    Ok(())
}

/// 跑到一半进程挂了：超过 10 分钟没动静的 running 作业放回队列。
pub(super) async fn reclaim_stale(pool: &SqlitePool) -> Result<()> {
    let now = Utc::now().timestamp();
    sqlx::query(
        "UPDATE cloud_jobs SET status = 'queued', updated_at = ? \
         WHERE status = 'running' AND updated_at < ?",
    )
    .bind(now)
    .bind(now - 600)
    .execute(pool)
    .await?;
    Ok(())
}

pub(super) async fn execute(pool: &SqlitePool, keys: &Keyring, cfg: &Config, mut job: Job) {
    let started = Instant::now();
    job.attempts += 1;
    let verdict = run_task(pool, keys, cfg, &job)
        .await
        .unwrap_or_else(|e| Verdict::Failed {
            detail: format!("执行器内部错误：{e}"),
        });
    let elapsed = started.elapsed().as_millis() as i64;
    if let Err(e) = apply(pool, keys, &job, verdict, elapsed).await {
        tracing::error!("作业 {} 落库失败: {e:#}", job.id);
    }
}

pub(super) async fn run_task(
    pool: &SqlitePool,
    keys: &Keyring,
    cfg: &Config,
    job: &Job,
) -> Result<Verdict> {
    // 同一账号下两台电脑可能有同名任务（默认任务都叫 `zepp-step`），所以一定要按设备取。
    let Some(device_id) = job.device_id else {
        return Ok(Verdict::Failed {
            detail: "这个作业没有设备归属（迁移前的旧数据），请让桌面端重新推一次快照".into(),
        });
    };
    let task: Option<(String, String, Option<String>, String)> = sqlx::query_as(
        "SELECT kind, schedule_json, connection_local_id, timezone FROM tasks \
         WHERE tenant_id = ? AND device_id = ? AND local_id = ? AND executor = 'cloud'",
    )
    .bind(job.tenant_id)
    .bind(device_id)
    .bind(&job.task_local_id)
    .fetch_optional(pool)
    .await?;
    let Some((kind, _schedule, connection, _timezone)) = task else {
        return Ok(Verdict::Failed {
            detail: "任务已不在云端执行列表里".into(),
        });
    };

    let tenant = TenantId(job.tenant_id);
    let (cred_kind, subject) =
        credentials::key_for(&kind, connection.as_deref(), &job.task_local_id);
    let opened = credentials::open(pool, keys, tenant, device_id, &cred_kind, &subject).await?;
    let Some(opened) = opened else {
        return Ok(Verdict::NeedsAuth {
            detail: "凭据未上传或已撤销，请在桌面端重新开启云端执行".into(),
        });
    };

    if kind == "site-checkin" {
        if let Some(verdict) = site_guard(pool, &opened.origin).await? {
            return Ok(verdict);
        }
        let cred = newapi::Cred::parse(&opened.origin, &opened.payload)?;
        return newapi::checkin(
            pool,
            cfg.allow_private_sites,
            tenant,
            &cred,
            &job.business_day,
        )
        .await;
    }

    zepp::run(pool, cfg, tenant, &opened.payload, &job.business_day).await
}
