//! 定时调度：可中断的后台线程，动态读取配置里的时间点，计算下一次执行时间。
//! 不依赖 GitHub Actions / 任何外部调度服务，纯本地。
//! 触发统一走 crate::commands::trigger_run()，手动/定时/托盘/补跑/重试共用一条路径。
//!
//! 三层兜底：
//! 1. 补跑——进程重启（含开机自启）时，若今天最近的执行点已过且今天没自动跑过，补一次；
//! 2. 重试——一轮全部账号失败时，30 / 60 分钟后再各试一次，不空等到下一个时间点；
//! 3. 抖动——按配置往后随机延迟若干分钟，避免每天同一分钟提交。

use chrono::{Datelike, Duration as ChronoDuration, Local, LocalResult, TimeZone, Timelike};
use rand::Rng;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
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

pub struct SchedulerState {
    pub running: AtomicBool,
    pub ctl: Mutex<Ctl>,
    pub cv: Condvar,
}

#[derive(Debug, Clone)]
pub struct Ctl {
    pub run_times: Vec<String>,
    /// 允许执行的星期（0=周日 … 6=周六）
    pub weekdays: Vec<u32>,
    /// 往后抖动的最大分钟数
    pub jitter_mins: u32,
    /// 配置变更时置 true 唤醒线程重算下一次执行
    pub wake: bool,
    /// 失败重试的预定时刻（Unix 秒）
    pub retry_at: Option<i64>,
    /// 本轮已经重试的次数
    pub retries: u32,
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
    Idle,
}

