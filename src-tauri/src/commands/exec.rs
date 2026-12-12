//! 执行入口：任务分派、触发、托盘状态刷新。
//!
//! 手动、定时、补跑、重试、托盘「立即执行全部」都从 [`trigger_task_with`] 进入。
//! 任务类型只在这里分派；调度、日志、通知这些骨架对两种任务一视同仁。

use serde::Serialize;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

use crate::app_state::{AppState, LastRun};
use crate::checkin::{self, CheckinOutcome, CheckinResult};
use crate::config::{self, AUTH_NEEDS_REAUTH, AppConfig, TaskConfig, TaskSpec};
use crate::run_log::{self, RunRecord};
use crate::runner::{self, AccountResult, StepParams};
use crate::scheduler::{self, PlanInstance};

/// 统一执行入口的返回：调度器据此决定是否安排失败重试。
#[derive(Debug, Clone, Copy, Serialize)]
pub struct RunSummary {
    pub total: usize,
    pub success: usize,
    pub failed: usize,
    /// 本轮失败能不能重试。由任务类型自己判定，调度器不替它做决定：
    /// 刷步是「全部失败」，签到只有「提交之前的临时故障」。
    pub retryable: bool,
}

impl RunSummary {
    fn empty() -> Self {
        Self {
            total: 0,
            success: 0,
            failed: 0,
            retryable: false,
        }
    }
}

/// 一次运行的产物：日志记录、状态栏快照、通知文案与后续动作。
struct RunOutcome {
    record: RunRecord,
    last: LastRun,
    /// 第一条错误文案
    first_error: String,
    retryable: bool,
    /// 授权类问题：暂停依赖该授权的任务，并把原因通知出去
    pause_for: Option<(String, String)>,
}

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

/// 站点会话正被别的流程占用时的结果。
pub fn busy_result(cfg: &AppConfig, connection: &str) -> CheckinResult {
    let conn = cfg.site_connections.iter().find(|c| c.id == connection);
    CheckinResult {
        site: conn
            .and_then(|c| checkin::template::find(&c.template))
            .map(|t| t.label.clone())
            .unwrap_or_default(),
        template_id: conn.map(|c| c.template.clone()).unwrap_or_default(),
        template_version: 0,
        adapter_version: checkin::template::ADAPTER_VERSION.to_string(),
        login_method: conn.map(|c| c.login_method.clone()).unwrap_or_default(),
        account: conn.map(|c| c.account_label.clone()).unwrap_or_default(),
        business_day: chrono::Local::now().format("%Y-%m-%d").to_string(),
        outcome: CheckinOutcome::Retryable {
            detail: "站点会话正被占用（可能正在绑定账号），稍后重试".into(),
        },
        elapsed_ms: 0,
    }
}

fn to_outcome(
    task: &TaskConfig,
    trigger: &str,
    result: CheckinResult,
    connection: Option<&str>,
) -> RunOutcome {
    let last = LastRun {
        time: runner::beijing_now(),
        trigger: trigger.to_string(),
        task_id: task.id.clone(),
        task_name: task.name.clone(),
        results: Vec::new(),
        success: result.success(),
        failed: result.failed(),
        checkin: Some(result.clone()),
    };
    let record = run_log::make_checkin_record(&task.id, &task.name, trigger, &result);
    let pause_for = result.outcome.pauses_task().then(|| {
        (
            connection.unwrap_or_default().to_string(),
            result.outcome.message(),
        )
    });
    RunOutcome {
        retryable: result.outcome.is_retryable(),
        record,
        last,
        first_error: result.outcome.message(),
        pause_for,
    }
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
    }
}

/// 授权类问题：暂停依赖这个授权的任务，并把授权标成「需要重新授权」。
/// 返回是否改动了配置。
///
/// 任务与历史都保留。被暂停的任务 id 记在授权上，重新授权成功后原样恢复 ——
/// 模板约定的是「授权后继续定时执行」，而不是让用户挨个手动打开。
pub fn pause_tasks_for_auth(state: &AppState, connection: &str, reason: &str) -> bool {
    let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let mut changed = false;
    if let Some(c) = cfg.site_connections.iter_mut().find(|c| c.id == connection)
        && c.auth_state != AUTH_NEEDS_REAUTH
    {
        c.auth_state = AUTH_NEEDS_REAUTH.into();
        changed = true;
    }
    let mut paused: Vec<String> = Vec::new();
    for t in cfg.tasks.iter_mut() {
        // 同一个授权下的任务会一个接一个撞上同一个问题，一起暂停
        if t.enabled && t.spec.checkin_ref().is_some_and(|(_, c)| c == connection) {
            t.enabled = false;
            paused.push(t.id.clone());
            changed = true;
        }
    }
    if !paused.is_empty()
        && let Some(c) = cfg.site_connections.iter_mut().find(|c| c.id == connection)
    {
        for id in paused {
            if !c.paused_tasks.contains(&id) {
                c.paused_tasks.push(id);
            }
        }
    }
    if !changed {
        return false;
    }
    if let Err(e) = config::save(&state.data_dir, &cfg) {
        log::warn!("暂停签到任务失败: {e}");
        return false;
    }
    // guard 还在手上，直接读，不能再 lock 一次
    state.sched.update_tracks(crate::app_state::tracks_of(&cfg));
    log::info!("签到任务因授权问题暂停: {reason}");
    true
}

