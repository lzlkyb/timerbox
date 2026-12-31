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
    // 已下线站点（简直了）的后台签到：任务行本该在快照里被丢掉，这里再兜一层，
    // 防止快照到达前的在途作业或直接写入的任务行拿刷步凭据去跑。
    if crate::device::is_retired_kind(&kind) {
        tracing::warn!("作业 {} 的任务类型 {kind} 已下线", job.id);
        return Ok(Verdict::Failed {
            detail: "任务类型已下线，请在桌面端更新或删除这个任务".into(),
        });
    }

    if job.business_day != today_in(&timezone) {
        if let Err(e) = crate::usage::release_now(pool, TenantId(job.tenant_id), &job.id).await {
            tracing::warn!("释放过期作业 {} 的额度预留失败: {e:#}", job.id);
        }
        return Ok(Verdict::Skipped {
            detail: "执行日已过，跳过旧作业".into(),
        });
    }
    if !enabled {
        if let Err(e) = crate::usage::release_now(pool, TenantId(job.tenant_id), &job.id).await {
            tracing::warn!("释放已暂停作业 {} 的额度预留失败: {e:#}", job.id);
        }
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
        // 账号密码型站点（AgentRouter）：凭据里存的可能是长期令牌，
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
        // 只认执行前随任务快照读取的随机编号，不能在回执落库时重新查询当前绑定。
        let binding = connection
            .as_deref()
            .and_then(|s| uuid::Uuid::parse_str(s).ok());
        #[cfg(test)]
        if let Some(origin) = &cfg.daily_mock {
            let api = crate::daily::Api::mock(site, token, origin);
            return run_daily(pool, tenant, &api, &account, password, job)
                .await
                .map(|v| with_account(v, &opened.label, binding));
        }
        if site.is_workbuddy()
            || site == crate::daily::Site::Xingchi
            || site == crate::daily::Site::Minimax
        {
            let refresh_origin = if site.is_workbuddy() {
                crate::workbuddy_login::login_origin(site)
                    .unwrap_or(site.origin())
                    .to_string()
            } else if site == crate::daily::Site::Minimax {
                // OAuth 续期在账号域，签到接口与凭据 origin 在 API 域，两者不同。
                crate::minimax_login::ACCOUNT_ORIGIN.to_string()
            } else {
                site.origin().to_string()
            };
            let ctx = site_auth::SiteCtx {
                pool,
                keys,
                tenant,
                device_id,
                cred_kind: &cred_kind,
                subject: &subject,
                account: &account,
                password,
                job,
                payload: &opened.payload,
                site,
                origin: site.origin().to_string(),
                refresh_origin,
                allow_private: cfg.allow_private_sites,
            };
            let verdict = if site.is_workbuddy() {
                site_auth::run_workbuddy(&ctx).await?
            } else if site == crate::daily::Site::Minimax {
                site_auth::run_minimax(&ctx).await?
            } else {
                site_auth::run_xingchi(&ctx).await?
            };
            return Ok(with_account(verdict, &opened.label, binding));
        }
        let (client, _) = http::client_for(site.origin(), false).await?;
        let api = crate::daily::Api::new(site, client, token);
        let verdict = run_daily(pool, tenant, &api, &account, password, job).await?;
        return Ok(with_account(verdict, &opened.label, binding));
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
    } else if kind != "zepp-step" {
        // 兜底：`from_kind` 不认、也不是站点签到或刷步的 kind（比如已下线站点
        // 残留在队列里的任务，或更新过的桌面端送来的新类型）。绝不能落入下面的
        // 刷步分支——那会拿刷步凭据去跑一个完全无关的站点任务。
        tracing::warn!("作业 {} 的任务类型 {kind} 已下线或不受支持", job.id);
        Verdict::Failed {
            detail: "任务类型已下线或不受支持，请在桌面端更新或删除这个任务".into(),
        }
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
            cred_subject: &subject,
            device_id: Some(device_id),
        };
        zepp::run(pool, keys, cfg, tenant, &input).await?
    };
    Ok(with_account(verdict, &opened.label, None))
}

