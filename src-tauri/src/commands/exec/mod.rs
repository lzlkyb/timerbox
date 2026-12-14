//! 执行入口：任务分派、触发、托盘状态刷新。
//!
//! 手动、定时、补跑、重试、托盘「立即执行全部」都从 [`trigger_task_with`] 进入。
//! 任务类型只在这里分派；调度、日志、通知这些骨架对两种任务一视同仁。

use crate::app_state::{AppState, LastRun};
use crate::checkin::{self, CheckinOutcome, CheckinResult};
use crate::config::{self, AUTH_NEEDS_REAUTH, AppConfig, TaskConfig, TaskSpec};
use crate::run_log::{self, RunRecord};
use crate::runner::{self, AccountResult, StepParams};
use crate::scheduler::{self, PlanInstance};
use serde::Serialize;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

mod summary;

pub use summary::*;

mod recover;

mod all;

pub use all::*;
pub use recover::*;

/// 按任务类型分派（刷步）。新增刷步参数只在这里加一条分支，
/// 调度/日志/UI/补跑/重试全都复用现成骨架。
fn execute(spec: &TaskSpec, cfg: &AppConfig, data_dir: &std::path::Path) -> Vec<AccountResult> {
    let TaskSpec::ZeppStep {
        min_step,
        max_step,
        verify,
    } = spec
    else {
        return Vec::new();
    };
    runner::run_all(
        cfg,
        StepParams {
            min_step: *min_step,
            max_step: *max_step,
            verify: *verify,
        },
        data_dir,
    )
}

/// 执行指定任务。持 run_lock 防止并发；跑完写日志、更新状态、推事件。
pub fn trigger_task(app: &AppHandle, task_id: &str, trigger: &str) -> RunSummary {
    trigger_task_with(app, task_id, trigger, None)
}

/// [`trigger_task`] 的带计划实例版本：调度器用它把「这一次是哪个执行点」传进来，
/// 签到任务靠它去重。手动运行没有计划实例。
pub fn trigger_task_with(
    app: &AppHandle,
    task_id: &str,
    trigger: &str,
    plan: Option<PlanInstance>,
) -> RunSummary {
    let state = app.state::<AppState>();
    // MutexGuard<()> 不携带数据，毒化没有实际风险；一次 panic 之后不能永久拒绝执行
    let _guard: MutexGuard<()> = state.run_lock.lock().unwrap_or_else(|e| e.into_inner());

    // 安装更新进行中：安装器一接手进程就没了，这时候开一轮执行只会停在半截。
    // 标记是在同一把执行锁底下立起来的，所以拿到锁之后看它一定是准的。
    if state.installing.load(Ordering::SeqCst) {
        skip(app, task_id, trigger, "正在安装更新，本次不执行");
        return RunSummary::empty();
    }

    let cfg: AppConfig = state
        .config
        .lock()
        .map(|c| c.clone())
        .unwrap_or_else(|e| e.into_inner().clone());

    // 任务可能在触发与执行之间被删除（托盘点了"立即执行"又刚删掉）
    let Some(task) = cfg
        .tasks
        .iter()
        .find(|t| t.id == task_id && t.enabled)
        .cloned()
    else {
        skip(app, task_id, trigger, "任务不存在或已停用");
        return RunSummary::empty();
    };
    // 由云端执行的任务不在这台电脑上跑：云端按同一份计划代为执行，手动点「执行」
    // 也不例外 —— 这里再跑一遍就成了同一天签两次、刷两次步。只是没跑，不是失败，
    // 所以不写运行日志。
    if task.cloud {
        skip(
            app,
            &task.id,
            trigger,
            "这个任务由云端执行，不会在这台电脑上运行",
        );
        return RunSummary::empty();
    }
    // 签到任务的授权已经不在了（解绑过）：它跑不了，也不该因为「到点白跑一趟」
    // 被停掉。调度轨道里本来没有它，这里兜住手动与托盘的触发。
    if !crate::app_state::is_schedulable(&cfg, &task) {
        skip(app, &task.id, trigger, "站点授权已解除，绑定账号后才会执行");
        return RunSummary::empty();
    }
    let _running = mark_running(&state, &task.id, &task.name, task.spec.kind_id());

    let _ = app.emit(
        "run-start",
        serde_json::json!({ "task_id": task.id, "task_name": task.name, "trigger": trigger }),
    );

    let outcome = match &task.spec {
        TaskSpec::ZeppStep { .. } => {
            // 「有没有可用的账号」按任务类型判断：刷步看 Zepp 账号，
            // 签到看自己的站点授权 —— 只有站点账号的用户也应该能执行签到。
            if cfg.accounts.iter().filter(|a| a.enabled).count() == 0 {
                skip(app, &task.id, trigger, "没有启用的账号");
                return RunSummary::empty();
            }
            run_zepp(&state, &cfg, &task, trigger)
        }
        TaskSpec::SiteCheckin { connection, .. } => {
            run_checkin(&state, &cfg, &task, connection, trigger, plan)
        }
    };
    finish(app, &state, &task, trigger, outcome)
}

