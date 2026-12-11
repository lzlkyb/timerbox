//! 定时调度：可中断的后台线程，每个任务一条独立轨道（各自的时间表/星期/抖动/重试）。
//! 不依赖 GitHub Actions / 任何外部调度服务，纯本地。
//! 触发统一走 crate::commands::trigger_task()，手动/定时/托盘/补跑/重试共用一条路径。
//!
//! 三层兜底（按任务独立生效）：
//! 1. 补跑——进程重启（含开机自启）时，若该任务今天最近的执行点已过且今天没跑过，补一次；
//! 2. 重试——该任务这一轮全部账号失败时，30 / 60 分钟后再各试一次，不空等到下一个时间点；
//! 3. 抖动——按任务配置往后随机延迟若干分钟，避免每天同一分钟提交。

use chrono::{Datelike, Duration as ChronoDuration, Local, LocalResult, TimeZone, Timelike};
use rand::Rng;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Manager};

use crate::marker::{self, Marker};

/// 启动后先等这么久再判断补跑：窗口/网络栈此时可能还没就绪。
const STARTUP_GRACE_SECS: u64 = 15;
/// 全部账号失败后的重试间隔（秒）；第 n 次重试等 RETRY_BASE_SECS * (n+1)。
const RETRY_BASE_SECS: i64 = 1_800;
/// 每轮最多重试次数，之后放弃等下一个执行点。
const MAX_RETRIES: u32 = 2;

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

/// 运行时轨道：配置 + 本轨道自己的重试与已排定的计划。
#[derive(Debug, Clone)]
struct Track {
    seed: TrackSeed,
    /// 失败重试的预定时刻（Unix 秒）
    retry_at: Option<i64>,
    /// 本轮已经重试的次数
    retries: u32,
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

