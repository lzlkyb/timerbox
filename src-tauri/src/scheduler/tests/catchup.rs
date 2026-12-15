use super::*;

#[test]
pub(super) fn catch_up_only_when_todays_slot_passed_and_unrun() {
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
    // 早上的回执只覆盖早上的点，不能吞掉中午的补跑
    let done = Marker {
        date: "2026-12-10".into(),
        slot: "08:30".into(),
    };
    assert_eq!(
        catch_up_slot(&times, &ALL_WEEK, &done, at("2026-12-10 13:00:00")),
        Some("12:39".into())
    );
    assert_eq!(
        catch_up_slot(&times, &ALL_WEEK, &done, at("2026-12-10 09:00:00")),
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
pub(super) fn catch_up_respects_weekday_filter() {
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

/// 补跑只属于启动。以前每次配置变更都把判定重做一遍：新增任务、启用账号、
/// 改个开关，都会让「今天还没跑过」的任务立刻执行一遍。
#[test]
pub(super) fn catch_up_runs_only_right_after_startup() {
    let mut c = CatchUp::new();
    assert!(c.pending("a", "2026-12-10"), "启动之后先做一轮补跑");
    c.record("a", "2026-12-10");
    assert!(!c.pending("a", "2026-12-10"), "同一天不重复尝试");
    assert!(c.pending("b", "2026-12-10"), "别的任务照常判定");

    // 这一轮查完（没有要补的了）：补跑阶段结束
    c.close();
    // 之后无论是新的一天、新启用的任务，还是配置变更，都不再补跑
    assert!(!c.pending("a", "2026-12-11"));
    assert!(!c.pending("new", "2026-12-10"));
    c.record("late", "2026-12-10");
    assert!(!c.pending("late", "2026-12-10"), "结束后记账也换不回补跑");
}

#[test]
pub(super) fn catch_up_slot_maps_to_todays_plan_instance() {
    let now = at("2026-12-10 13:00:00");
    assert_eq!(
        slot_ts_of_day("12:39", now),
        Some(at("2026-12-10 12:39:00").timestamp())
    );
    assert_eq!(slot_ts_of_day("25:00", now), None);
}

#[test]
fn returning_task_replays_only_the_latest_unacknowledged_slot_in_transit() {
    let start = at("2026-12-10 08:29:00").timestamp_millis();
    let now = at("2026-12-10 08:31:00");
    let slot = at("2026-12-10 08:30:00").timestamp();
    let next = at("2026-12-10 12:00:00").timestamp();
    let mut prior = Marker {
        date: "2026-12-10".into(),
        slot: "08:00".into(),
    };
    let restored = |last: &Marker, since, now| {
        let mut task = new_track(seed("returned", &["08:00", "08:30", "12:00"], 0));
        resume_track(&mut task, last, since, now);
        task.plan.unwrap()
    };
    let due = restored(&prior, start, now);
    assert_eq!((due.slot_ts, due.fire_ts), (slot, now.timestamp()));
    assert_eq!(restored(&prior, now.timestamp_millis(), now).slot_ts, next);
    assert_eq!(
        restored(&prior, start, at("2026-12-10 08:29:59")).fire_ts,
        slot
    );
    prior.slot = "08:30".into();
    assert_eq!(restored(&prior, start, now).slot_ts, next);
}
