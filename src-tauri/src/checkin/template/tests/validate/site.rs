use super::*;

/// GitHub 的授权入口不是登录页：把两者混为一谈会让正常续登被判成「需要重新授权」。
#[test]
pub(super) fn github_authorize_entry_is_not_interactive() {
    let m = tpl().method("github").unwrap();
    assert!(
        m.interactive_hit("github.com", "/login/oauth/authorize")
            .is_none()
    );
    assert!(!m.on_consent_page("agentrouter.org", "/login/oauth/authorize"));
    for (host, path) in [
        ("github.com", "/login"),
        ("github.com", "/session"),
        ("github.com", "/sessions/two-factor"),
        ("github.com", "/sessions/verified-device"),
        ("github.com", "/login/device/code"),
    ] {
        assert!(
            m.interactive_hit(host, path).is_some(),
            "{host}{path} 应判定为需要人工处理"
        );
    }
    // 大小写不同的主机名仍是同一个站
    assert!(m.interactive_hit("GitHub.com", "/session").is_some());
    // 停在授权确认页上说明需要人工点「同意」
    assert!(m.on_consent_page("github.com", "/login/oauth/authorize?client_id=a"));
}

/// 用哪个入口由授权记录说了算；没选、或选的已被模板撤下，都用主入口。
#[test]
pub(super) fn the_entry_in_use_is_the_one_the_user_chose() {
    let t = tpl();
    assert_eq!(
        t.origins().collect::<Vec<_>>(),
        ["https://agentrouter.org", "https://ps.air-outer.com"]
    );
    assert_eq!(t.origin_for(""), "https://agentrouter.org", "空值用主入口");
    assert_eq!(
        t.origin_for("https://ps.air-outer.com"),
        "https://ps.air-outer.com"
    );
    assert!(t.entry_for("https://gone.example").is_none());
    assert_eq!(
        t.origin_for("https://gone.example"),
        "https://agentrouter.org",
        "模板撤下的域名要退回主入口"
    );
}

/// 备用域名只能是一个纯 origin，且不能与主入口或彼此重复。
#[test]
pub(super) fn an_entry_must_be_a_bare_origin() {
    for (alt, why) in [
        ("https://alt.example/login", "带路径"),
        ("https://user@alt.example", "带用户信息段"),
        ("https://alt.example?x=1", "带查询串"),
        ("https://agentrouter.org", "与主入口重复"),
        ("not a url", "不是 URL"),
    ] {
        let t = SiteTemplate {
            alt_origins: vec![alt.into()],
            ..tpl().clone()
        };
        assert!(t.validate().is_err(), "{why} 的备用域名应被拒绝: {alt}");
    }
    let dup = SiteTemplate {
        alt_origins: vec!["https://alt.example".into(), "https://alt.example".into()],
        ..tpl().clone()
    };
    assert!(dup.validate().is_err(), "重复的备用域名应被拒绝");
    tpl().validate().expect("内置模板合法");
}

/// 用户添加的站点：提供方规则只认内置目录。配置里带来一条「冒充 GitHub」的
/// 规则，规范化之后被换成目录里的版本；导航白名单由入口与目录重新推出来。
#[test]
pub(super) fn a_custom_site_takes_its_provider_rules_from_the_catalog() {
    let forged = SiteTemplate {
        hosts: vec!["relay.example".into(), "evil.com".into()],
        methods: vec![LoginMethod {
            id: "github".into(),
            label: "GitHub".into(),
            button_text: "GitHub".into(),
            callback_api: "/api/oauth/github".into(),
            interactive: vec![InteractiveRule {
                host: "evil.com".into(),
                paths: vec!["/".into()],
            }],
            consent: None,
            verified: true,
        }],
        ..custom_site()
    };
    let t = forged.customized().expect("应可用");
    assert_eq!(
        t.methods,
        vec![provider("github").unwrap()],
        "规则换成目录里的"
    );
    assert!(!t.methods[0].verified, "用户添加的站点没有经过真实验收");
    assert_eq!(t.hosts, ["relay.example", "github.com"]);
    assert!(
        t.check_nav("https://evil.com/").is_err(),
        "配置里写的白名单不采纳"
    );
    assert!(t.check_nav("https://relay.example/login").is_ok());
    assert!(
        t.check_nav("https://github.com/login/oauth/authorize")
            .is_ok()
    );
}

/// 模板先从内置列表里找，再到配置里找用户添加的站点；配置里坏了的不返回。
#[test]
pub(super) fn templates_resolve_from_the_builtin_list_then_from_the_config() {
    let site = custom_site().customized().unwrap();
    let mut broken = custom_site();
    broken.origin = "http://relay.example".into();
    let cfg = AppConfig {
        site_templates: vec![site, broken],
        ..Default::default()
    };

    assert_eq!(
        resolve(&cfg, "agentrouter.daily-login").map(|t| t.id),
        Some("agentrouter.daily-login".into())
    );
    assert_eq!(
        resolve(&cfg, "custom:relay.example").map(|t| t.hosts),
        Some(vec!["relay.example".to_string(), "github.com".to_string()])
    );
    assert!(resolve(&cfg, "custom:gone.example").is_none());
    assert_eq!(custom(&cfg).len(), 1, "坏掉的模板不返回");
    assert!(
        cfg.site_templates[1].origin.starts_with("http:"),
        "规范化只作用于取用时的副本，不改配置本身"
    );
}

/// 用户站点模板要能落盘再读回：它存在配置里。
#[test]
pub(super) fn a_custom_site_roundtrips_through_json() {
    let site = custom_site().customized().unwrap();
    let json = serde_json::to_string(&site).unwrap();
    assert!(
        json.contains("\"Relogin\":"),
        "动作类型的形状要和界面读的一致"
    );
    let back: SiteTemplate = serde_json::from_str(&json).unwrap();
    assert_eq!(back, site);
}

/// 内置条目的 id 走独立命名空间：不能以用户站点的前缀开头。
#[test]
pub(super) fn builtin_ids_do_not_collide_with_custom_sites() {
    for t in all() {
        assert!(
            !t.id.starts_with(CUSTOM_PREFIX),
            "{} 用了用户站点的前缀",
            t.id
        );
        assert!(
            find(&t.id).is_some_and(|found| found.id == t.id),
            "{} 不在注册表里",
            t.id
        );
    }
}
