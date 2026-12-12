//! 站点签到的命令：模板列表、账号绑定与解绑、创建签到任务。
//!
//! 绑定是唯一会让用户在浏览器窗口里操作的流程，所以这里只负责「校验参数、
//! 起线程、推事件」；真正的等待逻辑在 `checkin::bind`，它不依赖 Tauri。
//!
//! 绑定放在后台线程里做：它要等用户最多十分钟，不能占着命令线程。

use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

use super::exec::{refresh_tray_title, try_acquire};
use crate::app_state::{AppState, BindProgress};
use crate::checkin::bind::{BindOptions, BindSuccess, bind};
use crate::checkin::browser;
use crate::checkin::result::{CheckinOutcome, CheckinResult};
use crate::checkin::template::{self, ADAPTER_VERSION, SiteTemplate};
use crate::config::{self, AUTH_OK, TaskSpec};

#[tauri::command]
pub fn list_checkin_templates() -> Vec<SiteTemplate> {
    template::all().to_vec()
}

#[tauri::command]
pub fn add_checkin_task(
    app: AppHandle,
    state: State<AppState>,
    name: String,
    template: String,
    connection: String,
) -> Result<String, String> {
    let id = super::task_cmds::add_checkin_task_core(&state, &name, &template, &connection)?;
    refresh_tray_title(&app);
    Ok(id)
}

/// 打开专用浏览器窗口，由用户完成站点登录。结果通过 `site-bind-complete` 事件回来。
///
/// - `connection` 给值：给这个已有授权重新登录（必须登录成同一个账号）；
/// - `task` 给值：绑定成功后把这个任务指向新的授权（被应用暂停的才恢复启用）
///   （从任务的「绑定账号 / 重新授权」入口进来时用）；
/// - `new_task` 给真：绑定成功的同时新建一个引用这次授权的签到任务。
///   任务由后端建，不由界面收到事件后再建 —— 绑定要等用户最多十分钟，这期间
///   主窗口可能被关掉，事件没人收，授权建好了却没有任务。
#[tauri::command]
pub fn start_site_bind(
    app: AppHandle,
    state: State<AppState>,
    template: String,
    method: String,
    connection: Option<String>,
    task: Option<String>,
    new_task: Option<bool>,
) -> Result<(), String> {
    let tpl = template::find(&template).ok_or_else(|| format!("未知签到模板: {template}"))?;
    if tpl.method(&method).is_none() {
        return Err(format!("{} 不支持登录方式 {method}", tpl.label));
    }
    let create_task = new_task.unwrap_or(false);
    if create_task && (connection.is_some() || task.is_some()) {
        return Err("新建任务的绑定不能同时指定已有的授权或任务".into());
    }
    // 参数在开浏览器之前校验完，免得窗口弹出来才发现配不上
    let reauth = match &connection {
        Some(id) => Some(
            state
                .config
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .site_connections
                .iter()
                .find(|c| c.id == id.as_str() && c.template == tpl.id)
                .cloned()
                .ok_or("站点授权不存在，或不属于这个签到模板")?,
        ),
        None => None,
    };
    if let Some(task_id) = &task {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        let valid = cfg.tasks.iter().any(|t| {
            t.id == task_id.as_str() && t.spec.checkin_ref().is_some_and(|(tp, _)| tp == tpl.id)
        });
        if !valid {
            return Err("任务不存在，或不是这个站点的签到任务".into());
        }
    }
    {
        // 同一时刻只允许一个绑定：两个窗口抢同一个站点，谁也说不清登录的是哪个。
        // 「正在安装更新」也在这把锁底下看：更新安装的判定与本处的写入互斥
        // （见 `update::safety`），谁先拿到谁定 —— 不会出现判定说没有绑定、
        // 转头窗口就弹出来的情况。
        let mut b = state.bind.lock().unwrap_or_else(|e| e.into_inner());
        if state.installing.load(Ordering::SeqCst) {
            return Err("正在安装更新，请重启后再绑定账号".into());
        }
        if b.is_some() {
            return Err("已有账号绑定正在进行".into());
        }
        *b = Some(BindProgress {
            template: tpl.id.clone(),
            site: tpl.label.clone(),
            reauth: reauth.is_some(),
        });
    }
    state.bind_cancel.store(false, Ordering::SeqCst);

    let conn_id = reauth
        .as_ref()
        .map(|c| c.id.clone())
        .unwrap_or_else(|| format!("conn-{}", uuid::Uuid::new_v4().simple()));
    let cancel = Arc::clone(&state.bind_cancel);
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let result = run_bind(
            &app,
            &state,
            tpl,
            &method,
            reauth.as_ref(),
            &conn_id,
            task.as_deref(),
            create_task,
            &cancel,
        );
        // 必须清掉：留着的话界面一直停在「绑定中」，更新安装也会一直判忙碌
        *state.bind.lock().unwrap_or_else(|e| e.into_inner()) = None;
        // 新建的任务 id 要带回给界面；从任务卡片进来的，带回的就是那个任务
        let created = result
            .as_ref()
            .ok()
            .and_then(|(_, _, created)| created.clone());
        let task = task.or(created);
        let payload = match &result {
            Ok((ok, receipt, _)) => json!({
                "ok": true,
                "template": tpl.id,
                "site": tpl.label,
                "connection": conn_id,
                "account": ok.account_label,
                "login_method": ok.login_method,
                "captured": ok.captured,
                "receipt": receipt,
                "reauth": reauth.is_some(),
                "task": task,
                "created": create_task,
            }),
            Err(e) => json!({
                "ok": false,
                "error": e,
                "template": tpl.id,
                "site": tpl.label,
                "reauth": reauth.is_some(),
                "task": task,
            }),
        };
        let _ = app.emit("site-bind-complete", payload);
    });
    Ok(())
}

