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
    // 锁中毒也得拿到旧配置：跳过回填等于把密码和站点授权一起抹掉。
    let mut old = state.config.lock().unwrap_or_else(|e| e.into_inner());
    config::merge_missing_passwords(&mut cfg, &old);
    // 站点授权只经专用命令（绑定/解绑）增删。前端回传的是它手上的整份配置，
    // 可能已经落后于后端：照单全收会把刚绑好的授权、或刚被标记的「需重新授权」
    // 用旧快照盖掉。
    cfg.site_connections = old.site_connections.clone();
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())?;
    *old = cfg.clone();
    drop(old);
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
