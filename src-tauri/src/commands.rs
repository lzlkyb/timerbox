//! Tauri IPC 命令层：前端所有操作入口。
//! 统一触发函数 trigger_task 供手动/定时/托盘共用，按任务类型分派到具体执行器。

use serde::Serialize;
use std::sync::MutexGuard;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::app_state::{AppState, LastRun};
use crate::config::{self, Account, AppConfig, TaskConfig, TaskSpec};
use crate::run_log::{self, RunRecord};
use crate::runner::{self, AccountResult, StepParams};
use crate::scheduler;
use crate::token_cache;
use crate::zepp::auth;

/// 统一执行入口的返回：调度器据此决定是否安排失败重试。
#[derive(Debug, Clone, Copy, Serialize)]
pub struct RunSummary {
    pub total: usize,
    pub success: usize,
    pub failed: usize,
}

/// 按任务类型分派。新增任务类型只在这里加一条分支，
/// 调度/日志/UI/补跑/重试全都复用现成骨架。
fn execute(spec: &TaskSpec, cfg: &AppConfig, data_dir: &std::path::Path) -> Vec<AccountResult> {
    match spec {
        TaskSpec::ZeppStep {
            min_step,
            max_step,
            verify,
        } => runner::run_all(
            cfg,
            StepParams {
                min_step: *min_step,
                max_step: *max_step,
                verify: *verify,
            },
            data_dir,
        ),
    }
}

/// 执行指定任务。持 run_lock 防止并发；跑完写日志、更新状态、推事件。
pub fn trigger_task(app: &AppHandle, task_id: &str, trigger: &str) -> RunSummary {
    let state = app.state::<AppState>();
    // MutexGuard<()> 不携带数据，毒化没有实际风险；一次 panic 之后不能永久拒绝执行
    let _guard: MutexGuard<()> = state.run_lock.lock().unwrap_or_else(|e| e.into_inner());

    let cfg: AppConfig = state
        .config
        .lock()
        .map(|c| c.clone())
        .unwrap_or_else(|e| e.into_inner().clone());

    // 任务可能在触发与执行之间被删除（托盘点了"立即执行"又刚删掉）
    let Some(task) = cfg.tasks.iter().find(|t| t.id == task_id && t.enabled) else {
        let _ = app.emit("run-start", serde_json::json!({ "task_id": task_id, "trigger": trigger }));
        let _ = app.emit("run-complete", serde_json::json!({
            "task_id": task_id, "trigger": trigger, "success": 0, "failed": 0, "results": [],
            "message": "任务不存在或已停用"
        }));
        return RunSummary { total: 0, success: 0, failed: 0 };
    };

    if cfg.accounts.iter().filter(|a| a.enabled).count() == 0 {
        let _ = app.emit("run-start", serde_json::json!({ "task_id": task_id, "trigger": trigger }));
        let _ = app.emit("run-complete", serde_json::json!({
            "task_id": task_id, "trigger": trigger, "success": 0, "failed": 0, "results": [],
            "message": "没有启用的账号"
        }));
        return RunSummary { total: 0, success: 0, failed: 0 };
    }

    let _ = app.emit(
        "run-start",
        serde_json::json!({ "task_id": task_id, "task_name": task.name, "trigger": trigger }),
    );

    let results = execute(&task.spec, &cfg, &state.data_dir);
    let record: RunRecord =
        run_log::make_record(&task.id, &task.name, trigger, results.clone());
    let _ = run_log::append(&state.data_dir, record);

    let success = results.iter().filter(|r| r.success).count();
    let failed = results.len() - success;
    let last = LastRun {
        time: runner::beijing_now(),
        trigger: trigger.to_string(),
        task_id: task.id.clone(),
        task_name: task.name.clone(),
        results: results.clone(),
        success,
        failed,
    };
    // 毒化后仍要写入，否则状态栏永远停在上一轮
    {
        let mut l = state.last.lock().unwrap_or_else(|e| e.into_inner());
        *l = Some(last);
    }

    let _ = app.emit(
        "run-complete",
        serde_json::json!({
            "task_id": task.id,
            "task_name": task.name,
            "trigger": trigger,
            "success": success,
            "failed": failed,
            "results": results,
        }),
    );
    refresh_tray_title(app);

    if failed > 0 {
        // 只在失败时弹系统通知：成功是常态，每天弹三次会让人关掉通知
        let first_error = results
            .iter()
            .find(|r| !r.success)
            .map(|r| r.message.clone())
            .unwrap_or_default();
        crate::notify::failure(app, &task.name, trigger, success, failed, &first_error);
    }

    RunSummary {
        total: results.len(),
        success,
        failed,
    }
}

