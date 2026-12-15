use super::*;

/// 跑到一半进程挂了（心跳停了）：超过这么久没动静的 running 作业放回队列。
pub(super) const STALE_AFTER_SECS: i64 = 600;

/// 执行期间刷新 `updated_at` 的心跳间隔。必须远小于 [`STALE_AFTER_SECS`]：
/// 否则正常的长作业会被当成僵死作业回收，和新的认领并发重跑同一份作业。
pub(super) const HEARTBEAT_SECS: i64 = 60;

const _: () = assert!(
    HEARTBEAT_SECS * 2 < STALE_AFTER_SECS,
    "心跳间隔太大，长作业会被误回收"
);

/// 跑到一半进程挂了：超过 [`STALE_AFTER_SECS`] 没心跳的 running 作业放回队列。
pub(super) async fn reclaim_stale(pool: &SqlitePool) -> Result<()> {
    let now = Utc::now().timestamp();
    sqlx::query(
        "UPDATE cloud_jobs SET status = 'queued', updated_at = ? \
         WHERE status = 'running' AND updated_at < ?",
    )
    .bind(now)
    .bind(now - STALE_AFTER_SECS)
    .execute(pool)
    .await?;
    Ok(())
}

/// 执行期间给作业续心跳：只要还在跑，`updated_at` 就保持新鲜，
/// `reclaim_stale` 不会把作业放回队列；进程真挂了心跳停，超时后照样回收。
/// 只在 `status = 'running'` 时写，作业落库后不会再把它改脏。
async fn heartbeat(pool: SqlitePool, job_id: String, attempt: i64, every: Duration) {
    let mut tick = tokio::time::interval(every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // 第一次 tick 立刻返回：认领时刚写过 updated_at，跳过
    tick.tick().await;
    loop {
        tick.tick().await;
        let res =
            sqlx::query("UPDATE cloud_jobs SET updated_at = ? WHERE id = ? AND status = 'running' AND attempts = ?")
                .bind(Utc::now().timestamp())
                .bind(&job_id).bind(attempt)
                .execute(&pool)
                .await;
        if let Err(e) = res {
            tracing::warn!("作业 {job_id} 心跳写入失败: {e:#}");
        }
    }
}

pub(super) async fn execute(pool: &SqlitePool, keys: &Keyring, cfg: &Config, job: Job) {
    execute_with_heartbeat(
        pool,
        keys,
        cfg,
        job,
        Duration::from_secs(HEARTBEAT_SECS as u64),
    )
    .await;
}

/// 带心跳的执行。`every` 单独传是为了测试能用毫秒级间隔验证心跳；
/// 生产入口 [`execute`] 固定用 [`HEARTBEAT_SECS`]。
pub(super) async fn execute_with_heartbeat(
    pool: &SqlitePool,
    keys: &Keyring,
    cfg: &Config,
    mut job: Job,
    every: Duration,
) {
    let started = Instant::now();
    job.attempts += 1;
    // 心跳任务随 `_beat` 的生命周期走：正常返回、run_task panic、外层被取消，
    // drop 都会把它 abort 掉。不能只靠返回前手动 abort —— panic 会绕过它，
    // 留下一个永远续心跳的孤儿，作业就再也不会被僵死回收。
    struct AbortOnDrop(tokio::task::JoinHandle<()>);
    impl Drop for AbortOnDrop {
        fn drop(&mut self) {
            self.0.abort();
        }
    }
    let _beat = AbortOnDrop(tokio::spawn(heartbeat(
        pool.clone(),
        job.id.clone(),
        job.attempts,
        every,
    )));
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
        "SELECT kind, timezone, connection_local_id, enabled FROM tasks \
         WHERE tenant_id = ? AND device_id = ? AND local_id = ? AND executor = 'cloud'
           AND EXISTS (SELECT 1 FROM tenants WHERE id = tasks.tenant_id AND status = 'active')
           AND EXISTS (SELECT 1 FROM cloud_jobs WHERE id = ? AND attempts = ? AND status = 'running'
                       AND schedule_version = tasks.schedule_version)",
    )
    .bind(job.tenant_id)
    .bind(device_id)
    .bind(&job.task_local_id)
    .bind(&job.id)
    .bind(job.attempts)
    .fetch_optional(pool)
    .await?;
    let Some((kind, timezone, connection, enabled)) = task else {
        return Ok(Verdict::Failed {
            detail: "任务已不在云端执行列表里".into(),
        });
    };

    if job.business_day != today_in(&timezone) {
        return Ok(Verdict::Skipped {
            detail: "执行日已过，跳过旧作业".into(),
        });
    }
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
