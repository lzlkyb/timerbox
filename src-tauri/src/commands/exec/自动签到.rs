use super::*;
use crate::commands::TaskCreatePlan;
use crate::daily::{self, Api, Site, State};
use serde_json::{Value, json};

fn entry(id: &str) -> Result<keyring::Entry, String> {
    if !cfg!(any(windows, target_os = "macos")) {
        return Err("当前平台缺少系统凭据存储".into());
    }
    keyring::Entry::new("TimerBox.Daily", id).map_err(|_| "无法打开系统凭据存储".into())
}
fn load_token(id: &str) -> Result<String, String> {
    entry(id)?
        .get_password()
        .map_err(|_| State::Auth.detail().into())
}
pub(crate) fn forget_daily(id: &str) -> Result<(), String> {
    match entry(id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        _ => Err("系统凭据删除失败，请在系统凭据管理器中移除 TimerBox.Daily".into()),
    }
}
pub(crate) fn daily_payload(
    site: Site,
    task: &TaskConfig,
    server: &str,
) -> Result<(String, String, Value), String> {
    if !server.starts_with("https://") {
        return Err("授权仅可上传到 HTTPS 云端".into());
    }
    let saved = load_token(&task.id)?;
    let payload = if site == Site::AgentrouterClaim {
        let (token, password) = saved.split_once('\n').ok_or(daily::agent::AUTH)?;
        json!({"token":token,"password":password})
    } else {
        json!({"token":saved})
    };
    Ok((task.name.clone(), site.origin().into(), payload))
}
fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| "网络初始化失败".into())
}

/// 直连失败时改走系统代理的备用客户端（见 `crate::net`）。没有系统代理就不设。
fn proxy_client() -> Option<reqwest::Client> {
    let addr = crate::net::system_proxy()?;
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .proxy(reqwest::Proxy::all(&addr).ok()?)
        .build()
        .ok()
}

/// 令牌后台签到的客户端：默认直连（或环境变量代理），连接失败时用系统代理再试一次。
fn api<'a>(site: Site, token: &'a str) -> Result<Api<'a>, String> {
    let mut api = Api::new(site, client()?, token);
    if let Some(fallback) = proxy_client() {
        api = api.with_fallback(fallback);
    }
    Ok(api)
}

// 保留旧提醒的计划和暂停状态。只有用户主动绑定后才升级。
//
// `new_id` 由调用方预先生成：绑定要分「锁内校验 → 锁外写凭据 → 锁内提交」三段，
// 提交时会再跑一遍本函数，两次必须落在同一个 id 上，否则凭据会挂在新建任务之外的 id 上。
fn display_name(site: Site, alias: &str) -> Result<String, String> {
    let alias = alias.trim();
    if alias.is_empty() || alias.chars().count() > 24 || alias.chars().any(char::is_control) {
        return Err("请填写 1 至 24 字的账号昵称".into());
    }
    Ok(format!("{} · {}", site.label(), alias))
}

