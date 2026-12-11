//! 状态查询与运行日志命令。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。

use tauri::State;

use crate::app_state::AppState;
use crate::run_log::{self, RunRecord};
use crate::scheduler;

#[tauri::command]
pub fn get_status(state: State<AppState>) -> Result<serde_json::Value, String> {
    let next = scheduler::next_run_label(state.sched.next_run_ts());
    let last = state
        .last
        .lock()
        .map(|l| l.clone())
        .map_err(|e| e.to_string())?;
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
