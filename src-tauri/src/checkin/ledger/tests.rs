use super::*;

fn key(day: &str) -> BizKey {
    BizKey {
        site: "agentrouter.daily-login".into(),
        account: "42".into(),
        item: "agentrouter.daily-login".into(),
        day: day.into(),
    }
}

fn ok() -> CheckinOutcome {
    CheckinOutcome::CheckedIn {
        receipt: "checked_in=true".into(),
    }
}

#[test]
fn claim_then_submit_then_settle() {
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    assert_eq!(claim(&mut l, &k, "t|slot-1", "定时", 1), Permit::Fresh);
    assert_eq!(l.days[&k.key()].phase, Phase::Prepared);

    assert!(mark_submitted(&mut l, &k, "t|slot-1", 2));
    assert_eq!(l.days[&k.key()].phase, Phase::Submitted);

    settle(&mut l, &k, "t|slot-1", &ok(), 3);
    assert_eq!(l.days[&k.key()].phase, Phase::Settled);
    assert_eq!(l.instances["t|slot-1"], ok());
}

/// 同一业务日：定时跑过之后，手动再点「执行」不能再次提交。
#[test]
fn settled_day_blocks_later_trigger_from_another_instance() {
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    claim(&mut l, &k, "t|slot-1", "定时", 1);
    mark_submitted(&mut l, &k, "t|slot-1", 2);
    settle(&mut l, &k, "t|slot-1", &ok(), 3);

    assert_eq!(
        claim(&mut l, &k, "t|manual-9", "手动", 9),
        Permit::DoneAlready {
            outcome: Some(ok()),
            trigger: "定时".into()
        }
    );
}

/// 同一个计划实例只执行一次：补跑、监管重启都不会让同一炮再打一遍。
#[test]
fn same_plan_instance_is_not_executed_twice() {
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    claim(&mut l, &k, "t|slot-1", "定时", 1);
    mark_submitted(&mut l, &k, "t|slot-1", 2);
    settle(&mut l, &k, "t|slot-1", &ok(), 3);

    // 换到下一天：业务键变了，但同一个实例键仍然有结论
    let next = key("2026-12-12");
    assert_eq!(
        claim(&mut l, &next, "t|slot-1", "补跑", 4),
        Permit::DoneAlready {
            outcome: Some(ok()),
            trigger: "同一计划实例".into()
        }
    );
    assert!(!l.days.contains_key(&next.key()), "被拒的触发不能留下登记");
}

/// 重试走同一个实例键：提交前失败后 release，第二次才能重新占用。
#[test]
fn retry_after_pre_submit_failure_can_reclaim_same_instance() {
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    assert_eq!(claim(&mut l, &k, "t|slot-1", "定时", 1), Permit::Fresh);
    release(&mut l, &k, "t|slot-1");
    assert!(l.days.is_empty());
    assert_eq!(claim(&mut l, &k, "t|slot-1", "重试", 2), Permit::Fresh);
}

/// 进程在提交之前退出：遗留的 Prepared 可以被任何实例接管。
#[test]
fn leftover_prepared_is_taken_over() {
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    claim(&mut l, &k, "t|slot-1", "定时", 1);
    assert_eq!(claim(&mut l, &k, "t|slot-2", "补跑", 2), Permit::Fresh);
    assert_eq!(l.days[&k.key()].instance, "t|slot-2");
}

/// 进程在提交之后、拿到回执之前退出：不能重复提交。
#[test]
fn leftover_submitted_is_reported_unresolved_not_reclaimed() {
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    claim(&mut l, &k, "t|slot-1", "定时", 7);
    mark_submitted(&mut l, &k, "t|slot-1", 8);
    assert_eq!(
        claim(&mut l, &k, "t|slot-2", "补跑", 9),
        Permit::Unresolved {
            instance: "t|slot-1".into(),
            trigger: "定时".into(),
            at: 8
        }
    );
    // 拒绝之后登记必须原样保留，不能被改成新实例的 Prepared
    assert_eq!(l.days[&k.key()].phase, Phase::Submitted);
    assert_eq!(l.days[&k.key()].instance, "t|slot-1");
}

/// release 只能撤销自己的 Prepared：已发出的提交不能被「撤销」成没提交过。
#[test]
fn release_cannot_erase_a_submitted_entry() {
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    claim(&mut l, &k, "t|slot-1", "定时", 1);
    mark_submitted(&mut l, &k, "t|slot-1", 2);
    release(&mut l, &k, "t|slot-1");
    assert_eq!(l.days[&k.key()].phase, Phase::Submitted);

    // 别的实例的 Prepared 也不能被误删
    let k2 = key("2026-12-12");
    claim(&mut l, &k2, "t|slot-1", "定时", 1);
    release(&mut l, &k2, "t|other");
    assert!(l.days.contains_key(&k2.key()));
}

/// 适配器证明了「动作没有发出去」时，已提交的登记可以作废；
/// 但只有结论自己声明「不落定业务日」才允许，别的不行。
#[test]
fn abort_retires_only_a_non_settling_submission_of_this_instance() {
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    claim(&mut l, &k, "t|slot-1", "定时", 1);
    mark_submitted(&mut l, &k, "t|slot-1", 2);

    // 落定的结论不能走作废：登记原样保留
    abort(&mut l, &k, "t|slot-1", &ok());
    assert_eq!(l.days[&k.key()].phase, Phase::Submitted);
    // 不是这个实例的登记也不能动
    let retryable = CheckinOutcome::Retryable {
        detail: String::new(),
    };
    abort(&mut l, &k, "t|slot-2", &retryable);
    assert_eq!(l.days[&k.key()].phase, Phase::Submitted);

    abort(&mut l, &k, "t|slot-1", &retryable);
    assert!(
        !l.days.contains_key(&k.key()),
        "登录窗口没开出来的那次不该占着这一天"
    );
    // 作废之后当天可以重新执行
    assert_eq!(claim(&mut l, &k, "t|slot-2", "重试", 3), Permit::Fresh);
}

