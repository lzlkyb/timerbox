//! 状态查询与运行日志命令。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。
//! 之后因「由云端执行」改过一处：时间表空着时「下次执行」的文案（见 `exec::next_run_text`）。

use tauri::{AppHandle, Manager, State};

use crate::app_state::AppState;
use crate::run_log::{self, RunRecord};
use crate::scheduler;

/// 界面状态快照。
///
/// 这个命令每 30 秒被调一次，`run-complete` 后前端还会立刻再调一次，而它要读签到
/// 台账（磁盘）并依次抢 config / last / running / bind 四把锁。Tauri 2 的**同步**
/// 命令直接跑在命令线程上，macOS 那侧就是主线程，所以它慢一点，整个窗口的按钮都
/// 在排队。做成 `async` + `spawn_blocking`，磁盘和锁都在阻塞线程池里等。
#[tauri::command]
pub async fn get_status(app: AppHandle) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || status_snapshot(&app.state::<AppState>()))
        .await
        .map_err(|e| e.to_string())?
}

fn status_snapshot(state: &AppState) -> Result<serde_json::Value, String> {
    let next = super::exec::next_run_text(state);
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
    // 绑定账号期间界面要显示「请在弹出的窗口里完成登录」
    let binding = state.bind.lock().unwrap_or_else(|e| e.into_inner()).clone();
    // 此刻在跑的任务：界面上的「正在执行」读它，不靠配对开始/结束事件 ——
    // 没有可运行的任务时一次事件都不会发，配对会让转圈永远停不下来
    let running = state
        .running
        .lock()
        .map(|r| r.clone())
        .map_err(|e| e.to_string())?;
    // 还需要人去站点核对的签到：通知只弹一次，界面上要能一直提醒到用户确认为止
    let unverified = {
        let cfg = state
            .config
            .lock()
            .map(|c| c.clone())
            .map_err(|e| e.to_string())?;
        crate::checkin::execute::unverified(&state.data_dir, &cfg, chrono::Local::now())
    };
    // 读配置时出的状况。读不出来时配置只是个替身、修改存不上：界面必须把这件事
    // 摆在明处，而不是等用户改完才发现没保存
    let config_notes: Vec<String> = state
        .config_notes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|n| n.describe())
        .collect();
    let config_readonly = crate::config::readonly(&state.data_dir);
    Ok(serde_json::json!({
        "next_run": next,
        "last": last,
        "tasks": per_task,
        "binding": binding,
        "running": running,
        "unverified": unverified,
        "config_notes": config_notes,
        "config_readonly": config_readonly,
    }))
}

#[tauri::command]
pub fn get_logs(state: State<AppState>) -> Result<Vec<RunRecord>, String> {
    Ok(run_log::load(&state.data_dir))
}

#[tauri::command]
pub fn clear_logs(state: State<AppState>) -> Result<(), String> {
    run_log::clear(&state.data_dir).map_err(|e| e.to_string())?;
    // 日志清空后状态条不应再显示上一轮结果
    *state.last.lock().unwrap_or_else(|e| e.into_inner()) = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    /// 守住 `get_status` 的执行位置：Tauri 2 的同步命令直接跑在命令线程上
    /// （macOS 即主线程），一旦有人把它改回 `pub fn`，读台账的磁盘 IO 和四把锁
    /// 就重新回到主线程，界面又会在状态刷新时整体卡顿。这条不测行为，只测结构 ——
    /// 行为层面的代价（卡几百毫秒）在单测里根本看不出来。
    #[test]
    fn get_status_stays_off_the_command_thread() {
        let src = include_str!("status_cmds.rs");
        let body = src
            .split("pub async fn get_status")
            .nth(1)
            .expect("get_status 应当是 async：同步命令跑在命令线程（macOS 主线程）上");
        let head = &body[..body.find("fn status_snapshot").unwrap_or(body.len())];
        assert!(
            head.contains("spawn_blocking"),
            "get_status 必须把磁盘与锁操作丢进阻塞线程池"
        );
    }
}
