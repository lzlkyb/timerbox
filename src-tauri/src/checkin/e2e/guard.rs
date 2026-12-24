use super::*;

/// 登录入口被改到白名单之外的主机：请求在离开浏览器之前就被拦下。
#[test]
pub(super) fn popup_outside_allowlist_is_blocked_before_it_leaves_the_browser() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let conn = fresh_conn("c1", sb.tpl);
    st(&sb.site).evil_popup = true;
    let r = run(&sb, &conn, "定时");
    assert!(
        matches!(r.outcome, CheckinOutcome::SiteRejected { ref detail } if detail.contains("越界")),
        "得到 {:?}",
        r.outcome
    );
    let s = st(&sb.site);
    assert_eq!(s.logins, 0);
    assert!(
        !s.requests.iter().any(|r| r.starts_with("GET /phish")),
        "越界请求到达了站点，导航守卫没有拦住: {:?}",
        s.requests
    );
}

/// 会话落在隔离的浏览器配置目录里。断言它没有以明文落盘 —— 这是
/// 「Windows 用户级保护」在这台机器上成立的经验证据。
#[test]
pub(super) fn session_is_not_stored_in_plaintext_in_the_profile() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let _conn = bound(&sb, "github");
    let plaintext = st(&sb.site).last_session.clone();
    assert!(!plaintext.is_empty(), "站点应已签发会话");

    let profile = browser::profile_dir(&sb.dir, "c1");
    let cookie_db = find_file_named(&profile, "Cookies").expect("配置目录里应有 Cookie 数据库");
    let bytes = std::fs::read(&cookie_db).unwrap();
    assert!(
        !bytes.is_empty(),
        "Cookie 数据库是空的：会话没有写回配置目录"
    );
    assert!(
        !bytes
            .windows(plaintext.len())
            .any(|w| w == plaintext.as_bytes()),
        "站点会话 id 以明文出现在 {}",
        cookie_db.display()
    );
    let local_state =
        std::fs::read_to_string(profile.join("Local State")).expect("应有 Local State");
    assert!(
        local_state.contains("os_crypt"),
        "Local State 里没有 os_crypt 配置"
    );
    assert!(
        local_state.contains("encrypted_key"),
        "没有加密密钥记录，Cookie 可能未被加密"
    );
    eprintln!(
        "cookie 库 {} 字节；密钥保护方式: {}",
        bytes.len(),
        if local_state.contains("app_bound_encrypted_key") {
            "应用绑定加密（DPAPI + 应用绑定）"
        } else {
            "DPAPI 用户级保护"
        }
    );
}

/// 应用拉起的浏览器不能把自己标成自动化：开启远程调试端口时 Chromium 会把
/// `navigator.webdriver` 置为 true，星驰登录页的 Cloudflare Turnstile 会因此报
/// 「验证失败」，用户自己点也过不去。
#[test]
pub(super) fn launched_browser_does_not_flag_itself_as_automation() {
    if !guard() {
        return;
    }
    let sb = sandbox(Kind::Relogin, Vec::new());
    let profile = browser::profile_dir(&sb.dir, "webdriver-check");
    let mut browser = Browser::open(&LaunchOptions {
        profile_dir: &profile,
        headless: true,
        user_agent: None,
        no_proxy: true,
    })
    .expect("浏览器应能启动");
    let mut flow = Flow::new(
        &mut browser.cdp,
        sb.tpl,
        vec![sb.tpl.self_api.clone()],
        None,
    );
    let (session, target) = main_page(flow.cdp).unwrap();
    flow.attach(&session, &target, TargetKind::Main, false);
    flow.navigate(&session, &format!("{}/", sb.site.origin))
        .unwrap();
    flow.wait_ready(&session, std::time::Duration::from_secs(10))
        .expect("模拟站点应能打开");
    let wd = flow
        .eval(
            &session,
            "navigator.webdriver",
            std::time::Duration::from_secs(5),
        )
        .expect("应能读到 navigator.webdriver");
    assert_eq!(
        wd.as_bool(),
        Some(false),
        "应用拉起的浏览器把 navigator.webdriver 标成了 true：{wd:?}"
    );
    drop(flow);
    browser.close();
}

/// 真实站点只读预检：只打开登录页核对入口，不点任何按钮、不登录、不带任何账号。
///
/// 默认不跑 —— 它访问公网。需要同时开两个开关：
///
/// ```text
/// TIMERBOX_BROWSER_TESTS=1 TIMERBOX_REAL_SITE=1 cargo test checkin::e2e::real_site -- --nocapture
/// ```
///
/// 用一次性的配置目录：浏览器里没有任何站点的 Cookie，这一次就是一次普通的匿名访问。
#[test]
pub(super) fn real_site_login_entry_is_reachable() {
    if !enabled() || std::env::var("TIMERBOX_REAL_SITE").is_err() {
        eprintln!("跳过：真实站点预检需要 TIMERBOX_REAL_SITE=1");
        return;
    }
    let tpl = template::find("agentrouter.daily-login").expect("内置模板");
    let dir = std::env::temp_dir().join(format!(
        "timerbox_precheck_{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let profile = browser::profile_dir(&dir, "precheck");
    let mut browser = Browser::open(&LaunchOptions {
        profile_dir: &profile,
        headless: true,
        user_agent: None,
        // 真实站点预检应与桌面端使用相同的系统网络设置。
        no_proxy: false,
    })
    .expect("浏览器应能启动");
    let mut flow = Flow::new(&mut browser.cdp, tpl, vec![tpl.self_api.clone()], None);
    let (session, target) = main_page(flow.cdp).unwrap();
    flow.attach(&session, &target, TargetKind::Main, false);
    flow.navigate(&session, &format!("{}{}", tpl.origin, tpl.login_path))
        .unwrap();
    flow.wait_ready(&session, std::time::Duration::from_secs(30))
        .expect("登录页应能打开");
    assert!(
        flow.obs().blocked.is_none(),
        "导航守卫拦下了登录页: {:?}",
        flow.diagnostics()
    );

    let title = flow
        .eval(
            &session,
            "document.title",
            std::time::Duration::from_secs(5),
        )
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default();
    eprintln!("已打开 {} · 标题「{title}」", flow.session_url(&session));
    for m in tpl.methods.iter().filter(|m| m.id != "site") {
        let found = flow
            .locate(
                &session,
                &browser::flow::agent_login_button(&m.id, &m.button_text),
                std::time::Duration::from_secs(15),
            )
            .unwrap();
        eprintln!(
            "登录入口「{}」按文本「{}」查找：{}",
            m.label,
            m.button_text,
            if found.is_some() {
                "找到"
            } else {
                "没找到"
            }
        );
        assert!(
            found.is_some(),
            "登录页上按文本「{}」没找到「{}」入口，模板的 button_text 需要更新",
            m.button_text,
            m.label
        );
    }
    let ua = flow.eval(&session, js_user_agent(), std::time::Duration::from_secs(5));
    eprintln!(
        "浏览器标识：{}",
        ua.ok()
            .and_then(|v| v["ua"].as_str().map(str::to_string))
            .unwrap_or_else(|| "（读取失败）".into())
    );
    drop(flow);
    browser.close();
    let _ = browser::remove_tree_with_retry(&dir);
}
