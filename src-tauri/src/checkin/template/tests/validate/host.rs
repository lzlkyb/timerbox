use super::*;

#[test]
pub(super) fn builtin_templates_are_well_formed() {
    for t in all() {
        t.validate().expect("模板 origin 合法");
        assert!(!t.methods.is_empty(), "{} 没有登录方式", t.id);
        let ids: Vec<&str> = t.methods.iter().map(|m| m.id.as_str()).collect();
        let mut dedup = ids.clone();
        dedup.sort_unstable();
        dedup.dedup();
        assert_eq!(ids, dedup, "{} 的登录方式 id 重复", t.id);
    }
}

/// 生产模板只允许公网域名：回环、私网、链路本地地址不可能以域名形式声明。
#[test]
pub(super) fn builtin_templates_only_navigate_to_public_hosts() {
    for t in all() {
        let origin = Url::parse(&t.origin).unwrap();
        let host = origin.host_str().unwrap();
        assert!(
            is_public_host(host),
            "{} 的 origin 不是公网域名: {host}",
            t.id
        );
        for h in &t.hosts {
            assert!(is_public_host(h), "{} 声明了非公网主机: {h}", t.id);
        }
        for alt in &t.alt_origins {
            let host = Url::parse(alt).unwrap().host_str().unwrap().to_string();
            assert!(
                is_public_host(&host),
                "{} 的备用域名不是公网域名: {alt}",
                t.id
            );
        }
        for m in &t.methods {
            for r in &m.interactive {
                assert!(is_public_host(&r.host), "{} 的登录规则主机非公网", t.id);
            }
            // 每个登录提供方都必须在白名单里，否则授权流程第一步就被拦下
            for r in &m.interactive {
                assert!(
                    t.hosts.iter().any(|h| h == &r.host),
                    "{} 的 {} 未列入导航白名单",
                    t.id,
                    r.host
                );
            }
        }
    }
}

#[test]
pub(super) fn is_public_host_rejects_ips_and_localhost() {
    assert!(is_public_host("agentrouter.org"));
    assert!(!is_public_host("127.0.0.1"));
    assert!(!is_public_host("::1"));
    assert!(!is_public_host("192.168.1.4"));
    assert!(!is_public_host("169.254.169.254"));
    assert!(!is_public_host("localhost"));
    assert!(!is_public_host("intranet"));
}

#[test]
pub(super) fn nav_allows_declared_hosts_on_declared_scheme_and_port() {
    let t = tpl();
    for url in [
        "https://agentrouter.org/login",
        "https://agentrouter.org/oauth/github?code=x&state=y",
        "https://github.com/login/oauth/authorize?client_id=a",
        "https://connect.linux.do/oauth2/authorize",
    ] {
        t.check_nav(url)
            .unwrap_or_else(|e| panic!("{url} 应放行: {e}"));
    }
}

/// 导航白名单的对抗用例：每个都是「看起来像站点、实际不是」的写法。
#[test]
pub(super) fn nav_rejects_lookalike_and_downgraded_targets() {
    let t = tpl();
    for url in [
        "https://agentrouter.org.evil.com/login", // 后缀拼接
        "https://evil.com/agentrouter.org/login", // 路径里带站点名
        "https://agentrouter.org@evil.com/login", // 用户信息段
        "https://evil.com#agentrouter.org",       // fragment
        "https://sub.agentrouter.org/login",      // 未声明的子域
        "http://agentrouter.org/login",           // 降级到 http
        "https://agentrouter.org:8443/login",     // 非默认端口
        "https://127.0.0.1/login",                // 回环
        "https://192.168.1.4/admin",              // 私网
        "https://example.com/",                   // 无关站点
        "file:///C:/Windows/win.ini",             // 本地文件
        "chrome://settings/",                     // 浏览器内部页
    ] {
        assert!(t.check_nav(url).is_err(), "{url} 应被拒绝");
    }
}