/// 触发了但没有真的执行：不写日志，只通知前端这一轮结束了。
fn skip(app: &AppHandle, task_id: &str, trigger: &str, message: &str) {
    let _ = app.emit(
        "run-complete",
        serde_json::json!({
            "task_id": task_id, "trigger": trigger, "success": 0, "failed": 0, "results": [],
            "message": message
        }),
    );
}

/// 登记「这个任务正在执行」，离开作用域时清掉（含提前返回与 panic 展开）。
///
/// 安装前的忙碌判定与界面上的「正在执行」都读这份登记：`last` 是上一轮的结果，
/// 任务跑着的时候它还是旧的。
struct RunningMark<'a>(&'a AppState);

impl Drop for RunningMark<'_> {
    fn drop(&mut self) {
        *self.0.running.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn mark_running<'a>(
    state: &'a AppState,
    task_id: &str,
    task_name: &str,
    kind: &str,
) -> RunningMark<'a> {
    *state.running.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(crate::app_state::RunningTask {
            task_id: task_id.to_string(),
            task_name: task_name.to_string(),
            kind: kind.to_string(),
        });
    RunningMark(state)
}

fn run_zepp(state: &AppState, cfg: &AppConfig, task: &TaskConfig, trigger: &str) -> RunOutcome {
    let results = execute(&task.spec, cfg, &state.data_dir);
    let success = results.iter().filter(|r| r.success).count();
    let failed = results.len() - success;
    let first_error = results
        .iter()
        .find(|r| !r.success)
        .map(|r| r.message.clone())
        .unwrap_or_default();
    let record = run_log::make_record(&task.id, &task.name, trigger, results.clone());
    let last = LastRun {
        time: runner::beijing_now(),
        trigger: trigger.to_string(),
        task_id: task.id.clone(),
        task_name: task.name.clone(),
        results,
        success,
        failed,
        checkin: None,
    };
    RunOutcome {
        retryable: !last.results.is_empty() && success == 0,
        retry_after: None,
        record,
        last,
        first_error,
        pause_for: None,
    }
}

fn run_checkin(
    state: &AppState,
    cfg: &AppConfig,
    task: &TaskConfig,
    connection: &str,
    trigger: &str,
    plan: Option<PlanInstance>,
) -> RunOutcome {
    // 绑定账号时会一直占着这个站点会话。等一小会儿，等不到就按「可重试」结束：
    // 本次什么都不提交，调度器稍后再来。
    let lock = state.profile_lock(connection);
    let result = match try_acquire(&lock, Duration::from_secs(20)) {
        Some(_guard) => checkin::execute::run(
            cfg,
            task,
            plan.map(checkin::execute::Origin::Plan)
                .unwrap_or(checkin::execute::Origin::Manual),
            trigger,
            &state.data_dir,
        ),
        None => busy_result(cfg, connection),
    };
    to_outcome(task, trigger, result, Some(connection))
}

/// 取一把执行互斥锁（站点会话 / 执行锁），最多等 `wait`。等不到返回 None。
///
/// 这里只借用 `lock`：守卫生效期间，它借自调用方手上的 `Arc`（`AppState::profile_lock`）
/// 或 `AppState` 本身，不会被回收。
pub fn try_acquire(lock: &Mutex<()>, wait: Duration) -> Option<MutexGuard<'_, ()>> {
    let deadline = Instant::now() + wait;
    loop {
        match lock.try_lock() {
            Ok(guard) => return Some(guard),
            // 毒化不影响：这把锁保护的是「谁在用配置目录」，毒化后这个事实依然成立
            Err(TryLockError::Poisoned(poisoned)) => return Some(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => {}
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// 一次运行收尾：写日志、更新状态栏、推事件、通知、按结论做后续动作。
fn finish(
    app: &AppHandle,
    state: &AppState,
    task: &TaskConfig,
    trigger: &str,
    run: RunOutcome,
) -> RunSummary {
    let _ = run_log::append(&state.data_dir, run.record);

    // 毒化后仍要写入，否则状态栏永远停在上一轮
    {
        let mut l = state.last.lock().unwrap_or_else(|e| e.into_inner());
        *l = Some(run.last.clone());
    }

    let _ = app.emit(
        "run-complete",
        serde_json::json!({
            "task_id": task.id,
            "task_name": task.name,
            "trigger": trigger,
            "success": run.last.success,
            "failed": run.last.failed,
            "results": run.last.results,
            "checkin": run.last.checkin,
        }),
    );
    refresh_tray_title(app);

    if let Some(result) = &run.last.checkin {
        // 成功、已签到、待确认、已跳过默认静默；
        // 待核实、需要重新授权、站点异常需要用户知道
        if result.failed() > 0 {
            crate::notify::checkin(app, result, trigger);
        }
    } else if run.last.failed > 0 {
        // 只在失败时弹系统通知：成功是常态，每天弹三次会让人关掉通知
        crate::notify::failure(
            app,
            &task.name,
            trigger,
            run.last.success,
            run.last.failed,
            &run.first_error,
        );
    }

    if let Some((connection, reason)) = &run.pause_for
        && pause_tasks_for_auth(state, connection, reason)
    {
        refresh_tray_title(app);
    }

    RunSummary {
        // 签到没有逐账号的结果列表，但确实执行了一个站点账号
        total: run.last.results.len() + usize::from(run.last.checkin.is_some()),
        success: run.last.success,
        failed: run.last.failed,
        retryable: run.retryable,
        retry_after: run.retry_after,
    }
}

/// 用户确认已经去站点核对过某一天的签到结果
/// （清单见 [`crate::checkin::execute::unverified`]）。
///
/// 放到阻塞线程池：登记是「读出 → 改 → 写回」，要排在执行锁后面，
/// 而等锁的时候不能占着主线程。
#[tauri::command]
pub async fn acknowledge_checkin(app: AppHandle, key: String) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _run = state.run_lock.lock().unwrap_or_else(|e| e.into_inner());
        checkin::execute::acknowledge(&state.data_dir, &key)
    })
    .await
    .map_err(|e| format!("确认失败: {e}"))
}