/// 登记不属于本实例时不允许推进到 Submitted —— 调用方据此放弃提交。
#[test]
fn mark_submitted_rejects_foreign_instance() {
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    claim(&mut l, &k, "t|slot-1", "定时", 1);
    assert!(!mark_submitted(&mut l, &k, "t|slot-2", 2));
    assert!(!mark_submitted(&mut l, &key("2027-01-01"), "t|slot-1", 2));
    assert_eq!(l.days[&k.key()].phase, Phase::Prepared);
}

#[test]
fn reopen_after_status_check_lets_the_day_run_again() {
    // 提交后没回执 -> 回查显示没签成 -> 当天可以再提交一次
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    claim(&mut l, &k, "t|slot-1", "定时", 1);
    mark_submitted(&mut l, &k, "t|slot-1", 2);
    reopen(&mut l, &k);
    assert_eq!(claim(&mut l, &k, "t|slot-2", "重试", 3), Permit::Fresh);
}

#[test]
fn resolve_settles_whichever_instance_submitted() {
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    claim(&mut l, &k, "t|slot-1", "定时", 1);
    mark_submitted(&mut l, &k, "t|slot-1", 2);
    let v = CheckinOutcome::NeedsVerification { detail: "d".into() };
    resolve(&mut l, &k, &v, 3);
    assert_eq!(l.days[&k.key()].phase, Phase::Settled);
    assert_eq!(l.days[&k.key()].trigger, "定时");
    assert_eq!(l.instances["t|slot-1"], v);
}

#[test]
fn open_submissions_and_prepared_are_separable() {
    let mut l = Ledger::default();
    claim(&mut l, &key("2026-12-10"), "a|slot-1", "定时", 1);
    claim(&mut l, &key("2026-12-11"), "b|slot-2", "定时", 1);
    mark_submitted(&mut l, &key("2026-12-11"), "b|slot-2", 2);
    claim(&mut l, &key("2026-12-12"), "c|slot-3", "定时", 1);
    settle(&mut l, &key("2026-12-12"), "c|slot-3", &ok(), 3);

    let open = open_submissions(&l);
    assert_eq!(open.len(), 1, "只有提交后未回执的那一条");
    assert_eq!(open[0].1.instance, "b|slot-2");

    assert_eq!(clear_prepared(&mut l), 1, "只清 Prepared");
    assert_eq!(l.days.len(), 2);
}

#[test]
fn prune_drops_old_days_and_instances_but_keeps_recent() {
    let now = 1_800_000_000;
    let mut l = Ledger::default();
    let old_ts = now - KEEP_SECS - 10;
    let recent_ts = now - 60;
    claim(
        &mut l,
        &key("old"),
        &format!("a|slot-{old_ts}"),
        "定时",
        old_ts,
    );
    claim(
        &mut l,
        &key("new"),
        &format!("b|manual-{recent_ts}"),
        "手动",
        recent_ts,
    );
    settle(
        &mut l,
        &key("new"),
        &format!("b|manual-{recent_ts}"),
        &ok(),
        recent_ts,
    );
    l.instances.insert("c|slot-1".into(), ok());
    prune(&mut l, now);
    assert!(!l.days.contains_key(&key("old").key()));
    assert!(l.days.contains_key(&key("new").key()));
    assert!(!l.instances.contains_key("c|slot-1"));
    assert!(l.instances.contains_key(&format!("b|manual-{recent_ts}")));
}

#[test]
fn save_load_roundtrip_and_garbage_falls_back_to_empty() {
    let dir = std::env::temp_dir().join(format!("timerbox_ledger_{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();

    let mut l = Ledger::default();
    let k = key("2026-12-11");
    claim(&mut l, &k, "t|slot-1", "定时", 1);
    mark_submitted(&mut l, &k, "t|slot-1", 2);
    save(&dir, &l).unwrap();
    assert_eq!(load(&dir), l, "重启后读到的登记必须与落盘前一致");

    // 损坏的登记不能让签到永久停摆
    fs::write(data_file(&dir), b"{not json").unwrap();
    assert_eq!(load(&dir), Ledger::default());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn biz_key_roundtrip_through_string() {
    let k = key("2026-12-11");
    let s = k.key();
    assert_eq!(
        parse_biz_key(&s),
        Some((
            "agentrouter.daily-login",
            "42",
            "agentrouter.daily-login",
            "2026-12-11"
        ))
    );
    assert_eq!(parse_biz_key("only|two"), None);
    assert_eq!(
        task_of_instance("agentrouter-checkin|slot-17"),
        Some("agentrouter-checkin")
    );
}

/// 重开当天后，同一个手动实例键（同一秒的时间戳）必须能重新占用。
#[test]
fn reopen_clears_the_instance_entry_of_that_day() {
    let mut l = Ledger::default();
    let k = key("2026-12-11");
    let instance = "t|manual-1";
    claim(&mut l, &k, instance, "定时", 1);
    mark_submitted(&mut l, &k, instance, 2);
    settle(&mut l, &k, instance, &ok(), 3);
    assert!(l.instances.contains_key(instance));

    reopen(&mut l, &k);
    assert!(!l.instances.contains_key(instance));
    assert_eq!(claim(&mut l, &k, instance, "手动", 3), Permit::Fresh);
}