fn prepare(
    site: Site,
    cfg: &mut AppConfig,
    alias: &str,
    target: Option<&str>,
    new_id: &str,
    plan: Option<&TaskCreatePlan>,
) -> Result<String, String> {
    let spec = TaskSpec::DailyCheckin { site };
    if let Some(id) = target {
        let task = cfg
            .tasks
            .iter()
            .find(|t| t.id == id)
            .ok_or("找不到原任务")?;
        if task.cloud {
            return Err("请先切回本机更新授权，再切回云端".into());
        }
        let same_spec = task.spec == spec;
        let from_reminder =
            matches!(&task.spec, TaskSpec::ManualCheckin { site: old, .. } if old == site.id());
        if !same_spec && !from_reminder {
            return Err("任务与站点不匹配".into());
        }
        // 昵称可以顺便改：前端更新授权时会带上原昵称，留空表示沿用。
        let name = match alias.trim() {
            "" => None,
            alias => Some(display_name(site, alias)?),
        };
        if let Some(name) = &name
            && cfg
                .tasks
                .iter()
                .any(|t| t.id != id && t.spec == spec && t.name == *name)
        {
            return Err("该昵称已有任务，请换个昵称或选择更新授权".into());
        }
        let task = cfg
            .tasks
            .iter_mut()
            .find(|t| t.id == id)
            .expect("上一段已确认存在");
        if let Some(name) = name {
            task.name = name;
        }
        task.spec = spec;
        return Ok(task.id.clone());
    }
    let id = new_id.to_string();
    let mut task = TaskConfig {
        id: id.clone(),
        name: display_name(site, alias)?,
        enabled: true,
        cloud: false,
        schedule: config::Schedule {
            jitter_mins: 0,
            ..config::Schedule::default_checkin()
        },
        spec,
    };
    if let Some(plan) = plan {
        plan.apply(&mut task);
    }
    if cfg
        .tasks
        .iter()
        .any(|t| t.spec == task.spec && t.name == task.name)
    {
        return Err("该名称已有任务，请换个名称或选择更新授权".into());
    }
    cfg.tasks.push(task);
    Ok(id)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn bind_daily(
    app: AppHandle,
    site: Site,
    alias: String,
    target: Option<String>,
    token: String,
    account_id: Option<String>,
    password: Option<String>,
    plan: Option<TaskCreatePlan>,
) -> Result<String, String> {
    if let Some(plan) = &plan {
        if target.is_some() {
            return Err("更新授权时不能替换原计划".into());
        }
        plan.validate()?;
    }
    let raw = token.trim();
    let packed;
    let token = if site.is_agent() {
        packed = format!("{}:{raw}", account_id.as_deref().unwrap_or_default().trim());
        if daily::agent::parts(&packed).is_none() {
            return Err("请填写站点数字用户 ID 和个人访问令牌，不能使用模型密钥".into());
        }
        packed.as_str()
    } else {
        raw
    };
    let status = api(site, token)?.status().await;
    if !matches!(status, State::Ready | State::Signed) {
        return Err(status.detail().into());
    }
    // 只读任务永远不接收密码。两段都禁止换行，放在同一个凭据项里一起更新和撤销。
    let token = if site == Site::AgentrouterClaim {
        let password = password
            .filter(|v| daily::agent::valid_password(v))
            .ok_or("请填写站内登录密码")?;
        format!("{token}\n{password}")
    } else {
        token.to_owned()
    };
    tauri::async_runtime::spawn_blocking(move || {
        bind_daily_core(&app, site, &alias, target.as_deref(), &token, plan.as_ref())
    })
    .await
    .map_err(|_| "绑定失败")?
}

/// 凭据已写、配置没提交成功时把凭据退回去：新建任务就把这条删掉，更新授权就写回原来那份。
fn restore_token(id: &str, previous: Option<&str>) {
    match previous {
        Some(old) => {
            if let Ok(e) = entry(id) {
                let _ = e.set_password(old);
            }
        }
        None => {
            let _ = forget_daily(id);
        }
    }
}

/// 绑定授权主体。
///
/// **系统凭据的读写不能占着配置锁。** macOS 上钥匙串一旦弹授权框（换了签名、钥匙串
/// 处于锁定状态），`set_password` / `get_password` 会一直等用户点按；而配置锁正被
/// 这里占着时，`get_status` 会排在同一把锁上 —— 30 秒一次的轮询和 `run-complete`
/// 后的立即刷新都进不去，界面就成了「点什么都点不动」。所以分三段：
///
/// 1. 锁内只做内存校验，拿到任务 id 和同站点其余任务的 id；
/// 2. 锁外读写凭据（可能弹窗、可能阻塞，但不持锁）；
/// 3. 回到锁内重新校验一遍再提交。
///
/// 三段之间只隔着一次 keyring 调用，`run_lock` 全程持有，别的绑定进不来；配置若
/// 被其他命令改过，第 3 段的 `prepare` / `sanitize` 会给出与第 1 段不同的结果，
/// 这时回滚凭据并报错，而不是把旧快照盖回去。
fn bind_daily_core(
    app: &AppHandle,
    site: Site,
    alias: &str,
    target: Option<&str>,
    token: &str,
    plan: Option<&TaskCreatePlan>,
) -> Result<String, String> {
    let state = app.state::<AppState>();
    let _guard = state.run_lock.lock().unwrap_or_else(|e| e.into_inner());
    let new_id = format!("{}-{}", site.id(), uuid::Uuid::new_v4());

    // 第一段：锁内校验，只取后面要用的 id
    let (id, others) = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut probe = cfg.clone();
        let id = prepare(site, &mut probe, alias, target, &new_id, plan)?;
        let others: Vec<String> = cfg
            .tasks
            .iter()
            .filter(|t| t.id != id && t.spec == (TaskSpec::DailyCheckin { site }))
            .map(|t| t.id.clone())
            .collect();
        (id, others)
    };

    // 第二段：锁外读写凭据
    // 防止误把同一份授权分配给两个定时任务。
    let uid = |value: &str| {
        daily::agent::parts(value.lines().next().unwrap_or_default()).map(|p| p.0.to_owned())
    };
    for other in &others {
        if load_token(other)
            .is_ok_and(|saved| saved == token || (site.is_agent() && uid(&saved) == uid(token)))
        {
            return Err("这个账号的授权已绑定，请选择对应任务更新".into());
        }
    }
    let previous = load_token(&id).ok();
    if site.is_agent()
        && previous
            .as_deref()
            .is_some_and(|old| uid(old) != uid(token))
    {
        return Err("用户 ID 与原任务不同，请添加新账号".into());
    }
    if entry(&id)?.set_password(token).is_err() {
        return Err("无法保存到系统凭据管理器".into());
    }

    // 第三段：锁内重新校验并提交
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut next = cfg.clone();
    let committed = match prepare(site, &mut next, alias, target, &new_id, plan) {
        Ok(v) => v,
        Err(e) => {
            drop(cfg);
            restore_token(&id, previous.as_deref());
            return Err(e);
        }
    };
    if committed != id {
        drop(cfg);
        restore_token(&id, previous.as_deref());
        return Err("配置刚刚被修改，请重试".into());
    }
    if let Err(e) = config::sanitize(&mut next) {
        drop(cfg);
        restore_token(&id, previous.as_deref());
        return Err(e.to_string());
    }
    next.daily_bindings
        .insert(id.clone(), uuid::Uuid::new_v4().to_string());
    if let Err(e) = config::save(&state.data_dir, &next) {
        drop(cfg);
        restore_token(&id, previous.as_deref());
        return Err(e.to_string());
    }
    *cfg = next;
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    drop(cfg);
    refresh_tray_title(app);
    Ok(id)
}

