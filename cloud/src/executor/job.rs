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
    let reclaimed = sqlx::query(
        "UPDATE cloud_jobs SET status = 'queued', updated_at = ? \
         WHERE status = 'running' AND updated_at < ?",
    )
    .bind(now)
    .bind(now - STALE_AFTER_SECS)
    .execute(pool)
    .await?
    .rows_affected();
    if reclaimed > 0 {
        tracing::warn!("回收僵死作业 {reclaimed} 个（心跳超过 {STALE_AFTER_SECS}s 未更新）");
    }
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
    let task: Option<(String, String, Option<String>, bool, String)> = sqlx::query_as(
        // kind, timezone, connection, enabled, zepp_account
        "SELECT kind, timezone, connection_local_id, enabled, zepp_account_id FROM tasks \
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
    let Some((kind, timezone, connection, enabled, zepp_account)) = task else {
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
    let (cred_kind, subject) = credentials::key_for(
        &kind,
        connection.as_deref(),
        &job.task_local_id,
        Some(&zepp_account),
    );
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
        // 账号密码型站点（AgentRouter / 简直了）：凭据里存的可能是长期令牌，
        // 也可能只是加密保存的密码。后者每次执行前登录一次换短期令牌。
        // 换出来的令牌只活在本次调用里，不回写凭据。
        let login = crate::newapi_login::LoginAuth::from_payload(&opened.payload);
        let owned;
        let token = if login.strategy() == Some(crate::newapi_login::Strategy::Password) {
            // 凭据整份已在 `credentials::open` 里解密，`secret` 就是明文密码。
            // 它只在本次调用内使用，不回写、不进日志。
            let client = http::client_for(site.origin(), false).await?.0;
            match crate::newapi_login::refresh_by_password(
                &client,
                site,
                &login.login,
                &login.secret,
            )
            .await
            {
                Ok(fresh) => {
                    owned = format!("{}:{fresh}", login.user_id);
                    owned.as_str()
                }
                Err(e) => {
                    tracing::warn!("账号 {device_id}:{subject} 登录失败: {e:#}");
                    return Ok(Verdict::NeedsAuth {
                        detail: "登录失败，请在桌面端更新这个账号的密码".into(),
                    });
                }
            }
        } else if login.user_id > 0 && !login.bearer().is_empty() {
            // 新格式：令牌与 uid 分开存，拼成上游认的 `uid:令牌`。
            owned = format!("{}:{}", login.user_id, login.bearer());
            owned.as_str()
        } else {
            token
        };
        let account = if site == crate::daily::Site::AgentrouterClaim {
            let Some((uid, _)) = crate::daily::agent::parts(token) else {
                return Ok(Verdict::NeedsAuth {
                    detail: crate::daily::agent::AUTH.into(),
                });
            };
            keys.account_digest(tenant, uid.as_bytes())?
        } else {
            format!("{device_id}:{subject}")
        };
        // 领取类要用站内密码登录。老格式存在 `password`，登录流程存在 `secret`，
        // 两处都认，避免同一种凭据因为写入路径不同而在执行时取不到密码。
        let password = ["password", "secret"]
            .into_iter()
            .filter_map(|key| opened.payload[key].as_str())
            .find(|v| !v.is_empty())
            .unwrap_or_default();
        #[cfg(test)]
        if let Some(origin) = &cfg.daily_mock {
            let api = crate::daily::Api::mock(site, token, origin);
            return run_daily(pool, tenant, &api, &account, password, job)
                .await
                .map(|v| with_account(v, &opened.label));
        }
        if site.is_workbuddy() {
            // WorkBuddy 两版的身份不止一个令牌：计费接口还要 `X-User-Id` 与 `X-Domain`。
            let mut auth = crate::daily::WorkbuddyAuth::from_payload(&opened.payload);
            if auth.uid.is_empty() {
                return Ok(Verdict::NeedsAuth {
                    detail: "这个账号是旧版授权，缺少用户 ID，请在桌面端重新登录".into(),
                });
            }
            // 令牌快到期就先续期。续期失败按「要重新登录」处理：拿过期令牌去撞 401
            // 会把一次本可续期的情况误报成授权失效。
            if auth.needs_refresh(Utc::now().timestamp()) {
                let (client, _) = http::client_for(site.origin(), false).await?;
                match crate::workbuddy_login::refresh(&client, site, &auth).await {
                    Ok(next) => {
                        // 上游轮换了 refreshToken，必须整份存回去，否则下次续期用旧的会失败。
                        if let Err(e) = credentials::rewrite_workbuddy(
                            pool, keys, tenant, device_id, &cred_kind, &subject, &next,
                        )
                        .await
                        {
                            tracing::warn!("账号 {device_id}:{subject} 续期结果存回失败: {e:#}");
                        }
                        auth = next;
                    }
                    Err(e) => {
                        tracing::warn!("账号 {device_id}:{subject} 续期失败: {e:#}");
                        return Ok(Verdict::NeedsAuth {
                            detail: "登录已过期，请在桌面端重新登录 WorkBuddy".into(),
                        });
                    }
                }
            }
            let (client, _) = http::client_for(site.origin(), false).await?;
            // token 拷一份再传：`Api` 要同时持有 `&str` 与 `WorkbuddyAuth`（后者已被移入）。
            let bearer = auth.token.clone();
            let api = crate::daily::Api::with_auth(site, client, &bearer, auth);
            let verdict = run_daily(pool, tenant, &api, &account, password, job).await?;
            return Ok(with_account(verdict, &opened.label));
        }
        if site == crate::daily::Site::Xingchi {
            // 星驰是 sub2api：access_token 是短期 JWT，靠滚动 refresh_token 续命。
            // **没有长期访问令牌**，所以「用户手填一个令牌」这种授权必然过期 ——
            // 这里必须每次执行前续一次，否则第二天开始每天都会 401。
            let mut auth = crate::xingchi_login::XingchiAuth::from_payload(&opened.payload);
            if auth.refreshable() {
                if auth.needs_refresh(Utc::now().timestamp()) {
                    let (client, _) = http::client_for(site.origin(), false).await?;
                    match crate::xingchi_login::renew(&client, site, &auth).await {
                        Ok(next) => {
                            // refresh_token 每次轮换，整份写回，否则下一次续期必然失败。
                            if let Err(e) = credentials::rewrite_xingchi(
                                pool, keys, tenant, device_id, &cred_kind, &subject, &next,
                            )
                            .await
                            {
                                tracing::warn!(
                                    "账号 {device_id}:{subject} 星驰续期结果存回失败: {e:#}"
                                );
                                return Ok(Verdict::NeedsAuth {
                                    detail: "星驰授权续期后无法保存，请在桌面端重新授权".into(),
                                });
                            }
                            auth = next;
                        }
                        Err(e) => {
                            tracing::warn!("账号 {device_id}:{subject} 星驰续期失败: {e:#}");
                            return Ok(Verdict::NeedsAuth {
                                detail: "星驰授权已过期，请在桌面端重新授权".into(),
                            });
                        }
                    }
                }
            } else if crate::daily::valid(opened.payload["token"].as_str().unwrap_or_default()) {
                // 老格式：只有手填的 access_token。它一定会过期，但此刻还能用，
                // 就照常用；等它失效时下面的 401 会给出「重新授权」的提示。
                tracing::info!(
                    "账号 {device_id}:{subject} 的星驰凭据没有续期令牌，过期后需重新授权"
                );
            }
            let token = auth.token.clone();
            let (client, _) = http::client_for(site.origin(), false).await?;
            let api = crate::daily::Api::new(site, client, &token);
            let verdict = run_daily(pool, tenant, &api, &account, password, job).await?;
            return Ok(with_account(verdict, &opened.label));
        }
        let (client, _) = http::client_for(site.origin(), false).await?;
        let api = crate::daily::Api::new(site, client, token);
        let verdict = run_daily(pool, tenant, &api, &account, password, job).await?;
        return Ok(with_account(verdict, &opened.label));
    }
    let verdict = if kind == "site-checkin" {
        if let Some(verdict) = site_guard(pool, &opened.origin).await? {
            return Ok(verdict);
        }
        let cred = newapi::Cred::parse(&opened.origin, &opened.payload)?;
        newapi::checkin(
            pool,
            cfg.allow_private_sites,
            tenant,
            &cred,
            &job.business_day,
        )
        .await?
    } else {
        let schedule: Value =
            sqlx::query_scalar("SELECT schedule_json FROM tasks WHERE tenant_id = ? AND device_id = ? AND local_id = ?")
                .bind(job.tenant_id)
                .bind(device_id)
                .bind(&job.task_local_id)
                .fetch_optional(pool)
                .await?
                .and_then(|raw: String| serde_json::from_str(&raw).ok())
                .unwrap_or(Value::Null);
        let times: Vec<String> = schedule["times"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let input = zepp::RunInput {
            payload: &opened.payload,
            business_day: &job.business_day,
            timezone: &timezone,
            times: &times,
            task_local_id: &job.task_local_id,
            device_id: Some(device_id),
        };
        zepp::run(pool, cfg, tenant, &input).await?
    };
    Ok(with_account(verdict, &opened.label))
}

fn with_account(mut verdict: Verdict, label: &str) -> Verdict {
    let claimed = matches!(&verdict, Verdict::Done { .. });
    match &mut verdict {
        Verdict::Done {
            balance: Some(v), ..
        }
        | Verdict::Already {
            balance: Some(v), ..
        }
        | Verdict::AuditPending { balance: v, .. }
        | Verdict::ReadbackFailed { balance: v, .. } => {
            if v.get("balance").is_some() {
                v["claimed"] = Value::Bool(claimed);
            }
            v["account"] = Value::String(label.to_owned())
        }
        Verdict::SkippedByRule {
            balance: Some(v), ..
        } => v["account"] = Value::String(label.to_owned()),
        _ => {}
    }
    verdict
}

const RECHECK_SECONDS: i64 = 600;

pub(super) fn can_recheck(job: &Job, now: chrono::DateTime<Utc>) -> bool {
    let next = now + chrono::Duration::seconds(RECHECK_SECONDS) + chrono::Duration::hours(8);
    job.trigger == "schedule"
        && job.attempts == 1
        && next.date_naive().to_string() == job.business_day
}

async fn run_agent(
    pool: &SqlitePool,
    tenant: TenantId,
    api: &crate::daily::Api,
    account: &str,
    password: &str,
    job: &Job,
) -> Result<Verdict> {
    use crate::{
        daily::{State, agent},
        ledger::{self, ClaimKey, Slot},
    };
    let day = job.business_day.as_str();
    let key = ClaimKey {
        site: api.site.origin(),
        account,
        item: "daily",
        day,
    };
    let mut balance = crate::readings::BalanceReading::default();
    let auth = || Verdict::NeedsAuth {
        detail: agent::AUTH.into(),
    };
    let (paid, login) = match api.inspect_agent(day, &mut balance).await {
        Ok(info) => info,
        Err(State::Auth) => return Ok(auth()),
        Err(State::Retry) => {
            return Ok(Verdict::Retry {
                after: 600,
                detail: State::Retry.detail().into(),
            });
        }
        Err(_) => {
            return Ok(Verdict::Uncertain {
                detail: agent::PENDING.into(),
            });
        }
    };
    let slot = ledger::begin(pool, tenant, &key).await?;
    let result = if paid.is_some() {
        Ok(false)
    } else if slot == Slot::Fresh {
        // 查询期间用户可能已撤销授权或切回本机。最后一次核对后才允许登录。
        let active:bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tasks t JOIN credentials c ON c.tenant_id=t.tenant_id AND c.device_id=t.device_id AND c.subject=t.local_id WHERE t.tenant_id=? AND t.device_id=? AND t.local_id=? AND t.kind=? AND t.enabled AND t.executor='cloud' AND c.kind=? AND c.account_key=?)")
            .bind(tenant.0).bind(job.device_id).bind(&job.task_local_id).bind(api.site.kind()).bind(api.site.credential()).bind(account).fetch_one(pool).await?;
        if !active {
            ledger::abort(pool, tenant, &key).await?;
            return Ok(auth());
        }
        let result = api.claim_agent(day, &login, password, &mut balance).await;
        if result.is_err() {
            ledger::mark_uncertain(pool, tenant, &key).await?;
        }
        result
    } else {
        Err(State::Unknown)
    };
    let reading = serde_json::json!({"balance":balance,"audit":true});
    Ok(match result {
        Ok(claimed) => {
            ledger::settle(pool, tenant, &key).await?;
            if claimed {
                Verdict::Done {
                    detail: agent::RECEIVED.into(),
                    balance: Some(reading),
                }
            } else {
                Verdict::Already {
                    detail: agent::CONFIRMED.into(),
                    balance: Some(reading),
                }
            }
        }
        Err(State::Auth) => auth(),
        Err(_) if can_recheck(job, Utc::now()) => Verdict::Retry {
            after: RECHECK_SECONDS,
            detail: "领取待核实，10 分钟后只查流水".into(),
        },
        Err(_) => Verdict::AuditPending {
            detail: agent::PENDING.into(),
            balance: reading,
        },
    })
}

