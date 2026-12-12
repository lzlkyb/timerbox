use super::*;

/// 提交后回执丢失：站点其实已经处理了这次登录，但本机没拿到回执。
/// 记「待核实」并通知，之后的触发不重复提交。
#[test]
pub(super) fn lost_receipt_after_submit_needs_verification_and_is_not_repeated() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    st(&sb.site).fail = FailMode::DropAfterApi;
    let started = std::time::Instant::now();
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::NeedsVerification { .. }),
        "得到 {}",
        r.outcome.message()
    );
    assert_eq!(r.failed(), 1, "待核实需要通知用户");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "回执请求已经失败，不该干等到超时"
    );
    {
        let s = st(&sb.site);
        assert_eq!(s.logins, 2, "站点那边其实已经登录并签到了");
        assert!(s.checked_in_today());
    }
    let again = run(&sb, &conn, "手动");
    assert!(matches!(again.outcome, CheckinOutcome::Skipped { .. }));
    assert_eq!(st(&sb.site).logins, 2, "结果不明时不能重复提交");
}

/// 提交之前的临时故障（站点退出接口 500）：不落定，稍后可以重来。
#[test]
pub(super) fn transient_failure_before_submit_is_retryable() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    st(&sb.site).fail = FailMode::Api500;
    let r = run(&sb, &conn, "定时");
    assert!(r.outcome.is_retryable(), "得到 {}", r.outcome.message());
    assert_eq!(st(&sb.site).logins, 1, "还没走到登录就停下了");

    let biz = execute::biz_key(sb.tpl, &conn, &r.business_day);
    assert!(
        !ledger::load(&sb.dir).days.contains_key(&biz.key()),
        "提交前失败不应留下业务日登记"
    );

    let retry = run(&sb, &conn, "重试");
    assert!(
        matches!(retry.outcome, CheckinOutcome::CheckedIn { .. }),
        "重试应成功，得到 {}",
        retry.outcome.message()
    );
}

/// 站点改版、登录按钮没了：记站点异常，不提交，也不落定业务日。
#[test]
pub(super) fn missing_login_button_is_rejected_without_submitting() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = fresh_conn("c1", sb.tpl);
    st(&sb.site).hide_login_button = true;
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::SiteRejected { .. }),
        "{}",
        r.outcome.message()
    );
    assert_eq!(st(&sb.site).logins, 0);
    assert!(!r.outcome.settles_day());
}

/// 登录窗口没开出来（被浏览器的弹窗拦截器拦下）：站点和授权来源都没收到请求。
/// 这是「什么都没发生」，可以重做 —— 不能标成「结果待核实」占住这一天。
#[test]
pub(super) fn blocked_login_window_is_retryable_not_unverified() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = fresh_conn("c1", sb.tpl);
    st(&sb.site).slow_state = true;
    let r = run(&sb, &conn, "定时");
    assert!(r.outcome.is_retryable(), "得到 {}", r.outcome.message());
    assert_eq!(st(&sb.site).logins, 0);
    let biz = execute::biz_key(sb.tpl, &conn, &r.business_day);
    assert!(
        !ledger::load(&sb.dir).days.contains_key(&biz.key()),
        "没有发生的提交不应留下业务日登记"
    );
}

/// 第二种签到类型：独立签到按钮 + 状态回查。
#[test]
pub(super) fn independent_checkin_reports_receipt_and_status() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Independent, Vec::new());
    let conn = bound(&sb, "github");

    // 第二天：点签到，接口回执与状态回查一致
    next_day(&sb, &conn);
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::CheckedIn { ref receipt } if receipt.contains("状态回查一致")),
        "得到 {}",
        r.outcome.message()
    );
    assert_eq!(st(&sb.site).checkin_calls, 1);

    // 站点已签、而登记里这一天还是空的（换了任务、或登记被清过）：回查直接得出
    // 「已签到」，不碰按钮。
    reopen_today(&sb, &conn);
    let again = run(&sb, &conn, "手动");
    assert!(
        matches!(again.outcome, CheckinOutcome::AlreadyCheckedIn { .. }),
        "得到 {}",
        again.outcome.message()
    );
    assert_eq!(st(&sb.site).checkin_calls, 1, "已签到的日子不应再点签到");
}

/// 提交后回执丢失，但站点支持状态回查：回查确认已签，不必标「待核实」。
#[test]
pub(super) fn lost_receipt_is_resolved_by_status_query_when_available() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Independent, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    st(&sb.site).fail = FailMode::DropAfterApi;
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::CheckedIn { ref receipt } if receipt.contains("回执丢失后状态回查")),
        "得到 {}",
        r.outcome.message()
    );
    assert_eq!(
        st(&sb.site).checkin_calls,
        1,
        "回查解决了悬案，不需要再提交一次"
    );
}

/// 独立签到遇到站点会话失效：暂停等重新授权，不碰签到按钮。
#[test]
pub(super) fn independent_checkin_needs_reauth_when_site_session_expires() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Independent, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    // 站点让会话失效了
    st(&sb.site).sessions.clear();
    let r = run(&sb, &conn, "定时");
    assert!(r.outcome.pauses_task(), "得到 {}", r.outcome.message());
    assert_eq!(st(&sb.site).checkin_calls, 0, "没登录就不能点签到");
}
