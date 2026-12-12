use super::*;

#[test]
pub(super) fn unknown_template_is_rejected() {
    let dir = tmp();
    let r = run_at(
        &AppConfig::default(),
        &task("no.such.template", "c"),
        Origin::Manual,
        "手动",
        &dir,
        at("2026-12-11 09:00:00"),
    );
    assert!(matches!(r.outcome, CheckinOutcome::SiteRejected { .. }));
    assert!(!r.outcome.is_retryable());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 授权被解绑后，依赖它的任务进入待授权：暂停任务并通知，不重试。
#[test]
pub(super) fn missing_connection_pauses_the_task() {
    let dir = tmp();
    let r = run_at(
        &AppConfig::default(),
        &task("agentrouter.daily-login", "gone"),
        Origin::Manual,
        "定时",
        &dir,
        at("2026-12-11 09:00:00"),
    );
    assert!(r.outcome.pauses_task());
    assert!(r.outcome.is_failure());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 首次绑定就拿到当天的回执：同一天之后的自动重登跳过，不重复登录。
#[test]
pub(super) fn binding_receipt_dedups_the_scheduled_run_of_that_day() {
    let dir = tmp();
    let c = conn("c1", "42");
    let cfg = cfg_with(c.clone());
    record_binding(
        &dir,
        agentrouter(),
        &c,
        &checked_in(),
        at("2026-12-11 08:40:00"),
    );

    // run_at 会重新从磁盘读登记，等价于一次进程重启
    let r = run_at(
        &cfg,
        &task("agentrouter.daily-login", "c1"),
        slot("2026-12-11 09:00:00"),
        "定时",
        &dir,
        at("2026-12-11 09:00:00"),
    );
    assert!(
        matches!(r.outcome, CheckinOutcome::Skipped { .. }),
        "绑定已拿到回执，却得到 {}",
        r.outcome.label()
    );
    // 第二天是新的业务日，不受影响
    let next = run_at(
        &cfg,
        &task("agentrouter.daily-login", "c1"),
        slot("2026-12-12 09:00:00"),
        "定时",
        &dir,
        at("2026-12-12 09:00:00"),
    );
    assert_ne!(next.business_day, r.business_day);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 定时与手动重叠：定时跑过之后，手动再点「执行」不会再次提交。
#[test]
pub(super) fn manual_run_after_scheduled_success_is_skipped() {
    let dir = tmp();
    let c = conn("c1", "42");
    let now = at("2026-12-11 09:00:00").timestamp();
    let mut l = ledger::Ledger::default();
    let biz = biz_key(agentrouter(), &c, "2026-12-11");
    ledger::settle(
        &mut l,
        &biz,
        &format!("site-checkin|slot-{now}"),
        &checked_in(),
        now,
    );
    ledger::save(&dir, &l).unwrap();

    let r = run_at(
        &cfg_with(c),
        &task("agentrouter.daily-login", "c1"),
        Origin::Manual,
        "手动",
        &dir,
        at("2026-12-11 10:00:00"),
    );
    match &r.outcome {
        CheckinOutcome::Skipped { reason } => {
            assert!(reason.contains("不重复提交"), "{reason}")
        }
        other => panic!("应跳过，得到 {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
