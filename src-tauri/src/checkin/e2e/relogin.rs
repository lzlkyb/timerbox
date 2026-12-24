use super::*;

#[test]
fn agentrouter_recovers_one_idle_click_and_requires_matching_rewards() {
    if !guard() {
        return;
    }
    let sb = sandbox_with(Kind::Relogin, vec![], |t| {
        t.id = "mock.agentrouter".into();
        t.methods.push(
            template::find("agentrouter.daily-login")
                .unwrap()
                .method("site")
                .unwrap()
                .clone(),
        );
    });
    let mut conn = bound(&sb, "github");
    next_day(&sb, &conn);
    st(&sb.site).ignore_first_click = true;
    let first = run(&sb, &conn, "定时");
    assert!(
        matches!(first.outcome, CheckinOutcome::CheckedIn { .. }),
        "{}",
        first.outcome.message()
    );
    assert_eq!(first.balance.today_usd.unwrap().as_f64(), Some(8.0));
    assert_eq!(st(&sb.site).logins, 2);
    reopen_today(&sb, &conn);
    let again = run(&sb, &conn, "手动");
    assert!(
        matches!(again.outcome, CheckinOutcome::AlreadyCheckedIn { .. }),
        "{}",
        again.outcome.message()
    );
    assert_eq!(st(&sb.site).logouts, 1);

    next_day(&sb, &conn);
    conn.login_method = "site".into();
    let audit = run(&sb, &conn, "定时");
    assert!(
        matches!(audit.outcome, CheckinOutcome::UserActionRequired { .. }),
        "{}",
        audit.outcome.message()
    );
    assert_eq!(st(&sb.site).logouts, 1);

    next_day(&sb, &conn);
    conn.login_method = "linuxdo".into();
    {
        let mut s = st(&sb.site);
        s.auto_login_provider = true;
        s.ignore_first_click = false;
        s.hide_reward = true;
    }
    let missing = run(&sb, &conn, "定时");
    assert!(
        matches!(missing.outcome, CheckinOutcome::Unconfirmed { .. }),
        "{}",
        missing.outcome.message()
    );
    assert!(missing.balance.today_usd.is_none());
    assert_eq!(st(&sb.site).logins, 3);
}

/// 登录回调后流水落账晚于回执（真实站点实测晚约 2 秒）：只读一次会误判待确认。
/// 重读后确认到账应记「签到成功」，不能把当天锁死。
#[test]
fn agentrouter_ledger_lag_after_login_still_confirms() {
    if !guard() {
        return;
    }
    let sb = sandbox_with(Kind::Relogin, vec![], |t| {
        t.id = "mock.agentrouter".into();
        t.methods.push(
            template::find("agentrouter.daily-login")
                .unwrap()
                .method("site")
                .unwrap()
                .clone(),
        );
    });
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    // 登录成功后的第一次流水查询看不到今日记录，第二次才可见。
    st(&sb.site).reward_lag_reads = 1;
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::CheckedIn { .. }),
        "流水晚一拍也应重读确认，得到 {}",
        r.outcome.message()
    );
    assert_eq!(r.balance.today_usd.unwrap().as_f64(), Some(8.0));
}

/// `/api/user/self` 被 WAF 挡成 200 + HTML 滑块页时（真实 AgentRouter 的现状）：
/// 身份改从页面 localStorage.user 核对，到账仍只认 `/api/log/self` 流水。
/// 已登录时要先退出再重登；已到账的不能再被写成「待确认」。
#[test]
fn agentrouter_waf_blocked_self_still_audits_and_logs_out() {
    if !guard() {
        return;
    }
    let sb = sandbox_with(Kind::Relogin, vec![], |t| {
        t.id = "mock.agentrouter".into();
        t.methods.push(
            template::find("agentrouter.daily-login")
                .unwrap()
                .method("site")
                .unwrap()
                .clone(),
        );
    });
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    st(&sb.site).waf_self = true;

    // 第二天：self 被拦，localStorage 有用户对象 → 先退出（logouts=1）→ 重登 → 流水到账
    let first = run(&sb, &conn, "定时");
    assert!(
        matches!(first.outcome, CheckinOutcome::CheckedIn { .. }),
        "被 WAF 拦截不能判成未登录或待确认，得到 {}",
        first.outcome.message()
    );
    assert_eq!(first.balance.today_usd.unwrap().as_f64(), Some(8.0));
    assert_eq!(st(&sb.site).logouts, 1, "已登录时仍要先走站点退出");
    assert_eq!(st(&sb.site).logins, 2);

    // 同一天再执行：已到账 → 不退出不重登
    reopen_today(&sb, &conn);
    let again = run(&sb, &conn, "手动");
    assert!(
        matches!(again.outcome, CheckinOutcome::AlreadyCheckedIn { .. }),
        "{}",
        again.outcome.message()
    );
    assert_eq!(st(&sb.site).logouts, 1);
    assert_eq!(st(&sb.site).logins, 2);

    // 流水查不到（hide_reward）且 self 被拦：仍记待确认，不编造成功
    next_day(&sb, &conn);
    st(&sb.site).hide_reward = true;
    let pending = run(&sb, &conn, "定时");
    assert!(
        matches!(pending.outcome, CheckinOutcome::Unconfirmed { .. }),
        "{}",
        pending.outcome.message()
    );
    assert!(pending.balance.today_usd.is_none());
}

