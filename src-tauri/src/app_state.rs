//! 全局状态：配置、调度器、执行互斥锁、数据目录。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use crate::config::AppConfig;
use crate::runner::AccountResult;
use crate::scheduler::SchedulerState;
use serde::Serialize;

pub struct AppState {
    pub data_dir: PathBuf,
    pub config: Mutex<AppConfig>,
    pub sched: Arc<SchedulerState>,
    /// 防止手动/定时并发刷步
    pub run_lock: Mutex<()>,
    /// 最近一次执行结果，供 UI 状态栏读取
    pub last: Mutex<Option<LastRun>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LastRun {
    pub time: String,
    pub trigger: String,
    pub results: Vec<AccountResult>,
    pub success: usize,
    pub failed: usize,
}

impl AppState {
    pub fn new(data_dir: PathBuf, config: AppConfig) -> Self {
        let sched = SchedulerState::new(
            config.run_times.clone(),
            config.weekdays.clone(),
            config.jitter_mins,
        );
        Self {
            data_dir,
            config: Mutex::new(config),
            sched: Arc::new(sched),
            run_lock: Mutex::new(()),
            last: Mutex::new(None),
        }
    }
}
