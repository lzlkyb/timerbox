//! 全局状态：配置、调度器、执行互斥锁、数据目录。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::config::AppConfig;
use crate::runner::AccountResult;
use crate::scheduler::{SchedulerState, TrackSeed};
use crate::supervisor::Supervisor;
use serde::Serialize;
use tauri::Manager;

pub struct AppState {
    pub data_dir: PathBuf,
    pub config: Mutex<AppConfig>,
    pub sched: Arc<SchedulerState>,
    /// 防止手动/定时并发执行（按任务分别加锁会让"同一份 token 缓存被两个任务同时写"）
    pub run_lock: Mutex<()>,
    /// 最近一次执行结果，供 UI 状态栏读取
    pub last: Mutex<Option<LastRun>>,
    /// 调度线程的监管句柄。
    ///
    /// 存这里而不是就地丢弃有两个原因：一是 `Supervisor` 被 drop 只是放弃 join 句柄，
    /// 线程本身还在跑，但退出时就没人能 `stop()` 它；二是将来加第二个后台任务
    /// （比如定时检查更新）时，同一处管理它们的生命周期。
    pub scheduler_guard: Mutex<Option<Supervisor>>,
    /// 是否有任务正在执行。托盘图标据此显示绿点，`refresh_tray_title` 读它。
    ///
    /// 用独立的 AtomicBool 而不是试锁 `run_lock`：`try_lock` 会真的去抢一次锁，
    /// 与正在执行的任务竞争，而且拿不到锁就分不清「有人在跑」和「锁被毒化」。
    pub busy: Arc<AtomicBool>,
    /// 前端是否存在未提交的输入（新增账号表单填了一半等）。
    ///
    /// 关窗时用它决定「销毁」还是「隐藏」：销毁能省下整个 WebView2 进程组（约 90MB），
    /// 但会丢掉 DOM 状态。宁可这一次不省内存，也不能静默吞掉用户刚敲进去的内容。
    pub dirty: Arc<AtomicBool>,
    /// 是否是用户主动选择「退出」。
    ///
    /// 关窗销毁最后一个窗口后，Tauri 会触发 `ExitRequested` 并默认退出进程 ——
    /// 对一个托盘常驻应用来说这是灾难：关个窗口就把定时任务全停了，而且用户
    /// 完全不会意识到。所以除了托盘「退出」，其余情况一律 `prevent_exit()`。
    pub quitting: Arc<AtomicBool>,
}

/// 「正在执行」的守卫：进入时置位，离开（含 panic 展开）时复位并刷新托盘。
///
/// 直接手写 `store(true)` / `store(false)` 会在中途 panic 时漏掉复位，
/// 表现为托盘永远显示绿点 —— 与之前单飞闸那个永久锁死是同一类缺陷。
pub struct BusyGuard {
    flag: Arc<AtomicBool>,
    app: Option<tauri::AppHandle>,
}

impl BusyGuard {
    /// 进入执行态。状态未就绪时返回 `None`（不阻断执行，只是没有托盘指示）。
    pub fn enter(app: &tauri::AppHandle) -> Option<Self> {
        let state = app.try_state::<AppState>()?;
        let flag = Arc::clone(&state.busy);
        flag.store(true, Ordering::SeqCst);
        // 立刻刷一次，让绿点在第一个网络请求之前就出现
        crate::commands::refresh_tray_title(app);
        Some(Self {
            flag,
            app: Some(app.clone()),
        })
    }
}

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::SeqCst);
        if let Some(app) = &self.app {
            crate::commands::refresh_tray_title(app);
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LastRun {
    pub time: String,
    pub trigger: String,
    pub task_id: String,
    pub task_name: String,
    pub results: Vec<AccountResult>,
    pub success: usize,
    pub failed: usize,
}

/// 配置 -> 调度轨道。放在这里而不是各调用点各拼一份，避免漏字段。
pub fn tracks_of(cfg: &AppConfig) -> Vec<TrackSeed> {
    cfg.tasks
        .iter()
        .filter(|t| t.enabled)
        .map(|t| TrackSeed {
            task_id: t.id.clone(),
            name: t.name.clone(),
            times: t.schedule.times.clone(),
            weekdays: t.schedule.weekdays.clone(),
            jitter_mins: t.schedule.jitter_mins,
        })
        .collect()
}

impl AppState {
    pub fn new(data_dir: PathBuf, config: AppConfig) -> Self {
        let sched = SchedulerState::new(tracks_of(&config));
        Self {
            data_dir,
            config: Mutex::new(config),
            sched: Arc::new(sched),
            run_lock: Mutex::new(()),
            last: Mutex::new(None),
            scheduler_guard: Mutex::new(None),
            busy: Arc::new(AtomicBool::new(false)),
            dirty: Arc::new(AtomicBool::new(false)),
            quitting: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 启动调度线程并把监管句柄收好。
    ///
    /// 必须 `manage` 之后才调用（命令层会通过 `State<AppState>` 取），否则
    /// `trigger_task` 里拿不到状态会直接跳过执行。
    pub fn start_scheduler(&self, app: &tauri::AppHandle) {
        let sup =
            crate::scheduler::spawn(app.clone(), Arc::clone(&self.sched), self.data_dir.clone());
        *self
            .scheduler_guard
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(sup);
    }
}
