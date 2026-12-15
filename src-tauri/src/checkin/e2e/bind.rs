use super::*;

/// 首次绑定：拿到站点账号、记下 UA，并把「首次登录就领了当天额度」作为回执带回来。
#[test]
pub(super) fn bind_captures_account_and_first_login_receipt() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    st(&sb.site).auto_login_provider = true;
    let cancel = AtomicBool::new(false);
    let ok = do_bind(&sb, "c1", "github", None, &cancel).expect("首次绑定应成功");

    assert!(ok.captured, "授权回调应被直接捕获");
    assert_eq!(ok.account_id, "42");
    assert!(
        ok.account_label.contains('*'),
        "账号只能以脱敏形式保留: {}",
        ok.account_label
    );
    assert_eq!(ok.login_method, "github");
    assert!(!ok.user_agent.is_empty(), "要记下绑定时的浏览器 UA");
    assert!(
        matches!(ok.receipt, CheckinOutcome::CheckedIn { .. }),
        "首次登录领了当天的额度，得到 {:?}",
        ok.receipt
    );
    let s = st(&sb.site);
    assert_eq!(s.logins, 1);
    assert_eq!(s.logouts, 0, "绑定不涉及站点退出");
    assert!(s.requests.iter().any(|r| r == "GET /api/oauth/state"));
    assert!(
        s.requests.iter().any(|r| r == "GET /api/oauth/github"),
        "回调页应调用回调接口: {:?}",
        s.requests
    );
}

/// 选 Linux DO 登录时走另一条回调接口，按钮也按「LinuxDO」找。
#[test]
pub(super) fn bind_with_the_other_login_method() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    st(&sb.site).auto_login_provider = true;
    let cancel = AtomicBool::new(false);
    let ok = do_bind(&sb, "c1", "linuxdo", None, &cancel).expect("首次绑定应成功");
    assert_eq!(ok.login_method, "linuxdo");
    assert!(
        st(&sb.site)
            .requests
            .iter()
            .any(|r| r == "GET /api/oauth/linuxdo")
    );
}

/// 备用域名：访问不了主域名的用户，绑定和之后的自动重登都落在备用入口上。
/// 授权记录记住选定的入口；登记仍按站点去重，换域名不算另一个站点。
#[test]
pub(super) fn binding_on_an_alternate_origin_sticks_to_it() {
    if !guard() {
        return;
    }
    // 主入口故意指向一个打不开的地址：整个流程只能走备用入口
    let sb = sandbox_with(Kind::Relogin, Vec::new(), |tpl| {
        tpl.alt_origins = vec![tpl.origin.clone()];
        tpl.origin = "https://primary.example".into();
    });
    let entry = sb.tpl.alt_origins[0].clone();

    st(&sb.site).auto_login_provider = true;
    let cancel = AtomicBool::new(false);
    let ok =
        do_bind_at(&sb, "c1", "github", None, &cancel, &entry).expect("在备用入口上绑定应成功");
    assert!(ok.captured, "授权回调应被直接捕获");
    let mut conn = into_conn("c1", sb.tpl, &ok);
    // 命令层把用户选的入口记在授权记录上
    conn.origin = entry;
    execute::record_binding(&sb.dir, sb.tpl, &conn, &ok.receipt, chrono::Local::now());
    st(&sb.site).auto_login_provider = false;

    // 第二天的自动重登：入口没用对的话，执行器会去打开那个打不开的主入口
    next_day(&sb, &conn);
    let next = run(&sb, &conn, "定时");
    assert!(
        matches!(next.outcome, CheckinOutcome::CheckedIn { .. }),
        "第二天重登应拿到回执，得到 {}",
        next.outcome.message()
    );
    assert_eq!(next.template_id, sb.tpl.id);
    let s = st(&sb.site);
    assert_eq!(s.logouts, 1, "重登之前必须先走站点的退出动作");
    assert_eq!(s.logins, 2);
}

/// 探测 → 添加 → 绑定 → 独立签到：用户添加站点的整条链路。
///
/// 模拟站点按上游 New API 的形状应答（`/api/status`、`/api/user/checkin`、
/// `data.stats.checked_in_today`、`data.quota_awarded`），所以这里用的是
/// 探测**生成**的模板，而不是手写的测试模板。
#[test]
pub(super) fn probed_site_is_added_bound_and_checked_in() {
    if !guard() {
        return;
    }
    let site = super::super::mock_site::start();
    let client = reqwest::blocking::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("探测客户端");
    let report = super::super::probe::probe_with(&client, &site.origin, false)
        .expect("应认出模拟站点是 New API");
    assert_eq!(report.kind, super::super::probe::newapi::KIND);
    assert_eq!(
        report.checkin,
        super::super::probe::CheckinKind::Independent
    );
    assert_eq!(report.label, "MockRouter");
    assert_eq!(
        report.template.id,
        format!("{}127.0.0.1", template::CUSTOM_PREFIX)
    );
    assert!(
        report.template.methods.iter().all(|m| !m.verified),
        "探测出来的站点没有经过真实验收"
    );

    // 用户确认添加：与命令层走同一道校验（这里只放行回环入口）
    let tpl = leak(
        report
            .template
            .customized_with(false)
            .expect("生成的模板应通过校验"),
    );
    template::test_registry::register(tpl);
    let dir = std::env::temp_dir().join(format!("timerbox_e2e_{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let sb = Sandbox { dir, site, tpl };

    let conn = bound(&sb, "github");
    next_day(&sb, &conn);
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::CheckedIn { ref receipt } if receipt.contains("状态回查一致")),
        "得到 {}",
        r.outcome.message()
    );
    assert_eq!(st(&sb.site).checkin_calls, 1);

    // 模拟同期消费了 20 额度，不能把净增 80 当作回执的 100。
    assert_eq!(r.balance.before.unwrap().quota, 2000);
    assert_eq!(r.balance.after.unwrap().quota, 2080);
    assert_eq!(r.balance.reward.unwrap().amount.as_u64(), Some(100));

    // 再跑一次：状态回查说今天已签，不再点按钮
    reopen_today(&sb, &conn);
    let again = run(&sb, &conn, "手动");
    assert!(
        matches!(again.outcome, CheckinOutcome::AlreadyCheckedIn { .. }),
        "得到 {}",
        again.outcome.message()
    );
    assert!(again.balance.reward.is_none());
    assert_eq!(st(&sb.site).checkin_calls, 1, "已签到的日子不应再点签到");
}

#[test]
pub(super) fn cancelling_binding_stops_it() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let cancel = AtomicBool::new(true);
    let started = std::time::Instant::now();
    match do_bind(&sb, "c1", "github", None, &cancel) {
        Err(e) => assert!(e.contains("已取消"), "得到 {e}"),
        Ok(_) => panic!("预先取消的绑定不应成功"),
    }
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
}