/// 绑定的主体：等用户登录 → 写入授权记录 → 把这次登录的结果记进登记与日志。
#[allow(clippy::too_many_arguments)]
fn run_bind(
    app: &AppHandle,
    state: &AppState,
    tpl: &'static SiteTemplate,
    method: &str,
    reauth: Option<&crate::config::SiteConnection>,
    conn_id: &str,
    task: Option<&str>,
    create_task: bool,
    cancel: &AtomicBool,
) -> Result<(BindSuccess, CheckinOutcome, Option<String>), String> {
    let profile_dir = browser::profile_dir(&state.data_dir, conn_id);
    let lock = state.profile_lock(conn_id);
    let _lease = try_acquire(&lock, Duration::from_secs(30))
        .ok_or("站点会话正被占用（可能正在执行签到），请稍后再试")?;

    // 这里**不**提前留配置快照：绑定要等用户最多十分钟，这期间配置可能已经被
    // 改过。写授权记录时重新读最新配置（见 `save_connection`）。
    let bound = bind(&mut BindOptions {
        tpl,
        profile_dir: &profile_dir,
        method_id: method.to_string(),
        reauth_for: reauth,
        cancel,
        headless: false,
        // 登录由用户在窗口里完成，应用不代替用户操作
        on_ready: None,
    });
    if bound.is_err() && reauth.is_none() {
        // 首次绑定没有成功：这个配置目录是刚为它建的，里面只可能有输了一半的
        // 登录，留着只会占地方。重新授权失败时不动 —— 目录里是还能用的旧会话。
        if let Err(e) = browser::remove_profile(&state.data_dir, conn_id) {
            log::warn!("绑定未成功，清理浏览器配置目录失败: {e}");
        }
    }
    let ok = bound?;

    // 浏览器已经关掉，会话锁可以放了：下面要拿执行锁，而锁的顺序是
    // 执行锁 → 会话锁。拿着会话锁去等执行锁会和一个正在跑的签到互相干等。
    drop(_lease);
    let receipt = ok.receipt.clone();
    let (conn, created) = match save_connection(
        state,
        tpl,
        &ok,
        conn_id,
        reauth.is_some(),
        task,
        create_task,
    ) {
        Ok(saved) => saved,
        Err(e) => {
            // 授权记录没写成。第一次绑定留下的浏览器目录里是刚登录的会话，而
            // 连接 id 每次绑定都是新的，没有记录引用它，以后谁也不会来清理
            if reauth.is_none()
                && let Err(err) = browser::remove_profile(&state.data_dir, conn_id)
            {
                log::warn!("授权记录没写成，浏览器配置目录也没删掉，会话可能还在磁盘上: {err}");
            }
            return Err(e);
        }
    };
    // 可能恢复了被暂停的任务，下次执行时间随之变化
    refresh_tray_title(app);

    // 绑定这次登录可能已经领了当天的额度：写进登记，当天的自动重登据此跳过；
    // 也写一条运行记录，让「首次绑定就到账」在日志里对得上。
    // 登记是「读出 → 改 → 写回」，与正在执行的签到共用同一个文件：必须排在
    // 执行锁后面，否则两边同时写会丢掉其中一边。
    let _run = state.run_lock.lock().unwrap_or_else(|e| e.into_inner());
    crate::checkin::execute::record_binding(
        &state.data_dir,
        tpl,
        &conn,
        &receipt,
        chrono::Local::now(),
    );
    let result = CheckinResult {
        site: tpl.label.clone(),
        template_id: tpl.id.clone(),
        template_version: tpl.version,
        adapter_version: ADAPTER_VERSION.to_string(),
        login_method: ok.login_method.clone(),
        account: ok.account_label.clone(),
        business_day: chrono::Local::now().format("%Y-%m-%d").to_string(),
        outcome: receipt.clone(),
        elapsed_ms: 0,
    };
    // 从「新建签到任务」进来的，这次登录记在新建的那个任务名下
    let task_id = task
        .or(created.as_deref())
        .unwrap_or("__bind__")
        .to_string();
    let record = crate::run_log::make_checkin_record(
        &task_id,
        &format!("{} 账号绑定", tpl.label),
        "绑定",
        &result,
    );
    let _ = crate::run_log::append(&state.data_dir, record);
    Ok((ok, receipt, created))
}