pub(crate) fn daily_result(
    site: Site,
    account: &str,
    day: String,
    outcome: CheckinOutcome,
    elapsed_ms: u64,
    adapter: &str,
) -> CheckinResult {
    CheckinResult {
        site: site.label().into(),
        template_id: site.kind().into(),
        template_version: 1,
        adapter_version: adapter.into(),
        login_method: if site == Site::AgentrouterClaim {
            "站内登录"
        } else {
            "访问令牌"
        }
        .into(),
        account: account.into(),
        business_day: day,
        outcome,
        elapsed_ms,
        balance: Default::default(),
        retry_after: None,
    }
}

pub(super) fn run(site: Site, state: &AppState, task: &TaskConfig, trigger: &str) -> RunOutcome {
    let start = Instant::now();
    let day = daily::today();
    let mut balance = crate::readings::BalanceReading::default();
    let outcome = match load_token(&task.id) {
        Err(reason) => CheckinOutcome::NeedsAuth { reason },
        Ok(saved) => {
            let (token, password) = saved.split_once('\n').unwrap_or((&saved, ""));
            match api(site, token) {
                Ok(api) => tauri::async_runtime::block_on(execute_daily(
                    &api,
                    password,
                    &state.data_dir,
                    &task.id,
                    &day,
                    &mut balance,
                )),
                Err(detail) => CheckinOutcome::Retryable { detail },
            }
        }
    };
    let mut result = daily_result(
        site,
        &task.name,
        day,
        outcome,
        start.elapsed().as_millis() as u64,
        "daily-v1",
    );
    result.balance = balance;
    to_outcome(task, trigger, result, None)
}

