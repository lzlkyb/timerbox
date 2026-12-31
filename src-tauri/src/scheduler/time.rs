use super::*;

pub(super) fn new_track(seed: TrackSeed) -> Track {
    Track {
        seed,
        retry_at: None,
        retries: 0,
        retry_slot: None,
        plan: None,
        roll: 0,
    }
}

/// 两条轨道定义的时间表是否相同。只有这三项会影响计划，任务名之类的改动不算。
pub(super) fn same_schedule(a: &TrackSeed, b: &TrackSeed) -> bool {
    a.times == b.times && a.weekdays == b.weekdays && a.jitter_mins == b.jitter_mins
}

/// 启动补跑的簿记。
///
/// 补跑只 promise 给「进程重启」：启动之后做一轮就结束。以前每次配置变更都把
/// 判定重做一遍，于是任何一次保存配置 —— 新增任务、启用账号、改个开关 ——
/// 都会让「今天还没跑过」的任务立刻执行一遍，用户完全没料到。
#[derive(Debug, Default)]
pub(super) struct CatchUp {
    /// 是否还处在启动补跑阶段。一轮判定查不到要补的任务时结束。
    pub(super) open: bool,
    /// 每个任务同一自然日只尝试一次补跑，避免「没有任何启用账号」时无限空转
    pub(super) tried: HashMap<String, String>,
}

impl CatchUp {
    pub(super) fn new() -> Self {
        Self {
            open: true,
            tried: HashMap::new(),
        }
    }

    /// 这个任务此刻要不要做补跑判定。
    pub(super) fn pending(&self, task_id: &str, today: &str) -> bool {
        self.open && self.tried.get(task_id).is_none_or(|d| d != today)
    }

    pub(super) fn record(&mut self, task_id: &str, today: &str) {
        self.tried.insert(task_id.to_string(), today.to_string());
    }

    /// 启动这一轮查完了。之后的配置变更不再触发补跑，下一个执行点照常来。
    pub(super) fn close(&mut self) {
        self.open = false;
    }
}