#[test]
pub(super) fn private_literal_detection_covers_loopback_private_and_ipv6() {
    for url in [
        "http://127.0.0.1:8080/admin",
        "http://localhost/",
        "http://dev.localhost:3000/",
        "http://10.0.0.1/",
        "http://192.168.1.1/",
        "http://172.16.0.5/",
        "http://169.254.169.254/latest/meta-data",
        "http://0.0.0.0/",
        "http://[::1]/",
        "http://[fe80::1]/",
        "http://[fc00::1]/",
        "http://[::ffff:127.0.0.1]/",
    ] {
        assert!(is_private_literal(url), "{url} 应判为私网/回环");
    }
    for url in [
        "https://agentrouter.org/login",
        "https://github.com/session",
        "https://1.1.1.1/",
        "https://8.8.8.8/",
        "https://example.com/",
        "about:blank",
    ] {
        assert!(!is_private_literal(url), "{url} 不应判为私网/回环");
    }
}

#[test]
pub(super) fn redact_strips_query_and_keeps_host_path() {
    // 查询串里有授权码和 state，诊断记录不能带出去
    assert_eq!(
        redact("https://agentrouter.org/oauth/github?code=SECRET&state=S"),
        "agentrouter.org/oauth/github"
    );
}

/// 配置是外部输入：用户站点模板里任何一条想扩大可达范围的写法都要被拒绝。
#[test]
pub(super) fn a_custom_site_cannot_widen_what_the_browser_may_reach() {
    custom_site()
        .clone()
        .customized()
        .expect("最小的用户站点应可用");

    let cases: Vec<Case> = vec![
        (
            "http 入口",
            Box::new(|t: &mut SiteTemplate| t.origin = "http://relay.example".into()),
        ),
        (
            "IP 入口",
            Box::new(|t: &mut SiteTemplate| t.origin = "https://127.0.0.1".into()),
        ),
        (
            "localhost 入口",
            Box::new(|t: &mut SiteTemplate| t.origin = "https://localhost".into()),
        ),
        (
            "带端口的入口",
            Box::new(|t: &mut SiteTemplate| t.origin = "https://relay.example:8443".into()),
        ),
        (
            "备用域名走 http",
            Box::new(|t: &mut SiteTemplate| t.alt_origins = vec!["http://alt.example".into()]),
        ),
        (
            "冒用内置 id",
            Box::new(|t: &mut SiteTemplate| t.id = "agentrouter.daily-login".into()),
        ),
        (
            "目录里没有的登录方式",
            Box::new(|t: &mut SiteTemplate| {
                let mut m = provider("github").unwrap();
                m.id = "wechat".into();
                t.methods = vec![m];
            }),
        ),
        (
            "重复的登录方式",
            Box::new(|t: &mut SiteTemplate| t.methods.push(provider("github").unwrap())),
        ),
        (
            "没有登录方式",
            Box::new(|t: &mut SiteTemplate| t.methods.clear()),
        ),
        (
            "余额字段不是字段名",
            Box::new(|t: &mut SiteTemplate| t.balance = balance("a\"] ; alert(1)", 500_000)),
        ),
        (
            "余额换算比例不是正数",
            Box::new(|t: &mut SiteTemplate| t.balance = balance("quota", 0)),
        ),
        (
            "账号接口带协议",
            Box::new(|t: &mut SiteTemplate| t.self_api = "https://evil.com/api/user/self".into()),
        ),
        (
            "账号接口指向别的主机",
            Box::new(|t: &mut SiteTemplate| t.self_api = "//evil.com/api/user/self".into()),
        ),
        (
            "登录页带 ..",
            Box::new(|t: &mut SiteTemplate| t.login_path = "/../admin".into()),
        ),
        (
            "回执字段不是字段名",
            Box::new(|t: &mut SiteTemplate| {
                t.action = Action::Relogin {
                    receipt_field: "a\"] ; alert(1)".into(),
                    already_messages: Vec::new(),
                    receipt_text: "签到成功".into(),
                };
            }),
        ),
        (
            "签到接口不是站内路径",
            Box::new(|t: &mut SiteTemplate| {
                t.action = Action::Click {
                    page: "/".into(),
                    button_text: "签到".into(),
                    action_api: "javascript:alert(1)".into(),
                    receipt_field: "checked_in".into(),
                    status: StatusQuery {
                        api: "/api/user/checkin".into(),
                        done_field: "checked_in".into(),
                    },
                };
            }),
        ),
    ];
    for (what, tweak) in cases {
        let mut t = custom_site();
        tweak(&mut t);
        let verdict = t.customized();
        assert!(
            verdict.is_err(),
            "{what} 应被拒绝，却得到 {:?}",
            verdict.map(|t| t.hosts)
        );
    }
}
