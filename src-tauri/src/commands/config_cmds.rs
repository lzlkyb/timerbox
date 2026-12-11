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
    let result = if enabled {
        auto.enable()
    } else {
        auto.disable()
    };
    if let Err(e) = result {
        log::error!("开机自启设置失败 enabled={enabled}: {e}");
    }
}