    /// 配置变更：重建轨道。已排定的计划全部作废（时间表可能整个换了）。
    pub fn update_tracks(&self, seeds: Vec<TrackSeed>) {
        {
            let mut c = lock(self);
            // 保留仍在的轨道的重试状态：改个时间点不该把「刚失败待重试」一起清掉
            let old: HashMap<String, (Option<i64>, u32)> = c
                .tracks
                .iter()
                .map(|t| (t.seed.task_id.clone(), (t.retry_at, t.retries)))
                .collect();
            c.tracks = seeds
                .into_iter()
                .map(|s| {
                    let mut t = new_track(s);
                    if let Some((retry_at, retries)) = old.get(&t.seed.task_id) {
                        t.retry_at = *retry_at;
                        t.retries = *retries;
                    }
                    t
                })
                .collect();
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

fn new_track(seed: TrackSeed) -> Track {
    Track {
        seed,
        retry_at: None,
        retries: 0,
        plan: None,
        roll: 0,
    }
}

/// 轨道下一次执行的显示时刻：已排定的计划优先（含抖动，与实际触发一致），
/// 否则用不抖动的计划点（此时线程还没排计划，属于启动瞬间的短暂状态）。
fn track_next_ts(t: &Track) -> Option<i64> {
    let plan_ts = match t.plan {
        Some(p) => Some(p.fire_ts),
        None => compute_next(&t.seed.times, &t.seed.weekdays, Local::now()),
    };
    match (plan_ts, t.retry_at) {
        (Some(s), Some(r)) => Some(s.min(r)),
        (Some(s), None) => Some(s),
        (None, r) => r,
    }
}

/// 解析 "HH:MM" 为当天分钟数。配置校验与调度共用同一套解析，避免两处口径不一致。
pub fn parse_hhmm(s: &str) -> Option<i64> {
    let mut it = s.trim().split(':');
    let h: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    if (0..24).contains(&h) && (0..60).contains(&m) {
        Some(h * 60 + m)
    } else {
        None
    }
}

/// 本地时区解析：夏令时空档跳过，重复时刻取较早的那个（国内无夏令时，仅作防御）。
fn localize(ndt: chrono::NaiveDateTime) -> Option<chrono::DateTime<Local>> {
    match Local.from_local_datetime(&ndt) {
        LocalResult::Single(dt) => Some(dt),
        LocalResult::Ambiguous(a, _) => Some(a),
        LocalResult::None => None,
    }
}

/// 严格晚于 `now` 的最近执行点，按星期过滤。今天没有就往后找，最多看 7 天。
fn compute_next(times: &[String], weekdays: &[u32], now: chrono::DateTime<Local>) -> Option<i64> {
    if times.is_empty() {
        return None;
    }
    let now_ts = now.timestamp();
    let mut best: Option<i64> = None;
    for offset in 0..=7 {
        let date = (now + ChronoDuration::days(offset)).date_naive();
        if !day_allowed(weekdays, date.weekday().num_days_from_sunday()) {
            continue;
        }
        for t in times {
            let Some(m) = parse_hhmm(t) else { continue };
            let Some(ndt) = date.and_hms_opt((m / 60) as u32, (m % 60) as u32, 0) else {
                continue;
            };
            let Some(dt) = localize(ndt) else { continue };
            let ts = dt.timestamp();
            if ts > now_ts && best.is_none_or(|b| ts < b) {
                best = Some(ts);
            }
        }
    }
    best
}

#[derive(Debug, Clone, Copy)]
struct Plan {
    /// 计划执行点（配置里写的那一分钟）
    slot_ts: i64,
    /// 叠加抖动后真正触发的时刻
    fire_ts: i64,
}

/// 计算下一次执行计划：`roll` 为本次随机数（0..=jitter_mins）。
/// 抖动只往后推，且绝不越过下一个执行点——越过就会把下一个点整颗吃掉。
fn plan_next(
    times: &[String],
    weekdays: &[u32],
    jitter_mins: u32,
    roll: u32,
    now: chrono::DateTime<Local>,
) -> Option<Plan> {
    let slot_ts = compute_next(times, weekdays, now)?;
    let slot_dt = Local.timestamp_opt(slot_ts, 0).single()?;
    let next_slot_ts = compute_next(times, weekdays, slot_dt);
    let room = match next_slot_ts {
        Some(n) => ((n - slot_ts) / 60 - 1).max(0),
        None => i64::from(jitter_mins),
    };
    let off = i64::from(roll.min(jitter_mins)).min(room).max(0);
    Some(Plan {
        slot_ts,
        fire_ts: slot_ts + off * 60,
    })
}

/// 补跑判定：今天有没有「已经过去、但该任务今天还没自动跑过」的执行点。
/// 进程在第一个点之前就开着、或今天已经跑过，都不会返回 Some。
pub fn catch_up_slot(
    times: &[String],
    weekdays: &[u32],
    marker: &Marker,
    now: chrono::DateTime<Local>,
) -> Option<String> {
    if times.is_empty() {
        return None;
    }
    if !day_allowed(weekdays, now.weekday().num_days_from_sunday()) {
        return None;
    }
    if marker.date == now.format("%Y-%m-%d").to_string() {
        return None;
    }
    let now_min = now.hour() as i64 * 60 + now.minute() as i64;
    let mut best: Option<i64> = None;
    for t in times {
        if let Some(m) = parse_hhmm(t)
            && m <= now_min
            && best.is_none_or(|b| m > b)
        {
            best = Some(m);
        }
    }
    best.map(|m| format!("{:02}:{:02}", m / 60, m % 60))
}

/// 下一轮重试延迟（秒）；达到上限返回 None 表示放弃本轮。
fn retry_delay_secs(retries: u32) -> Option<i64> {
    if retries >= MAX_RETRIES {
        return None;
    }
    Some(RETRY_BASE_SECS * (i64::from(retries) + 1))
}

/// 根据某个任务本轮的结果安排重试或清除重试。
fn schedule_retry_after(sched: &SchedulerState, task_id: &str, total: usize, success: usize) {
    let mut c = lock(sched);
    let Some(t) = c.tracks.iter_mut().find(|t| t.seed.task_id == task_id) else {
        return;
    };
    if total > 0
        && success == 0
        && let Some(delay) = retry_delay_secs(t.retries)
    {
        t.retry_at = Some(Local::now().timestamp() + delay);
        t.retries += 1;
        return;
    }
    t.retry_at = None;
    t.retries = 0;
}

/// 某个任务本轮结束后，把它已消费掉的计划清空，强制下一轮重算。
fn clear_plan(sched: &SchedulerState, task_id: &str) {
    let mut c = lock(sched);
    if let Some(t) = c.tracks.iter_mut().find(|t| t.seed.task_id == task_id) {
        t.plan = None;
    }
}

/// 只给「还没有计划」的轨道排计划，已有计划原样保留。
///
/// 抽成函数是为了能被测试直接调用：这条「不重算」的纪律正是防「错过的点被
/// 静默丢弃」的关键，必须能单独验证它没有退化。
fn plan_pending_tracks(tracks: &mut [Track], now: chrono::DateTime<Local>) {
    let mut rng = rand::thread_rng();
    for t in tracks.iter_mut() {
        if t.plan.is_some() {
            continue;
        }
        t.roll = if t.seed.jitter_mins > 0 {
            rng.gen_range(0..=t.seed.jitter_mins)
        } else {
            0
        };
        t.plan = plan_next(
            &t.seed.times,
            &t.seed.weekdays,
            t.seed.jitter_mins,
            t.roll,
            now,
        );
    }
}

/// 本轮到点的目标。
struct Due {
    task_id: String,
    kind: Kind,
    /// 配置里写的时间点（HH:MM），用于写 marker
    slot_label: String,
    fire_ts: i64,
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

/// 调度主循环。返回 `true` 表示「意外结束、请求重启」，`false` 表示收到停机信号。
///
/// **等待状态全部是局部变量**（`booted` / `grace_pending` / `catch_day`），所以每次
/// panic 重启都是干净的重新开始：启动缓冲重走一遍、补跑判定重算。代价是可能重复
/// 触发一次同任务的补跑，但 `marker` 与 `catch_day` 双重去重能挡住绝大多数情况，
/// 而「少跑一次」的代价比「多跑一次」大得多。
fn run_loop(app: &AppHandle, sched: &Arc<SchedulerState>, data_dir: &std::path::Path) -> bool {
    let booted = Instant::now();
    let mut grace_pending = true;
    // 每个任务同一自然日只尝试一次补跑，避免「没有任何启用账号」时无限空转
    let mut catch_day: HashMap<String, String> = HashMap::new();

    loop {
        if !sched.running.load(Ordering::SeqCst) {
            return false;
        }

        // 0) 启动缓冲：让窗口和网络栈先就绪，也避免「刚跑完就重启」立刻重复执行
        if grace_pending {
            let left = STARTUP_GRACE_SECS.saturating_sub(booted.elapsed().as_secs());
            if left > 0 {
                let g = lock(sched);
                let (_g, _) = sched
                    .cv
                    .wait_timeout(g, Duration::from_secs(left))
                    .unwrap_or_else(|e| e.into_inner());
                continue;
            }
            grace_pending = false;
        }

        let now = Local::now();
        let today = now.format("%Y-%m-%d").to_string();

        // 1) 补跑：逐个任务检查「今天有已过去的点，而该任务今天一次都没自动跑过」
        let catch = {
            let book = marker::load(data_dir);
            let c = lock(sched);
            let mut found: Option<(String, String)> = None;
            for t in c.tracks.iter() {
                let id = &t.seed.task_id;
                if catch_day.get(id).is_some_and(|d| d == &today) {
                    continue;
                }
                if let Some(slot) =
                    catch_up_slot(&t.seed.times, &t.seed.weekdays, &book.get(id), now)
                {
                    found = Some((id.clone(), slot));
                    break;
                }
            }
            found
        };
        if let Some((task_id, slot)) = catch {
            catch_day.insert(task_id.clone(), today.clone());
            log::info!("补跑任务 {task_id}，时间点 {slot}");
            let summary = crate::commands::trigger_task(app, &task_id, "补跑");
            // 只要真的跑了账号就记标记（含失败），否则失败后会反复补跑打云端
            if summary.total > 0 {
                marker::mark(data_dir, &task_id, &today, &slot);
                schedule_retry_after(sched, &task_id, summary.total, summary.success);
            }
            clear_plan(sched, &task_id);
            continue;
        }

        // 2) 为每条轨道排定计划（计划稳定保存，不每轮重掷抖动）并取最早的一个
        let due = {
            let mut c = lock(sched);
            // **已排定的计划不能重算**。`plan_next` 只找严格晚于 now 的点，
            // 一旦某轮提前返回（Condvar 虚假唤醒、系统休眠、应用状态未就绪），
            // 该执行点就变成「已过期」，重算会直接跳过它，当天永久丢失 ——
            // 表现为「定时任务没跑」。见 plan_pending_tracks 的守卫测试。
            plan_pending_tracks(&mut c.tracks, now);

            let mut best: Option<Due> = None;
            for t in c.tracks.iter() {
                let id = t.seed.task_id.clone();
                // 定时点
                if let Some(p) = t.plan {
                    let label = Local
                        .timestamp_opt(p.slot_ts, 0)
                        .single()
                        .map(|d| d.format("%H:%M").to_string())
                        .unwrap_or_default();
                    let cand = Due {
                        task_id: id.clone(),
                        kind: Kind::Slot,
                        slot_label: label,
                        fire_ts: p.fire_ts,
                    };
                    if best.as_ref().is_none_or(|b| cand.fire_ts < b.fire_ts) {
                        best = Some(cand);
                    }
                }
                // 重试点
                if let Some(r) = t.retry_at {
                    let cand = Due {
                        task_id: id,
                        kind: Kind::Retry,
                        slot_label: String::new(),
                        fire_ts: r,
                    };
                    if best.as_ref().is_none_or(|b| cand.fire_ts < b.fire_ts) {
                        best = Some(cand);
                    }
                }
            }
            best
        };

        let Some(due) = due else {
            // 没有任何任务或都没配时间点：短暂等待后在下一轮重新读取配置
            let g = lock(sched);
            let (mut g, _) = sched
                .cv
                .wait_timeout(g, Duration::from_secs(60))
                .unwrap_or_else(|e| e.into_inner());
            if g.wake {
                g.wake = false;
            }
            continue;
        };

        let wait_secs = (due.fire_ts - Local::now().timestamp()).max(1) as u64;
        log::debug!("等待 {wait_secs} 秒后执行任务 {}", due.task_id);

        // 可中断等待：配置变更或停止会立即唤醒。
        // 已经到点（或已过期）就不要等了 —— 否则 wait_secs 被 clamp 成 1，
        // 会在「到点」与「下一轮」之间每秒空转一次。
        let due_now = Local::now().timestamp() >= due.fire_ts;
        if !due_now {
            let g = lock(sched);
            let (mut g, _) = sched
                .cv
                .wait_timeout(g, Duration::from_secs(wait_secs))
                .unwrap_or_else(|e| e.into_inner());
            if g.wake {
                g.wake = false;
                // 配置变了：补跑判定与计划都应重做一次
                catch_day.clear();
                continue;
            }
        }

        if !sched.running.load(Ordering::SeqCst) {
            return false;
        }
        // Condvar 允许虚假唤醒、系统休眠也会让等待提前返回；只有真的到点才触发。
        // 注意这里是 `continue` 而不是丢弃计划：`t.plan` 保留着，下一轮仍会瞄准同一个
        // 执行点，不会像以前那样被 `plan_next` 悄悄换成一个更晚的点。
        if Local::now().timestamp() < due.fire_ts {
            continue;
        }
        if app.try_state::<crate::app_state::AppState>().is_none() {
            log::warn!("应用状态尚未就绪，跳过本次执行");
            continue;
        }

        let trigger = match due.kind {
            Kind::Retry => {
                lock(sched).tracks.iter_mut().for_each(|t| {
                    if t.seed.task_id == due.task_id {
                        t.retry_at = None;
                    }
                });
                "重试"
            }
            Kind::Slot => "定时",
        };
        log::info!("触发任务 {}（{}）", due.task_id, trigger);
        let summary = crate::commands::trigger_task(app, &due.task_id, trigger);
        if due.kind == Kind::Slot && summary.total > 0 {
            let fired = Local::now().format("%Y-%m-%d").to_string();
            marker::mark(data_dir, &due.task_id, &fired, &due.slot_label);
        }
        schedule_retry_after(sched, &due.task_id, summary.total, summary.success);
        clear_plan(sched, &due.task_id);
    }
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
mod tests {
    use super::*;

    /// 固定日期便于断言：2026-12-10 是周四
    fn at(s: &str) -> chrono::DateTime<Local> {
        let ndt = chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap();
        localize(ndt).unwrap()
    }

    fn times(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn seed(id: &str, times_v: &[&str], jitter: u32) -> TrackSeed {
        TrackSeed {
            task_id: id.into(),
            name: id.into(),
            times: times(times_v),
            weekdays: ALL_WEEK.to_vec(),
            jitter_mins: jitter,
        }
    }

    #[test]
    fn parse_valid_and_invalid() {
        assert_eq!(parse_hhmm("08:30"), Some(510));
        assert_eq!(parse_hhmm("22:49"), Some(1369));
        assert_eq!(parse_hhmm("25:00"), None);
        assert_eq!(parse_hhmm("abc"), None);
    }

    #[test]
    fn compute_next_picks_future_or_tomorrow() {
        let ts = compute_next(&times(&["00:01", "23:59"]), &ALL_WEEK, Local::now());
        assert!(ts.is_some(), "应算出下一次执行时间");
        assert!(ts.unwrap() > Local::now().timestamp());
    }

    #[test]
    fn compute_next_skips_unselected_weekdays() {
        // 只允许周日：周四 10:00 算出来的必须是周日，不能被明天的 08:30 吸走
        let now = at("2026-12-10 10:00:00");
        let ts = compute_next(&times(&["08:30"]), &[0], now).unwrap();
        let dt = Local.timestamp_opt(ts, 0).single().unwrap();
        assert_eq!(dt.weekday().num_days_from_sunday(), 0, "必须落在周日");
        assert_eq!(dt.format("%H:%M").to_string(), "08:30");
    }

    #[test]
    fn compute_next_returns_none_without_times() {
        assert_eq!(compute_next(&[], &ALL_WEEK, Local::now()), None);
    }

    /// 回归守卫：已排定的计划不能在下一轮被重算掉。
    ///
    /// 缺陷原貌：主循环每轮无条件 `t.plan = plan_next(..., now)`。某轮若提前返回
    /// （虚假唤醒 / 系统休眠 / 应用状态未就绪），该执行点已过期，`plan_next`
    /// 只找严格晚于 now 的点，于是它被悄悄换成一个更晚的点 —— 当天的定时就此丢失。
    #[test]
    fn scheduled_plan_survives_later_rounds() {
        let mut tracks = vec![new_track(seed("a", &["08:30", "12:39"], 0))];
        let morning = at("2026-12-10 08:00:00");
        plan_pending_tracks(&mut tracks, morning);
        let planned = tracks[0].plan.expect("首轮应排出计划");
        assert_eq!(planned.slot_ts, at("2026-12-10 08:30:00").timestamp());

        // 时间推进到 08:35：这一炮已经该打了，但假设主循环因某种原因还没触发它。
        // 此时重排**不允许**把它换成 12:39。
        let late = at("2026-12-10 08:35:00");
        plan_pending_tracks(&mut tracks, late);
        let kept = tracks[0].plan.expect("计划不能被清掉");
        assert_eq!(
            kept.slot_ts,
            planned.slot_ts,
            "已排定的 08:30 被改成了 {:?}，当天的定时会永久丢失",
            Local.timestamp_opt(kept.slot_ts, 0).single()
        );
        assert_eq!(kept.fire_ts, planned.fire_ts, "触发时刻也必须保持不变");
    }

    /// 计划的清空只应由 `clear_plan`（消费后）触发；清空后下一轮才重排。
    #[test]
    fn plan_is_rescheduled_only_after_clear() {
        let mut tracks = vec![new_track(seed("a", &["08:30"], 0))];
        let morning = at("2026-12-10 08:00:00");
        plan_pending_tracks(&mut tracks, morning);
        let first = tracks[0].plan.unwrap();

        // 模拟消费后清空
        tracks[0].plan = None;
        plan_pending_tracks(&mut tracks, at("2026-12-10 09:00:00"));
        let next = tracks[0].plan.unwrap();
        assert_ne!(next.slot_ts, first.slot_ts, "清空后应排到下一个点");
        assert_eq!(next.slot_ts, at("2026-12-11 08:30:00").timestamp());
    }

    #[test]
    fn jitter_never_crosses_next_slot() {
        // 08:00 与 08:10 之间只有 9 分钟可用：抖动 30 分钟必须被压到 9 分钟，
        // 否则 08:00 这一炮会跑到 08:10 之后，把下一个执行点整颗吃掉
        let now = at("2026-12-10 07:00:00");
        let p = plan_next(&times(&["08:00", "08:10"]), &ALL_WEEK, 30, 30, now).unwrap();
        assert_eq!(p.slot_ts, at("2026-12-10 08:00:00").timestamp());
        assert_eq!(p.fire_ts - p.slot_ts, 9 * 60, "抖动应被夹到 9 分钟");
    }

    #[test]
    fn jitter_only_moves_later() {
        let now = at("2026-12-10 07:00:00");
        let p = plan_next(&times(&["08:00", "12:00"]), &ALL_WEEK, 10, 0, now).unwrap();
        assert_eq!(p.fire_ts, p.slot_ts, "roll=0 时必须准点，不能提前");

        let p2 = plan_next(&times(&["08:00", "12:00"]), &ALL_WEEK, 10, 7, now).unwrap();
        assert_eq!(p2.fire_ts - p2.slot_ts, 7 * 60);
        assert!(p2.fire_ts > p2.slot_ts, "抖动只能往后");
    }

    #[test]
    fn catch_up_only_when_todays_slot_passed_and_unrun() {
        let m_empty = Marker::default();
        let times = times(&["08:30", "12:39"]);

        // 09:00、今天没跑过 -> 补跑 08:30
        assert_eq!(
            catch_up_slot(&times, &ALL_WEEK, &m_empty, at("2026-12-10 09:00:00")),
            Some("08:30".into())
        );
        // 13:00 -> 补最近的那个 12:39，而不是 08:30
        assert_eq!(
            catch_up_slot(&times, &ALL_WEEK, &m_empty, at("2026-12-10 13:00:00")),
            Some("12:39".into())
        );
        // 07:00 还没到点 -> 不补跑（等正常定时）
        assert_eq!(
            catch_up_slot(&times, &ALL_WEEK, &m_empty, at("2026-12-10 07:00:00")),
            None
        );
        // 今天已经自动跑过 -> 不重复
        let done = Marker {
            date: "2026-12-10".into(),
            slot: "08:30".into(),
        };
        assert_eq!(
            catch_up_slot(&times, &ALL_WEEK, &done, at("2026-12-10 13:00:00")),
            None
        );
        // 昨天跑过、今天没跑 -> 仍要补
        let yesterday = Marker {
            date: "2026-12-09".into(),
            slot: "22:49".into(),
        };
        assert_eq!(
            catch_up_slot(&times, &ALL_WEEK, &yesterday, at("2026-12-10 13:00:00")),
            Some("12:39".into())
        );
    }

    #[test]
    fn catch_up_respects_weekday_filter() {
        // 只在周一/周三/周五跑；2026-12-10 是周四 -> 不补跑
        let m = Marker::default();
        assert_eq!(
            catch_up_slot(
                &times(&["08:30"]),
                &[1, 3, 5],
                &m,
                at("2026-12-10 09:00:00")
            ),
            None
        );
    }

    #[test]
    fn retry_delay_gives_up_after_two() {
        assert_eq!(retry_delay_secs(0), Some(1_800));
        assert_eq!(retry_delay_secs(1), Some(3_600));
        assert_eq!(retry_delay_secs(2), None);
    }

    #[test]
    fn next_run_is_earliest_across_tracks() {
        // 多轨的核心语义：谁先到点就报谁，不能被某一条轨道独占
        let s = SchedulerState::new(vec![
            seed("step", &["23:59"], 0),
            seed("signin", &["00:01"], 0),
        ]);
        let all = s.next_run_ts().unwrap();
        let step = s.next_run_ts_of("step").unwrap();
        let signin = s.next_run_ts_of("signin").unwrap();
        assert_eq!(all, step.min(signin));
        assert!(all <= step && all <= signin);
    }

    #[test]
    fn retry_on_one_track_does_not_affect_another() {
        // A 失败进入重试，不能把 B 也拖进重试；否则一个任务挂了会连累另一个。
        // 失败的那个必须排在第二位：如果放在第一位，"错误地只处理第一个轨道"
        // 这种 bug 会恰好写对目标而让测试假通过（实测踩过）。
        let s = SchedulerState::new(vec![seed("a", &["23:59"], 0), seed("b", &["23:59"], 0)]);
        schedule_retry_after(&s, "b", 2, 0);
        assert!(s.has_pending_retry("b"), "B 应有待重试");
        assert!(!s.has_pending_retry("a"), "A 不应被牵连");

        // 成功则清除本轨道重试
        schedule_retry_after(&s, "b", 2, 2);
        assert!(!s.has_pending_retry("b"));
    }

    #[test]
    fn retry_is_bounded_per_track() {
        let s = SchedulerState::new(vec![seed("a", &["23:59"], 0)]);
        for _ in 0..MAX_RETRIES {
            schedule_retry_after(&s, "a", 1, 0);
        }
        // 两次重试用完后再失败，就不该再排重试
        schedule_retry_after(&s, "a", 1, 0);
        assert!(!s.has_pending_retry("a"), "超过上限应放弃本轮");
    }

    #[test]
    fn update_tracks_keeps_pending_retry_of_surviving_task() {
        // 改个执行时间不该把「刚失败、待重试」一起清掉
        let s = SchedulerState::new(vec![seed("a", &["23:59"], 0)]);
        schedule_retry_after(&s, "a", 1, 0);
        assert!(s.has_pending_retry("a"));

        s.update_tracks(vec![seed("a", &["08:00"], 0), seed("b", &["09:00"], 0)]);
        assert!(s.has_pending_retry("a"), "存活任务的待重试要保留");
        assert!(!s.has_pending_retry("b"), "新任务不该继承别人的重试");
    }

    #[test]
    fn update_tracks_drops_removed_task() {
        let s = SchedulerState::new(vec![seed("a", &["23:59"], 0)]);
        s.update_tracks(vec![seed("b", &["23:59"], 0)]);
        assert!(!s.has_pending_retry("a"));
        assert!(
            s.next_run_ts_of("a").is_none(),
            "已删除的任务不应再有下次时间"
        );
        assert!(s.next_run_ts_of("b").is_some());
    }

    #[test]
    fn empty_tracks_report_no_next_run() {
        // 用户删光任务：不能返回某个默认时刻，否则会去做一件不存在的事
        let s = SchedulerState::new(vec![]);
        assert!(s.next_run_ts().is_none());
        assert_eq!(next_run_label(None), "未设置执行时间");
    }

    #[test]
    fn poisoned_ctl_still_computes_next_run() {
        // 历史问题：锁毒化后 next_run_ts 返回 None，托盘显示「未设置」并永久盲等
        let s = SchedulerState::new(vec![seed("a", &["23:59"], 0)]);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _g = s.ctl.lock().unwrap();
            panic!("poison the mutex");
        }));
        assert!(s.ctl.is_poisoned(), "前提：锁必须真的被毒化");
        assert!(s.next_run_ts().is_some(), "毒化后仍应算出下一次执行时间");
    }

    #[test]
    fn label_shows_weekday_when_not_today() {
        // 明天 08:30 只显示「08:30」会让人以为今天是
        let now = Local::now();
        let tomorrow = localize(
            (now + ChronoDuration::days(1))
                .date_naive()
                .and_hms_opt(8, 30, 0)
                .unwrap(),
        )
        .unwrap();
        let label = next_run_label(Some(tomorrow.timestamp()));
        assert!(label.starts_with('周'), "跨天必须带星期，实际: {label}");
    }
}
