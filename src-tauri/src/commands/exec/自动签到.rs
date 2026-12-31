use super::*;
use crate::commands::TaskCreatePlan;
use crate::daily::{self, Api, Site, State};
use serde_json::{Value, json};

/// 读某个任务的签到凭据（加密文件，旧系统凭据库自动迁移，见 [`crate::daily_store`]）。
pub(crate) fn load_token(data_dir: &std::path::Path, id: &str) -> Result<String, String> {
    crate::daily_store::load(data_dir, id)
}
/// 把整份签到凭据写回本机加密存储。
///
/// 上游刷新时会轮换 refresh 令牌，旧的当场失效；不写回的话下一次续期必然失败，
/// 用户会莫名其妙被要求重新登录。
fn save_token(data_dir: &std::path::Path, id: &str, value: &str) -> Result<(), String> {
    crate::daily_store::save(data_dir, id, value)
}

/// 供「任务从云端切回本机」时写回凭据用（见 `cloud::creds::disable`）。
///
/// 单独开一个入口而不是把 `save_token` 直接暴露：写凭据是敏感动作，
/// 想让它被谁调用一眼可见。
pub(crate) fn store_daily_token(
    data_dir: &std::path::Path,
    id: &str,
    value: &str,
) -> Result<(), String> {
    save_token(data_dir, id, value)
}

