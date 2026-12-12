//! 系统集成命令：开机自启、日志文件。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。

use tauri::{AppHandle, State};

use crate::app_state::AppState;
use crate::config;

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
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.autostart = enabled;
    config::save(&state.data_dir, &cfg).map_err(|e| e.to_string())
}
/// 前端渲染异常上报。落进同一份日志，方便把「界面崩了」和「后端怎么了」对上时间。
#[tauri::command]
pub fn log_frontend_error(message: String, stack: String) {
    log::error!("前端异常: {message}\n{stack}");
}

/// 打开日志文件（不存在时先建一个空文件，避免「打开」按钮报错）。
///
/// 用系统默认编辑器打开而不是内置查看器：日志是给排查用的，用户需要能复制段落。
#[tauri::command]
pub fn open_log_file(state: State<AppState>) -> Result<(), String> {
    let path = crate::logger::log_path(&state.data_dir);
    if !path.exists() {
        let _ = std::fs::write(&path, b"");
    }
    tauri_plugin_opener::open_path(path.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| e.to_string())
}

/// 日志文件路径，供界面展示（用户手动去找时不用猜）。
#[tauri::command]
pub fn get_log_path(state: State<AppState>) -> String {
    crate::logger::log_path(&state.data_dir)
        .to_string_lossy()
        .to_string()
}

/// 前端上报「是否有未提交的输入」。
///
/// 关窗时后端据此决定销毁还是隐藏：销毁能释放整个 WebView2 进程组（约 90MB），
/// 但会丢掉 DOM 状态，包括用户刚填了一半的新增账号表单。这里让前端把事实告诉
/// 后端，而不是让前端自己 `preventDefault` —— 窗口生命周期的决策集中在一处，
/// 才不会出现「前端拦了一半、后端又销毁一次」这种互补失效。
#[tauri::command]
pub fn set_window_dirty(state: State<AppState>, dirty: bool) {
    state
        .dirty
        .store(dirty, std::sync::atomic::Ordering::SeqCst);
}
