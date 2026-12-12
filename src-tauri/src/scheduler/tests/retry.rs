use super::*;

#[test]
pub(super) fn retry_delay_gives_up_after_two() {
    assert_eq!(retry_delay_secs(0), Some(1_800));
    assert_eq!(retry_delay_secs(1), Some(3_600));
    assert_eq!(retry_delay_secs(2), None);
}

/// 签到任务只有「提交之前的临时故障」才重试。待授权、待核实、站点异常
/// 都是不可重试的结论 —— 排回队列只会在同样的地方再失败一次，
/// 对「待核实」来说还等于重复提交。
#[test]
pub(super) fn retry_is_scheduled_only_when_the_run_says_retryable() {
    use crate::checkin::CheckinOutcome as O;
    let s = SchedulerState::new(vec![seed("checkin", &["23:59"], 0)]);
    // 不可重试的结论：每一条都不该把任务排回队列
    for outcome in [
        O::NeedsAuth {
            reason: String::new(),
        },
        O::NeedsVerification {
            detail: String::new(),
        },
        O::SiteRejected {
            detail: String::new(),
        },
        O::Refused {
            detail: String::new(),
        },
        O::CheckedIn {
            receipt: String::new(),
        },
        O::AlreadyCheckedIn {
            evidence: String::new(),
        },
        O::Unconfirmed {
            detail: String::new(),
        },
    ] {
        schedule_retry(
            &s,
            "checkin",
            outcome.is_retryable(),
            Some(1_700_000_000),
            None,
        );
        assert!(
            !s.has_pending_retry("checkin"),
            "{} 不应排重试",
            outcome.label()
        );
    }

    let transient = O::Retryable {
        detail: String::new(),
    };
    schedule_retry(
        &s,
        "checkin",
        transient.is_retryable(),
        Some(1_700_000_000),
        None,
    );
    assert!(s.has_pending_retry("checkin"), "提交前的临时故障应排重试");
    let slot = lock(&s).tracks[0].retry_slot;
    assert_eq!(slot, Some(1_700_000_000), "重试要记住自己属于哪个计划实例");

    // 不可重试的结果同时清掉已有的重试
    schedule_retry(&s, "checkin", false, None, None);
    assert!(!s.has_pending_retry("checkin"));
}

/// 站点限流给的 `Retry-After` 只作下限：比本来的退避长就往后推，
/// 比退避短（或写了负数）就忽略；最长认 3 小时，再长交给下一个执行点。
#[test]
pub(super) fn retry_after_only_pushes_the_retry_later() {
    let s = SchedulerState::new(vec![seed("checkin", &["23:59"], 0)]);
    let now = Local::now().timestamp();

    // 站点要求等 600 秒，比第一次退避（1800 秒）短：照退避走
    schedule_retry(&s, "checkin", true, None, Some(600));
    let t = lock(&s).tracks[0].retry_at.expect("应排重试");
    assert!(
        (now + RETRY_BASE_SECS..=now + RETRY_BASE_SECS + 5).contains(&t),
        "{t}"
    );

    // 站点要求等 2 小时，比退避长：按站点说的来
    let s = SchedulerState::new(vec![seed("checkin", &["23:59"], 0)]);
    schedule_retry(&s, "checkin", true, None, Some(7200));
    let t = lock(&s).tracks[0].retry_at.expect("应排重试");
    assert!((now + 7200..=now + 7200 + 5).contains(&t), "{t}");

    // 站点要求等一天：封顶 3 小时，不用一整天都在等
    let s = SchedulerState::new(vec![seed("checkin", &["23:59"], 0)]);
    schedule_retry(&s, "checkin", true, None, Some(86_400));
    let t = lock(&s).tracks[0].retry_at.expect("应排重试");
    assert!(
        (now + RETRY_AFTER_CAP_SECS..=now + RETRY_AFTER_CAP_SECS + 5).contains(&t),
        "{t}"
    );

    // 负数当作没给：不能把重试排到过去（那样会立刻重跑）
    let s = SchedulerState::new(vec![seed("checkin", &["23:59"], 0)]);
    schedule_retry(&s, "checkin", true, None, Some(-30));
    let t = lock(&s).tracks[0].retry_at.expect("应排重试");
    assert!(
        (now + RETRY_BASE_SECS..=now + RETRY_BASE_SECS + 5).contains(&t),
        "{t}"
    );
}

/// 改时间表时，待重试所属的计划实例也要一起保留，否则重试会变成一个没有实例的触发。
#[test]
pub(super) fn update_tracks_keeps_retry_slot() {
    let s = SchedulerState::new(vec![seed("a", &["23:59"], 0)]);
    schedule_retry(&s, "a", true, Some(1_700_000_100), None);
    s.update_tracks(vec![seed("a", &["08:00"], 0)]);
    assert_eq!(lock(&s).tracks[0].retry_slot, Some(1_700_000_100));
}

#[test]
pub(super) fn retry_on_one_track_does_not_affect_another() {
    // A 失败进入重试，不能把 B 也拖进重试；否则一个任务挂了会连累另一个。
    // 失败的那个必须排在第二位：如果放在第一位，"错误地只处理第一个轨道"
    // 这种 bug 会恰好写对目标而让测试假通过（实测踩过）。
    let s = SchedulerState::new(vec![seed("a", &["23:59"], 0), seed("b", &["23:59"], 0)]);
    schedule_retry(&s, "b", true, None, None);
    assert!(s.has_pending_retry("b"), "B 应有待重试");
    assert!(!s.has_pending_retry("a"), "A 不应被牵连");

    // 成功则清除本轨道重试
    schedule_retry(&s, "b", false, None, None);
    assert!(!s.has_pending_retry("b"));
}

#[test]
pub(super) fn retry_is_bounded_per_track() {
    let s = SchedulerState::new(vec![seed("a", &["23:59"], 0)]);
    for _ in 0..MAX_RETRIES {
        schedule_retry(&s, "a", true, None, None);
    }
    // 两次重试用完后再失败，就不该再排重试
    schedule_retry(&s, "a", true, None, None);
    assert!(!s.has_pending_retry("a"), "超过上限应放弃本轮");
}
