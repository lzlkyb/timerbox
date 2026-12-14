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
    // 站点那边的登录次数会是 2 或更多：`DropAfterApi` 断的是 TCP 连接，
    // Chromium 对发出去却没拿到响应的请求会自己重试，重试会再走一遍登录。
    // 那个数字衡量的是浏览器重试，不是产品行为 —— 产品该守住的是下面这条：
    // 结果不明时不再发起第二次触发。
    let logins_after_first = {
        let s = st(&sb.site);
        assert!(s.logins >= 2, "站点那边其实已经登录了，得到 {}", s.logins);
        assert!(s.checked_in_today());
        s.logins
    };
    let again = run(&sb, &conn, "手动");
    assert!(matches!(again.outcome, CheckinOutcome::Skipped { .. }));
    assert_eq!(
        st(&sb.site).logins,
        logins_after_first,
        "结果不明时不能重复提交"
    );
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
    let started = std::time::Instant::now();
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::SiteRejected { .. }),
        "{}",
        r.outcome.message()
    );
    // 「按钮不存在」在页面加载完就确定了，不该等满生产的 20 秒。
    // 这条断言是防回归用的护栏，不是性能指标：它要能区分「3 秒」与「20 秒」，
    // 但**不能卡在两者之间** —— 全量跑时机器负载高，光浏览器启动就要好几秒，
    // 曾经把 12 秒设成上限，实测某轮 12.14 秒就红了（改的超时其实没退回去）。
    // 退回旧行为时实测是 22.4 秒，所以上限取 18 秒：健康区间（6~13 秒）留足余量，
    // 旧行为照样会被抓住。
    assert!(
        started.elapsed() < std::time::Duration::from_secs(18),
        "确认「按钮不存在」用了 {:?}，按钮查找超时又被调大了",
        started.elapsed()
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
    let started = std::time::Instant::now();
    let r = run(&sb, &conn, "定时");
    assert!(r.outcome.is_retryable(), "得到 {}", r.outcome.message());
    // 窗口被拦是「点了之后什么都没发生」。浏览器对用户手势只放行几秒，
    // 判定不必等满 90 秒的登录回执超时 —— 这里锁住「不会退回去干等」。
    // 健康区间 11~13 秒（含浏览器启动 + 站点那条 8 秒慢响应），旧行为是 93 秒；
    // 上限取 25 秒，两头都留足余量，负载高时也不会误报。
    assert!(
        started.elapsed() < std::time::Duration::from_secs(25),
        "判定「窗口被拦」用了 {:?}，无动静提前判定失效了",
        started.elapsed()
    );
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
    // 这里不能断言 `checkin_calls == 1`：`DropAfterApi` 断的是 TCP 连接，
    // 而 Chromium 对被重置的请求会自己重试（实测 POST 也会，站点侧看到 3 次）。
    // 那个数字衡量的是浏览器底层重试，不是产品行为。
    // 产品该守住的是「点一次按钮、只做一次判断」：回查把悬案解掉，不再点第二次。
    assert!(
        st(&sb.site).checkin_calls < 5,
        "站点收到 {} 次签到请求，明显不止浏览器的一次重试",
        st(&sb.site).checkin_calls
    );
    assert!(
        st(&sb.site).checked_in_today(),
        "站点那边应当已经签到了（回查才可能有结论）"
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

#[test]
fn independent_missing_or_delayed_status_never_causes_extra_submission() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Independent, Vec::new());
    let conn = bound(&sb, "github");
    st(&sb.site).missing_status = true;
    assert!(matches!(
        run(&sb, &conn, "手动").outcome,
        CheckinOutcome::SiteRejected { .. }
    ));
    assert_eq!(st(&sb.site).checkin_calls, 0);
    next_day(&sb, &conn);
    st(&sb.site).missing_status = false;
    let input = crate::checkin::adapter::RunInput {
        tpl: sb.tpl,
        conn: &conn,
        profile_dir: browser::profile_dir(&sb.dir, &conn.id),
        headless: true,
        button_timeout: None,
    };
    assert_eq!(
        crate::checkin::adapter::preview(&input).unwrap(),
        "今日尚未签到，未提交"
    );
    assert_eq!(st(&sb.site).checkin_calls, 0);
    st(&sb.site).stale_after_submit = true;
    assert!(matches!(
        run(&sb, &conn, "定时").outcome,
        CheckinOutcome::NeedsVerification { .. }
    ));
    assert!(matches!(
        run(&sb, &conn, "手动").outcome,
        CheckinOutcome::Skipped { .. }
    ));
    assert_eq!(st(&sb.site).checkin_calls, 1);
}

#[test]
fn local_trial_checks_manual_site_without_clicking_and_verifies_seekai() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Independent, vec![]);
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    for (id, count) in [("jianzhile.assisted", 0), ("seekai.daily-checkin", 1)] {
        let mut tpl = template::find(id).unwrap().clone();
        tpl.origin = sb.site.origin.clone();
        tpl.hosts = sb.tpl.hosts.clone();
        let input = crate::checkin::adapter::RunInput {
            tpl: &tpl,
            conn: &conn,
            profile_dir: browser::profile_dir(&sb.dir, &conn.id),
            headless: true,
            button_timeout: Some(std::time::Duration::from_secs(3)),
        };
        use crate::checkin::adapter::{RunObs, RunStep, run};
        let mut submitted = 0;
        let mut check = || {
            run(
                &input,
                &mut || {
                    submitted += 1;
                    Ok(())
                },
                &mut RunObs::default(),
            )
        };
        if tpl.assisted() {
            assert!(matches!(
                check(),
                RunStep::Done(CheckinOutcome::UserActionRequired { .. })
            ));
            st(&sb.site).mark_checked_today();
        } else {
            assert!(matches!(
                check(),
                RunStep::Done(CheckinOutcome::CheckedIn { .. })
            ));
        }
        assert!(matches!(
            check(),
            RunStep::Done(CheckinOutcome::AlreadyCheckedIn { .. })
        ));
        assert_eq!(submitted, count);
        assert_eq!(st(&sb.site).checkin_calls, count);
        next_day(&sb, &conn);
    }
}