fn with_account(mut verdict: Verdict, label: &str, binding: Option<uuid::Uuid>) -> Verdict {
    let claimed = matches!(&verdict, Verdict::Done { .. });
    if binding.is_some()
        && let Verdict::Done { balance, .. } | Verdict::Already { balance, .. } = &mut verdict
    {
        // 已签但没有余额的站点也要能展示确认状态。
        balance.get_or_insert_with(|| serde_json::json!({}));
    }
    match &mut verdict {
        Verdict::Done {
            balance: Some(v), ..
        }
        | Verdict::Already {
            balance: Some(v), ..
        }
        | Verdict::AuditPending { balance: v, .. }
        | Verdict::ReadbackFailed { balance: v, .. } => {
            if let Some(id) = binding {
                v["binding_id"] = Value::String(id.to_string());
            }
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

fn daily_readings(
    api: &crate::daily::Api,
    reading: Option<crate::readings::BalanceReading>,
) -> Option<Value> {
    let mut result = serde_json::Map::new();
    if let Some(reading) = reading {
        result.insert("balance".into(), serde_json::json!(reading));
    }
    // 已签到但读不到积分时，账号页仍需要把结论归到实际使用的授权。
    if let Some(key) = api.receipt_account_key() {
        result.insert("receipt_account_key".into(), Value::String(key));
    }
    (!result.is_empty()).then_some(Value::Object(result))
}

pub(super) async fn run_daily(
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
            // 魔搭：状态是从账单判出来的，已签到也要把当日魔粒带回去展示。
            // 这里只读，不会重复提交。其余站点维持原口径。
            let mut reading = api.signed_reward(day).await.unwrap_or_default();
            // 已签也顺手读一次积分余额：界面「我的账号资产」靠它显示剩余积分，
            // 不能只在刚签完那一次才有数字。
            api.capture_credits(&mut reading).await;
            let balance = daily_readings(
                api,
                (reading.reward.is_some() || reading.credits.is_some()).then_some(reading),
            );
            return Ok(Verdict::Already { detail, balance });
        }
        State::Ready => {}
    }
    // 账本已经定过的结论要照实回，不能一律报「待核实」：那会让界面把
    // 「今天已签」「上一笔还在飞」都说成结果不明。
    match ledger::begin(pool, tenant, &key).await? {
        Slot::Fresh => {
            match api.submit_once(day).await {
                daily::SubmitOutcome::Done(mut reading) => {
                    ledger::settle(pool, tenant, &key).await?;
                    api.capture_credits(&mut reading).await;
                    Ok(Verdict::Done {
                        detail: State::Signed.detail().into(),
                        balance: daily_readings(api, Some(*reading)),
                    })
                }
                // 领取明确没生效：撤销登记，让下次触发（10 分钟后）可以重试。
                daily::SubmitOutcome::NotClaimed { detail } => {
                    ledger::abort(pool, tenant, &key).await?;
                    tracing::warn!("签到领取未生效: {detail}");
                    Ok(Verdict::Retry { after: 600, detail })
                }
                daily::SubmitOutcome::Auth { detail } => {
                    ledger::abort(pool, tenant, &key).await?;
                    tracing::warn!("签到领取授权失效: {detail}");
                    Ok(Verdict::NeedsAuth { detail })
                }
                daily::SubmitOutcome::Uncertain { detail } => {
                    ledger::mark_uncertain(pool, tenant, &key).await?;
                    tracing::warn!("签到领取结果待核实: {detail}");
                    Ok(Verdict::Uncertain { detail })
                }
            }
        }
        Slot::Done => {
            let mut reading = crate::readings::BalanceReading::default();
            api.capture_credits(&mut reading).await;
            let balance = daily_readings(api, reading.credits.is_some().then_some(reading));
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