impl SchedulerState {
    pub fn new(run_times: Vec<String>, weekdays: Vec<u32>, jitter_mins: u32) -> Self {
        Self {
            running: AtomicBool::new(true),
            ctl: Mutex::new(Ctl {
                run_times,
                weekdays,
                jitter_mins,
                wake: false,
                retry_at: None,
                retries: 0,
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

    pub fn update_schedule(&self, run_times: Vec<String>, weekdays: Vec<u32>, jitter_mins: u32) {
        {
            let mut c = lock(self);
            c.run_times = run_times;
            c.weekdays = weekdays;
            c.jitter_mins = jitter_mins;
            c.wake = true;
        }
        self.cv.notify_all();
    }

    /// 下一次执行时间（Unix 秒）：定时点与重试时刻取更早者。
    pub fn next_run_ts(&self) -> Option<i64> {
        let c = lock(self);
        let slot = compute_next(&c.run_times, &c.weekdays, Local::now());
        match (slot, c.retry_at) {
            (Some(s), Some(r)) => Some(s.min(r)),
            (Some(s), None) => Some(s),
            (None, r) => r,
        }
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

/// 补跑判定：今天有没有「已经过去、但今天还没自动跑过」的执行点。
/// 进程在 08:30 前就开着、或今天已经跑过，都不会返回 Some。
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

/// 根据本轮结果安排重试或清除重试。
fn schedule_retry_after(sched: &SchedulerState, total: usize, success: usize) {
    let mut c = lock(sched);
    if total > 0
        && success == 0
        && let Some(delay) = retry_delay_secs(c.retries)
    {
        c.retry_at = Some(Local::now().timestamp() + delay);
        c.retries += 1;
        return;
    }
    c.retry_at = None;
    c.retries = 0;
}

/// 启动后台线程。返回线程句柄，退出时可 join。
pub fn spawn(
    app: AppHandle,
    sched: Arc<SchedulerState>,
    data_dir: std::path::PathBuf,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let booted = Instant::now();
        let mut grace_pending = true;
        // 同一自然日内只尝试一次补跑，避免「没有任何启用账号」时无限空转
        let mut catch_day: Option<String> = None;

        loop {
            if !sched.running.load(Ordering::SeqCst) {
                break;
            }

            // 0) 启动缓冲：让窗口和网络栈先就绪，也避免「刚跑完就重启」立刻重复执行
            if grace_pending {
                let left = STARTUP_GRACE_SECS.saturating_sub(booted.elapsed().as_secs());
                if left > 0 {
                    let g = lock(&sched);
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

            // 1) 补跑：今天有已过去的执行点，而今天一次都没自动跑过
            if catch_day.as_deref() != Some(today.as_str()) {
                let slot = {
                    let c = lock(&sched);
                    catch_up_slot(&c.run_times, &c.weekdays, &marker::load(&data_dir), now)
                };
                if let Some(slot) = slot {
                    catch_day = Some(today.clone());
                    let summary = crate::commands::trigger_run(&app, "补跑");
                    // 只要真的跑了账号就记标记（含失败），否则失败后会反复补跑打云端
                    if summary.total > 0 {
                        marker::mark(&data_dir, &today, &slot);
                        schedule_retry_after(&sched, summary.total, summary.success);
                    }
                    continue;
                }
            }

            // 2) 计算目标：定时点（含抖动）与重试时刻取更早者
            let jitter = lock(&sched).jitter_mins;
            let roll = if jitter > 0 {
                rand::thread_rng().gen_range(0..=jitter)
            } else {
                0
            };
            let (target, kind, slot_label) = {
                let c = lock(&sched);
                let plan = plan_next(&c.run_times, &c.weekdays, c.jitter_mins, roll, now);
                match (plan, c.retry_at) {
                    (Some(p), Some(r)) if r <= p.fire_ts => (Some(r), Kind::Retry, String::new()),
                    (Some(p), _) => {
                        let label = Local
                            .timestamp_opt(p.slot_ts, 0)
                            .single()
                            .map(|d| d.format("%H:%M").to_string())
                            .unwrap_or_default();
                        (Some(p.fire_ts), Kind::Slot, label)
                    }
                    (None, Some(r)) => (Some(r), Kind::Retry, String::new()),
                    (None, None) => (None, Kind::Idle, String::new()),
                }
            };

            let Some(target) = target else {
                // 没配时间点也没有待重试：短暂等待后在下一轮重新读取配置
                let g = lock(&sched);
                let (mut g, _) = sched
                    .cv
                    .wait_timeout(g, Duration::from_secs(60))
                    .unwrap_or_else(|e| e.into_inner());
                if g.wake {
                    g.wake = false;
                }
                continue;
            };

            let wait_secs = (target - Local::now().timestamp()).max(1) as u64;

            // 可中断等待：配置变更或停止会立即唤醒
            {
                let g = lock(&sched);
                let (mut g, _) = sched
                    .cv
                    .wait_timeout(g, Duration::from_secs(wait_secs))
                    .unwrap_or_else(|e| e.into_inner());
                if g.wake {
                    g.wake = false;
                    // 配置变了：补跑判定也应重新做一次
                    catch_day = None;
                    continue;
                }
            }

            if !sched.running.load(Ordering::SeqCst) {
                break;
            }
            // Condvar 允许虚假唤醒、系统休眠也会让等待提前返回；只有真的到点才触发
            if Local::now().timestamp() < target {
                continue;
            }
            if app.try_state::<crate::app_state::AppState>().is_none() {
                continue;
            }

            let trigger = match kind {
                Kind::Retry => {
                    lock(&sched).retry_at = None;
                    "重试"
                }
                _ => "定时",
            };
            let summary = crate::commands::trigger_run(&app, trigger);
            if kind == Kind::Slot && summary.total > 0 {
                let fired = Local::now().format("%Y-%m-%d").to_string();
                marker::mark(&data_dir, &fired, &slot_label);
            }
            schedule_retry_after(&sched, summary.total, summary.success);
        }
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
            catch_up_slot(&times(&["08:30"]), &[1, 3, 5], &m, at("2026-12-10 09:00:00")),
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
    fn poisoned_ctl_still_computes_next_run() {
        // 历史问题：锁毒化后 next_run_ts 返回 None，托盘显示「未设置」并永久盲等
        let s = SchedulerState::new(times(&["23:59"]), ALL_WEEK.to_vec(), 0);
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _g = s.ctl.lock().unwrap();
            panic!("poison the mutex");
        }));
        assert!(s.ctl.is_poisoned(), "前提：锁必须真的被毒化");
        assert!(s.next_run_ts().is_some(), "毒化后仍应算出下一次执行时间");
    }

    #[test]
    fn label_shows_weekday_when_not_today() {
        // 明天 08:30 只显示「08:30」会让人以为是今天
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