/// 轨道下一次执行的显示时刻：已排定的计划优先（含抖动，与实际触发一致），
/// 否则用不抖动的计划点（此时线程还没排计划，属于启动瞬间的短暂状态）。
pub(super) fn track_next_ts(t: &Track) -> Option<i64> {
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
pub(super) fn localize(ndt: chrono::NaiveDateTime) -> Option<chrono::DateTime<Local>> {
    match Local.from_local_datetime(&ndt) {
        LocalResult::Single(dt) => Some(dt),
        LocalResult::Ambiguous(a, _) => Some(a),
        LocalResult::None => None,
    }
}

/// 严格晚于 `now` 的最近执行点，按星期过滤。今天没有就往后找，最多看 7 天。
pub(super) fn compute_next(
    times: &[String],
    weekdays: &[u32],
    now: chrono::DateTime<Local>,
) -> Option<i64> {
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
pub(super) struct Plan {
    /// 计划执行点（配置里写的那一分钟）
    pub(super) slot_ts: i64,
    /// 叠加抖动后真正触发的时刻
    pub(super) fire_ts: i64,
}

/// 计算下一次执行计划：`roll` 为本次随机数（0..=jitter_mins）。
/// 抖动只往后推，且绝不越过下一个执行点——越过就会把下一个点整颗吃掉。
pub(super) fn plan_next(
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
    // 跨日后站点已开始下一次签到，昨天的时点不能占用今天的奖励。
    let until_midnight = i64::from(1439 - slot_dt.hour() * 60 - slot_dt.minute());
    let mut off = i64::from(roll.min(jitter_mins))
        .min(room)
        .min(until_midnight);
    // 部分时区在午夜附近切换夏令时，实际剩余分钟可能更少。
    while off > 0 && (slot_dt + ChronoDuration::minutes(off)).date_naive() != slot_dt.date_naive() {
        off -= 1;
    }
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
    let done = (marker.date == now.format("%Y-%m-%d").to_string())
        .then(|| parse_hhmm(&marker.slot).unwrap_or(1439));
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
    best.filter(|m| done.is_none_or(|d| *m > d))
        .map(|m| format!("{:02}:{:02}", m / 60, m % 60))
}

/// 交接版本由发起端的 Unix 毫秒生成。只追补交接期间最近的未处理时点，
/// 避免用户在下午切回时意外执行早上已经错过的任务。
pub(super) fn resume_track(
    track: &mut Track,
    last: &Marker,
    started_ms: i64,
    now: chrono::DateTime<Local>,
) {
    let seed = &track.seed;
    if let Some(slot) = catch_up_slot(&seed.times, &seed.weekdays, last, now)
        && let Some(slot_ts) = slot_ts_of_day(&slot, now)
        && slot_ts >= started_ms.div_euclid(1000)
    {
        track.plan = Some(Plan {
            slot_ts,
            fire_ts: now.timestamp(),
        });
    }
    // 确认时还未到点，也要立即排好下一次，避免线程唤醒跨过时点。
    plan_pending_tracks(std::slice::from_mut(track), now);
}

/// 下一轮重试延迟（秒）；达到上限返回 None 表示放弃本轮。
pub(super) fn retry_delay_secs(retries: u32) -> Option<i64> {
    if retries >= MAX_RETRIES {
        return None;
    }
    Some(RETRY_BASE_SECS * (i64::from(retries) + 1))
}

/// 通用重试安排。`retryable` 由执行入口按任务类型判定：
/// 刷步看「全失败」，签到只认「提交之前的临时故障」—— 待授权、待核实、
/// 站点异常排回队列只会在同样的地方再失败一次。`slot` 是这一轮所属的计划实例。
///
/// `retry_after`：站点限流时要求的最短间隔（秒）。它只能把重试往后推，
/// 推不了太久 —— 站点说等十分钟、而本来的退避就要等半小时时，照半小时来。
pub(super) fn schedule_retry(
    sched: &SchedulerState,
    task_id: &str,
    retryable: bool,
    slot: Option<i64>,
    retry_after: Option<i64>,
) {
    let mut c = lock(sched);
    let Some(t) = c.tracks.iter_mut().find(|t| t.seed.task_id == task_id) else {
        return;
    };
    if retryable && let Some(delay) = retry_delay_secs(t.retries) {
        let floor = retry_after.unwrap_or(0).clamp(0, RETRY_AFTER_CAP_SECS);
        t.retry_at = Some(Local::now().timestamp() + delay.max(floor));
        t.retry_slot = slot;
        t.retries += 1;
        return;
    }
    t.retry_at = None;
    t.retry_slot = None;
    t.retries = 0;
}

/// 今天某个时间点（HH:MM）对应的 Unix 秒。补跑用它还原出计划实例。
pub(super) fn slot_ts_of_day(label: &str, now: chrono::DateTime<Local>) -> Option<i64> {
    let m = parse_hhmm(label)?;
    let ndt = now
        .date_naive()
        .and_hms_opt((m / 60) as u32, (m % 60) as u32, 0)?;
    localize(ndt).map(|d| d.timestamp())
}

/// 重试和补跑结束时，轨道上可能已经排好甚至到达下一时点，只消费对应实例。
pub(super) fn clear_plan(sched: &SchedulerState, task_id: &str, slot: Option<i64>) {
    let mut c = lock(sched);
    if let Some(t) = c.tracks.iter_mut().find(|t| t.seed.task_id == task_id)
        && t.plan.is_some_and(|p| Some(p.slot_ts) == slot)
    {
        t.plan = None;
    }
}

/// 只给「还没有计划」的轨道排计划，已有计划原样保留。
///
/// 抽成函数是为了能被测试直接调用：这条「不重算」的纪律正是防「错过的点被
/// 静默丢弃」的关键，必须能单独验证它没有退化。
pub(super) fn plan_pending_tracks(tracks: &mut [Track], now: chrono::DateTime<Local>) {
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
