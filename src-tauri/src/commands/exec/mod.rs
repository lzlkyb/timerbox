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
use std::sync::{Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[path = "签到提醒.rs"]
mod manual;
pub use manual::*;
#[path = "自动签到.rs"]
mod automatic;
pub use automatic::*;
#[path = "自动核对.rs"]
mod auto_recheck;
pub use auto_recheck::*;
#[path = "workbuddy_login_cmds.rs"]
mod workbuddy_login_cmds;
pub use workbuddy_login_cmds::*;
#[path = "xingchi_login_cmds.rs"]
mod xingchi_login_cmds;
pub use xingchi_login_cmds::*;
#[path = "minimax_login_cmds.rs"]
mod minimax_login_cmds;
pub use minimax_login_cmds::*;
mod summary;

pub use summary::*;

mod recover;

mod all;

pub use all::*;
pub use recover::*;

/// 按任务类型分派（刷步）。新增刷步参数只在这里加一条分支，
/// 调度/日志/UI/补跑/重试全都复用现成骨架。
fn execute(
    task: &TaskConfig,
    spec: &TaskSpec,
    cfg: &AppConfig,
    data_dir: &std::path::Path,
    force: bool,
) -> Vec<AccountResult> {
    let TaskSpec::ZeppStep { account_id, step } = spec else {
        return Vec::new();
    };
    let now = chrono::Local::now();
    runner::run_bound(
        cfg,
        account_id,
        &StepParams {
            settings: step.clone(),
            task_id: task.id.clone(),
            times: task.schedule.times.clone(),
            now,
            force,
        },
        data_dir,
    )
}

/// 执行指定任务。持 run_lock 防止并发；跑完写日志、更新状态、推事件。
pub fn trigger_task(app: &AppHandle, task_id: &str, trigger: &str) -> RunSummary {
    trigger_task_with(app, task_id, trigger, None, false)
}

/// [`trigger_task`] 的带计划实例版本：调度器用它把「这一次是哪个执行点」传进来，
/// 签到任务靠它去重。手动运行没有计划实例。
///
/// `force` 只给手动执行用：用户在弹出的二次确认里点了「仍要执行」，
/// 越过刷步任务的 `min_gap_mins` 最小间隔。定时/补跑/云端触发一律 false。
pub fn trigger_task_with(
    app: &AppHandle,
    task_id: &str,
    trigger: &str,
    plan: Option<PlanInstance>,
    force: bool,
) -> RunSummary {
    trigger_task_outcome(app, task_id, trigger, plan, force).summary
}

/// 与 [`trigger_task_with`] 相同，但同时说明这次触发有没有真的执行：
/// 被主动跳过时带上原因，调用方不需要靠「日志里有没有新记录」去猜。
pub fn trigger_task_outcome(
    app: &AppHandle,
    task_id: &str,
    trigger: &str,
    plan: Option<PlanInstance>,
    force: bool,
) -> TriggerOutcome {
    let state = app.state::<AppState>();
    // MutexGuard<()> 不携带数据，毒化没有实际风险；一次 panic 之后不能永久拒绝执行
    let _guard: MutexGuard<()> = state.run_lock.lock().unwrap_or_else(|e| e.into_inner());

    // 安装更新进行中：安装器一接手进程就没了，这时候开一轮执行只会停在半截。
    // 标记是在同一把执行锁底下立起来的，所以拿到锁之后看它一定是准的。
    if state.installing.load(Ordering::SeqCst) {
        return skipped(app, task_id, trigger, "正在安装更新，本次不执行");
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
        return skipped(app, task_id, trigger, "任务不存在或已停用");
    };
    // 由云端执行的任务不在这台电脑上跑：云端按同一份计划代为执行，手动点「执行」
    // 也不例外 —— 这里再跑一遍就成了同一天签两次、刷两次步。只是没跑，不是失败，
    // 所以不写运行日志。
    if task.cloud {
        return skipped(
            app,
            &task.id,
            trigger,
            "这个任务由云端执行，不会在这台电脑上运行",
        );
    }
    // 签到任务的授权已经不在了（解绑过）：它跑不了，也不该因为「到点白跑一趟」
    // 被停掉。调度轨道里本来没有它，这里兜住手动与托盘的触发。
    if !checkin::acceptance::eligible(&cfg, &task, plan.is_none() && trigger == "手动") {
        return skipped(
            app,
            &task.id,
            trigger,
            "站点授权或验收未完成，请在任务卡单独验证",
        );
    }
    let _running = mark_running(app, &state, &task.id, &task.name, task.spec.kind_id());

    let _ = app.emit(
        "run-start",
        serde_json::json!({ "task_id": task.id, "task_name": task.name, "trigger": trigger }),
    );

    let started = chrono::Utc::now().timestamp();
    let mut outcome = match &task.spec {
        TaskSpec::ZeppStep { account_id, .. } => {
            if let Err(reason) = cfg.zepp_account_of(account_id) {
                return skipped(app, &task.id, trigger, &reason);
            }
            run_zepp(&state, &cfg, &task, trigger, force)
        }
        TaskSpec::SiteCheckin { connection, .. } => {
            run_checkin(&state, &cfg, &task, connection, trigger, plan)
        }
        TaskSpec::DailyCheckin { site } => automatic::run(*site, &state, &task, trigger),
        TaskSpec::ManualCheckin {
            site,
            confirmed_day,
        } => {
            let Some(target) = checkin::registry::candidate(site).filter(|_| trigger != "云端触发")
            else {
                return skipped(app, &task.id, trigger, "仅支持本机预置提醒");
            };
            let day = chrono::Local::now().date_naive().to_string();
            let outcome = reminder(target, confirmed_day.as_deref(), &day);
            manual_result(&task, trigger, target, day, outcome)
        }
    };
    outcome.record.binding_id = cfg.daily_bindings.get(&task.id).cloned();
    outcome.record.connection_id = task.spec.checkin_ref().map(|(_, id)| id.to_owned());
    let performed = outcome.last.checkin.as_ref().is_some_and(|r| {
        !matches!(
            r.outcome,
            CheckinOutcome::Skipped { .. } | CheckinOutcome::Deferred { .. }
        )
    }) || outcome.last.results.iter().any(|r| !r.skipped);
    let summary = finish(app, &state, &task, trigger, outcome);
    if performed {
        crate::install_activity::executed(
            app,
            started,
            matches!(trigger, "定时" | "补跑" | "重试"),
        );
    }
    // 交接也持有 run_lock，避免请求结束后读到旧标记。
    if summary.total > 0 && trigger != "重试" {
        if let Some(plan) = plan {
            if let Some(at) = chrono::DateTime::from_timestamp(plan.slot_ts, 0) {
                let at = at.with_timezone(&chrono::Local);
                crate::marker::mark(
                    &state.data_dir,
                    task_id,
                    &at.format("%F").to_string(),
                    &at.format("%H:%M").to_string(),
                );
            }
        } else {
            // 手动/即时执行不占计划时点，不写自动标记（否则会打乱调度补跑判定），
            // 另记一笔：开启云端执行时折算成交接标记，免得同一个时点被云端重复补跑。
            let now = chrono::Local::now();
            crate::marker::mark_manual(
                &state.data_dir,
                task_id,
                &now.format("%F").to_string(),
                &now.format("%H:%M").to_string(),
            );
        }
    }
    TriggerOutcome::finished(summary)
}

/// 触发了但没有真的执行：不写日志，只通知前端这一轮结束了。
/// 返回值带着同一个原因，AI 管家据此如实告诉用户「被跳过以及为什么」。
fn skipped(app: &AppHandle, task_id: &str, trigger: &str, message: &str) -> TriggerOutcome {
    let _ = app.emit(
        "run-complete",
        serde_json::json!({
            "task_id": task_id, "trigger": trigger, "success": 0, "failed": 0, "results": [],
            "message": message
        }),
    );
    TriggerOutcome::skipped(message)
}

/// 登记「这个任务正在执行」，离开作用域时清掉（含提前返回与 panic 展开）。
///
/// 安装前的忙碌判定与界面上的「正在执行」都读这份登记：`last` 是上一轮的结果，
/// 任务跑着的时候它还是旧的。
struct RunningMark<'a>(&'a AppState, &'a AppHandle);

impl Drop for RunningMark<'_> {
    fn drop(&mut self) {
        *self.0.running.lock().unwrap_or_else(|e| e.into_inner()) = None;
        refresh_mac_status(self.1);
    }
}

