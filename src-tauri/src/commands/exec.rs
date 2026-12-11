//! 执行入口：任务分派、触发、托盘状态刷新。
//!
//! 从 `commands.rs` 单文件拆出，纯搬移，逻辑未改。

use serde::Serialize;
use std::sync::MutexGuard;
use tauri::{AppHandle, Emitter, Manager};

use crate::app_state::{AppState, LastRun};
use crate::config::{AppConfig, TaskSpec};
use crate::run_log::{self, RunRecord};
use crate::runner::{self, AccountResult, StepParams};
use crate::scheduler;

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
        let _ = app.emit(
            "run-start",
            serde_json::json!({ "task_id": task_id, "trigger": trigger }),
        );
        let _ = app.emit(
            "run-complete",
            serde_json::json!({
                "task_id": task_id, "trigger": trigger, "success": 0, "failed": 0, "results": [],
                "message": "任务不存在或已停用"
            }),
        );
        return RunSummary {
            total: 0,
            success: 0,
            failed: 0,
        };
    };

    if cfg.accounts.iter().filter(|a| a.enabled).count() == 0 {
        let _ = app.emit(
            "run-start",
            serde_json::json!({ "task_id": task_id, "trigger": trigger }),
        );
        let _ = app.emit(
            "run-complete",
            serde_json::json!({
                "task_id": task_id, "trigger": trigger, "success": 0, "failed": 0, "results": [],
                "message": "没有启用的账号"
            }),
        );
        return RunSummary {
            total: 0,
            success: 0,
            failed: 0,
        };
    }

    let _ = app.emit(
        "run-start",
        serde_json::json!({ "task_id": task_id, "task_name": task.name, "trigger": trigger }),
    );

    let results = execute(&task.spec, &cfg, &state.data_dir);
    let record: RunRecord = run_log::make_record(&task.id, &task.name, trigger, results.clone());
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

    let mut total = RunSummary {
        total: 0,
        success: 0,
        failed: 0,
    };
    for id in ids {
        let s = trigger_task(app, &id, trigger);
        total.total += s.total;
        total.success += s.success;
        total.failed += s.failed;
    }
    total
}

/// 刷新托盘标题与提示：显示最近结果 + 下次执行时间。
///
/// 托盘图标保持固定（不叠加运行中/失败状态点）：状态点在小尺寸托盘里辨识度低，
/// 而「上次结果」已经在 tooltip 和界面状态栏里写清楚了。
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
