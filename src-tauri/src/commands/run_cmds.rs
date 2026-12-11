//! 手动执行命令（立即执行某个/全部任务）。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。

use tauri::AppHandle;

use super::exec::{trigger_all, trigger_task};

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