fn mark_running<'a>(
    app: &'a AppHandle,
    state: &'a AppState,
    task_id: &str,
    task_name: &str,
    kind: &str,
) -> RunningMark<'a> {
    *state.running.lock().unwrap_or_else(|e| e.into_inner()) =
        Some(crate::app_state::RunningTask::new(task_id, task_name, kind));
    refresh_mac_status(app);
    RunningMark(state, app)
}

fn refresh_mac_status(app: &AppHandle) {
    if cfg!(target_os = "macos") {
        refresh_tray_title(app);
    }
}

fn run_zepp(
    state: &AppState,
    cfg: &AppConfig,
    task: &TaskConfig,
    trigger: &str,
    force: bool,
) -> RunOutcome {
    // 最小间隔：定时/补跑/重试一律跳过并记日志；手动执行只有用户确认「仍要执行」
    // 才会带着 force 进来，跳过这层直接放行（执行详情里注明越过）。
    if let TaskSpec::ZeppStep { account_id, step } = &task.spec {
        let now = chrono::Local::now();
        let last = runner::last_success_time(&state.data_dir, &task.id);
        if let Some(reason) = runner::min_gap_block(step, last, now, force) {
            let user = cfg
                .zepp_account_of(account_id)
                .map(|a| config::mask_user(&a.user))
                .unwrap_or_else(|_| "Zepp 账号".into());
            let result = AccountResult {
                user,
                success: false,
                step: None,
                cloud_step: None,
                reading: None,
                device: String::new(),
                message: format!("已跳过：{reason}"),
                elapsed_ms: 0,
                from_cache: false,
                skipped: true,
            };
            let record = run_log::make_record(&task.id, &task.name, trigger, vec![result.clone()]);
            let last = LastRun {
                time: runner::beijing_now(),
                trigger: trigger.to_string(),
                task_id: task.id.clone(),
                task_name: task.name.clone(),
                results: vec![result],
                success: 0,
                failed: 0,
                checkin: None,
            };
            return RunOutcome {
                retryable: false,
                retry_after: None,
                record,
                last,
                pause_for: None,
            };
        }
    }
    let mut results = execute(task, &task.spec, cfg, &state.data_dir, force);
    // 用户点「仍要执行」越过最小间隔的，详情里留下痕迹，事后能看出这一次不是正常定时触发的
    if force
        && let TaskSpec::ZeppStep { step, .. } = &task.spec
        && step.min_gap_mins > 0
    {
        for r in results.iter_mut().filter(|r| !r.skipped) {
            r.message.push_str(&format!(
                " · 手动越过最小间隔（{} 分钟）",
                step.min_gap_mins
            ));
        }
    }
    let success = results.iter().filter(|r| r.success).count();
    // 按规则跳过（已达上限 / 未到最小间隔等）不算失败，也不触发失败通知
    let failed = results.iter().filter(|r| !r.success && !r.skipped).count();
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
        retryable: !last.results.is_empty() && success == 0 && failed > 0,
        retry_after: None,
        record,
        last,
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
    // 定时执行成功也累计验收记录（只用于展示「本机已验证」；AgentRouter 已不再
    // 以两日证据作为调度准入）。
    if result.outcome.is_success() {
        record_verification(state, cfg, connection, &result);
    }
    to_outcome(task, trigger, result, Some(connection))
}