async fn run_daily(
    pool: &SqlitePool,
    tenant: TenantId,
    api: &crate::daily::Api,
    account: &str,
    password: &str,
    job: &Job,
) -> Result<Verdict> {
    use crate::{
        daily::{self, State},
        ledger::{self, ClaimKey, Slot},
    };
    let day = job.business_day.as_str();
    if day != daily::today() {
        return Ok(Verdict::Failed {
            detail: "签到日已过，跳过旧作业".into(),
        });
    }
    if api.site == daily::Site::AgentrouterClaim {
        return run_agent(pool, tenant, api, account, password, job).await;
    }
    if api.site == daily::Site::Agentrouter {
        let mut balance = crate::readings::BalanceReading::default();
        return Ok(match api.audit(day, &mut balance).await {
            // 站点流水可能延迟。只重排首次定时查询，手动核验立即给出结论。
            Ok(false) if can_recheck(job, Utc::now()) => Verdict::Retry {
                after: RECHECK_SECONDS,
                detail: "暂未查到今日签到流水，10 分钟后自动复查一次".into(),
            },
            Ok(true) => Verdict::Already {
                detail: daily::agent::CONFIRMED.into(),
                balance: Some(serde_json::json!({"balance":balance})),
            },
            Err(State::Auth) => Verdict::NeedsAuth {
                detail: State::Auth.detail().into(),
            },
            Err(State::Retry) => Verdict::Retry {
                after: 600,
                detail: State::Retry.detail().into(),
            },
            _ if balance.after.is_some() || balance.month_usd.is_some() => Verdict::AuditPending {
                detail: daily::agent::PENDING.into(),
                balance: serde_json::json!({"balance":balance, "audit":true}),
            },
            _ => Verdict::Uncertain {
                detail: daily::agent::PENDING.into(),
            },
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
            // 已签也顺手读一次积分余额：界面「我的账号资产」靠它显示剩余积分，
            // 不能只在刚签完那一次才有数字。
            let mut reading = crate::readings::BalanceReading::default();
            api.capture_credits(&mut reading).await;
            let balance = if reading.credits.is_some() {
                Some(serde_json::json!({"balance": reading}))
            } else {
                None
            };
            return Ok(Verdict::Already { detail, balance });
        }
        State::Ready => {}
    }
    // 账本已经定过的结论要照实回，不能一律报「待核实」：那会让界面把
    // 「今天已签」「上一笔还在飞」都说成结果不明。
    match ledger::begin(pool, tenant, &key).await? {
        Slot::Fresh => {
            if let Some(mut reading) = api.submit_once(day).await {
                ledger::settle(pool, tenant, &key).await?;
                api.capture_credits(&mut reading).await;
                return Ok(Verdict::Done {
                    detail: State::Signed.detail().into(),
                    balance: Some(serde_json::json!({"balance":reading})),
                });
            }
            ledger::mark_uncertain(pool, tenant, &key).await?;
            Ok(Verdict::Uncertain {
                detail: "领取结果待核实，今天不重复提交".into(),
            })
        }
        Slot::Done => {
            let mut reading = crate::readings::BalanceReading::default();
            api.capture_credits(&mut reading).await;
            let balance = if reading.credits.is_some() {
                Some(serde_json::json!({"balance": reading}))
            } else {
                None
            };
            Ok(Verdict::Already {
                balance,
                detail: "今天已经签过".into(),
            })
        }
        Slot::InFlight => Ok(Verdict::Retry {
            after: 60,
            detail: "上一笔签到还在处理中".into(),
        }),
        Slot::Uncertain => Ok(Verdict::Uncertain {
            detail: "结果待核实，今天不重复提交".into(),
        }),
    }
}