async fn execute_daily(
    api: &Api<'_>,
    password: &str,
    dir: &std::path::Path,
    id: &str,
    day: &str,
    balance: &mut crate::readings::BalanceReading,
) -> CheckinOutcome {
    if api.site == Site::Agentrouter {
        return match api.audit(day, balance).await {
            Ok(true) => CheckinOutcome::AlreadyCheckedIn {
                evidence: daily::agent::CONFIRMED.into(),
            },
            Err(State::Auth) => CheckinOutcome::NeedsAuth {
                reason: State::Auth.detail().into(),
            },
            Err(State::Retry) => CheckinOutcome::Retryable {
                detail: State::Retry.detail().into(),
            },
            _ => CheckinOutcome::NeedsVerification {
                detail: daily::agent::PENDING.into(),
            },
        };
    }
    let mut login = String::new();
    let status = if api.site == Site::AgentrouterClaim {
        match api.inspect_agent(day, balance).await {
            Ok((Some(_), _)) => {
                return CheckinOutcome::AlreadyCheckedIn {
                    evidence: daily::agent::CONFIRMED.into(),
                };
            }
            Ok((None, name)) => {
                login = name;
                State::Ready
            }
            Err(State::Auth) => {
                return CheckinOutcome::NeedsAuth {
                    reason: daily::agent::AUTH.into(),
                };
            }
            Err(other) => other,
        }
    } else {
        api.status().await
    };
    let detail = status.detail().into();
    match status {
        State::Auth => return CheckinOutcome::NeedsAuth { reason: detail },
        State::Signed => return CheckinOutcome::AlreadyCheckedIn { evidence: detail },
        State::Retry => return CheckinOutcome::Retryable { detail },
        State::Inactive => return CheckinOutcome::Skipped { reason: detail },
        State::Unknown => return CheckinOutcome::SiteRejected { detail },
        State::Ready => {}
    }
    // 执行锁串行化，先持久化日期，进程在提交后退出也只能回查。
    let marker = daily_marker(dir, id);
    match std::fs::read_to_string(&marker) {
        Ok(last) if last.as_str() >= day => return uncertain(),
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return uncertain(),
        _ => {}
    }
    if crate::atomic::write(&marker, day.as_bytes()).is_err() {
        return CheckinOutcome::SiteRejected {
            detail: "无法写入签到登记，未提交".into(),
        };
    }
    if api.site == Site::AgentrouterClaim {
        return match api.claim_agent(day, &login, password, balance).await {
            Ok(true) => CheckinOutcome::CheckedIn {
                receipt: daily::agent::RECEIVED.into(),
            },
            Ok(false) => CheckinOutcome::AlreadyCheckedIn {
                evidence: daily::agent::CONFIRMED.into(),
            },
            Err(State::Auth) => {
                *balance = Default::default();
                CheckinOutcome::NeedsAuth {
                    reason: daily::agent::AUTH.into(),
                }
            }
            Err(_) => uncertain(),
        };
    }
    if let Some(reading) = api.submit_once(day).await {
        *balance = reading;
        CheckinOutcome::CheckedIn {
            receipt: State::Signed.detail().into(),
        }
    } else {
        uncertain()
    }
}
pub(crate) fn daily_marker(dir: &std::path::Path, id: &str) -> std::path::PathBuf {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(id.as_bytes());
    dir.join(format!(
        "签到记录-{}.txt",
        base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, digest)
    ))
}
fn uncertain() -> CheckinOutcome {
    CheckinOutcome::NeedsVerification {
        detail: "领取结果待核实，今天不重复提交".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn prepare_t(
        site: Site,
        cfg: &mut AppConfig,
        alias: &str,
        target: Option<&str>,
    ) -> Result<String, String> {
        let new_id = format!("{}-{}", site.id(), uuid::Uuid::new_v4());
        prepare(site, cfg, alias, target, &new_id, None)
    }

    #[test]
    fn schedule_and_upgrade() {
        let mut cfg = AppConfig::default();
        for site in [Site::Workbuddy, Site::Xingchi] {
            let id = prepare_t(site, &mut cfg, "主号", None).unwrap();
            assert!(prepare_t(site, &mut cfg, "主号", None).is_err());
            let second = prepare_t(site, &mut cfg, "备用", None).unwrap();
            assert_ne!(id, second);
            let t = cfg.tasks.iter().find(|t| t.id == id).unwrap();
            assert_eq!(t.schedule.times, ["09:00"]);
            assert!(crate::app_state::is_schedulable(&cfg, t));
            assert!(cfg.cloud_blocker(t).is_none());
            let t = cfg.tasks.iter_mut().find(|t| t.id == id).unwrap();
            t.spec = TaskSpec::ManualCheckin {
                site: site.id().into(),
                confirmed_day: None,
            };
            t.enabled = false;
            assert_eq!(prepare_t(site, &mut cfg, "主号", Some(&id)).unwrap(), id);
            let t = cfg.tasks.iter_mut().find(|t| t.id == id).unwrap();
            assert!(!t.enabled);
            assert_eq!(t.spec, TaskSpec::DailyCheckin { site });
            t.cloud = true;
            assert!(prepare_t(site, &mut cfg, "", Some(&id)).is_err());
            assert_eq!(
                prepare_t(site, &mut cfg, "", Some(&second)).unwrap(),
                second
            );
        }
    }

    #[tokio::test]
    async fn agentrouter_claim_only_once_after_switching() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", socket.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let mut writes = 0;
            for _ in 0..9 {
                let (mut stream, _) = socket.accept().unwrap();
                let mut buf = [0; 4096];
                let n = stream.read(&mut buf).unwrap();
                let request = String::from_utf8_lossy(&buf[..n]);
                let data = if request.starts_with("GET /api/user/self ") {
                    json!({"id":42,"username":"owner"})
                } else if request.starts_with("GET /api/log/self?") {
                    json!({"items":[],"total":0})
                } else {
                    assert!(request.starts_with("POST /api/user/login "));
                    writes += 1;
                    json!({"id":42,"checked_in":true})
                };
                let body = json!({"success":true,"data":data}).to_string();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
            writes
        });
        let day = daily::today();
        std::fs::write(daily_marker(&dir, "back"), &day).unwrap();
        let api = Api::mock(Site::AgentrouterClaim, "42:mock", &origin);
        for id in ["back", "fresh", "fresh"] {
            let result = execute_daily(
                &api,
                "mock-password",
                &dir,
                id,
                &day,
                &mut Default::default(),
            )
            .await;
            assert!(matches!(result, CheckinOutcome::NeedsVerification { .. }));
        }
        assert_eq!(server.join().unwrap(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn local_accounts_recheck_after_restart() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        for site in [Site::Workbuddy, Site::Xingchi] {
            let socket = TcpListener::bind("127.0.0.1:0").unwrap();
            let origin = format!("http://{}", socket.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                let mut writes = Vec::new();
                for _ in 0..8 {
                    let (mut stream, _) = socket.accept().unwrap();
                    let mut buf = [0; 4096];
                    let size = stream.read(&mut buf).unwrap();
                    let req = String::from_utf8_lossy(&buf[..size]);
                    let claim = req.starts_with("POST /api/v1/user/checkin ")
                        || req.starts_with("POST /v2/billing/meter/daily-checkin ");
                    let first = req.contains("Bearer first");
                    if claim {
                        writes.push(first);
                    }
                    let signed = first && writes.contains(&true);
                    let data = match site {
                        Site::Workbuddy => json!({"active":true,"today_checked_in":signed}),
                        Site::Agentrouter | Site::AgentrouterClaim => unreachable!(),
                        Site::Xingchi => json!({"enabled":true,"claimed_today":signed}),
                    };
                    let data = if claim {
                        json!({"credit":10,"amount":300})
                    } else {
                        data
                    };
                    let body = json!({"code":0,"data":data}).to_string();
                    write!(
                        stream,
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                    .unwrap();
                }
                writes
            });
            for (token, expected) in [
                ("first", "签到成功"),
                ("second", "结果待核实"),
                ("first", "已签到"),
                ("second", "结果待核实"),
            ] {
                let api = Api::mock(site, token, &origin);
                let id = format!("{}-{token}", site.id());
                let mut balance = Default::default();
                let outcome =
                    execute_daily(&api, "", &dir, &id, &daily::today(), &mut balance).await;
                assert_eq!(balance.reward.is_some(), expected == "签到成功");
                assert_eq!(outcome.label(), expected);
            }
            assert_eq!(server.join().unwrap(), [true, false]);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