fn record_verification(state: &AppState, started: &AppConfig, id: &str, result: &CheckinResult) {
    let mut current = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let Some(tpl) = checkin::template::resolve(started, &result.template_id) else {
        return;
    };
    let mut cfg = current.clone();
    let Some(conn) = cfg.site_connections.iter_mut().find(|c| c.id == id) else {
        return;
    };
    // 运行中换绑的账号不能继承原账号的回执。
    if !started.site_connections.contains(conn)
        || checkin::template::resolve(&current, &result.template_id).as_ref() != Some(&tpl)
    {
        return;
    }
    let prev = conn.verification.clone();
    checkin::acceptance::record(conn, &tpl, &result.business_day);
    if conn.verification == prev {
        return;
    }
    if let Err(e) = config::save(&state.data_dir, &cfg) {
        log::warn!("签到验收进度保存失败: {e}");
        return;
    }
    *current = cfg;
    state
        .sched
        .update_tracks(crate::app_state::tracks_of(&current));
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
        if result.failed() > 0
            || matches!(result.outcome, CheckinOutcome::UserActionRequired { .. })
        {
            crate::notify::checkin(app, result, trigger);
        }
    } else if run.last.failed > 0 {
        // 只在失败时弹系统通知：成功是常态，每天弹三次会让人关掉通知
        crate::notify::failure(app, &task.name, trigger, run.last.success, run.last.failed);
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

/// 对一条「待核实 / 待确认」的签到做只读回查：只查站点今天的状态，不提交、不登录。
///
/// 查到今天已签到就把结论改成「已签到」并补一条「重新核对」日志；查不到或查不了
/// 时只回一句说明，账本不动。放到阻塞线程池：要开浏览器或等网络，还会等站点会话锁。
#[tauri::command]
pub async fn recheck_checkin(
    app: AppHandle,
    key: String,
) -> Result<checkin::execute::CheckinRecheck, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let cfg = state
            .config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_else(|e| e.into_inner().clone());
        let _run = state.run_lock.lock().unwrap_or_else(|e| e.into_inner());
        if checkin::ledger::parse_biz_key(&key)
            .is_some_and(|(site, _, _, _)| site.starts_with("daily:"))
        {
            return automatic::recheck_daily(&state, &cfg, &key);
        }
        // 站点签到：占住该授权的浏览器会话目录（与绑定/执行互斥），等一小会儿，
        // 等不到就明说，不硬开第二个浏览器抢同一个 profile。
        let conn_id = checkin::ledger::parse_biz_key(&key).and_then(|(site, account, _, _)| {
            cfg.site_connections
                .iter()
                .find(|c| c.template == site && c.account_id == account)
                .map(|c| c.id.clone())
        });
        let lock = conn_id.as_deref().map(|id| state.profile_lock(id));
        let lease = lock
            .as_ref()
            .and_then(|l| try_acquire(l, Duration::from_secs(5)));
        if conn_id.is_some() && lease.is_none() {
            return Err("站点会话正被占用（可能正在绑定或执行），请稍后再试".into());
        }
        checkin::execute::recheck_site(&state.data_dir, &cfg, &key, chrono::Local::now())
    })
    .await
    .map_err(|e| format!("重新核对失败: {e}"))?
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
///   也会立刻刷一次）→ 它要读 `last` / `config` / `sched` / `running` / `run_lock`；
/// - 两边的锁一旦有一把重叠，就谁都不动。窗口标题栏变「未响应」。
///
/// Windows 上不显现，是因为那边的托盘写入不需要回主线程。所以症状只在 mac 复现，
/// 而「全部执行」几乎必中：一次批量跑完好几个任务，`finish` 每个都要刷一次托盘，
/// 撞上那 30 秒一次的轮询只是时间问题。
///
/// 两道保险，缺一不可：
/// 1. 锁只包住「读一份快照」，算字符串与写托盘都在锁外（见下）；
/// 2. 写托盘再挪到独立线程 —— 调用方可能正握着执行锁或配置锁，它们在别的路径上
///    也是主线程要的。放到独立线程后，最坏只是那个线程多等一会儿，谁都不会被拖住。
pub fn refresh_tray_title(app: &AppHandle) {
    // 只排刷新请求。等到实际写入前再读状态，避免旧请求覆盖刚结束的任务。
    if let Some(worker) = tray_worker() {
        match worker.try_send(app.clone()) {
            Ok(()) | Err(std::sync::mpsc::TrySendError::Full(_)) => return,
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {}
        }
    }
    let app = app.clone();
    let _ = std::thread::Builder::new().spawn(move || write_tray(&app));
}

