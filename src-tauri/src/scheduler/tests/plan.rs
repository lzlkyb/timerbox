use super::*;

#[test]
fn jitter_stays_on_the_scheduled_day() {
    let now = at("2026-12-10 23:00:00");
    let p = plan_next(&times(&["23:55"]), &[4], 10, 10, now).unwrap();
    assert_eq!(p.fire_ts, at("2026-12-10 23:59:00").timestamp());
    let p = plan_next(&times(&["23:59"]), &ALL_WEEK, 30, 30, now).unwrap();
    assert_eq!(p.fire_ts, p.slot_ts);
}

#[test]
fn retry_finishing_after_next_slot_keeps_that_slot() {
    let s = SchedulerState::new(vec![seed("a", &["08:00", "08:31"], 0)]);
    plan_pending_tracks(&mut lock(&s).tracks, at("2026-12-10 08:01:00"));
    let retry_slot = Some(at("2026-12-10 08:00:00").timestamp());
    schedule_retry(&s, "a", false, retry_slot, None);
    clear_plan(&s, "a", retry_slot);
    plan_pending_tracks(&mut lock(&s).tracks, at("2026-12-10 08:31:05"));
    let slot = at("2026-12-10 08:31:00").timestamp();
    assert_eq!(lock(&s).tracks[0].plan.unwrap().slot_ts, slot);
    clear_plan(&s, "a", Some(slot));
    assert!(lock(&s).tracks[0].plan.is_none());
}

#[test]
pub(super) fn parse_valid_and_invalid() {
    assert_eq!(parse_hhmm("08:30"), Some(510));
    assert_eq!(parse_hhmm("22:49"), Some(1369));
    assert_eq!(parse_hhmm("25:00"), None);
    assert_eq!(parse_hhmm("abc"), None);
}

#[test]
pub(super) fn compute_next_picks_future_or_tomorrow() {
    let ts = compute_next(&times(&["00:01", "23:59"]), &ALL_WEEK, Local::now());
    assert!(ts.is_some(), "应算出下一次执行时间");
    assert!(ts.unwrap() > Local::now().timestamp());
}

#[test]
pub(super) fn compute_next_skips_unselected_weekdays() {
    // 只允许周日：周四 10:00 算出来的必须是周日，不能被明天的 08:30 吸走
    let now = at("2026-12-10 10:00:00");
    let ts = compute_next(&times(&["08:30"]), &[0], now).unwrap();
    let dt = Local.timestamp_opt(ts, 0).single().unwrap();
    assert_eq!(dt.weekday().num_days_from_sunday(), 0, "必须落在周日");
    assert_eq!(dt.format("%H:%M").to_string(), "08:30");
}

#[test]
pub(super) fn compute_next_returns_none_without_times() {
    assert_eq!(compute_next(&[], &ALL_WEEK, Local::now()), None);
}

/// 回归守卫：已排定的计划不能在下一轮被重算掉。
///
/// 缺陷原貌：主循环每轮无条件 `t.plan = plan_next(..., now)`。某轮若提前返回
/// （虚假唤醒 / 系统休眠 / 应用状态未就绪），该执行点已过期，`plan_next`
/// 只找严格晚于 now 的点，于是它被悄悄换成一个更晚的点 —— 当天的定时就此丢失。
#[test]
pub(super) fn scheduled_plan_survives_later_rounds() {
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
pub(super) fn plan_is_rescheduled_only_after_clear() {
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
pub(super) fn jitter_never_crosses_next_slot() {
    // 08:00 与 08:10 之间只有 9 分钟可用：抖动 30 分钟必须被压到 9 分钟，
    // 否则 08:00 这一炮会跑到 08:10 之后，把下一个执行点整颗吃掉
    let now = at("2026-12-10 07:00:00");
    let p = plan_next(&times(&["08:00", "08:10"]), &ALL_WEEK, 30, 30, now).unwrap();
    assert_eq!(p.slot_ts, at("2026-12-10 08:00:00").timestamp());
    assert_eq!(p.fire_ts - p.slot_ts, 9 * 60, "抖动应被夹到 9 分钟");
}

#[test]
pub(super) fn jitter_only_moves_later() {
    let now = at("2026-12-10 07:00:00");
    let p = plan_next(&times(&["08:00", "12:00"]), &ALL_WEEK, 10, 0, now).unwrap();
    assert_eq!(p.fire_ts, p.slot_ts, "roll=0 时必须准点，不能提前");

    let p2 = plan_next(&times(&["08:00", "12:00"]), &ALL_WEEK, 10, 7, now).unwrap();
    assert_eq!(p2.fire_ts - p2.slot_ts, 7 * 60);
    assert!(p2.fire_ts > p2.slot_ts, "抖动只能往后");
}
