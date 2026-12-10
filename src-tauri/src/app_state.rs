//! 全局状态：配置、调度器、执行互斥锁、数据目录。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::Mutex;

use crate::config::AppConfig;
use crate::runner::AccountResult;
use crate::scheduler::{SchedulerState, TrackSeed};
use serde::Serialize;

pub struct AppState {
    pub data_dir: PathBuf,
    pub config: Mutex<AppConfig>,
    pub sched: Arc<SchedulerState>,
    /// 防止手动/定时并发执行（按任务分别加锁会让"同一份 token 缓存被两个任务同时写"）
    pub run_lock: Mutex<()>,
    /// 最近一次执行结果，供 UI 状态栏读取
    pub last: Mutex<Option<LastRun>>,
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
        }
    }
}