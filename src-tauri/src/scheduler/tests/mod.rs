use super::*;

mod catchup;
mod plan;
mod retry;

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

/// 回归守卫：保存配置不能丢掉「执行点已经到了、还在抖动窗口里等着」的那一炮。
///
/// 缺陷原貌：`update_tracks` 把所有轨道的计划清空再重排，而重排只找严格晚于
/// 现在的执行点。08:30 的点抖到 08:38，08:33 改个任务名 —— 08:38 那一炮就没了。
#[test]
fn update_tracks_keeps_the_scheduled_plan_when_the_schedule_is_unchanged() {
    let s = SchedulerState::new(vec![seed("a", &["08:30"], 0)]);
    plan_pending_tracks(&mut lock(&s).tracks, at("2026-12-10 08:00:00"));
    let planned = lock(&s).tracks[0].plan.expect("应排出 08:30 的计划");
    assert_eq!(planned.slot_ts, at("2026-12-10 08:30:00").timestamp());

    // 08:33：只改了任务名，时间表没动
    let mut renamed = seed("a", &["08:30"], 0);
    renamed.name = "改过名字".into();
    s.update_tracks(vec![renamed]);

    let c = lock(&s);
    assert_eq!(c.tracks[0].seed.name, "改过名字", "新配置要生效");
    let kept = c.tracks[0].plan.expect("计划不能被清掉");
    assert_eq!(
        kept.fire_ts, planned.fire_ts,
        "抖动窗口内的执行点被换掉了，当天的定时会永久丢失"
    );
}

/// 时间表真的变了：旧计划必须作废，按新的时间表重排。
#[test]
fn update_tracks_drops_the_plan_when_the_schedule_changes() {
    let s = SchedulerState::new(vec![seed("a", &["08:30"], 0)]);
    plan_pending_tracks(&mut lock(&s).tracks, at("2026-12-10 08:00:00"));
    assert!(lock(&s).tracks[0].plan.is_some());

    s.update_tracks(vec![seed("a", &["09:00"], 0)]);
    assert!(
        lock(&s).tracks[0].plan.is_none(),
        "时间表变了就不能沿用旧计划"
    );
    plan_pending_tracks(&mut lock(&s).tracks, at("2026-12-10 08:10:00"));
    let replanned = lock(&s).tracks[0].plan.unwrap();
    assert_eq!(replanned.slot_ts, at("2026-12-10 09:00:00").timestamp());
}

/// 抖动上限变了也算时间表变了：同一炮的抖动需要重掷。
#[test]
fn changing_the_jitter_limit_replans() {
    let s = SchedulerState::new(vec![seed("a", &["08:30"], 0)]);
    plan_pending_tracks(&mut lock(&s).tracks, at("2026-12-10 08:00:00"));
    s.update_tracks(vec![seed("a", &["08:30"], 10)]);
    assert!(lock(&s).tracks[0].plan.is_none(), "抖动变了就该重排");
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
fn update_tracks_keeps_pending_retry_of_surviving_task() {
    // 改个执行时间不该把「刚失败、待重试」一起清掉
    let s = SchedulerState::new(vec![seed("a", &["23:59"], 0)]);
    schedule_retry(&s, "a", true, None, None);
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