/// 校验一份「从云端取回来」的后台签到凭据能不能用。
///
/// 只做形状检查，不联网：切回本机这个动作不该因为站点暂时打不开就失败。
/// 形状不对时必须拦住 —— 坏数据一旦写进本机凭据，原始内容就找不回来了。
///
/// 口径与云端 `credentials::validate` 的签到分支保持一致（那边是权威实现，
/// 这边是本地兜底，因为桌面端没有把云端 crate 作为依赖）。
pub(crate) fn daily_payload_check(site: Site, payload: &Value) -> Result<(), String> {
    let Some(obj) = payload.as_object().filter(|o| !o.is_empty()) else {
        return Err("云端凭据为空".into());
    };
    let text = |key: &str| obj.get(key).and_then(Value::as_str).map(str::trim);
    let ok = match site {
        Site::Minimax => {
            // MiniMax 双令牌：必须带 refresh_token（access 可暂时为空），与云端
            // `credentials::validate` 的 Minimax 分支口径一致。
            let refresh = text("refresh_token").is_some_and(daily::valid);
            let access = text("token").filter(|t| !t.is_empty());
            refresh && access.is_none_or(daily::valid)
        }
        Site::Xingchi => {
            // 双令牌：access 可以暂时为空（绑定时只贴了续期令牌，等第一次续期才填上），
            // 所以「空串」和「没有这个字段」都要当成「还没有 access」，
            // 不能因为 access 是空串就把整份凭据判死。
            let refresh = text("refresh_token").is_some_and(daily::valid);
            let access = text("token").filter(|t| !t.is_empty());
            let access_ok = access.is_none_or(daily::valid);
            if refresh {
                access_ok
            } else {
                // 老格式：只有一个手填的 access_token，且必须真的有值
                access.is_some() && obj.len() == 1
            }
        }
        Site::Workbuddy | Site::WorkbuddyAi => {
            // 必须带 uid 与 domain，光有令牌打不通计费接口
            text("token").is_some_and(daily::valid)
                && text("uid").is_some_and(daily::valid_uid)
                && text("domain").is_some_and(|d| !d.is_empty())
        }
        Site::Modelscope => {
            // 魔搭：静态 ms- 令牌，兼容整段 Cookie（只取 m_session_id，其他字段丢弃）。
            // 与云端 credentials::validate 的魔搭分支同口径。
            obj.len() == 1
                && text("token")
                    .and_then(crate::modelscope::normalize)
                    .is_some()
        }
        _ => obj
            .get("token")
            .and_then(Value::as_str)
            .is_some_and(daily::valid),
    };
    if !ok {
        return Err("云端凭据格式不正确".into());
    }
    Ok(())
}
pub(crate) fn forget_daily(data_dir: &std::path::Path, id: &str) -> Result<(), String> {
    crate::daily_store::delete(data_dir, id)
}
pub(crate) fn daily_payload(
    data_dir: &std::path::Path,
    site: Site,
    task: &TaskConfig,
    server: &str,
) -> Result<(String, String, Value), String> {
    if !server.starts_with("https://") {
        return Err("授权仅可上传到 HTTPS 云端".into());
    }
    let saved = load_token(data_dir, &task.id)?;
    // 登录流程存的是整段 JSON；手工填的老任务是一串裸令牌（AgentRouter 领取类
    // 还多一行密码）。三种形态都要能上传，否则升级后老账号全部推不上去。
    let as_json = serde_json::from_str::<Value>(&saved)
        .ok()
        .filter(Value::is_object);
    let payload = match as_json {
        Some(v) => v,
        None if site == Site::AgentrouterClaim => {
            let (token, password) = saved.split_once('\n').ok_or(daily::agent::AUTH)?;
            json!({"token":token,"password":password})
        }
        None => json!({"token":saved}),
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
fn api(site: Site, token: &str) -> Result<Api, String> {
    let mut api = Api::new(site, client()?, token);
    if let Some(fallback) = proxy_client() {
        api = api.with_fallback(fallback);
    }
    Ok(api)
}

// 云端可能持有轮换后的凭据。手动刷新只使用现有授权，绝不抢先续期或重新登录。
fn snapshot_api(site: Site, saved: &str) -> Result<Api, String> {
    let value = serde_json::from_str::<Value>(saved)
        .ok()
        .filter(Value::is_object);
    let unavailable = "当前授权无法只读查询，等待下次执行更新";
    if site.is_workbuddy() {
        let auth = daily::WorkbuddyAuth::from_payload(value.as_ref().ok_or(unavailable)?);
        if auth.receipt_account_key(site).is_none() || !daily::valid(&auth.token) {
            return Err(unavailable.into());
        }
        let token = auth.token.clone();
        return Ok(Api::with_auth(site, client()?, &token, auth));
    }
    let raw = saved.lines().next().unwrap_or_default();
    let token = match (site, value.as_ref()) {
        (Site::Minimax, _) => return Err(unavailable.into()),
        (Site::Agentrouter | Site::AgentrouterClaim, Some(v)) => {
            let auth = crate::newapi_login::LoginAuth::from_payload(v);
            if auth.user_id > 0 && !auth.bearer().is_empty() {
                format!("{}:{}", auth.user_id, auth.bearer())
            } else {
                auth.token
            }
        }
        (_, Some(v)) => v["token"].as_str().ok_or(unavailable)?.into(),
        (_, None) => raw.to_string(),
    };
    if !daily::valid(&token) || (site.is_agent() && daily::agent::parts(&token).is_none()) {
        return Err(unavailable.into());
    }
    api(site, &token)
}

#[tauri::command]
pub async fn refresh_daily_balance(
    app: AppHandle,
    task_id: String,
    binding_id: Option<String>,
    receipt_account_key: Option<String>,
) -> Result<crate::readings::BalanceReading, String> {
    let state = app.state::<AppState>();
    let current = || {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        if cfg.daily_bindings.get(&task_id) != binding_id.as_ref() {
            return None;
        }
        cfg.tasks.iter().find_map(|task| match task.spec {
            TaskSpec::DailyCheckin { site } if task.id == task_id => Some(site),
            _ => None,
        })
    };
    let changed = "授权已变更，请重试";
    let site = current().ok_or(changed)?;
    let dir = state.data_dir.clone();
    let id = task_id.clone();
    let api = tauri::async_runtime::spawn_blocking(move || {
        let saved = load_token(&dir, &id).map_err(|_| "本机没有可用授权")?;
        snapshot_api(site, &saved)
    })
    .await
    .map_err(|_| "读取授权失败")??;
    if (binding_id.is_none() && !site.is_workbuddy())
        || api.receipt_account_key() != receipt_account_key
    {
        return Err(changed.into());
    }
    let reading = api
        .balance_snapshot()
        .await
        .ok_or("暂未读到余额，请稍后重试")?;
    if current() != Some(site) {
        return Err(changed.into());
    }
    Ok(reading)
}

/// WorkBuddy 的凭据可能有两种形状：登录流程写入的整段 JSON，或手工填的裸令牌。
/// 前者要连 uid / domain 一起给，否则计费接口会 401。
///
/// 这里也负责「快到期的先续一次」：手工绑定与后台执行都走这条，
/// 用户不会因为令牌过期而被要求重新登录。
pub(crate) async fn workbuddy_api(
    data_dir: Option<&std::path::Path>,
    site: Site,
    saved: &str,
    save_id: Option<&str>,
) -> Result<Api, String> {
    let mut auth = match serde_json::from_str::<Value>(saved) {
        Ok(v) if v.is_object() => daily::WorkbuddyAuth::from_payload(&v),
        _ => daily::WorkbuddyAuth {
            token: saved.to_string(),
            ..daily::WorkbuddyAuth::default()
        },
    };
    if auth.token.is_empty() {
        return Err(State::Auth.detail().into());
    }
    // 旧格式没有 uid，也没法续期：直接把原因说清楚，别让用户对着 401 猜。
    if auth.uid.is_empty() && auth.refresh_token.is_empty() {
        return Err("这个账号是旧版授权，缺少用户 ID，请改用「登录 WorkBuddy」重新授权".into());
    }
    let client = client()?;
    if auth.needs_refresh(chrono::Utc::now().timestamp()) {
        match crate::workbuddy_login::refresh(&client, site, &auth).await {
            Ok(next) => auth = next,
            Err(e) => return Err(format!("登录已过期，请重新登录：{e:#}")),
        }
        // 上游轮换了 refresh 令牌，必须整份写回，否则下一轮续期拿旧令牌会失败。
        // 写回失败不拦住本次执行：手里这份新令牌还能用，但下次可能要重新登录。
        if let (Some(dir), Some(id)) = (data_dir, save_id) {
            match serde_json::to_string(&auth) {
                Ok(packed) => {
                    if let Err(e) = save_token(dir, id, &packed) {
                        log::warn!("WorkBuddy 续期结果写回本机凭据失败: {e}");
                    }
                }
                Err(_) => log::warn!("WorkBuddy 续期结果序列化失败，未写回凭据"),
            }
        }
    }
    // 令牌拷一份：`auth` 会被移进 `Api`，不能再从它上面借。
    let bearer = auth.token.clone();
    let mut api = Api::with_auth(site, client, &bearer, auth);
    if let Some(fallback) = proxy_client() {
        api = api.with_fallback(fallback);
    }
    Ok(api)
}

/// MiniMax Code 的客户端：凭据是 OAuth 设备授权的双令牌，access 短期、refresh 轮换。
///
/// 与 [`xingchi_api`] 同构：快到期先续一次并把轮换后的令牌写回；执行时凭据里
/// 可能没有 access（刚签发或刚轮换），此时必须先续期，不能拿空串去撞 401。
pub(crate) async fn minimax_api(
    data_dir: Option<&std::path::Path>,
    site: Site,
    saved: &str,
    save_id: Option<&str>,
) -> Result<Api, String> {
    let mut auth = match serde_json::from_str::<Value>(saved) {
        Ok(v) if v.is_object() => crate::minimax_login::MinimaxAuth::from_payload(&v),
        _ => crate::minimax_login::MinimaxAuth {
            token: saved.to_string(),
            ..crate::minimax_login::MinimaxAuth::default()
        },
    };
    let client = client()?;
    if !auth.refreshable() && !daily::valid(&auth.token) {
        return Err("MiniMax 凭据不可用，请在桌面端重新登录".into());
    }
    if auth.needs_refresh(chrono::Utc::now().timestamp()) {
        match crate::minimax_login::renew(&client, site, &auth).await {
            Ok(next) => auth = next,
            Err(e) => return Err(format!("MiniMax 授权已过期，请重新登录：{e:#}")),
        }
        // refresh_token 每次轮换，必须整份写回；写回失败不拦本次执行。
        if let (Some(dir), Some(id)) = (data_dir, save_id) {
            match serde_json::to_string(&auth) {
                Ok(packed) => {
                    if let Err(e) = save_token(dir, id, &packed) {
                        log::warn!("MiniMax 续期结果写回本机凭据失败: {e}");
                    }
                }
                Err(_) => log::warn!("MiniMax 续期结果序列化失败，未写回凭据"),
            }
        }
    }
    let mut api = Api::new(site, client, &auth.token);
    if let Some(fallback) = proxy_client() {
        api = api.with_fallback(fallback);
    }
    Ok(api)
}

/// 星驰的客户端：凭据是 sub2api 的双令牌，access_token 短期有效，执行前要续期。
///
/// 与 [`workbuddy_api`] 同构：都负责「快到期先续一次」并把轮换后的令牌写回。
/// 区别只在协议 —— 星驰没有长期访问令牌，所以「手填一个令牌」注定会过期；
/// 有 refresh_token 时这里能把授权一直维持下去。
pub(crate) async fn xingchi_api(
    data_dir: Option<&std::path::Path>,
    site: Site,
    saved: &str,
    save_id: Option<&str>,
) -> Result<Api, String> {
    let mut auth = match serde_json::from_str::<Value>(saved) {
        Ok(v) if v.is_object() => crate::xingchi_login::XingchiAuth::from_payload(&v),
        _ => crate::xingchi_login::XingchiAuth {
            token: saved.to_string(),
            ..crate::xingchi_login::XingchiAuth::default()
        },
    };
    let client = client()?;
    if auth.refreshable() {
        if auth.needs_refresh(chrono::Utc::now().timestamp()) {
            match crate::xingchi_login::renew(&client, site, &auth).await {
                Ok(next) => auth = next,
                Err(e) => return Err(format!("星驰授权已过期，请重新授权：{e:#}")),
            }
            // refresh_token 每次轮换，必须整份写回；写回失败不拦本次执行，
            // 但下次续期会用到已作废的令牌，所以留一条日志。
            if let (Some(dir), Some(id)) = (data_dir, save_id) {
                match serde_json::to_string(&auth) {
                    Ok(packed) => {
                        if let Err(e) = save_token(dir, id, &packed) {
                            log::warn!("星驰续期结果写回本机凭据失败: {e}");
                        }
                    }
                    Err(_) => log::warn!("星驰续期结果序列化失败，未写回凭据"),
                }
            }
        }
    } else if !daily::valid(&auth.token) {
        return Err("星驰凭据不可用，请在桌面端重新授权".into());
    }
    let mut api = Api::new(site, client, &auth.token);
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

/// 星驰授权：用户贴一次「续期令牌」，其余全自动。
///
/// 星驰是 sub2api，**没有长期访问令牌**。面板里能拿到的是短命 access_token
/// （几小时就过期）和滚动 refresh_token。如果让用户贴 access_token，绑定那一刻
/// 验证能过，第二天签到必然 401 —— 这正是「授权总是不好使」的根因。
///
/// 所以这里收的是 refresh_token：立刻续一次换出 access_token，验证能读到今日状态，
/// 再把「双令牌 + 到期时间」整份存起来。之后每次执行前自动续期。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn bind_xingchi_login(
    app: AppHandle,
    alias: String,
    target: Option<String>,
    refresh_token: String,
    plan: Option<TaskCreatePlan>,
) -> Result<String, String> {
    if let Some(plan) = &plan {
        if target.is_some() {
            return Err("更新授权时不能替换原计划".into());
        }
        plan.validate()?;
    }
    let site = Site::Xingchi;
    let mut auth = crate::xingchi_login::XingchiAuth {
        token: String::new(),
        refresh_token: refresh_token.trim().to_string(),
        expires_at: 0,
        login: String::new(),
    };
    if !auth.refreshable() {
        return Err("请填写星驰的续期令牌（refresh_token），不是访问令牌".into());
    }
    let client = client()?;
    // 绑定时就续一次：既验证令牌有效，也顺手拿到 access_token。
    auth = crate::xingchi_login::renew(&client, site, &auth)
        .await
        .map_err(|e| format!("{e:#}"))?;
    // 自检：确认这份授权真能读到今日签到状态，而不是等到第一次执行才发现不行。
    let status = api(site, &auth.token)?.status().await;
    if !matches!(status, State::Ready | State::Signed) {
        return Err(status.detail().into());
    }
    let packed = serde_json::to_string(&auth).map_err(|_| "凭据格式错误")?;
    tauri::async_runtime::spawn_blocking(move || {
        bind_daily_core(
            &app,
            site,
            &alias,
            target.as_deref(),
            &packed,
            plan.as_ref(),
        )
    })
    .await
    .map_err(|_| "绑定失败")?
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
    // 星驰没有长期访问令牌。这个入口只可能来自还没升级的旧客户端 —— 新界面走
    // `bind_xingchi_login` 收续期令牌。这里不硬拒：旧令牌此刻可能还有效，
    // 拦下来等于让老用户连绑都绑不上；让它绑上，等过期时执行器会明确提示重新授权。
    if site == Site::Xingchi {
        log::warn!("收到星驰的裸令牌绑定（旧客户端路径），该凭据过期后需重新授权");
    }
    if site == Site::Minimax {
        return Err("MiniMax Code 请用设备授权登录，不支持手工填访问令牌".into());
    }
    // 魔搭允许贴整段 Cookie：这里统一抽成裸 `m_session_id` 再校验/落盘，
    // 其余 Cookie 字段（csrf_token 等）不保存也不外发。
    let normalized;
    let token = if site == Site::Modelscope {
        normalized = crate::modelscope::normalize(token).ok_or_else(|| {
            "请填写魔搭 ms- 访问令牌，或粘贴包含 m_session_id 的整段 Cookie".to_string()
        })?;
        normalized.as_str()
    } else {
        token
    };
    // WorkBuddy 两版要带 uid / domain，光有令牌打不通计费接口；
    // 旧格式（只有令牌）在这里就会被明确拒绝，而不是等到执行时 401。
    let status = if site.is_workbuddy() {
        workbuddy_api(None, site, token, None).await?.status().await
    } else {
        api(site, token)?.status().await
    };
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

/// 账号密码绑定：用户只填账号和密码，其余由这里换出来。
///
/// 两种策略：
/// - `token`：登录 → 申请用户级长期令牌 → 密码丢弃。系统凭据里只有令牌与 uid。
/// - `password`：登录验证一次 → 把账号密码存进系统凭据（系统钥匙串本身就是加密的），
///   每次执行前由云端或本机重新登录。
///
/// 两条路都会在写入前用真实接口自检一次，避免「绑上了但其实是坏凭据」，
/// 那会在第一次执行时才发现，用户很难对应到是密码填错了。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn bind_daily_login(
    app: AppHandle,
    site: Site,
    alias: String,
    target: Option<String>,
    login: String,
    password: String,
    strategy: String,
    plan: Option<TaskCreatePlan>,
) -> Result<String, String> {
    if let Some(plan) = &plan {
        if target.is_some() {
            return Err("更新授权时不能替换原计划".into());
        }
        plan.validate()?;
    }
    if !site.is_password() {
        return Err("这个站点暂不支持账号密码绑定".into());
    }
    let Some(strategy) = crate::newapi_login::Strategy::parse(&strategy) else {
        return Err("请选择授权方式".into());
    };
    let login = login.trim().to_owned();
    if login.is_empty() {
        return Err("请填写账号".into());
    }
    if !daily::agent::valid_password(&password) {
        return Err("密码格式不合法".into());
    }

    let client = client()?;
    let auth = crate::newapi_login::bind(&client, site, &login, &password, strategy)
        .await
        .map_err(|e| format!("{e:#}"))?;

    // 凭据整段存成 JSON：`daily_payload` 会把它原样当成对象上传，
    // 执行器再按 `strategy` 决定要不要登录。
    let mut payload = serde_json::to_value(&auth).map_err(|_| "凭据格式错误")?;
    if strategy == crate::newapi_login::Strategy::Password {
        payload["secret"] = Value::String(password.clone());
    } else {
        payload["secret"] = Value::String(String::new());
    }
    let packed = serde_json::to_string(&payload).map_err(|_| "凭据格式错误")?;

    // 自检：用刚换到的身份查一次本人资料，确认 uid 与令牌对得上。
    // 绑定时就验掉，否则要等到第一次执行才发现「密码填错了」。
    let probe = if strategy == crate::newapi_login::Strategy::Password {
        let fresh = crate::newapi_login::refresh_by_password(&client, site, &auth.login, &password)
            .await
            .map_err(|e| format!("{e:#}"))?;
        format!("{}:{fresh}", auth.user_id)
    } else {
        format!("{}:{}", auth.user_id, auth.bearer())
    };
    let status = api(site, &probe)?.status().await;
    if !matches!(status, State::Ready | State::Signed) {
        return Err(status.detail().into());
    }

    tauri::async_runtime::spawn_blocking(move || {
        bind_daily_core(
            &app,
            site,
            &alias,
            target.as_deref(),
            &packed,
            plan.as_ref(),
        )
    })
    .await
    .map_err(|_| "绑定失败")?
}

/// 登录流程写入凭据：内容已经是整段 JSON（含 uid / domain / refreshToken），
/// 不再做「裸令牌校验」——那份数据刚从服务端换回来，再打一次只读接口只会
/// 让登录多等一个来回，且登录本身已证明凭据可用。
///
/// 与 [`bind_daily`] 共用同一套三段式写入（见 [`bind_daily_core`]）。
pub(crate) fn bind_daily_auth(
    app: &AppHandle,
    site: Site,
    alias: &str,
    target: Option<&str>,
    payload: &str,
    plan: Option<&TaskCreatePlan>,
) -> Result<String, String> {
    if let Some(plan) = plan {
        if target.is_some() {
            return Err("更新授权时不能替换原计划".into());
        }
        plan.validate()?;
    }
    bind_daily_core(app, site, alias, target, payload, plan)
}

/// 凭据已写、配置没提交成功时把凭据退回去：新建任务就把这条删掉，更新授权就写回原来那份。
fn restore_token(data_dir: &std::path::Path, id: &str, previous: Option<&str>) {
    match previous {
        Some(old) => {
            let _ = save_token(data_dir, id, old);
        }
        None => {
            let _ = forget_daily(data_dir, id);
        }
    }
}

/// 从凭据里取出站点账号的用户 ID：手写格式是 `用户ID:令牌`（领取类再跟一行密码），
/// 登录流程写入的是整段 JSON。两种都要能认，否则同一个账号会被误判成换了人，
/// 或者被重复绑到两条任务上（后一次登录还会把前一条的令牌轮换掉）。
///
/// 星驰没有用户 id（sub2api 的 refresh 不返回身份），用 `login`（邮箱/用户名）
/// 当身份键。这条不能省：refresh_token 每次轮换，同一账号绑成两条任务会让它们
/// 互相作废对方的令牌，表现就是「昨天还好，今天两条全挂」。
fn credential_uid(value: &str) -> Option<String> {
    if let Ok(v) = serde_json::from_str::<Value>(value)
        && v.is_object()
    {
        let id = crate::newapi_login::LoginAuth::from_payload(&v).user_id;
        if id > 0 {
            return Some(id.to_string());
        }
        let login = crate::xingchi_login::XingchiAuth::from_payload(&v).login;
        if !login.is_empty() {
            return Some(login);
        }
        let login = crate::minimax_login::MinimaxAuth::from_payload(&v).login;
        return (!login.is_empty()).then_some(login);
    }
    daily::agent::parts(value.lines().next().unwrap_or_default()).map(|p| p.0.to_owned())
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
    let data_dir = state.data_dir.clone();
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
    // 凭据有两种形态：手写的 `用户ID:令牌`（领取类再跟一行密码），以及登录流程
    // 写入的整段 JSON。两种都要能取出用户 ID，否则同一个账号会被误判成换了人，
    // 或者被重复绑到两条任务上（后一次登录还会把前一条的令牌轮换掉）。
    let uid = credential_uid;
    for other in &others {
        if load_token(&data_dir, other).is_ok_and(|saved| {
            saved == token
                || (site.is_password() && uid(&saved).is_some() && uid(&saved) == uid(token))
        }) {
            return Err("这个账号的授权已绑定，请选择对应任务更新".into());
        }
    }
    let previous = load_token(&data_dir, &id).ok();
    if site.is_password()
        && previous
            .as_deref()
            .is_some_and(|old| matches!((uid(old), uid(token)), (Some(a), Some(b)) if a != b))
    {
        return Err("用户 ID 与原任务不同，请添加新账号".into());
    }
    save_token(&data_dir, &id, token)?;

    // 第三段：锁内重新校验并提交
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut next = cfg.clone();
    let committed = match prepare(site, &mut next, alias, target, &new_id, plan) {
        Ok(v) => v,
        Err(e) => {
            drop(cfg);
            restore_token(&data_dir, &id, previous.as_deref());
            return Err(e);
        }
    };
    if committed != id {
        drop(cfg);
        restore_token(&data_dir, &id, previous.as_deref());
        return Err("配置刚刚被修改，请重试".into());
    }
    if let Err(e) = config::sanitize(&mut next) {
        drop(cfg);
        restore_token(&data_dir, &id, previous.as_deref());
        return Err(e.to_string());
    }
    next.daily_bindings
        .insert(id.clone(), uuid::Uuid::new_v4().to_string());
    if let Err(e) = config::save(&state.data_dir, &next) {
        drop(cfg);
        restore_token(&data_dir, &id, previous.as_deref());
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
        receipt_account_key: None,
        retry_after: None,
    }
}

pub(super) fn run(site: Site, state: &AppState, task: &TaskConfig, trigger: &str) -> RunOutcome {
    let start = Instant::now();
    let day = daily::today();
    let mut balance = crate::readings::BalanceReading::default();
    let mut receipt_account_key = None;
    let outcome = match load_token(&state.data_dir, &task.id) {
        Err(reason) => CheckinOutcome::NeedsAuth { reason },
        Ok(saved) => tauri::async_runtime::block_on(async {
            let (api, password) = match build_api(site, state, task, &saved).await {
                Ok(v) => v,
                Err(detail) => return CheckinOutcome::Retryable { detail },
            };
            receipt_account_key = api.receipt_account_key();
            execute_daily(
                &api,
                &password,
                &state.data_dir,
                &task.id,
                &day,
                &mut balance,
            )
            .await
        }),
    };
    record_daily_outcome(&state.data_dir, site, &task.id, trigger, &day, &outcome);
    let mut result = daily_result(
        site,
        &task.name,
        day,
        outcome,
        start.elapsed().as_millis() as u64,
        "daily-v1",
    );
    result.balance = balance;
    result.receipt_account_key = receipt_account_key;
    to_outcome(task, trigger, result, None)
}

/// 按凭据构造本次执行（或回查）用的 [`Api`]，并返回账号密码型站点本次要用的密码。
async fn build_api(
    site: Site,
    state: &AppState,
    task: &TaskConfig,
    saved: &str,
) -> Result<(Api, String), String> {
    let (token, password) = saved.split_once('\n').unwrap_or((saved, ""));
    // 账号密码登录写入的凭据是整段 JSON，执行前要先按策略取出本次的令牌。
    // 直接拿 JSON 当令牌发出去会被判成未登录，所以在这里统一解析。
    let (token, password) = if site.is_password() {
        prepare_login(site, token, password).await?
    } else {
        (token.to_string(), password.to_string())
    };
    // WorkBuddy 的凭据可能是整段 JSON（登录流程写的），也可能是裸令牌（手工填的）。
    // 走 `workbuddy_api` 由它统一辨认，并在快到期时先续一次。
    // 星驰同理：sub2api 的 access_token 短期有效，必须靠 refresh_token 续期。
    let built = if site.is_workbuddy() {
        workbuddy_api(Some(&state.data_dir), site, &token, Some(&task.id)).await
    } else if site == Site::Xingchi {
        xingchi_api(Some(&state.data_dir), site, &token, Some(&task.id)).await
    } else if site == Site::Minimax {
        minimax_api(Some(&state.data_dir), site, &token, Some(&task.id)).await
    } else {
        api(site, &token)
    };
    Ok((built?, password))
}

/// 把后台签到当天的结论写进签到账本，让「待核实 / 待确认」能进统一核对清单。
///
/// 后台签到的去重仍靠 `daily_marker`；账本只记录结论，供界面提醒与确认。
/// 写回时不做降级：已经有确定结论（比如重新核对确认过已签到）或用户已确认过的，
/// 不会再被同一天重复触发的「待核实」盖掉。
fn record_daily_outcome(
    data_dir: &std::path::Path,
    site: Site,
    task_id: &str,
    trigger: &str,
    day: &str,
    outcome: &CheckinOutcome,
) {
    if !outcome.settles_day() {
        return;
    }
    let key = crate::checkin::execute::daily_biz_key(site, task_id, day);
    let mut l = crate::checkin::ledger::load(data_dir);
    let new_pending = crate::checkin::ledger::is_pending(Some(outcome));
    if let Some(existing) = l.days.get(&key.key())
        && existing.phase == crate::checkin::ledger::Phase::Settled
    {
        let old_pending = crate::checkin::ledger::is_pending(existing.outcome.as_ref());
        // 确定结论不能被待核实盖掉；已确认过的也不再重新提醒
        if !old_pending || (existing.acknowledged && new_pending) {
            return;
        }
    }
    let now = chrono::Local::now();
    crate::checkin::ledger::settle(
        &mut l,
        &key,
        &format!("daily|{task_id}|manual-{}", now.timestamp()),
        outcome,
        now.timestamp(),
    );
    // 保留原有触发方式（settle 会沿用账本里旧的 trigger，为空时用本次的）
    if let Some(entry) = l.days.get_mut(&key.key())
        && entry.trigger.is_empty()
    {
        entry.trigger = trigger.to_string();
    }
    if let Err(e) = crate::checkin::ledger::save(data_dir, &l) {
        log::warn!("后台签到结论写入签到账本失败: {e}");
    }
}

/// 对一条后台签到的「待核实 / 待确认」做只读回查：只查今日状态，不提交。
pub(crate) fn recheck_daily(
    state: &AppState,
    cfg: &AppConfig,
    key: &str,
) -> Result<crate::checkin::execute::CheckinRecheck, String> {
    use crate::checkin::execute::CheckinRecheck;
    let (site_key, task_id, _item, day) =
        crate::checkin::ledger::parse_biz_key(key).ok_or("核对项格式不正确")?;
    let site_id = site_key
        .strip_prefix("daily:")
        .ok_or("这不是后台签到的核对项")?;
    let site = [
        Site::Workbuddy,
        Site::WorkbuddyAi,
        Site::Xingchi,
        Site::Minimax,
        Site::Modelscope,
        Site::Agentrouter,
        Site::AgentrouterClaim,
    ]
    .into_iter()
    .find(|s| s.id() == site_id)
    .ok_or("不认识的签到站点")?;
    let task = cfg
        .tasks
        .iter()
        .find(|t| t.id == task_id)
        .ok_or("对应的任务已经不存在了")?;
    let today = daily::today();
    if day != today {
        return Ok(CheckinRecheck::new(
            "unavailable",
            format!("只能回查今天的签到状态（这条是 {day}），请直接到站点确认"),
        ));
    }
    let saved = load_token(&state.data_dir, task_id).map_err(|e| format!("读取凭据失败：{e}"))?;
    let status_label = tauri::async_runtime::block_on(async {
        let (api, _password) = match build_api(site, state, task, &saved).await {
            Ok(v) => v,
            Err(detail) => return Err(detail),
        };
        Ok::<_, String>((api.status().await, api.receipt_account_key()))
    });
    let (status_label, receipt_account_key) = match status_label {
        Err(detail) => {
            // 凭据过期/刷新失败这类：让人重新授权
            let auth =
                detail.contains("过期") || detail.contains("授权") || detail.contains("登录");
            let code = if auth { "needs-auth" } else { "unavailable" };
            return Ok(CheckinRecheck::new(code, format!("回查失败：{detail}")));
        }
        Ok(result) => result,
    };
    match status_label {
        State::Signed => {
            let now = chrono::Local::now();
            let outcome = CheckinOutcome::AlreadyCheckedIn {
                evidence: "重新核对：站点显示今天已签到".into(),
            };
            let biz = crate::checkin::execute::daily_biz_key(site, task_id, day);
            let mut l = crate::checkin::ledger::load(&state.data_dir);
            crate::checkin::ledger::settle(
                &mut l,
                &biz,
                &format!("daily|{task_id}|manual-{}", now.timestamp()),
                &outcome,
                now.timestamp(),
            );
            if let Some(entry) = l.days.get_mut(&biz.key())
                && entry.trigger.is_empty()
            {
                entry.trigger = "重新核对".into();
            }
            if let Err(e) = crate::checkin::ledger::save(&state.data_dir, &l) {
                log::warn!("后台签到重新核对结论写入账本失败: {e}");
            }
            let mut result =
                daily_result(site, &task.name, day.to_string(), outcome, 0, "daily-v1");
            result.receipt_account_key = receipt_account_key;
            if let Err(e) = crate::run_log::append(
                &state.data_dir,
                crate::run_log::make_checkin_record(&task.id, &task.name, "重新核对", &result),
            ) {
                log::warn!("写入重新核对记录失败: {e}");
            }
            Ok(CheckinRecheck::new(
                "already-checked-in",
                "回查确认今天已签到，已记为已签到",
            ))
        }
        State::Ready => Ok(CheckinRecheck::new(
            "not-checked-in",
            "站点显示今天还没签到。为免重复提交，自动任务不会再发一次，请到站点手动签到",
        )),
        State::Auth => Ok(CheckinRecheck::new(
            "needs-auth",
            "回查失败：授权不可用，请重新登录这个账号",
        )),
        State::Retry | State::Inactive | State::Unknown => Ok(CheckinRecheck::new(
            "unavailable",
            format!("回查失败：{}，请稍后再试", status_label.detail()),
        )),
    }
}

/// 账号密码型站点在执行前取本次要用的 `(令牌, 密码)`。
///
/// 凭据可能是三种形态，逐个认：
/// - 登录流程写的 JSON（含 `strategy` 与 `user_id`）：`token` 策略直接用换来的长期令牌，
///   `password` 策略当场登录换一个短期令牌（只在本次用，不回写）；
/// - 老格式的 `uid:令牌`（AgentRouter 手工填的）：原样用；
/// - 老格式 `令牌\n密码`（AgentRouter 领取类）：拆成两半。
///
/// 出问题时返回给用户看的说明，由调用方收成 `CheckinOutcome`。
async fn prepare_login(
    site: Site,
    saved: &str,
    password: &str,
) -> Result<(String, String), String> {
    let auth = match serde_json::from_str::<Value>(saved) {
        Ok(v) if v.is_object() => Some(crate::newapi_login::LoginAuth::from_payload(&v)),
        _ => None,
    };
    let Some(auth) = auth else {
        return Ok((saved.to_string(), password.to_string()));
    };
    match auth.strategy() {
        Some(crate::newapi_login::Strategy::Password) => {
            let client = client()?;
            let fresh =
                crate::newapi_login::refresh_by_password(&client, site, &auth.login, &auth.secret)
                    .await
                    .map_err(|e| format!("登录失败：{e:#}"))?;
            Ok((format!("{}:{fresh}", auth.user_id), auth.secret))
        }
        _ => {
            let token = if auth.user_id > 0 && !auth.bearer().is_empty() {
                format!("{}:{}", auth.user_id, auth.bearer())
            } else {
                auth.bearer().to_string()
            };
            Ok((token, String::new()))
        }
    }
}

async fn execute_daily(
    api: &Api,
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
        State::Signed => {
            // 魔搭：判已签到靠的就是账单里有当日签到记录，金额不能丢。
            // 只读回查一次，不重复提交；读不到就保持原来的「已签到」结论。
            if let Some(reading) = api.signed_reward(day).await {
                *balance = reading;
            }
            // WorkBuddy：已签时也读一次积分余额（界面「我的账号资产」靠它显示剩余积分）。
            if api.site.is_workbuddy() {
                api.capture_credits(balance).await;
            }
            return CheckinOutcome::AlreadyCheckedIn { evidence: detail };
        }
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
    match api.submit_once(day).await {
        daily::SubmitOutcome::Done(mut reading) => {
            api.capture_credits(&mut reading).await;
            *balance = *reading;
            CheckinOutcome::CheckedIn {
                receipt: State::Signed.detail().into(),
            }
        }
        // 领取明确没生效：清掉当日登记，让调度器/手动重跑能再试一次。
        // 下次执行先查状态，若其实已到账会走 AlreadyCheckedIn，不会重复提交。
        daily::SubmitOutcome::NotClaimed { detail } => {
            log::warn!("签到领取未生效: {detail}");
            if clear_marker(&marker) {
                CheckinOutcome::Retryable { detail }
            } else {
                uncertain()
            }
        }
        // 授权失效：同样清掉登记，重新授权后可以再跑；已到账的情况由下次状态查询兜底。
        daily::SubmitOutcome::Auth { detail } => {
            log::warn!("签到领取授权失效: {detail}");
            if clear_marker(&marker) {
                CheckinOutcome::NeedsAuth { reason: detail }
            } else {
                uncertain()
            }
        }
        daily::SubmitOutcome::Uncertain { detail } => {
            log::warn!("签到领取结果待核实: {detail}");
            CheckinOutcome::NeedsVerification { detail }
        }
    }
}
/// 删除当日签到登记。返回 false 表示登记还在（删除失败），调用方必须按「待核实」处理。
fn clear_marker(marker: &std::path::Path) -> bool {
    match std::fs::remove_file(marker) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(e) => {
            log::warn!("清除签到登记失败: {e}");
            false
        }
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
    fn credential_uid_reads_both_formats() {
        // 手写格式：`用户ID:令牌`，领取类再跟一行站内密码
        assert_eq!(credential_uid("42:secret-token").as_deref(), Some("42"));
        assert_eq!(
            credential_uid("42:secret-token\nsite-password").as_deref(),
            Some("42")
        );
        // 登录流程写入的 JSON：token / password 两种策略都要能取出 user_id
        assert_eq!(
            credential_uid(r#"{"strategy":"token","login":"a@b.c","token":"long","user_id":77}"#)
                .as_deref(),
            Some("77")
        );
        assert_eq!(
            credential_uid(
                r#"{"strategy":"password","login":"a@b.c","user_id":"78","secret":"pw"}"#
            )
            .as_deref(),
            Some("78")
        );
        // 没有用户 ID 的凭据认不出来，不能拿去互相比较
        assert_eq!(credential_uid("bare-token"), None);
        assert_eq!(credential_uid(r#"{"token":"bare"}"#), None);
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
                // 领取后状态仍是未签到会短退避重查 5 次（共 6 次状态查询），
                // 第二次领取（"second"）重试两次，WorkBuddy 还要读积分余额。
                let connections = if site.is_workbuddy() { 22 } else { 20 };
                for _ in 0..connections {
                    let (mut stream, _) = socket.accept().unwrap();
                    let mut buf = [0; 4096];
                    let size = stream.read(&mut buf).unwrap();
                    let req = String::from_utf8_lossy(&buf[..size]);
                    if req.starts_with("POST /billing/meter/get-user-resource-summary ") {
                        let body = json!({"code":0,"data":{"Packages":[
                            {"CycleRemainCapacity":"88","CapacityUnit":"credits"}
                        ]}})
                        .to_string();
                        write!(
                            stream,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        )
                        .unwrap();
                        continue;
                    }
                    let claim = req.starts_with("POST /api/v1/user/checkin ")
                        || req.starts_with("POST /v2/billing/meter/daily-checkin ");
                    let first = req.contains("Bearer first");
                    if claim {
                        writes.push(first);
                    }
                    let signed = first && writes.contains(&true);
                    let data = match site {
                        Site::Workbuddy | Site::WorkbuddyAi => {
                            json!({"active":true,"today_checked_in":signed})
                        }
                        Site::Agentrouter | Site::AgentrouterClaim => unreachable!(),
                        Site::Xingchi => json!({"enabled":true,"claimed_today":signed}),
                        Site::Minimax => unreachable!("MiniMax 不走这个 mock"),
                        Site::Modelscope => unreachable!("魔搭不走这个 mock"),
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
                // 领取接口回执成功但复查仍是可领取：确定没生效，清登记并允许重试，
                // 不能再记成「待核实」把当天锁死。
                ("second", "失败，稍后重试"),
                ("first", "已签到"),
                ("second", "失败，稍后重试"),
            ] {
                let api = Api::mock(site, token, &origin);
                let id = format!("{}-{token}", site.id());
                let mut balance = Default::default();
                let outcome =
                    execute_daily(&api, "", &dir, &id, &daily::today(), &mut balance).await;
                assert_eq!(balance.reward.is_some(), expected == "签到成功");
                if site.is_workbuddy() && expected == "已签到" {
                    assert_eq!(
                        balance.credits.as_ref().map(|c| c.remaining),
                        Some(88.0),
                        "已签也应读到积分余额"
                    );
                }
                if expected == "失败，稍后重试" {
                    assert!(
                        !daily_marker(&dir, &id).exists(),
                        "明确未生效必须清掉当日登记，下一次才能重试"
                    );
                }
                assert_eq!(outcome.label(), expected);
            }
            assert_eq!(server.join().unwrap(), [true, false, false]);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 魔搭已签到时也要把当日魔粒带回去：状态本身就是从账单判出来的，
    /// 不能因为没走 submit_once 就把金额丢成 null。
    #[tokio::test]
    async fn modelscope_already_signed_still_reads_magicube_reward() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::{Arc, Mutex},
        };
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", socket.local_addr().unwrap());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = paths.clone();
        let server = std::thread::spawn(move || {
            let day = daily::today();
            // 两次账单和一次余额，都不应触发 login/info。
            for i in 0..3 {
                let (mut stream, _) = socket.accept().unwrap();
                let mut buf = [0; 4096];
                let n = stream.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                seen.lock()
                    .unwrap()
                    .push(req.lines().next().unwrap_or("").to_string());
                let body = if i == 2 {
                    assert!(req.starts_with("GET /openapi/v1/magicubes/balance "));
                    assert!(req.to_lowercase().contains("authorization: bearer ms-test"));
                    json!({"success":true,"data":{"available_balance":18.5,"total_balance":200}})
                        .to_string()
                } else {
                    assert!(req.starts_with("GET /openapi/v1/magicubes/transactions?"));
                    assert!(req.to_lowercase().contains("cookie: m_session_id=ms-test"));
                    json!({"Success":true,"Data":{"records":[
                        {"type":"EARN","gmt_created":format!("{day} 08:00:00"),
                         "rule_key":"daily_active","total_amount":200}
                    ]}})
                    .to_string()
                };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                )
                .unwrap();
            }
        });
        let api = Api::mock(Site::Modelscope, "ms-test", &origin);
        let mut balance = Default::default();
        let outcome = execute_daily(
            &api,
            "",
            &dir,
            "modelscope-signed",
            &daily::today(),
            &mut balance,
        )
        .await;
        assert_eq!(outcome.label(), "已签到");
        let reward = balance.reward.expect("已签到也要读到魔粒");
        assert_eq!(reward.amount.as_f64(), Some(200.0));
        assert_eq!(serde_json::to_value(&reward.unit).unwrap(), json!("魔粒"));
        server.join().unwrap();
        assert_eq!(balance.available_magicubes, Some(18.5));
        assert_eq!(paths.lock().unwrap().len(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 守卫：从云端接回来的凭据必须先过形状检查，再写进本机凭据。
    ///
    /// 背景：星驰的 `refresh_token` 在云端续期时会被轮换，任务切回本机时必须
    /// 把云端那份取回来。但如果取回来的是坏数据（云端版本不一致、字段漂移、
    /// 被人改过），**写进本机凭据就等于把原始内容弄丢了** —— 用户连「重新粘贴
    /// 一次」的依据都没有。所以进库前必须拦。
    #[test]
    fn cloud_payload_is_checked_before_writing_back() {
        // 星驰双令牌：合格
        daily_payload_check(
            Site::Xingchi,
            &json!({"token":"access","refresh_token":"rt_1","expires_at":1_800_000_000_i64,
                    "login":"me@example.org"}),
        )
        .expect("双令牌必须通过");
        // 只有续期令牌也可以：第一次执行前会续期填上 access
        daily_payload_check(Site::Xingchi, &json!({"token":"","refresh_token":"rt_1"}))
            .expect("只带续期令牌也应通过");
        // 老格式（单个手填 access_token）继续放行
        daily_payload_check(Site::Xingchi, &json!({"token":"hand-filled"}))
            .expect("老格式必须还能用");

        // 空对象、空串、缺字段都要拒
        for bad in [
            json!({}),
            json!({"token":""}),
            json!({"refresh_token":""}),
            json!({"refresh_token":"has space"}),
            json!(null),
            json!("不是对象"),
        ] {
            assert!(
                daily_payload_check(Site::Xingchi, &bad).is_err(),
                "这个必须被拒: {bad}"
            );
        }

        // WorkBuddy：光有令牌不够，uid 与 domain 缺一不可（否则计费接口 401）
        daily_payload_check(
            Site::Workbuddy,
            &json!({"token":"t","uid":"2d708ec3-d2a7-4c37-8d8f-02b44bd868c1",
                    "domain":"workbuddy.cn"}),
        )
        .expect("完整 WorkBuddy 凭据必须通过");
        assert!(
            daily_payload_check(Site::Workbuddy, &json!({"token":"t"})).is_err(),
            "缺 uid/domain 的 WorkBuddy 凭据不能进库"
        );
        assert!(
            daily_payload_check(
                Site::Workbuddy,
                &json!({"token":"t","uid":"","domain":"workbuddy.cn"})
            )
            .is_err(),
            "uid 为空必须拒绝"
        );

        // MiniMax Code：必须带 refresh_token，access 可暂时为空；只有裸令牌不行
        daily_payload_check(
            Site::Minimax,
            &json!({"token":"access","refresh_token":"rt_1","expires_at":1_800_000_000_i64,
                    "login":"me@example.org"}),
        )
        .expect("MiniMax 双令牌必须通过");
        daily_payload_check(Site::Minimax, &json!({"token":"","refresh_token":"rt_1"}))
            .expect("access 暂时为空也应通过");
        for bad in [
            json!({"token":"hand-filled"}),
            json!({"token":"t","refresh_token":""}),
            json!({"token":"t","refresh_token":"has space"}),
            json!({}),
        ] {
            assert!(
                daily_payload_check(Site::Minimax, &bad).is_err(),
                "MiniMax 这个必须被拒: {bad}"
            );
        }

        // MiniMax 用 login 当账号身份键：同一账号重复绑定必须能认出来
        assert_eq!(
            credential_uid(r#"{"token":"a","refresh_token":"rt_1","login":"me@example.org"}"#)
                .as_deref(),
            Some("me@example.org")
        );
    }

    #[test]
    fn modelscope_static_token_payload() {
        // 魔搭静态 ms- 令牌，以及用户粘贴的整段 Cookie（只取其中的 m_session_id）
        daily_payload_check(Site::Modelscope, &json!({"token":"ms-abc123"}))
            .expect("魔搭静态令牌必须通过");
        daily_payload_check(
            Site::Modelscope,
            &json!({"token":"Cookie: m_session_id=ms-abc123; csrf_token=secret"}),
        )
        .expect("粘贴整段 Cookie 必须通过");
        for bad in [
            json!({"token":""}),
            json!({"token":"has space"}),
            json!({"token":"csrf_token=only"}),
            json!({"token":"ms-abc123","extra":"x"}),
            json!({"refresh_token":"rt"}),
            json!({}),
        ] {
            assert!(
                daily_payload_check(Site::Modelscope, &bad).is_err(),
                "魔搭这个必须被拒: {bad}"
            );
        }
    }
}
