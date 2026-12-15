//! 定时调度：可中断的后台线程，每个任务一条独立轨道（各自的时间表/星期/抖动/重试）。
//! 不依赖 GitHub Actions / 任何外部调度服务，纯本地。
//! 触发统一走 crate::commands::trigger_task()，手动/定时/托盘/补跑/重试共用一条路径。
//!
//! 三层兜底（按任务独立生效）：
//! 1. 补跑——进程重启（含开机自启）时，若该任务今天最近的执行点已过且今天没跑过，补一次；
//! 2. 重试——该任务这一轮全部账号失败时，30 / 60 分钟后再各试一次，不空等到下一个时间点；
//! 3. 抖动——按任务配置往后随机延迟若干分钟，避免每天同一分钟提交。

use crate::marker::{self, Marker};
use chrono::{Datelike, Duration as ChronoDuration, Local, LocalResult, TimeZone, Timelike};
use rand::Rng;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

mod run;
mod time;

use run::*;
pub use time::*;

/// 启动后先等这么久再判断补跑：窗口/网络栈此时可能还没就绪。
const STARTUP_GRACE_SECS: u64 = 15;

/// 全部账号失败后的重试间隔（秒）；第 n 次重试等 RETRY_BASE_SECS * (n+1)。
const RETRY_BASE_SECS: i64 = 1_800;

/// 每轮最多重试次数，之后放弃等下一个执行点。
const MAX_RETRIES: u32 = 2;

/// 站点在 `Retry-After` 里要求的间隔最长认到多久（3 小时）：再长就交给下一个执行点。
const RETRY_AFTER_CAP_SECS: i64 = 3 * 3600;

const ALL_WEEK: [u32; 7] = [0, 1, 2, 3, 4, 5, 6];

/// 由配置层传下来的轨道定义（不含运行时状态）。
#[derive(Debug, Clone)]
pub struct TrackSeed {
    pub task_id: String,
    pub name: String,
    pub times: Vec<String>,
    pub weekdays: Vec<u32>,
    pub jitter_mins: u32,
}

/// 一次定时触发的计划实例。
///
/// 签到任务靠它去重：同一个计划时刻只执行一次，失败重试与重启后的补跑
/// 带的都是同一个实例。刷步任务不关心它。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanInstance {
    /// 配置里写的那个执行点（Unix 秒）
    pub slot_ts: i64,
}

/// 运行时轨道：配置 + 本轨道自己的重试与已排定的计划。
#[derive(Debug, Clone)]
struct Track {
    seed: TrackSeed,
    /// 失败重试的预定时刻（Unix 秒）
    retry_at: Option<i64>,
    /// 本轮已经重试的次数
    retries: u32,
    /// 待重试的那一轮所属的计划实例（重试要沿用同一个实例）
    retry_slot: Option<i64>,
    /// 已排定的下一次执行计划；稳定保存是为了让界面显示与实际触发一致
    plan: Option<Plan>,
    /// 当前计划使用的抖动随机数，只在重新排计划时重掷
    roll: u32,
}

pub struct SchedulerState {
    /// 停机标志。用 Arc 是因为监管线程与调度线程要共享同一个标志：
    /// 托盘「退出」置 false 后，监管器不能继续重启，调度线程的等待也要能醒。
    pub running: Arc<AtomicBool>,
    pub ctl: Mutex<Ctl>,
    pub cv: Condvar,
}

#[derive(Debug, Clone)]
pub struct Ctl {
    tracks: Vec<Track>,
    /// 配置变更时置 true 唤醒线程重算下一次执行
    pub wake: bool,
}

/// 锁毒化不致命：`MutexGuard<Ctl>` 没有不变量要维护，一次 panic 之后不能永久停摆。
fn lock(sched: &SchedulerState) -> MutexGuard<'_, Ctl> {
    sched.ctl.lock().unwrap_or_else(|e| e.into_inner())
}

/// 星期过滤：空列表按「每天」处理，绝不能因为脏数据变成永久不执行。
fn day_allowed(weekdays: &[u32], day: u32) -> bool {
    if weekdays.is_empty() {
        return ALL_WEEK.contains(&day);
    }
    weekdays.contains(&day)
}

/// 本次要执行的是哪个目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Slot,
    Retry,
}

impl SchedulerState {
    pub fn new(seeds: Vec<TrackSeed>) -> Self {
        let tracks = seeds.into_iter().map(new_track).collect();
        Self {
            running: Arc::new(AtomicBool::new(true)),
            ctl: Mutex::new(Ctl {
                tracks,
                wake: false,
            }),
            cv: Condvar::new(),
        }
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.wake();
    }

    pub fn wake(&self) {
        lock(self).wake = true;
        self.cv.notify_all();
    }