/// 启动时处理「提交后没有回执」的签到登记。
///
/// 登记的整理（清掉从未发出的、列出悬案）在调度线程启动之前同步完成；
/// 悬案的了结可能要开浏览器回查，放到后台线程，不拖慢启动。
pub fn recover_checkins(app: &AppHandle) {
    let state = app.state::<AppState>();
    let cfg: AppConfig = state
        .config
        .lock()
        .map(|c| c.clone())
        .unwrap_or_else(|e| e.into_inner().clone());
    let pending = checkin::execute::recover(&state.data_dir, chrono::Local::now());
    if pending.is_empty() {
        return;
    }
    log::info!("启动时发现 {} 条签到结果待核实", pending.len());
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        // 等启动缓冲过去再动浏览器，别和刚拉起的窗口抢资源
        std::thread::sleep(Duration::from_secs(3));
        for rec in pending {
            let conn_id =
                checkin::ledger::parse_biz_key(&rec.biz_key).and_then(|(site, account, _, _)| {
                    cfg.site_connections
                        .iter()
                        .find(|c| c.template == site && c.account_id == account)
                        .map(|c| c.id.clone())
                });
            let Some(conn_id) = conn_id else {
                continue;
            };
            let lock = state.profile_lock(&conn_id);
            // 与手动/定时执行互斥
            let _run = state.run_lock.lock().unwrap_or_else(|e| e.into_inner());
            // 拿到执行锁之后再安装就插不进来了；但安装可能恰好先一步立起标记
            if state.installing.load(Ordering::SeqCst) {
                log::info!("正在安装更新，剩下的签到核实留到下次启动");
                break;
            }
            let _running = mark_running(&state, &rec.instance, "签到结果核实", "recover");
            // 等不到会话锁就不动浏览器：没有锁的回查会和绑定/执行抢同一个配置目录。
            // 这条登记留待下次运行该任务时由 `verify_unresolved` 了结。
            let Some(_lease) = try_acquire(&lock, Duration::from_secs(5)) else {
                log::info!("站点会话正被占用，跳过一条签到结果核实");
                continue;
            };
            let Some(res) = checkin::execute::resolve_recovery(
                &cfg,
                &state.data_dir,
                &rec,
                chrono::Local::now(),
            ) else {
                continue;
            };
            let task_name = cfg
                .tasks
                .iter()
                .find(|t| t.id == res.task_id)
                .map(|t| t.name.clone())
                .unwrap_or_else(|| res.result.site.clone());
            let record =
                run_log::make_checkin_record(&res.task_id, &task_name, "重启核实", &res.result);
            let _ = run_log::append(&state.data_dir, record);
            // 重启核实本来就说明上一次没拿到回执，无论结论如何都该让用户知道
            if !res.result.outcome.is_success() {
                crate::notify::checkin(&app, &res.result, "重启核实");
            }
        }
    });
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

/// 执行所有「可运行」的任务。托盘「立即执行全部」与界面的「全部执行一次」用。
///
/// 同一时刻只排一次：托盘菜单连点几下、或界面和托盘各点一次，不该让所有任务
/// 跑上好几遍。两次触发之间的执行本来就被 `run_lock` 排成先后，拦下的只是重复。
pub fn trigger_all(app: &AppHandle, trigger: &str) -> RunSummary {
    let state = app.state::<AppState>();
    if state
        .running_all
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        log::info!("「执行全部」已在进行，忽略这次触发（{trigger}）");
        return RunSummary::empty();
    }
    let _once = RunAllGuard(&state);

    let ids: Vec<String> = {
        let cfg = state
            .config
            .lock()
            .map(|c| c.clone())
            .unwrap_or_else(|e| e.into_inner().clone());
        let has_zepp = cfg.accounts.iter().any(|a| a.enabled);
        cfg.tasks
            .iter()
            // 没有授权的签到任务不跑；刷步任务要有启用的账号
            .filter(|t| {
                crate::app_state::is_schedulable(&cfg, t)
                    && (t.spec.checkin_ref().is_some() || has_zepp)
            })
            .map(|t| t.id.clone())
            .collect()
    };

    let mut total = RunSummary::empty();
    for id in ids {
        let s = trigger_task(app, &id, trigger);
        total.total += s.total;
        total.success += s.success;
        total.failed += s.failed;
    }
    total
}

/// 「执行全部」的占位守卫：离开作用域（含 panic 展开）时放行下一次。
struct RunAllGuard<'a>(&'a AppState);

impl Drop for RunAllGuard<'_> {
    fn drop(&mut self) {
        self.0.running_all.store(false, Ordering::SeqCst);
    }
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
    let last = state.last.lock().unwrap_or_else(|e| e.into_inner());
    let summary = match &*last {
        Some(x) => {
            let verdict = match &x.checkin {
                // 签到看核验结论，「成功 1 / 失败 0」对「待确认」说不清
                Some(c) => c.outcome.label().to_string(),
                None => format!("成功{}/失败{}", x.success, x.failed),
            };
            format!("上次 {} · {} {}", x.task_name, x.time, verdict)
        }
        None => "尚未执行".to_string(),
    };

    if let Some(tray) = app.tray_by_id("main-tray") {
        let _ = tray.set_title(Some(&format!("TimerBox · {}", next)));
        let _ = tray.set_tooltip(Some(&format!("{}\n{}", next, summary)));
    }
}
