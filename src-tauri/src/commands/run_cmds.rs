//! 手动执行命令（立即执行某个/全部任务）。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。

use tauri::{AppHandle, Manager};

use super::exec::{batch_ids, trigger_selection, trigger_task};

/// 立即执行某个任务。
#[tauri::command]
pub fn run_task(app: AppHandle, task_id: String) {
    // 必须挪到后台线程：同步命令会占住这次 IPC 调用直到所有账号跑完（几十秒），
    // 期间前端其它 invoke 只能排队。前端靠 run-start / run-complete 事件更新状态。
    std::thread::spawn(move || {
        trigger_task(&app, &task_id, "手动");
    });
}

#[tauri::command]
pub async fn preview_run_now(app: AppHandle) -> Vec<String> {
    let state = app.state::<crate::app_state::AppState>();
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    batch_ids(&cfg, None)
}

/// 只派发用户预览时看到且目前仍可调度的本机任务。
#[tauri::command]
pub fn run_now(app: AppHandle, task_ids: Vec<String>) {
    std::thread::spawn(move || {
        trigger_selection(&app, "手动", Some(&task_ids));
    });
}