    /// 配置变更：重建轨道。
    ///
    /// **时间表没变的轨道，已排定的计划原样保留。** 以前是全部作废再重排，而重排
    /// 只找严格晚于现在的执行点：执行点已经到了、还在抖动窗口里等着的这几分钟，
    /// 任何一次保存配置（改任务名、加账号、解绑授权）都会把这一炮悄悄换成下一个
    /// 执行点 —— 表现为「定时任务没跑」，而且只发生在那几分钟里，极难复现。
    /// 时间表真的变了才作废。
    pub fn update_tracks(&self, seeds: Vec<TrackSeed>) {
        self.replace_tracks(seeds, None);
    }

    pub(crate) fn replace_tracks(
        &self,
        seeds: Vec<TrackSeed>,
        returned: Option<(&str, &crate::config::Handoff)>,
    ) {
        {
            let mut c = lock(self);
            let old: HashMap<String, Track> = c
                .tracks
                .drain(..)
                .map(|t| (t.seed.task_id.clone(), t))
                .collect();
            c.tracks = seeds
                .into_iter()
                .map(|s| {
                    let mut t = new_track(s);
                    if let Some(prev) = old.get(&t.seed.task_id) {
                        // 保留重试状态：改个时间点不该把「刚失败待重试」一起清掉
                        t.retry_at = prev.retry_at;
                        t.retries = prev.retries;
                        t.retry_slot = prev.retry_slot;
                        if same_schedule(&prev.seed, &t.seed) {
                            t.plan = prev.plan;
                            t.roll = prev.roll;
                        }
                    }
                    t
                })
                .collect();
            // 切回本机时，在唤醒调度线程前一次性装入补跑计划，避免普通配置变更触发补跑。
            if let Some((id, ack)) = returned
                && !ack.cloud
                && !ack.pending
                && let Some(track) = c.tracks.iter_mut().find(|t| t.seed.task_id == id)
            {
                resume_track(track, &ack.last, ack.version, Local::now());
            }
            c.wake = true;
        }
        self.cv.notify_all();
    }

    /// 全体任务里最早的下一次执行时刻（Unix 秒）。
    pub fn next_run_ts(&self) -> Option<i64> {
        let c = lock(self);
        c.tracks.iter().filter_map(track_next_ts).min()
    }

    /// 某个任务的下一次执行时刻。
    pub fn next_run_ts_of(&self, task_id: &str) -> Option<i64> {
        let c = lock(self);
        c.tracks
            .iter()
            .find(|t| t.seed.task_id == task_id)
            .and_then(track_next_ts)
    }

    /// 供前端展示：每个任务的 (task_id, 下次执行 Unix 秒)。
    pub fn next_run_map(&self) -> Vec<(String, Option<i64>)> {
        let c = lock(self);
        c.tracks
            .iter()
            .map(|t| (t.seed.task_id.clone(), track_next_ts(t)))
            .collect()
    }

    /// 该任务当前是否有待重试。
    pub fn has_pending_retry(&self, task_id: &str) -> bool {
        let c = lock(self);
        c.tracks
            .iter()
            .find(|t| t.seed.task_id == task_id)
            .is_some_and(|t| t.retry_at.is_some())
    }
}

/// 启动后台线程，外套 panic 自愈监管。
///
/// 返回 `Supervisor` 而不是 `JoinHandle`：调度线程 panic 后必须能被重启，而裸
/// `thread::spawn` 的 panic 只会静默终止那条线程 —— 窗口和托盘照常，界面照样
/// 显示「下次 08:30」，但再也不会执行任何任务。这是最难被用户察觉的故障形态。
pub fn spawn(
    app: AppHandle,
    sched: Arc<SchedulerState>,
    data_dir: std::path::PathBuf,
) -> crate::supervisor::Supervisor {
    let running = Arc::clone(&sched.running);
    crate::supervisor::spawn("定时调度", running, move || {
        run_loop(&app, &sched, &data_dir)
    })
}

/// 供前端展示的下次执行倒计时文本。跨天时带上星期，否则「08:30」分不清是今天还是明天。
pub fn next_run_label(ts: Option<i64>) -> String {
    match ts {
        None => "未设置执行时间".into(),
        Some(ts) => {
            let now = Local::now();
            let delta = ts - now.timestamp();
            if delta <= 0 {
                return "即将执行".into();
            }
            let target = Local.timestamp_opt(ts, 0).single().unwrap_or(now);
            let hhmm = target.format("%H:%M").to_string();
            let days = (target.date_naive() - now.date_naive()).num_days();
            let h = delta / 3600;
            let m = (delta % 3600) / 60;
            if days > 0 {
                let week = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"]
                    [target.weekday().num_days_from_sunday() as usize];
                return format!("{} {}（{}天后）", week, hhmm, days);
            }
            if h > 0 {
                format!("{}（{}小时{}分后）", hhmm, h, m)
            } else {
                format!("{}（{}分后）", hhmm, m)
            }
        }
    }
}

#[cfg(test)]
mod tests;