/// 刷新托盘标题与提示：显示最近结果 + 下次执行时间。
///
/// 托盘图标保持固定（不叠加运行中/失败状态点）：状态点在小尺寸托盘里辨识度低，
/// 而「上次结果」已经在 tooltip 和界面状态栏里写清楚了。
///
/// # 为什么写托盘要另起线程
///
/// `tray.set_title` / `set_tooltip` 在 macOS 上是**同步回主线程**的：tauri 的
/// `run_item_main_thread!` 先 `run_on_main_thread()` 投递，再 `rx.recv()` 等主线程
/// 把活干完（见 `tauri/src/menu/mod.rs`）。于是出现这类互等：
///
/// - 后台线程刚跑完一个任务，手握执行锁走进来要写托盘 → 卡在 `rx.recv()`；
/// - 主线程正在跑同步命令 `get_status`（每 30 秒一次，前端收到 `run-complete`
///   也会立刻刷一次）→ 它要读 `last` / `config` / `sched` / `running`；
/// - 两边的锁一旦有一把重叠，就谁都不动。窗口标题栏变「未响应」。
///
/// Windows 上不显现，是因为那边的托盘写入不需要回主线程。所以症状只在 mac 复现，
/// 而「全部执行」几乎必中：一次批量跑完好几个任务，`finish` 每个都要刷一次托盘，
/// 撞上那 30 秒一次的轮询只是时间问题。
///
/// 两道保险，缺一不可：
/// 1. 锁只包住「读一份快照」，算字符串与写托盘都在锁外；
/// 2. 写托盘再挪到独立线程 —— 调用方可能正握着执行锁或配置锁，它们在别的路径上
///    也是主线程要的。放到独立线程后，最坏只是那个线程多等一会儿，谁都不会被拖住。
pub fn refresh_tray_title(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let next = next_run_text(&state);
    let summary = tray_summary(&state);

    let Some(tray) = app.tray_by_id("main-tray") else {
        return;
    };
    // `TrayIcon` 是 Send + Sync（tauri 显式实现），可以直接交给别的线程。
    std::thread::spawn(move || {
        let _ = tray.set_title(Some(&format!("TimerBox · {next}")));
        let _ = tray.set_tooltip(Some(&format!("{next}\n{summary}")));
    });
}

/// tooltip 的第二行：上一轮结果。**返回时 `last` 锁一定已经放开**。
///
/// 单独抽出来是为了能写测试钉住这一点：这个函数的返回值一旦被拼进字符串，
/// 调用方接下来就要去写托盘，而写托盘在 macOS 上会同步等主线程 —— 主线程又要
/// 这把锁。少放一次就是一次「未响应」。
fn tray_summary(state: &AppState) -> String {
    let last = state.last.lock().unwrap_or_else(|e| e.into_inner());
    match &*last {
        Some(x) => {
            let verdict = match &x.checkin {
                // 签到看核验结论，「成功 1 / 失败 0」对「待确认」说不清
                Some(c) => c.outcome.label().to_string(),
                None => format!("成功{}/失败{}", x.success, x.failed),
            };
            format!("上次 {} · {} {}", x.task_name, x.time, verdict)
        }
        None => "尚未执行".to_string(),
    }
}

#[cfg(test)]
mod tests;
