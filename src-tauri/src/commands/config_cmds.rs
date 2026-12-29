//! 配置读写命令。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。

use tauri::{AppHandle, State};

use super::exec::refresh_tray_title;
use crate::app_state::AppState;
use crate::config::{self, AppConfig};

#[tauri::command]
pub fn get_config(state: State<AppState>) -> Result<AppConfig, String> {
    let mut cfg = state
        .config
        .lock()
        .map(|c| c.clone())
        .map_err(|e| e.to_string())?;
    // 密码不出后端：前端只需要知道「设过没有」，明文经 IPC 进 DOM 等于把凭据摊在界面上。
    // 保存时 password 为空代表「不修改」，由 save_config 从内存配置里补回。
    for a in &mut cfg.accounts {
        a.password.clear();
    }
    let mut connections = std::mem::take(&mut cfg.site_connections);
    for conn in &mut connections {
        let Some(tpl) = crate::checkin::template::resolve(&cfg, &conn.template) else {
            conn.verification = Default::default();
            continue;
        };
        crate::checkin::acceptance::invalidate_if_changed(conn, &tpl);
    }
    cfg.site_connections = connections;
    Ok(cfg)
}

#[tauri::command]
pub fn save_config(app: AppHandle, state: State<AppState>, cfg: AppConfig) -> Result<(), String> {
    // 刷步任务由云端执行时，云端拿着它的整份步数设置（区间、模式、折算、上限、回读…）。
    // 记下保存前的值，稍后比较：任何一项改了都要把新的那份传给云端。
    let before: Vec<(String, Option<config::StepSettings>)> = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.tasks
            .iter()
            .map(|t| (t.id.clone(), t.spec.step_settings()))
            .collect()
    };
    let saved = save_config_core(&state, cfg)?;
    // 这些参数在这次保存里改了：把新的那份传给云端（后台线程，不占界面线程）
    for task in saved.tasks.iter().filter(|t| t.cloud) {
        let Some(settings) = task.spec.step_settings() else {
            continue;
        };
        let changed = before
            .iter()
            .find(|(id, _)| id == &task.id)
            .is_none_or(|(_, was)| *was != Some(settings));
        if changed {
            crate::cloud::creds::refresh_zepp(app.clone(), task.id.clone());
        }
    }
    // 自启开关跟着配置走：注册表项可能指向旧 exe（debug→release），每次保存都重写一遍
    apply_autostart(&app, saved.autostart);
    refresh_tray_title(&app);
    Ok(())
}

/// 保存界面回传的整份配置，返回真正落盘的那一份。
///
/// 抽出来是为了能在测试里直接跑（不依赖 AppHandle）。
pub(crate) fn save_config_core(state: &AppState, mut cfg: AppConfig) -> Result<AppConfig, String> {
    // 后端是最后一道闸：前端的输入约束可能被绕过，也可能是旧版本前端
    // 锁中毒也得拿到旧配置：跳过回填等于把密码和站点授权一起抹掉。
    let mut old = state.config.lock().unwrap_or_else(|e| e.into_inner());
    // 「由云端执行」只经 `set_task_cloud` 变更（先上传凭据，成功才置位）。界面回传的是
    // 它手上的整份配置，可能落后于后端：照单全收会把刚开启的云端执行用旧快照关掉，
    // 而服务器上的凭据还在。新建的任务不可能已经上过云，一律从关着开始。
    cfg.handoffs = old.handoffs.clone();
    cfg.daily_bindings = old.daily_bindings.clone();
    if old
        .tasks
        .iter()
        .any(|t| t.cloud && !cfg.tasks.iter().any(|n| n.id == t.id))
    {
        return Err("请先完成云端任务交接".into());
    }
    for task in &mut cfg.tasks {
        task.cloud = old.tasks.iter().any(|t| t.id == task.id && t.cloud);
    }
    // 站点、授权和人工确认由专用命令维护。防止旧窗口覆盖当日确认或替换任务目标。
    cfg.site_templates = old.site_templates.clone();
    cfg.site_connections = old.site_connections.clone();
    // AI 设置同理：由 AI 设置命令维护，界面回传的整份配置可能落后于后端
    cfg.ai = old.ai.clone();
    for task in &mut cfg.tasks {
        let saved = old.tasks.iter().find(|t| t.id == task.id);
        match (saved.map(|t| &t.spec), &task.spec) {
            (
                Some(config::TaskSpec::ZeppStep {
                    account_id: old_account,
                    ..
                }),
                config::TaskSpec::ZeppStep { account_id, .. },
            ) => {
                // 云端凭据按账号主体存：云端任务换绑等于换了一份凭据，必须先切回本机
                if saved.is_some_and(|t| t.cloud) && old_account.trim() != account_id.trim() {
                    return Err("由云端执行的刷步任务不能直接换绑账号，请先切回本机再改".into());
                }
            }
            (None, config::TaskSpec::ZeppStep { .. }) => {}
            (Some(spec), _) if spec.kind_id() == task.spec.kind_id() => task.spec = spec.clone(),
            _ => return Err("任务类型或授权已变更，请刷新后重试".into()),
        }
    }
    config::merge_account_ids(&mut cfg, &old);
    // 前端拿不到密码（get_config 已清空），回传空串表示「不修改」。
    // 必须在 sanitize 之前补回：云端刷步任务的账号检查会看密码，空密码会被误判成缺密码。
    config::merge_missing_passwords(&mut cfg, &old);
    // 必须在补回之后才校验：查的是真正要落盘的那一份（比如账号变了、已上云的任务不再满足条件）
    config::sanitize(&mut cfg)?;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    *old = cfg.clone();
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    Ok(cfg)
}