/// 把绑定结果写成授权记录。读的是**此刻**的配置。
///
/// 绑定等了用户最多十分钟，这期间配置可能已经被改过（改任务、加账号、暂停别的
/// 任务……）。所以这里重新读、原地改，不拿调用方手上的任何快照 —— 用旧快照整体
/// 写回，会把这期间的所有改动一并抹掉。
///
/// 重新授权：恢复因这个授权被暂停的任务（「授权后继续定时执行」）。
/// 首次绑定：同一个站点账号如果已经绑过，旧连接让位，引用它的任务改指向新连接。
///
/// 哪些任务会被打开是有讲究的：**只恢复被应用暂停的**。用户自己关掉的任务，
/// 绑定账号不等于同意它定时执行，开关保持原样。
///
/// `create_task`：与授权记录同一次落盘地新建一个引用它的签到任务，返回新任务的 id。
fn save_connection(
    state: &AppState,
    tpl: &'static SiteTemplate,
    ok: &BindSuccess,
    conn_id: &str,
    reauth: bool,
    task: Option<&str>,
    create_task: bool,
) -> Result<(crate::config::SiteConnection, Option<String>), String> {
    // 拿一次 guard，原地改，改完存；改完绝不回头再 lock 一次
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    // 这个任务是不是「因为授权问题被应用暂停」的。必须在下面改动授权列表之前判断
    let task_was_auto_paused = task.is_some_and(|id| {
        cfg.site_connections
            .iter()
            .any(|c| c.paused_tasks.iter().any(|paused| paused == id))
    });
    let existing = cfg
        .site_connections
        .iter()
        .find(|c| c.id == conn_id)
        .cloned();
    let paused_tasks = if reauth {
        existing
            .as_ref()
            .map(|c| c.paused_tasks.clone())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let conn = crate::config::SiteConnection {
        id: conn_id.to_string(),
        template: tpl.id.clone(),
        login_method: ok.login_method.clone(),
        account_id: ok.account_id.clone(),
        account_label: ok.account_label.clone(),
        auth_state: AUTH_OK.into(),
        user_agent: ok.user_agent.clone(),
        ua_ch: ok.ua_ch.clone(),
        bound_at: chrono::Local::now().timestamp(),
        paused_tasks: Vec::new(),
    };

    if reauth {
        match cfg.site_connections.iter_mut().find(|c| c.id == conn_id) {
            Some(slot) => *slot = conn.clone(),
            None => cfg.site_connections.push(conn.clone()),
        }
        for id in &paused_tasks {
            if let Some(t) = cfg.tasks.iter_mut().find(|t| t.id == *id) {
                t.enabled = true;
            }
        }
        log::info!(
            "重新授权完成，恢复 {} 个被暂停的签到任务",
            paused_tasks.len()
        );
    } else {
        let stale: Vec<crate::config::SiteConnection> = cfg
            .site_connections
            .iter()
            .filter(|c| c.template == tpl.id && c.account_id == ok.account_id && c.id != conn_id)
            .cloned()
            .collect();
        for old in &stale {
            for t in cfg.tasks.iter_mut() {
                if t.spec.checkin_ref().is_some_and(|(_, c)| c == old.id)
                    && let TaskSpec::SiteCheckin { connection, .. } = &mut t.spec
                {
                    *connection = conn_id.to_string();
                }
                // 同一个账号重新登录成功，就是授权恢复了：旧连接上因授权问题
                // 暂停的任务同样该回来，不能因为换了连接 id 就一直停着
                if old.paused_tasks.iter().any(|id| id == &t.id) {
                    t.enabled = true;
                }
            }
        }
        cfg.site_connections
            .retain(|c| !stale.iter().any(|old| old.id == c.id));
        cfg.site_connections.push(conn.clone());
        for old in &stale {
            // 旧连接的浏览器数据里有同一个账号的旧会话。删不掉不算绑定失败，
            // 但要留下线索：会话还留在磁盘上。
            if let Err(e) = browser::remove_profile(&state.data_dir, &old.id) {
                log::warn!(
                    "旧授权 {} 的浏览器配置目录没有删掉，会话可能还在磁盘上: {e}",
                    old.id
                );
            }
        }
    }

    // 从任务的「绑定账号 / 重新授权」入口进来：任务指向这次授权，
    // 并且只在「它是被应用暂停的」时恢复启用。判断要在上面改授权列表**之前**做：
    // 重新绑定同一账号时，记着暂停清单的旧连接已经被移走了。
    if let Some(task_id) = task
        && let Some(t) = cfg.tasks.iter_mut().find(|t| t.id == task_id)
        && let TaskSpec::SiteCheckin { connection, .. } = &mut t.spec
    {
        *connection = conn_id.to_string();
        if task_was_auto_paused {
            t.enabled = true;
        }
    }

    // 任务和授权记录写在同一份配置里：要么都在，要么都不在
    let created = create_task.then(|| {
        let id = super::task_cmds::next_task_id(&cfg, crate::config::SITE_CHECKIN_ID);
        cfg.tasks.push(config::TaskConfig {
            id: id.clone(),
            name: format!("{} 签到", tpl.label),
            enabled: true,
            schedule: config::Schedule::default_checkin(),
            spec: TaskSpec::SiteCheckin {
                template: tpl.id.clone(),
                connection: conn_id.to_string(),
            },
        });
        id
    });

    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    // guard 还在手上，直接读，不能再 lock 一次
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    Ok((conn, created))
}

#[tauri::command]
pub fn cancel_site_bind(state: State<AppState>) {
    state.bind_cancel.store(true, Ordering::SeqCst);
}

/// 解除站点授权：删掉授权记录与它的浏览器配置目录（里面的会话一并消失）。
/// 引用它的任务保留，**开关也不动**：之后显示「待授权」，重新绑定即可恢复。
///
/// 放到阻塞线程池：等会话锁、删目录都可能要几秒，同步命令跑在主线程上会把界面冻住。
#[tauri::command]
pub async fn unbind_site_account(app: AppHandle, connection: String) -> Result<(), String> {
    let done = tauri::async_runtime::spawn_blocking({
        let app = app.clone();
        let connection = connection.clone();
        move || unbind_core(&app, &connection)
    })
    .await;
    match done {
        Ok(Ok(())) => {
            refresh_tray_title(&app);
            Ok(())
        }
        Ok(Err(e)) => Err(e),
        Err(e) => Err(format!("解除授权失败: {e}")),
    }
}

fn unbind_core(app: &AppHandle, connection: &str) -> Result<(), String> {
    let state = app.state::<AppState>();
    let lock = state.profile_lock(connection);
    // 先确认没有浏览器正在用这个配置目录
    let _lease =
        try_acquire(&lock, Duration::from_secs(10)).ok_or("该站点会话正在使用中，请稍后再试")?;
    detach_connection(&state, connection)?;
    // 授权记录已经删掉。浏览器数据删不干净时会话其实还留在磁盘上，必须让用户
    // 知道并告诉他目录在哪 —— 只写一行日志等于骗他「会话已清除」。
    browser::remove_profile(&state.data_dir, connection).map_err(|e| {
        format!(
            "授权已解除，但浏览器数据没有删干净，请手动删除这个目录：{}（{e}）",
            browser::profile_dir(&state.data_dir, connection).display()
        )
    })
}

/// 解绑的配置部分：删掉授权记录。任务的开关**不动**。
///
/// 解绑之后这些任务跑不了，但也轮不到应用替用户做主：它们不进调度
/// （见 `app_state::is_schedulable`），重新绑定后自己回到时间表上。
fn detach_connection(state: &AppState, connection: &str) -> Result<(), String> {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.site_connections.retain(|c| c.id != connection);
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    // guard 还在手上，直接读，不能再 lock 一次
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkin::CheckinOutcome;

    fn tmp() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("timerbox_bindcmd_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn bound(id: &str, account: &str, paused: Vec<String>) -> crate::config::SiteConnection {
        crate::config::SiteConnection {
            id: id.into(),
            template: "agentrouter.daily-login".into(),
            login_method: "github".into(),
            account_id: account.into(),
            account_label: "ab***wxyz".into(),
            auth_state: crate::config::AUTH_NEEDS_REAUTH.into(),
            user_agent: "UA".into(),
            ua_ch: None,
            bound_at: 1,
            paused_tasks: paused,
        }
    }

    fn checkin_task(id: &str, connection: &str, enabled: bool) -> config::TaskConfig {
        config::TaskConfig {
            id: id.into(),
            name: id.into(),
            enabled,
            schedule: config::Schedule::default_checkin(),
            spec: TaskSpec::SiteCheckin {
                template: "agentrouter.daily-login".into(),
                connection: connection.into(),
            },
        }
    }

    fn success(account: &str) -> BindSuccess {
        BindSuccess {
            login_method: "github".into(),
            account_id: account.into(),
            account_label: "ab***wxyz".into(),
            user_agent: "UA/1".into(),
            ua_ch: None,
            receipt: CheckinOutcome::Unconfirmed {
                detail: String::new(),
            },
            captured: true,
        }
    }

    /// 「授权后继续定时执行」：重新授权成功后，因授权问题被暂停的任务原样恢复，
    /// 授权状态回到 ok，暂停清单清空。
    #[test]
    fn reauth_restores_tasks_paused_for_auth() {
        let dir = tmp();
        let state = AppState::new(
            dir.clone(),
            config::AppConfig {
                site_connections: vec![bound("c1", "42", vec!["t1".into(), "t2".into()])],
                tasks: vec![
                    checkin_task("t1", "c1", false),
                    checkin_task("t2", "c1", false),
                ],
                ..Default::default()
            },
        );
        let tpl = template::find("agentrouter.daily-login").unwrap();
        let (conn, _) =
            save_connection(&state, tpl, &success("42"), "c1", true, None, false).unwrap();

        assert_eq!(conn.auth_state, AUTH_OK);
        let saved = config::load(&dir);
        assert_eq!(saved.site_connections[0].auth_state, AUTH_OK);
        assert!(saved.site_connections[0].paused_tasks.is_empty());
        assert!(saved.tasks.iter().all(|t| t.enabled), "被暂停的任务应恢复");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 绑定要等用户最多十分钟，这期间配置可能已经被改过。写授权记录必须读
    /// **此刻**的配置 —— 曾经是拿绑定开始时的快照整体写回，把这期间的改动一并抹掉。
    #[test]
    fn saving_a_binding_keeps_changes_made_while_it_ran() {
        let dir = tmp();
        let state = AppState::new(dir.clone(), config::AppConfig::default());
        let tpl = template::find("agentrouter.daily-login").unwrap();

        // 绑定开始之后，用户改了东西：改任务名、加账号
        {
            let mut cfg = state.config.lock().unwrap();
            cfg.tasks[0].name = "绑定期间改的名字".into();
            cfg.accounts.push(config::Account {
                user: "13800138000".into(),
                password: "pw".into(),
                enabled: true,
            });
        }
        save_connection(&state, tpl, &success("7"), "c9", false, None, false).unwrap();

        let saved = config::load(&dir);
        assert_eq!(
            saved.tasks[0].name, "绑定期间改的名字",
            "绑定期间的改动不能被抹掉"
        );
        assert_eq!(saved.accounts.len(), 1, "绑定期间加的账号不能丢");
        assert_eq!(saved.site_connections.len(), 1, "新授权要写进去");
        // 内存里的配置是同一份：界面读的是它
        let live = state.config.lock().unwrap().clone();
        assert_eq!(live.site_connections.len(), 1);
        assert_eq!(live.tasks[0].name, "绑定期间改的名字");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 「新建签到任务」：任务随授权记录同一次落盘。以前由界面收到绑定完成的事件后
    /// 再建 —— 主窗口在绑定期间被关掉时事件没人收，授权建好了却没有任务。
    #[test]
    fn a_binding_can_land_its_new_task_in_the_same_save() {
        let dir = tmp();
        let state = AppState::new(dir.clone(), config::AppConfig::default());
        let tpl = template::find("agentrouter.daily-login").unwrap();

        let (conn, created) =
            save_connection(&state, tpl, &success("7"), "c9", false, None, true).unwrap();

        assert_eq!(created.as_deref(), Some("site-checkin"));
        let saved = config::load(&dir);
        let task = saved
            .tasks
            .iter()
            .find(|t| t.id == "site-checkin")
            .expect("新任务要落盘");
        assert!(task.enabled);
        assert_eq!(
            task.spec.checkin_ref(),
            Some(("agentrouter.daily-login", conn.id.as_str()))
        );
        assert_eq!(saved.site_connections[0].id, "c9");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 首次绑定到同一个站点账号：旧连接让位，引用它的任务改指向新连接。
    #[test]
    fn rebinding_the_same_account_repoints_its_tasks() {
        let dir = tmp();
        let state = AppState::new(
            dir.clone(),
            config::AppConfig {
                site_connections: vec![bound("old", "42", Vec::new())],
                tasks: vec![checkin_task("t1", "old", true)],
                ..Default::default()
            },
        );
        let tpl = template::find("agentrouter.daily-login").unwrap();
        save_connection(&state, tpl, &success("42"), "new", false, None, false).unwrap();

        let saved = config::load(&dir);
        assert_eq!(saved.site_connections.len(), 1, "同一账号只保留一条授权");
        assert_eq!(saved.site_connections[0].id, "new");
        assert_eq!(
            saved.tasks[0].spec.checkin_ref(),
            Some(("agentrouter.daily-login", "new"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 同一个账号重新登录成功，就是授权恢复了：旧连接上因授权问题暂停的任务
    /// 也要回来，不能因为换了个连接 id 就一直停着。
    #[test]
    fn rebinding_the_same_account_restores_tasks_paused_on_the_old_connection() {
        let dir = tmp();
        let state = AppState::new(
            dir.clone(),
            config::AppConfig {
                site_connections: vec![bound("old", "42", vec!["t1".into()])],
                tasks: vec![checkin_task("t1", "old", false)],
                ..Default::default()
            },
        );
        let tpl = template::find("agentrouter.daily-login").unwrap();
        save_connection(&state, tpl, &success("42"), "new", false, None, false).unwrap();

        let saved = config::load(&dir);
        assert!(saved.tasks[0].enabled, "被应用暂停的任务应随授权恢复");
        assert_eq!(
            saved.tasks[0].spec.checkin_ref(),
            Some(("agentrouter.daily-login", "new"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 从任务的「绑定账号」入口进来：任务指向新的授权，开关**不动**。
    /// 用户自己关掉的任务，绑定账号不等于同意它定时执行 —— 以前会被悄悄打开。
    #[test]
    fn bind_started_from_a_task_repoints_it_without_flipping_its_switch() {
        let tpl = template::find("agentrouter.daily-login").unwrap();
        for enabled in [false, true] {
            let dir = tmp();
            let state = AppState::new(
                dir.clone(),
                config::AppConfig {
                    tasks: vec![checkin_task("t1", "gone", enabled)],
                    ..Default::default()
                },
            );
            save_connection(&state, tpl, &success("7"), "c9", false, Some("t1"), false).unwrap();

            let saved = config::load(&dir);
            assert_eq!(
                saved.tasks[0].enabled, enabled,
                "开关应保持用户设的样子（原值 {enabled}）"
            );
            assert_eq!(
                saved.tasks[0].spec.checkin_ref(),
                Some(("agentrouter.daily-login", "c9"))
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// 因授权问题被应用暂停的任务，从它的卡片重新授权后要恢复。
    #[test]
    fn reauth_started_from_a_paused_task_reenables_it() {
        let dir = tmp();
        let state = AppState::new(
            dir.clone(),
            config::AppConfig {
                site_connections: vec![bound("c1", "42", vec!["t1".into()])],
                tasks: vec![checkin_task("t1", "c1", false)],
                ..Default::default()
            },
        );
        let tpl = template::find("agentrouter.daily-login").unwrap();
        save_connection(&state, tpl, &success("42"), "c1", true, Some("t1"), false).unwrap();

        let saved = config::load(&dir);
        assert!(saved.tasks[0].enabled, "被应用暂停的任务应在重新授权后恢复");
        assert_eq!(
            saved.tasks[0].spec.checkin_ref(),
            Some(("agentrouter.daily-login", "c1"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 解绑不动任务的开关，但任务不再进调度：解绑后它跑不了，
    /// 留在时间表上只会在到点时白跑一趟、还顺手把任务停掉。
    #[test]
    fn unbinding_keeps_the_task_switch_but_drops_it_from_the_schedule() {
        let dir = tmp();
        let state = AppState::new(
            dir.clone(),
            config::AppConfig {
                site_connections: vec![bound("c1", "42", Vec::new())],
                tasks: vec![checkin_task("t1", "c1", true)],
                ..Default::default()
            },
        );
        {
            let cfg = state.config.lock().unwrap().clone();
            assert_eq!(
                crate::app_state::tracks_of(&cfg).len(),
                1,
                "有授权时任务在调度里"
            );
        }
        let tpl = template::find("agentrouter.daily-login").unwrap();

        detach_connection(&state, "c1").unwrap();

        let cfg = state.config.lock().unwrap().clone();
        assert!(cfg.site_connections.is_empty());
        assert!(cfg.tasks[0].enabled, "开关是用户的意图，解绑不该动它");
        assert!(
            crate::app_state::tracks_of(&cfg).is_empty(),
            "没有授权的签到任务不进调度"
        );
        assert!(
            config::load(&dir).tasks[0].enabled,
            "落盘的配置里开关也没动"
        );

        // 重新绑定后不用再去动开关，任务自己回到调度里
        save_connection(&state, tpl, &success("42"), "c9", false, Some("t1"), false).unwrap();
        let cfg = state.config.lock().unwrap().clone();
        assert_eq!(
            crate::app_state::tracks_of(&cfg).len(),
            1,
            "绑定后任务回到调度"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