/// 执行所有「有启用账号」的任务。托盘「立即执行全部」用。
pub fn trigger_all(app: &AppHandle, trigger: &str) -> RunSummary {
    let ids: Vec<String> = {
        let state = app.state::<AppState>();
        let cfg = state
            .config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_else(|e| e.into_inner().clone());
        cfg.tasks
            .iter()
            .filter(|t| t.enabled)
            .map(|t| t.id.clone())
            .collect()
    };

    let mut total = RunSummary { total: 0, success: 0, failed: 0 };
    for id in ids {
        let s = trigger_task(app, &id, trigger);
        total.total += s.total;
        total.success += s.success;
        total.failed += s.failed;
    }
    total
}

/// 刷新托盘标题：显示最近结果 + 下次执行时间。
pub fn refresh_tray_title(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let next = scheduler::next_run_label(state.sched.next_run_ts());
    let summary = match state.last.lock() {
        Ok(l) => match &*l {
            Some(x) => format!(
                "上次 {} · {} 成功{}/失败{}",
                x.task_name, x.time, x.success, x.failed
            ),
            None => "尚未执行".to_string(),
        },
        Err(_) => String::new(),
    };
    if let Some(tray) = app.tray_by_id("main-tray") {
        let _ = tray.set_title(Some(&format!("TimerBox · {}", next)));
        let _ = tray.set_tooltip(Some(&format!("{}\n{}", next, summary)));
    }
}

// ---------- 前端命令 ----------

#[tauri::command]
pub fn get_config(state: State<AppState>) -> Result<AppConfig, String> {
    let mut cfg = state.config.lock().map(|c| c.clone()).map_err(|e| e.to_string())?;
    // 密码不出后端：前端只需要知道「设过没有」，明文经 IPC 进 DOM 等于把凭据摊在界面上。
    // 保存时 password 为空代表「不修改」，由 save_config 从内存配置里补回。
    for a in &mut cfg.accounts {
        a.password.clear();
    }
    Ok(cfg)
}

#[tauri::command]
pub fn save_config(
    app: AppHandle,
    state: State<AppState>,
    mut cfg: AppConfig,
) -> Result<(), String> {
    // 后端是最后一道闸：前端的输入约束可能被绕过，也可能是旧版本前端
    config::sanitize(&mut cfg)?;
    // 前端拿不到密码（get_config 已清空），回传空串表示「不修改」。
    // 不补回旧值的话，任何一次保存（改步数、改时间）都会把密码抹成空。
    if let Ok(old) = state.config.lock() {
        config::merge_missing_passwords(&mut cfg, &old);
    }
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    if let Ok(mut c) = state.config.lock() {
        *c = cfg.clone();
    }
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    // 自启开关跟着配置走：注册表项可能指向旧 exe（debug→release），每次保存都重写一遍
    apply_autostart(&app, cfg.autostart);
    refresh_tray_title(&app);
    Ok(())
}

/// 按期望状态写入/清除开机自启。失败只记日志，不影响配置保存。
fn apply_autostart(app: &AppHandle, enabled: bool) {
    use tauri_plugin_autostart::ManagerExt;
    let auto = app.autolaunch();
    let result = if enabled { auto.enable() } else { auto.disable() };
    if let Err(e) = result {
        eprintln!("[autostart] 设置失败 enabled={enabled}: {e}");
    }
}

/// 立即执行某个任务。
#[tauri::command]
pub fn run_task(app: AppHandle, task_id: String) {
    // 必须挪到后台线程：同步命令会占住这次 IPC 调用直到所有账号跑完（几十秒），
    // 期间前端其它 invoke 只能排队。前端靠 run-start / run-complete 事件更新状态。
    std::thread::spawn(move || {
        trigger_task(&app, &task_id, "手动");
    });
}

/// 立即执行全部启用任务。
#[tauri::command]
pub fn run_now(app: AppHandle) {
    std::thread::spawn(move || {
        trigger_all(&app, "手动");
    });
}

