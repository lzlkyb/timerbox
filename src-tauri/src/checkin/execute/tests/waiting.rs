use super::*;
use crate::config::TaskSpec;
use crate::run_log;

fn daily_task(id: &str, site: crate::daily::Site) -> TaskConfig {
    TaskConfig {
        id: id.into(),
        name: "WorkBuddy 国际版 · 主号".into(),
        enabled: true,
        cloud: false,
        schedule: crate::config::Schedule::default(),
        spec: TaskSpec::DailyCheckin { site },
    }
}

/// 「签到待确认」和「结果待核实」一样要进常驻清单、一样能确认。
/// 只认其中一种时，另一种会永远卡在任务卡上只剩「查看结果」。
#[test]
pub(super) fn unconfirmed_also_waits_for_the_user_and_can_be_acknowledged() {
    let dir = tmp();
    let now = at("2026-12-12 09:00:00");
    let tpl = agentrouter();
    let c = conn("c1", "42");
    let cfg = cfg_with(c);
    let mut l = ledger::Ledger::default();
    let biz = biz_key(tpl, &cfg.site_connections[0], "2026-12-12");
    ledger::settle(
        &mut l,
        &biz,
        "site-checkin|slot-1",
        &CheckinOutcome::Unconfirmed {
            detail: "登录回执到了，但流水里还没有到账记录".into(),
        },
        now.timestamp(),
    );
    ledger::save(&dir, &l).unwrap();

    let listed = unverified(&dir, &cfg, now);
    assert_eq!(listed.len(), 1, "待确认也要进清单");
    assert_eq!(listed[0].business_day, "2026-12-12");
    assert!(listed[0].detail.contains("流水里还没有到账"));
    assert_eq!(listed[0].task_id, "site-checkin", "要能挂回任务卡");

    let all = pending(&dir, &cfg, now);
    assert_eq!(all.len(), 1);
    assert!(!all[0].acknowledged);

    assert!(acknowledge(&dir, &biz.key()));
    assert!(unverified(&dir, &cfg, now).is_empty(), "确认后不再提醒");
    let all = pending(&dir, &cfg, now);
    assert_eq!(all.len(), 1, "已确认的仍在待核对清单里，供界面收起待处理");
    assert!(all[0].acknowledged);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 后台签到的待核实也要进同一份清单，并能在账本里被确认。
#[test]
pub(super) fn daily_checkin_uncertain_is_listed_and_acknowledged() {
    let dir = tmp();
    let now = at("2026-12-12 09:00:00");
    let site = crate::daily::Site::WorkbuddyAi;
    let task = daily_task("wb-ai-1", site);
    let cfg = AppConfig {
        tasks: vec![task],
        ..AppConfig::default()
    };
    let biz = daily_biz_key(site, "wb-ai-1", "2026-12-12");
    let mut l = ledger::Ledger::default();
    ledger::settle(
        &mut l,
        &biz,
        "daily|wb-ai-1|manual-1",
        &CheckinOutcome::NeedsVerification {
            detail: "领取结果待核实，今天不重复提交".into(),
        },
        now.timestamp(),
    );
    ledger::save(&dir, &l).unwrap();

    let listed = unverified(&dir, &cfg, now);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].site, "WorkBuddy 国际版");
    assert_eq!(listed[0].business_day, "2026-12-12");
    assert_eq!(listed[0].task_id, "wb-ai-1");
    assert_eq!(listed[0].account, "WorkBuddy 国际版 · 主号");

    assert!(acknowledge(&dir, &biz.key()));
    assert!(unverified(&dir, &cfg, now).is_empty());
    assert!(!acknowledge(&dir, &biz.key()), "同一条不能重复确认");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 旧版本只在运行日志里留下「待核实」、账本里没有登记：
