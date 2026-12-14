use super::*;
use std::collections::HashMap;

/// 给所有「已到点」的云端任务补上今天的作业。任务表里没有的、停用的都不建；
/// 租户被封的也不建 —— 封禁要即时生效，不能等到它解封那天才停。
///
/// 套餐上限与当天已用名额按租户/时区批量预取一次（原来是每个任务各查两三遍，
/// 任务上百时每 30 秒就是几百次小查询）。
pub(super) async fn seed_due_jobs(pool: &SqlitePool) -> Result<()> {
    let plans: HashMap<i64, crate::quota::Limits> =
        sqlx::query_as::<_, (i64, String)>("SELECT id, plan FROM tenants WHERE status = 'active'")
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|(id, plan)| (id, crate::quota::limits(&plan)))
            .collect();
    let rows: Vec<(i64, Option<i64>, String, String, String, String)> = sqlx::query_as(
        "SELECT tenant_id, device_id, local_id, kind, schedule_json, timezone FROM tasks \
         WHERE executor = 'cloud' AND enabled = 1 AND device_id IS NOT NULL",
    )
    .fetch_all(pool)
    .await?;
    let now = Utc::now().timestamp();
    // (tenant, timezone) -> 该业务日已新建的作业数；本函数新建成功后自增
    let mut used: HashMap<(i64, String), i64> = HashMap::new();
    for (tenant_id, device_id, local_id, kind, schedule_json, timezone) in rows {
        let Some(limits) = plans.get(&tenant_id) else {
            continue;
        };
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
        let Some(slot) = due_slot(&schedule, local.hour() * 60 + local.minute()) else {
            continue;
        };
        let day = local.date_naive().to_string();
        // 套餐里每天的云端执行次数有限额，到了就不再新建作业。
        // 日界按这个任务的业务时区算（原来按 UTC，也在每晚 8 点重置配额的坑里）。
        let quota_key = (tenant_id, timezone.clone());
        let used_now = match used.get(&quota_key) {
            Some(n) => *n,
            None => {
                let n = crate::quota::cloud_runs_used(
                    pool,
                    TenantId(tenant_id),
                    &timezone,
                    now,
                )
                .await?;
                used.insert(quota_key.clone(), n);
                n
            }
        };
        if used_now >= limits.cloud_runs {
            continue;
        }
        // 手动触发（slot = -1）占住今天的这一次：它已经跑过或还在队列里，
        // 计划时间点不再叠加。同一个计划时间点也只建一条。
        let slots: Vec<i64> = sqlx::query_scalar(
            "SELECT slot FROM cloud_jobs \
             WHERE tenant_id = ? AND device_id = ? AND task_local_id = ? AND business_day = ?",
        )
        .bind(tenant_id)
        .bind(device_id)
        .bind(&local_id)
        .bind(&day)
        .fetch_all(pool)
        .await?;
        let slot = i64::from(slot);
        if slots.contains(&-1) || slots.contains(&slot) {
            continue;
        }
        let inserted = sqlx::query(
            "INSERT OR IGNORE INTO cloud_jobs \
             (id, tenant_id, device_id, task_local_id, kind, business_day, slot, status, attempts, \
              run_at, trigger, detail, updated_at, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, 'queued', 0, ?, 'schedule', '', ?, ?)",
        )
        .bind(new_id())
        .bind(tenant_id)
        .bind(device_id)
        .bind(&local_id)
        .bind(&kind)
        .bind(&day)
        .bind(slot)
        .bind(now)
        .bind(now)
        .bind(now)
        .execute(pool)
        .await?
        .rows_affected();
        if inserted > 0 {
            if let Some(n) = used.get_mut(&quota_key) {
                *n += 1;
            }
        }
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
    let task: Option<(String, String, Option<String>, bool)> = sqlx::query_as(
        "SELECT kind, schedule_json, connection_local_id, enabled FROM tasks \
         WHERE tenant_id = ? AND device_id = ? AND local_id = ? AND executor = 'cloud'",
    )
    .bind(job.tenant_id)
    .bind(device_id)
    .bind(&job.task_local_id)
    .fetch_optional(pool)
    .await?;
    let Some((kind, _schedule, connection, enabled)) = task else {
        return Ok(Verdict::Failed {
            detail: "任务已不在云端执行列表里".into(),
        });
    };

    if !enabled {
        return Ok(Verdict::Skipped {
            detail: "任务已暂停，本次不执行".into(),
        });
    }
    let tenant = TenantId(job.tenant_id);
    let (cred_kind, subject) =
        credentials::key_for(&kind, connection.as_deref(), &job.task_local_id);
    let opened = credentials::open(pool, keys, tenant, device_id, &cred_kind, &subject).await?;
    let Some(opened) = opened else {
        return Ok(Verdict::NeedsAuth {
            detail: "凭据未上传或已撤销，请在桌面端重新开启云端执行".into(),
        });
    };

    if let Some(site) = crate::daily::Site::from_kind(&kind) {
        if job.kind != kind || opened.origin != site.origin() {
            return Ok(Verdict::Failed {
                detail: "签到站点与任务不匹配".into(),
            });
        }
        if let Some(verdict) = site_guard(pool, site.origin()).await? {
            return Ok(verdict);
        }
        let token = opened.payload["token"].as_str().unwrap_or_default();
        #[cfg(test)]
        if let Some(origin) = &cfg.daily_mock {
            return run_daily(
                pool,
                tenant,
                &crate::daily::Api::mock(site, token, origin),
                &format!("{device_id}:{subject}"),
                &job.business_day,
            )
            .await;
        }
        let (client, _) = http::client_for(site.origin(), false).await?;
        return run_daily(
            pool,
            tenant,
            &crate::daily::Api::new(site, client, token),
            &format!("{device_id}:{subject}"),
            &job.business_day,
        )
        .await;
    }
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

async fn run_daily(
    pool: &SqlitePool,
    tenant: TenantId,
    api: &crate::daily::Api<'_>,
    account: &str,
    day: &str,
) -> Result<Verdict> {
    use crate::{
        daily::{self, State},
        ledger::{self, ClaimKey, Slot},
    };
    if day != daily::today() {
        return Ok(Verdict::Failed {
            detail: "签到日已过，跳过旧作业".into(),
        });
    }
    let status = api.status().await;
    let detail = status.detail().into();
    // 授权按设备与任务隔离。令牌更新不能绕过同一任务的当日登记。
    let key = ClaimKey {
        site: api.site.origin(),
        account,
        item: "daily",
        day,
    };
    match status {
        State::Auth => return Ok(Verdict::NeedsAuth { detail }),
        State::Retry => return Ok(Verdict::Retry { after: 600, detail }),
        State::Unknown | State::Inactive => return Ok(Verdict::Failed { detail }),
        State::Signed => {
            ledger::begin(pool, tenant, &key).await?;
            ledger::settle(pool, tenant, &key).await?;
            return Ok(Verdict::Already { detail });
        }
        State::Ready => {}
    }
    // 账本已经定过的结论要照实回，不能一律报「待核实」：那会让界面把
    // 「今天已签」「上一笔还在飞」都说成结果不明。
    match ledger::begin(pool, tenant, &key).await? {
        Slot::Fresh => {
            if api.submit_once(day).await {
                ledger::settle(pool, tenant, &key).await?;
                return Ok(Verdict::Done {
                    detail: State::Signed.detail().into(),
                    balance: None,
                });
            }
            ledger::mark_uncertain(pool, tenant, &key).await?;
            Ok(Verdict::Uncertain {
                detail: "领取结果待核实，今天不重复提交".into(),
            })
        }
        Slot::Done => Ok(Verdict::Already {
            detail: "今天已经签过".into(),
        }),
        Slot::InFlight => Ok(Verdict::Retry {
            after: 60,
            detail: "上一笔签到还在处理中".into(),
        }),
        Slot::Uncertain => Ok(Verdict::Uncertain {
            detail: "结果待核实，今天不重复提交".into(),
        }),
    }
}