/// 单独设置某账号密码。密码不走 get_config，只能单向写入。
#[tauri::command]
pub fn set_password(state: State<AppState>, user: String, password: String) -> Result<(), String> {
    if password.is_empty() {
        return Err("密码不能为空".into());
    }
    let target = auth::normalize_user(user.trim());
    let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
    let acc = cfg
        .accounts
        .iter_mut()
        .find(|a| a.user == target || a.user == user)
        .ok_or_else(|| "账号不存在".to_string())?;
    acc.password = password;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn get_status(state: State<AppState>) -> Result<serde_json::Value, String> {
    let next = scheduler::next_run_label(state.sched.next_run_ts());
    let last = state.last.lock().map(|l| l.clone()).map_err(|e| e.to_string())?;
    // 每个任务各自的下次执行时间：任务卡片上要分别显示
    let per_task: Vec<serde_json::Value> = state
        .sched
        .next_run_map()
        .into_iter()
        .map(|(id, ts)| {
            serde_json::json!({
                "task_id": id,
                "next_run": scheduler::next_run_label(ts),
                "has_retry": state.sched.has_pending_retry(&id),
            })
        })
        .collect();
    Ok(serde_json::json!({ "next_run": next, "last": last, "tasks": per_task }))
}

#[tauri::command]
pub fn get_logs(state: State<AppState>) -> Result<Vec<RunRecord>, String> {
    Ok(run_log::load(&state.data_dir))
}

#[tauri::command]
pub fn clear_logs(state: State<AppState>) -> Result<(), String> {
    run_log::clear(&state.data_dir).map_err(|e| e.to_string())?;
    // 日志清空后状态条不应再显示上一轮结果
    if let Ok(mut l) = state.last.lock() {
        *l = None;
    }
    Ok(())
}

#[tauri::command]
pub fn add_account(state: State<AppState>, user: String, password: String) -> Result<(), String> {
    let trimmed = user.trim();
    if trimmed.is_empty() {
        return Err("账号不能为空".into());
    }
    if password.is_empty() {
        return Err("密码不能为空".into());
    }
    // 统一成规范写法，避免 13800138000 与 +8613800138000 被当成两个账号
    let user = auth::normalize_user(trimmed);
    let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
    if cfg.accounts.iter().any(|a| a.user == user) {
        return Err("账号已存在".into());
    }
    cfg.accounts.push(Account {
        user,
        password,
        enabled: true,
    });
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn remove_account(state: State<AppState>, user: String) -> Result<(), String> {
    let target = auth::normalize_user(user.trim());
    {
        let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
        cfg.accounts
            .retain(|a| a.user != target && a.user != user);
        config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    }
    // 账号删掉后，token 缓存里的 app_token 也要清干净，否则凭据仍留在磁盘上
    let mut tokens = token_cache::load(&state.data_dir);
    let mut hit = tokens.remove(&target).is_some();
    hit |= tokens.remove(&user).is_some();
    if hit {
        let _ = token_cache::save(&state.data_dir, &tokens);
    }
    Ok(())
}

#[tauri::command]
pub fn set_account_enabled(
    state: State<AppState>,
    user: String,
    enabled: bool,
) -> Result<(), String> {
    let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
    if let Some(a) = cfg.accounts.iter_mut().find(|a| a.user == user) {
        a.enabled = enabled;
    }
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())
}

/// 新增任务。目前只有「刷步」一种类型，id 由后端生成，避免前端塞重名 id。
#[tauri::command]
pub fn add_task(
    app: AppHandle,
    state: State<AppState>,
    name: String,
    kind: String,
) -> Result<String, String> {
    let spec = match kind.as_str() {
        "zepp-step" => TaskSpec::ZeppStep {
            min_step: 18000,
            max_step: 25000,
            verify: true,
        },
        other => return Err(format!("未知任务类型: {other}")),
    };
    let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
    // id 用「类型-序号」，与 marker 的 v1 兼容路径（zepp-step）不冲突：
    // 第一个刷步任务沿用 zepp-step，再加的用 zepp-step-2
    let base = spec.kind_id().to_string();
    let id = if !cfg.tasks.iter().any(|t| t.id == base) {
        base
    } else {
        let mut n = 2;
        loop {
            let cand = format!("{base}-{n}");
            if !cfg.tasks.iter().any(|t| t.id == cand) {
                break cand;
            }
            n += 1;
        }
    };
    let shown = if name.trim().is_empty() {
        format!("{} {}", spec.label(), cfg.tasks.len() + 1)
    } else {
        name.trim().to_string()
    };
    cfg.tasks.push(TaskConfig {
        id: id.clone(),
        name: shown,
        enabled: true,
        schedule: config::Schedule::default(),
        spec,
    });
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    if let Ok(mut c) = state.config.lock() {
        *c = cfg.clone();
    }
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    refresh_tray_title(&app);
    Ok(id)
}

#[tauri::command]
pub fn remove_task(app: AppHandle, state: State<AppState>, task_id: String) -> Result<(), String> {
    let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
    cfg.tasks.retain(|t| t.id != task_id);
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    if let Ok(mut c) = state.config.lock() {
        *c = cfg.clone();
    }
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    refresh_tray_title(&app);
    Ok(())
}

#[tauri::command]
pub fn get_autostart(app: AppHandle) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

/// 开关自启：同时落盘到配置，否则重启后按配置又把注册表项写回去（表现为关不掉）。
#[tauri::command]
pub fn set_autostart(app: AppHandle, state: State<AppState>, enabled: bool) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt;
    let auto = app.autolaunch();
    if enabled {
        auto.enable().map_err(|e| e.to_string())?;
    } else {
        auto.disable().map_err(|e| e.to_string())?;
    }
    let mut cfg = state.config.lock().map_err(|e| e.to_string())?;
    cfg.autostart = enabled;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())
}