/// 升级后也要能进清单、能确认，否则仍只剩「查看结果」。
#[test]
pub(super) fn legacy_run_log_entry_is_listed_and_can_be_acknowledged() {
    let dir = tmp();
    let now = at("2026-12-12 12:00:00");
    let cfg = AppConfig::default();
    let result = CheckinResult {
        site: "AgentRouter".into(),
        template_id: "agentrouter.daily-login".into(),
        template_version: 1,
        adapter_version: "browser-v1".into(),
        login_method: "github".into(),
        account: "ghi***jklm".into(),
        business_day: "2026-12-12".into(),
        outcome: CheckinOutcome::Unconfirmed {
            detail: "没有拿到回执".into(),
        },
        elapsed_ms: 10,
        balance: Default::default(),
        receipt_account_key: None,
        retry_after: None,
    };
    let record = run_log::make_checkin_record("site-checkin", "AgentRouter 签到", "定时", &result);
    run_log::append(&dir, record).unwrap();

    let listed = unverified(&dir, &cfg, now);
    assert_eq!(listed.len(), 1, "旧日志里的待确认也要能核对");
    assert_eq!(listed[0].business_day, "2026-12-12");
    assert_eq!(listed[0].task_id, "site-checkin");
    assert!(listed[0].detail.contains("没有拿到回执"));

    // 账本里没有这一条：确认要把它补记成已确认，之后不再重复列出
    assert!(acknowledge(&dir, &listed[0].key));
    assert!(unverified(&dir, &cfg, now).is_empty());
    let all = pending(&dir, &cfg, now);
    assert!(all.iter().any(|m| m.key == listed[0].key && m.acknowledged));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 隔得太久的旧日志不再提醒，免得几周前的记录永远挂在界面上。
#[test]
pub(super) fn legacy_run_log_entry_expires() {
    let dir = tmp();
    let cfg = AppConfig::default();
    let result = CheckinResult {
        site: "AgentRouter".into(),
        template_id: "agentrouter.daily-login".into(),
        template_version: 1,
        adapter_version: "browser-v1".into(),
        login_method: "github".into(),
        account: "ghi***jklm".into(),
        business_day: "2026-12-01".into(),
        outcome: CheckinOutcome::NeedsVerification {
            detail: "请到站点核对".into(),
        },
        elapsed_ms: 10,
        balance: Default::default(),
        receipt_account_key: None,
        retry_after: None,
    };
    run_log::append(
        &dir,
        run_log::make_checkin_record("site-checkin", "AgentRouter 签到", "定时", &result),
    )
    .unwrap();
    let now = at("2026-12-12 12:00:00");
    assert!(unverified(&dir, &cfg, now).is_empty(), "超过保留期不再提醒");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 账本里当天已经重新核对成「已签到」后，早上那条「待核实」日志不能再被补回来。
#[test]
pub(super) fn settled_ledger_hides_older_pending_run_log_record() {
    let dir = tmp();
    let now = at("2026-12-12 18:00:00");
    let site = crate::daily::Site::WorkbuddyAi;
    let task = daily_task("wb-ai-1", site);
    let cfg = AppConfig {
        tasks: vec![task],
        ..AppConfig::default()
    };
    let result = CheckinResult {
        site: "WorkBuddy 国际版".into(),
        template_id: "workbuddy-ai-checkin".into(),
        template_version: 1,
        adapter_version: "daily-v1".into(),
        login_method: "token".into(),
        account: "WorkBuddy 国际版 · 主号".into(),
        business_day: "2026-12-12".into(),
        outcome: CheckinOutcome::NeedsVerification {
            detail: "领取结果待核实，今天不重复提交".into(),
        },
        elapsed_ms: 10,
        balance: Default::default(),
        receipt_account_key: None,
        retry_after: None,
    };
    run_log::append(
        &dir,
        run_log::make_checkin_record("wb-ai-1", "WorkBuddy 国际版 · 主号", "补跑", &result),
    )
    .unwrap();
    assert_eq!(unverified(&dir, &cfg, now).len(), 1, "旧日志仍能补出待核对");

    let biz = daily_biz_key(site, "wb-ai-1", "2026-12-12");
    let mut l = ledger::Ledger::default();
    ledger::settle(
        &mut l,
        &biz,
        "daily|wb-ai-1|manual-1",
        &CheckinOutcome::AlreadyCheckedIn {
            evidence: "重新核对：站点显示今天已签到".into(),
        },
        now.timestamp(),
    );
    ledger::save(&dir, &l).unwrap();

    assert!(
        unverified(&dir, &cfg, now).is_empty(),
        "账本已有确定结论，旧日志不能复活待核对"
    );
    let all = pending(&dir, &cfg, now);
    assert!(all.is_empty(), "{}", all.len());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 同一任务同一天后来已经跑出「已签到」日志时，旧日志里的「待核实」不再列出。
#[test]
pub(super) fn newer_success_record_hides_older_pending_run_log_record() {
    let dir = tmp();
    let now = at("2026-12-12 18:00:00");
    let site = crate::daily::Site::WorkbuddyAi;
    let task = daily_task("wb-ai-1", site);
    let cfg = AppConfig {
        tasks: vec![task],
        ..AppConfig::default()
    };
    let mut result = CheckinResult {
        site: "WorkBuddy 国际版".into(),
        template_id: "workbuddy-ai-checkin".into(),
        template_version: 1,
        adapter_version: "daily-v1".into(),
        login_method: "token".into(),
        account: "WorkBuddy 国际版 · 主号".into(),
        business_day: "2026-12-12".into(),
        outcome: CheckinOutcome::NeedsVerification {
            detail: "领取结果待核实，今天不重复提交".into(),
        },
        elapsed_ms: 10,
        balance: Default::default(),
        receipt_account_key: None,
        retry_after: None,
    };
    run_log::append(
        &dir,
        run_log::make_checkin_record("wb-ai-1", "WorkBuddy 国际版 · 主号", "补跑", &result),
    )
    .unwrap();
    assert_eq!(unverified(&dir, &cfg, now).len(), 1);

    result.outcome = CheckinOutcome::AlreadyCheckedIn {
        evidence: "重新核对：站点显示今天已签到".into(),
    };
    run_log::append(
        &dir,
        run_log::make_checkin_record("wb-ai-1", "WorkBuddy 国际版 · 主号", "重新核对", &result),
    )
    .unwrap();
    assert!(
        unverified(&dir, &cfg, now).is_empty(),
        "最新回执已有确定结论，更早的待核实不再提醒"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 只读回查历史日直接说明原因，不开浏览器、不动账本；已经有结论的也不允许再核对。
#[test]
pub(super) fn recheck_refuses_past_days_and_settled_entries() {
    let dir = tmp();
    let now = at("2026-12-12 09:00:00");
    let tpl = agentrouter();
    let c = conn("c1", "42");
    let cfg = cfg_with(c);
    let mut l = ledger::Ledger::default();
    let pending_key = biz_key(tpl, &cfg.site_connections[0], "2026-12-11");
    ledger::settle(
        &mut l,
        &pending_key,
        "site-checkin|slot-1",
        &CheckinOutcome::NeedsVerification {
            detail: "请到站点核对".into(),
        },
        now.timestamp(),
    );
    let ok_day = biz_key(tpl, &cfg.site_connections[0], "2026-12-12");
    ledger::settle(
        &mut l,
        &ok_day,
        "site-checkin|slot-2",
        &checked_in(),
        now.timestamp(),
    );
    ledger::save(&dir, &l).unwrap();

    let r = recheck_site(&dir, &cfg, &pending_key.key(), now).expect("历史日返回说明而不是报错");
    assert_eq!(r.status, "unavailable");
    assert!(r.detail.contains("只能回查今天"), "{}", r.detail);

    let err = recheck_site(&dir, &cfg, &ok_day.key(), now).expect_err("已定论的不再核对");
    assert!(err.contains("已经有结论"), "{err}");
    // 回查没有改动账本
    let after = ledger::load(&dir);
    assert!(!after.days[&pending_key.key()].acknowledged);
    let _ = std::fs::remove_dir_all(&dir);
}
