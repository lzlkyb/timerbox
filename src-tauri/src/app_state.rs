//! 全局状态：配置、调度器、执行互斥锁、数据目录。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use crate::config::AppConfig;
use crate::runner::AccountResult;
use crate::scheduler::{SchedulerState, TrackSeed};
use crate::supervisor::Supervisor;
use serde::Serialize;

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