/// 主链路：绑定当天不再自动重登；第二天先退出再登录并拿到回执；
/// 浏览器关掉再打开之后，站点与提供方的会话都还在；用完的浏览器进程已退出。
#[test]
pub(super) fn relogin_next_day_logs_out_first_and_gets_the_receipt() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = bound(&sb, "github");
    assert_eq!(st(&sb.site).logins, 1);

    // 绑定当天：定时触发不再登录
    let same = run(&sb, &conn, "定时");
    assert!(
        matches!(same.outcome, CheckinOutcome::Skipped { .. }),
        "{}",
        same.outcome.message()
    );
    assert_eq!(st(&sb.site).logins, 1, "绑定已拿到回执，同一天不能再登录");

    // 第二天
    next_day(&sb, &conn);
    let next = run(&sb, &conn, "定时");
    assert_eq!(next.site, "MockRouter");
    assert_eq!(next.account, conn.account_label);
    assert_eq!(next.login_method, "github");
    assert!(
        matches!(next.outcome, CheckinOutcome::CheckedIn { .. }),
        "第二天重登应拿到回执，得到 {}",
        next.outcome.message()
    );
    {
        let s = st(&sb.site);
        assert_eq!(s.logouts, 1, "重登之前必须先走站点的退出动作");
        assert_eq!(s.logins, 2);
        assert_eq!(s.last_ua, conn.user_agent, "自动执行要沿用绑定时的 UA");
        assert!(s.requests.contains(&"GET /api/user/logout".to_string()));
    }
    let ledger = ledger::load(&sb.dir);
    let biz = execute::biz_key(sb.tpl, &conn, &next.business_day);
    assert_eq!(ledger.days[&biz.key()].phase, Phase::Settled);

    // 第二天再点「执行」：不重复提交
    let again = run(&sb, &conn, "手动");
    assert!(matches!(again.outcome, CheckinOutcome::Skipped { .. }));
    assert_eq!(st(&sb.site).logins, 2);

    #[cfg(windows)]
    assert_eq!(
        processes_mentioning(&sb.dir.to_string_lossy()),
        0,
        "运行结束后不应留下使用这个配置目录的浏览器进程"
    );
}

/// 普通登录成功、没有签到回执：记「待确认」，不能当成成功，也不算失败。
#[test]
pub(super) fn plain_login_without_receipt_is_unconfirmed() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    // 当天已经在别的客户端签过了，站点这次不会再发额度
    st(&sb.site).mark_checked_today();
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::Unconfirmed { .. }),
        "{}",
        r.outcome.message()
    );
    assert_eq!(r.success(), 0);
    assert_eq!(r.failed(), 0, "待确认不算失败，不打扰用户");
    assert_eq!(st(&sb.site).logins, 2, "登录确实发生了");
}

/// 站点明确返回「今日已签到」：记「已签到」。前提是模板声明过这个关键字。
#[test]
pub(super) fn explicit_already_signal_is_recorded_as_already_checked_in() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, vec!["已签到".into()]);
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    {
        let mut s = st(&sb.site);
        // 当天已经在别的客户端签过了，站点这次只会说「今日已签到」
        s.mark_checked_today();
        s.explicit_already = true;
    }
    let r = run(&sb, &conn, "定时");
    assert_eq!(
        r.outcome,
        CheckinOutcome::AlreadyCheckedIn {
            evidence: "站点返回「今日已签到」".into()
        }
    );
    assert_eq!(r.success(), 1);
}

/// 提供方会话过期：新窗口停在提供方的登录页。暂停任务等重新授权；
/// 站点那边没有发生登录，之后的触发也不再提交。
#[test]
pub(super) fn expired_provider_session_needs_reauth() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    st(&sb.site).expire_provider_on_logout = true;
    let r = run(&sb, &conn, "定时");
    assert!(r.outcome.pauses_task(), "得到 {}", r.outcome.message());
    assert!(
        r.outcome.detail().contains("GitHub"),
        "要说明是哪个提供方: {}",
        r.outcome.message()
    );
    assert_eq!(
        st(&sb.site).logins,
        1,
        "提供方没有放行，站点没有发生第二次登录"
    );

    let again = run(&sb, &conn, "手动");
    assert!(
        matches!(again.outcome, CheckinOutcome::Skipped { .. }),
        "授权问题落定后不再提交"
    );
}

/// 重新授权必须登录成原来那个账号。
#[test]
pub(super) fn reauth_requires_the_same_account() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    st(&sb.site).auto_login_provider = true;
    let mut other = fresh_conn("c1", sb.tpl);
    other.account_id = "99".into();
    let cancel = AtomicBool::new(false);
    match do_bind(&sb, "c1", "github", Some(&other), &cancel) {
        Err(e) => assert!(e.contains("不一致"), "得到 {e}"),
        Ok(_) => panic!("换账号登录不应通过重新授权"),
    }
}
