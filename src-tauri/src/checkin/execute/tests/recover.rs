use super::*;

/// 重启恢复：提交之后进程退出。没有状态回查能力的站点标「待核实」，
/// 之后的触发都不再提交。
#[test]
pub(super) fn leftover_submission_is_not_resubmitted_on_a_later_trigger() {
    let dir = tmp();
    let c = conn("c1", "42");
    // 上一次运行在 Submitted 阶段崩溃
    let now = at("2026-12-11 09:00:00").timestamp();
    let mut l = ledger::Ledger::default();
    let biz = biz_key(agentrouter(), &c, "2026-12-11");
    ledger::claim(
        &mut l,
        &biz,
        &format!("site-checkin|slot-{now}"),
        "定时",
        now,
    );
    assert!(ledger::mark_submitted(
        &mut l,
        &biz,
        &format!("site-checkin|slot-{now}"),
        now
    ));
    ledger::save(&dir, &l).unwrap();

    let r = run_at(
        &cfg_with(c),
        &task("agentrouter.daily-login", "c1"),
        Origin::Manual,
        "手动",
        &dir,
        at("2026-12-11 10:00:00"),
    );
    assert!(
        matches!(r.outcome, CheckinOutcome::NeedsVerification { .. }),
        "得到 {}",
        r.outcome.label()
    );
    assert!(r.outcome.settles_day());

    let again = run_at(
        &cfg_with(conn("c1", "42")),
        &task("agentrouter.daily-login", "c1"),
        Origin::Manual,
        "手动",
        &dir,
        at("2026-12-11 11:00:00"),
    );
    assert!(matches!(again.outcome, CheckinOutcome::Skipped { .. }));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
pub(super) fn startup_recovery_lists_unanswered_submissions_and_clears_prepared() {
    let dir = tmp();
    let now = at("2026-12-11 09:00:00").timestamp();
    let tpl = agentrouter();
    let mut l = ledger::Ledger::default();
    let submitted = biz_key(tpl, &conn("c1", "42"), "2026-12-11");
    ledger::claim(&mut l, &submitted, &format!("t|slot-{now}"), "定时", now);
    assert!(ledger::mark_submitted(
        &mut l,
        &submitted,
        &format!("t|slot-{now}"),
        now
    ));
    let prepared = biz_key(tpl, &conn("c2", "43"), "2026-12-11");
    ledger::claim(&mut l, &prepared, &format!("t2|slot-{now}"), "定时", now);
    ledger::save(&dir, &l).unwrap();

    let pending = recover(&dir, at("2026-12-11 12:00:00"));
    assert_eq!(pending.len(), 1, "只有提交后没回执的那一条");
    assert_eq!(pending[0].instance, format!("t|slot-{now}"));
    let after = ledger::load(&dir);
    assert!(
        !after.days.contains_key(&prepared.key()),
        "Prepared 应被清掉"
    );
    assert_eq!(after.days[&submitted.key()].phase, Phase::Submitted);

    let resolved = resolve_recovery(
        &cfg_with(conn("c1", "42")),
        &dir,
        &pending[0],
        at("2026-12-11 12:00:00"),
    )
    .expect("模板与授权都在");
    assert_eq!(resolved.task_id, "t");
    assert!(matches!(
        resolved.result.outcome,
        CheckinOutcome::NeedsVerification { .. }
    ));
    let after = ledger::load(&dir);
    assert_eq!(after.days[&submitted.key()].phase, Phase::Settled);

    // 授权已被解绑的悬案没法核实，留给过期清理
    let mut l = ledger::Ledger::default();
    let orphan = biz_key(tpl, &conn("c9", "99"), "2026-12-11");
    ledger::claim(&mut l, &orphan, &format!("t|slot-{now}"), "定时", now);
    ledger::mark_submitted(&mut l, &orphan, &format!("t|slot-{now}"), now);
    ledger::save(&dir, &l).unwrap();
    let pending = recover(&dir, at("2026-12-11 12:00:00"));
    assert_eq!(pending.len(), 1);
    assert!(
        resolve_recovery(
            &AppConfig::default(),
            &dir,
            &pending[0],
            at("2026-12-11 12:00:00")
        )
        .is_none()
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
pub(super) fn business_day_follows_the_planned_slot_not_the_firing_time() {
    let dir = tmp();
    let cfg = AppConfig::default();
    let late = at("2026-12-12 00:01:00");
    let r = run_at(
        &cfg,
        &task("no.such.template", "c"),
        slot("2026-12-11 23:59:00"),
        "定时",
        &dir,
        late,
    );
    assert_eq!(r.business_day, "2026-12-11");
    let m = run_at(
        &cfg,
        &task("no.such.template", "c"),
        Origin::Manual,
        "手动",
        &dir,
        late,
    );
    assert_eq!(m.business_day, "2026-12-12");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 启动核实里「回查说没签成」要重新打开这一天。曾经是落定成「待确认」：
/// 落定之后手动执行会被去重跳过，提示里的「可手动执行一次」就是一句空话。
#[test]
pub(super) fn recovery_that_finds_no_checkin_reopens_the_day() {
    let now = at("2026-12-12 09:00:00").timestamp();
    let tpl = agentrouter();
    let c = conn("c1", "42");
    let biz = biz_key(tpl, &c, "2026-12-12");
    let mut l = ledger::Ledger::default();
    // 上一个进程在提交之后退出：登记停在 Submitted
    let crashed = "site-checkin|slot-1";
    assert_eq!(
        ledger::claim(&mut l, &biz, crashed, "定时", now),
        Permit::Fresh
    );
    assert!(ledger::mark_submitted(&mut l, &biz, crashed, now));

    let outcome = conclude_recovery(&mut l, &biz, UnresolvedVerdict::NotCheckedIn, "定时", now);
    assert!(
        matches!(outcome, CheckinOutcome::Unconfirmed { ref detail } if detail.contains("可以手动执行"))
    );
    assert_eq!(
        ledger::claim(&mut l, &biz, "site-checkin|manual-2", "手动", now),
        Permit::Fresh,
        "回查显示未签到时，这一天必须能再次提交"
    );

    // 回查有结论（已签到 / 查不了）则照常落定：之后的触发跳过
    let pending = CheckinOutcome::NeedsVerification {
        detail: "请到站点核对".into(),
    };
    let again = "site-checkin|slot-3";
    assert_eq!(
        ledger::claim(&mut l, &biz, again, "定时", now),
        Permit::Fresh
    );
    assert!(ledger::mark_submitted(&mut l, &biz, again, now));
    let outcome = conclude_recovery(
        &mut l,
        &biz,
        UnresolvedVerdict::Settled(pending.clone()),
        "定时",
        now,
    );
    assert_eq!(outcome, pending);
    assert!(matches!(
        ledger::claim(&mut l, &biz, "site-checkin|manual-4", "手动", now),
        Permit::DoneAlready { .. }
    ));
}

/// 「待核实」要一直提醒到用户确认为止；别的结论不进这份清单，
/// 隔得太久的也不再提醒。
#[test]
pub(super) fn unverified_days_are_reminded_until_the_user_acknowledges_them() {
    let dir = tmp();
    let now = at("2026-12-12 09:00:00");
    let tpl = agentrouter();
    let c = conn("c1", "42");
    let cfg = AppConfig::default();
    let mut l = ledger::Ledger::default();
    let pending = biz_key(tpl, &c, "2026-12-12");
    assert_eq!(
        ledger::claim(
            &mut l,
            &pending,
            "site-checkin|slot-1",
            "定时",
            now.timestamp()
        ),
        Permit::Fresh
    );
    ledger::settle(
        &mut l,
        &pending,
        "site-checkin|slot-1",
        &CheckinOutcome::NeedsVerification {
            detail: "请到站点核对".into(),
        },
        now.timestamp(),
    );
    let fine = biz_key(tpl, &c, "2026-12-11");
    ledger::settle(
        &mut l,
        &fine,
        "site-checkin|slot-0",
        &CheckinOutcome::CheckedIn {
            receipt: "r".into(),
        },
        now.timestamp(),
    );
    ledger::save(&dir, &l).unwrap();

    let listed = unverified(&dir, &cfg, now);
    assert_eq!(listed.len(), 1, "只有「待核实」的那一天进清单");
    assert_eq!(listed[0].key, pending.key());
    assert_eq!(listed[0].site, tpl.label);
    assert_eq!(listed[0].business_day, "2026-12-12");
    assert_eq!(listed[0].trigger, "定时");
    assert!(listed[0].account.is_empty(), "没有授权记录时不编造账号标签");

    // 隔得太久（超过保留期）的不再提醒
    assert!(unverified(&dir, &cfg, now + chrono::Duration::days(8)).is_empty());

    // 确认之后不再提醒；不是「待核实」的登记无从确认
    assert!(acknowledge(&dir, &pending.key()));
    assert!(unverified(&dir, &cfg, now).is_empty());
    assert!(!acknowledge(&dir, &fine.key()));
    let _ = std::fs::remove_dir_all(&dir);
}