/// 按期望状态写入/清除开机自启。失败只记日志，不影响配置保存。
fn apply_autostart(app: &AppHandle, enabled: bool) {
    use tauri_plugin_autostart::ManagerExt;
    let auto = app.autolaunch();
    let result = if enabled {
        auto.enable()
    } else {
        auto.disable()
    };
    if let Err(e) = result {
        log::error!("开机自启设置失败 enabled={enabled}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Account, TaskConfig};

    fn tmp() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("timerbox_savecfg_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn account(user: &str) -> Account {
        Account {
            id: format!("acc-{user}"),
            user: user.into(),
            password: "pw".into(),
            enabled: true,
        }
    }

    /// 界面回传的是它手上的整份配置，可能落后于后端。「由云端执行」以后端为准：
    /// 旧快照关不掉它（服务器上的凭据还在），新任务也不能绕过上传直接上云。
    #[test]
    fn a_stale_config_cannot_flip_the_cloud_flag() {
        let dir = tmp();
        let mut cfg = AppConfig {
            accounts: vec![account("a@b.c")],
            ..AppConfig::with_step_fixture()
        };
        if let crate::config::TaskSpec::ZeppStep { account_id, .. } = &mut cfg.tasks[0].spec {
            *account_id = cfg.accounts[0].id.clone();
        }
        cfg.tasks[0].cloud = true;
        let state = AppState::new(dir.clone(), cfg);

        // 界面手上还是开启之前的快照：cloud 是关着的
        let mut posted = state.config.lock().unwrap().clone();
        posted.tasks[0].cloud = false;
        posted.tasks[0].name = "改了名字".into();
        posted.tasks.push(TaskConfig {
            id: "zepp-step-2".into(),
            name: "夹带的".into(),
            cloud: true,
            spec: crate::config::TaskSpec::ZeppStep {
                account_id: posted.accounts[0].id.clone(),
                step: crate::config::StepSettings::default(),
            },
            ..TaskConfig::default_zepp_step()
        });

        let saved = save_config_core(&state, posted).unwrap();
        assert!(saved.tasks[0].cloud, "云端执行不被旧快照关掉");
        assert_eq!(saved.tasks[0].name, "改了名字", "别的修改照常生效");
        assert!(!saved.tasks[1].cloud, "新任务不能绕过上传直接上云");
        assert!(config::load(&dir).tasks[0].cloud, "落盘的也是开着");
        assert_eq!(
            crate::app_state::tracks_of(&saved).len(),
            1,
            "云端任务不进时间表，新任务进了"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// AI 设置由专用命令维护：界面回传的整份配置里哪怕是默认值，也不能把它冲回去。
    #[test]
    fn a_stale_config_cannot_reset_the_ai_settings() {
        let dir = tmp();
        let cfg = AppConfig {
            accounts: vec![account("a@b.c")],
            ..AppConfig::with_step_fixture()
        };
        let state = AppState::new(dir.clone(), cfg);
        crate::agent::settings::update_core(
            &state,
            &crate::agent::AgentState::default(),
            crate::agent::settings::AiSettingsPatch {
                allow_send: Some(false),
                timeout_secs: Some(45),
                ..Default::default()
            },
        )
        .unwrap();

        // 界面手上还是改设置之前的快照：ai 字段是默认值
        let mut posted = state.config.lock().unwrap().clone();
        posted.ai = Default::default();
        posted.tasks[0].name = "改了名字".into();

        let saved = save_config_core(&state, posted).unwrap();
        assert!(!saved.ai.allow_send, "AI 设置以专用命令写入的为准");
        assert_eq!(saved.ai.timeout_secs, 45);
        assert_eq!(saved.tasks[0].name, "改了名字", "别的修改照常生效");
        assert!(!config::load(&dir).ai.allow_send, "落盘的也是改过的值");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 别的修改让已上云的任务不再满足条件：拒绝这次保存，磁盘上的配置原样不动。
    #[test]
    fn a_change_that_breaks_a_cloud_task_is_refused() {
        let dir = tmp();
        let mut cfg = AppConfig {
            accounts: vec![account("a@b.c")],
            ..AppConfig::with_step_fixture()
        };
        if let crate::config::TaskSpec::ZeppStep { account_id, .. } = &mut cfg.tasks[0].spec {
            *account_id = cfg.accounts[0].id.clone();
        }
        cfg.tasks[0].cloud = true;
        config::save(&dir, &cfg).unwrap();
        let state = AppState::new(dir.clone(), cfg);

        // 停用绑定的账号：云端任务失去执行前提
        let mut posted = state.config.lock().unwrap().clone();
        posted.accounts[0].enabled = false;
        let err = save_config_core(&state, posted).unwrap_err();
        assert!(err.contains("已停用"), "{err}");
        assert!(err.contains("请先关闭"), "{err}");
        let on_disk = config::load(&dir);
        assert!(on_disk.accounts[0].enabled, "被拒绝的保存不能落盘");
        assert!(on_disk.tasks[0].cloud);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 界面回传的配置里密码永远是空的（get_config 清空过）。保存已上云的刷步任务配置时
    /// 不能因此被误判成「缺少密码」而拒绝保存。
    #[test]
    fn saving_with_cleared_passwords_keeps_a_cloud_zepp_task_valid() {
        let dir = tmp();
        let mut cfg = AppConfig {
            accounts: vec![account("a@b.c")],
            ..AppConfig::with_step_fixture()
        };
        if let crate::config::TaskSpec::ZeppStep { account_id, .. } = &mut cfg.tasks[0].spec {
            *account_id = cfg.accounts[0].id.clone();
        }
        cfg.tasks[0].cloud = true;
        let state = AppState::new(dir.clone(), cfg);

        let mut posted = state.config.lock().unwrap().clone();
        for a in &mut posted.accounts {
            a.password.clear();
        }
        posted.tasks[0].name = "改个名字".into();
        let saved = save_config_core(&state, posted).unwrap();
        assert_eq!(saved.tasks[0].name, "改个名字");
        assert!(saved.tasks[0].cloud);
        assert_eq!(saved.accounts[0].password, "pw", "密码从旧配置补回");
        assert_eq!(config::load(&dir).accounts[0].password, "pw");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 云端刷步任务不能直接换绑账号：云端凭据按账号主体存，换绑等于换了一份凭据。
    #[test]
    fn a_cloud_zepp_task_cannot_be_rebound_to_another_account() {
        let dir = tmp();
        let mut cfg = AppConfig {
            accounts: vec![account("a@b.c"), account("other@b.c")],
            ..AppConfig::with_step_fixture()
        };
        if let crate::config::TaskSpec::ZeppStep { account_id, .. } = &mut cfg.tasks[0].spec {
            *account_id = cfg.accounts[0].id.clone();
        }
        cfg.tasks[0].cloud = true;
        let state = AppState::new(dir.clone(), cfg);

        let mut posted = state.config.lock().unwrap().clone();
        let other_id = posted.accounts[1].id.clone();
        if let crate::config::TaskSpec::ZeppStep { account_id, .. } = &mut posted.tasks[0].spec {
            *account_id = other_id;
        }
        let err = save_config_core(&state, posted).unwrap_err();
        assert!(err.contains("不能直接换绑账号"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