fn tray_title(state: &AppState, next: &str) -> String {
    let busy = state.running_all.load(Ordering::SeqCst)
        || state
            .running
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some();
    format!("TimerBox · {}", if busy { "执行中" } else { next })
}

fn write_tray(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let next = next_run_text(&state);
    let summary = tray_summary(&state);

    let Some(tray) = app.tray_by_id("main-tray") else {
        return;
    };
    if cfg!(target_os = "macos") {
        let _ = tray.set_title(Some(&tray_title(&state, &next)));
    }
    let _ = tray.set_tooltip(Some(&format!("{next}\n{summary}")));
}

/// 写托盘在 macOS 上同步回主线程，不能留在调用方（见 [`refresh_tray_title`] 的说明）。
///
/// 原来每次刷新都 `std::thread::spawn` 一个新线程。「全部执行」一次批量跑完好几个
/// 任务会连着触发很多次刷新。只留一个待处理请求，后台线程始终读取最新状态。
fn tray_worker() -> Option<&'static std::sync::mpsc::SyncSender<AppHandle>> {
    static TX: OnceLock<Option<std::sync::mpsc::SyncSender<AppHandle>>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::sync_channel::<AppHandle>(1);
        std::thread::Builder::new()
            .name("tray-title".into())
            .spawn(move || {
                while let Ok(app) = rx.recv() {
                    write_tray(&app);
                }
            })
            .ok()
            .map(|_| tx)
    })
    .as_ref()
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
