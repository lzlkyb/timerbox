use super::*;
use crate::config::TaskSpec;

fn pending_ledger(now: i64, outcome: CheckinOutcome) -> (ledger::Ledger, BizKey) {
    let tpl = agentrouter();
    let c = conn("c1", "42");
    let biz = biz_key(tpl, &c, "2026-12-12");
    let mut l = ledger::Ledger::default();
    ledger::settle(&mut l, &biz, "site-checkin|slot-1", &outcome, now);
    (l, biz)
}

/// 自动核对只挑「今天、还没确认、还没查够次数」的待核实 / 待确认，
/// 并且两轮之间必须隔开——否则后台线程每 60 秒就给同一个站点开一次浏览器。
#[test]
pub(super) fn auto_due_picks_only_todays_unconfirmed_pending_and_respects_gap() {
    let now = at("2026-12-12 09:00:00").timestamp();
    let tpl = agentrouter();
    let c = conn("c1", "42");
    let cfg = cfg_with(c.clone());
    let mut l = ledger::Ledger::default();

    // 今天待核实：到期
    let today_pending = biz_key(tpl, &cfg.site_connections[0], "2026-12-12");
    ledger::settle(
        &mut l,
        &today_pending,
        "site-checkin|slot-1",
        &CheckinOutcome::NeedsVerification {
            detail: "请到站点核对".into(),
        },
        now,
    );
    // 今天已签到：不是待核实，不该进自动核对
    let today_ok = BizKey {
        account: "43".into(),
        ..today_pending.clone()
    };
    ledger::settle(&mut l, &today_ok, "site-checkin|slot-2", &checked_in(), now);
    // 昨天的待核实：状态接口只能回答今天，不回查
    let yesterday = BizKey {
        day: "2026-12-11".into(),
        ..today_pending.clone()
    };
    ledger::settle(
        &mut l,
        &yesterday,
        "site-checkin|slot-0",
        &CheckinOutcome::NeedsVerification {
            detail: "请到站点核对".into(),
        },
        now,
    );

    let due = ledger::auto_due(&l, &["2026-12-12"], now, 120, 6);
    assert_eq!(due.len(), 1, "只挑今天待核实的那一条");
    assert_eq!(due[0].0, today_pending.key());

    // 刚核对过就隔开，不重复开浏览器
    ledger::note_recheck(&mut l, &today_pending.key(), now);
    let due = ledger::auto_due(&l, &["2026-12-12"], now + 60, 120, 6);
    assert!(due.is_empty(), "间隔未到不再核对");
    let due = ledger::auto_due(&l, &["2026-12-12"], now + 120, 120, 6);
    assert_eq!(due.len(), 1, "间隔到了才能再核对");

    // 查够轮数就停手，留给用户
    for _ in 0..6 {
        ledger::note_recheck(&mut l, &today_pending.key(), now);
    }
    assert!(
        ledger::auto_due(&l, &["2026-12-12"], now + 999, 1, 6).is_empty(),
        "超过自动核对轮数上限后不再自动查"
    );
}

/// 用户确认过以后，自动核对不再碰这一条——那是用户已经拍板的结果。
#[test]
pub(super) fn auto_due_skips_acknowledged_entries() {
    let now = at("2026-12-12 09:00:00").timestamp();
    let (mut l, biz) = pending_ledger(
        now,
        CheckinOutcome::Unconfirmed {
            detail: "待确认".into(),
        },
    );
    assert_eq!(ledger::auto_due(&l, &["2026-12-12"], now, 0, 6).len(), 1);
    assert!(ledger::acknowledge(&mut l, &biz.key()));
    assert!(
        ledger::auto_due(&l, &["2026-12-12"], now, 0, 6).is_empty(),
        "用户已确认的不再自动核对"
    );
}

/// 自动核对动作（查不到时记一轮尝试）不会把待核实的结论改掉。
#[test]
pub(super) fn note_recheck_keeps_the_pending_outcome() {
    let now = at("2026-12-12 09:00:00").timestamp();
    let (mut l, biz) = pending_ledger(
        now,
        CheckinOutcome::NeedsVerification {
            detail: "请到站点核对".into(),
        },
    );
    ledger::note_recheck(&mut l, &biz.key(), now);
    let entry = &l.days[&biz.key()];
    assert_eq!(entry.rechecks, 1);
    assert_eq!(entry.last_recheck_at, now);
    assert!(matches!(
        entry.outcome,
        Some(CheckinOutcome::NeedsVerification { .. })
    ));
    assert!(!entry.acknowledged);
    let _ = TaskSpec::SiteCheckin {
        template: "x".into(),
        connection: "y".into(),
    };
}
