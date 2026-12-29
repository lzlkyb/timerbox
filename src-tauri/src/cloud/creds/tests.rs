use super::*;

fn account(user: &str, enabled: bool) -> Account {
    Account {
        id: format!("acc-{user}"),
        user: user.into(),
        password: "pw".into(),
        enabled,
    }
}

fn zepp_task(cloud: bool) -> TaskConfig {
    TaskConfig {
        cloud,
        ..TaskConfig::default_zepp_step()
    }
}

/// New API 一族的站点：独立签到接口 + 状态回查。
fn click_site() -> SiteTemplate {
    template::test_registry::api_checkin_site("/api/user/checkin")
}

fn site_task(connection: &str) -> TaskConfig {
    TaskConfig {
        id: "site-checkin".into(),
        name: "Relay 签到".into(),
        enabled: true,
        cloud: false,
        schedule: config::Schedule::default_checkin(),
        spec: TaskSpec::SiteCheckin {
            template: "custom:relay.example".into(),
            connection: connection.into(),
        },
    }
}

fn conn(id: &str, account_id: &str) -> SiteConnection {
    SiteConnection {
        id: id.into(),
        template: "custom:relay.example".into(),
        origin: String::new(),
        login_method: "github".into(),
        account_id: account_id.into(),
        account_label: "ab***wxyz".into(),
        auth_state: config::AUTH_OK.into(),
        user_agent: String::new(),
        ua_ch: None,
        bound_at: 0,
        paused_tasks: Vec::new(),
        verification: Default::default(),
    }
}

fn site_cfg() -> AppConfig {
    AppConfig {
        site_templates: vec![click_site()],
        site_connections: vec![conn("c1", "42")],
        ..Default::default()
    }
}

fn cookie(name: &str, domain: &str, expires: f64) -> Value {
    json!({ "name": name, "value": format!("v-{name}"), "domain": domain, "path": "/",
                "expires": expires, "httpOnly": true, "secure": true, "session": expires < 0.0 })
}

#[test]
fn zepp_payload_carries_the_one_account_and_this_tasks_range() {
    let mut cfg = AppConfig::with_step_fixture();
    cfg.tasks[0] = TaskConfig {
        cloud: true,
        spec: TaskSpec::ZeppStep {
            account_id: "acc-a@b.c".into(),
            step: crate::config::StepSettings {
                min_step: 7_000,
                max_step: 8_000,
                verify: false,
                auto_bind: true,
                ..Default::default()
            },
        },
        ..TaskConfig::default_zepp_step()
    };
    // 第二个账号停用着：上传的只能是那个启用的
    cfg.accounts = vec![account("a@b.c", true), account("+8613800138000", false)];

    let payload = zepp_payload(&cfg, &cfg.tasks[0]).unwrap();
    // 旧字段保留原名，旧云端只认这四项也不会坏
    assert_eq!(payload["username"], "a@b.c");
    assert_eq!(payload["password"], "pw");
    assert_eq!(payload["min_step"], 7_000);
    assert_eq!(payload["max_step"], 8_000);
    assert_eq!(payload["verify"], false);
    assert_eq!(payload["auto_bind"], true);
    // 新字段一并上传（新云端才认；缺省即旧行为）
    assert_eq!(payload["step_mode"], "range");
    assert_eq!(payload["ramp_floor_pct"], 60);
    assert_eq!(payload["ramp_end"], "22:00");
    assert_eq!(payload["keep_higher"], true);
    assert_eq!(payload["inc_min"], 150);
    assert_eq!(payload["inc_max"], 800);
    assert_eq!(payload["readback_retries"], 3);
    assert_eq!(payload["readback_interval_secs"], 1);
    assert_eq!(payload["daily_cap"], 0);
    assert_eq!(payload["daily_goal"], 0);
    assert_eq!(payload["min_gap_mins"], 0);
    assert_eq!(payload["daily_swing_pct"], 0);
    assert_eq!(payload["device_id"], "");
    assert!(
        payload.get("stagger_mins").is_none(),
        "错峰只影响桌面端建任务的时间表"
    );
    // 标签只以脱敏形式出现
    assert_eq!(config::mask_user(text(&payload, "username")), "a***c");
}

/// 新模式与约束必须原样传到云端，不能悄悄丢掉。
#[test]
fn zepp_payload_carries_extended_step_settings() {
    let mut cfg = AppConfig::with_step_fixture();
    cfg.tasks[0] = TaskConfig {
        cloud: true,
        spec: TaskSpec::ZeppStep {
            account_id: "acc-a@b.c".into(),
            step: crate::config::StepSettings {
                step_mode: crate::zepp::StepMode::Incremental,
                daily_goal: 20_000,
                daily_cap: 22_000,
                min_gap_mins: 60,
                device_id: "DAA1D0C6E83F0273".into(),
                ..Default::default()
            },
        },
        ..TaskConfig::default_zepp_step()
    };
    cfg.accounts = vec![account("a@b.c", true)];
    let p = zepp_payload(&cfg, &cfg.tasks[0]).unwrap();
    assert_eq!(p["step_mode"], "incremental");
    assert_eq!(p["daily_goal"], 20_000);
    assert_eq!(p["daily_cap"], 22_000);
    assert_eq!(p["min_gap_mins"], 60);
    assert_eq!(p["device_id"], "DAA1D0C6E83F0273");
}

#[test]
fn zepp_payload_requires_the_bound_enabled_account() {
    let mut cfg = AppConfig::default();
    let err = zepp_payload(&cfg, &zepp_task(true)).unwrap_err();
    assert!(err.contains("还没有绑定账号"), "{err}");

    cfg.accounts = vec![account("a@b.c", true), account("+8613800138000", true)];
    // 绑定的账号不存在
    let mut missing = zepp_task(true);
    missing.spec = TaskSpec::ZeppStep {
        account_id: "acc-gone".into(),
        step: crate::config::StepSettings::default(),
    };
    let err = zepp_payload(&cfg, &missing).unwrap_err();
    assert!(err.contains("已不存在"), "{err}");

    // 绑定停用账号
    cfg.accounts[1].enabled = false;
    let mut disabled = zepp_task(true);
    disabled.spec = TaskSpec::ZeppStep {
        account_id: cfg.accounts[1].id.clone(),
        step: crate::config::StepSettings::default(),
    };
    let err = zepp_payload(&cfg, &disabled).unwrap_err();
    assert!(err.contains("已停用"), "{err}");

    // 密码是空的：不能把登不上的账号传上去
    cfg.accounts[0].password = String::new();
    let mut bound = zepp_task(true);
    bound.spec = TaskSpec::ZeppStep {
        account_id: cfg.accounts[0].id.clone(),
        step: crate::config::StepSettings::default(),
    };
    assert!(zepp_payload(&cfg, &bound).unwrap_err().contains("缺少密码"));
}

/// Cookie 头只带这个站点上还有效的 Cookie：过期的丢、别的域的丢、会话 Cookie 留。
#[test]
fn cookie_header_keeps_live_cookies_for_this_host_only() {
    let now = 1_700_000_000;
    let cookies = vec![
        cookie("session", "relay.example", -1.0),
        cookie("old", "relay.example", now as f64 - 1.0),
        cookie("just_now", "relay.example", now as f64),
        cookie("fresh", ".relay.example", now as f64 + 3_600.0),
        cookie("other", "evil.example", -1.0),
        cookie("suffix", "notrelay.example", -1.0),
        cookie("parent", ".example", -1.0),
        // 只属于子域的 Cookie 不会发往主域
        cookie("sub", "api.relay.example", -1.0),
        // 没有名字的 Cookie 没法写成 `名字=值`
        json!({ "name": "", "value": "v", "domain": "relay.example", "expires": -1.0 }),
    ];
    assert_eq!(
        cookie_header(&cookies, "relay.example", now),
        "session=v-session; fresh=v-fresh; parent=v-parent"
    );
    // 同一个 Cookie 被两个地址各带回来一次：只留一条
    let twice = vec![
        cookie("session", "relay.example", -1.0),
        cookie("session", "relay.example", -1.0),
    ];
    assert_eq!(
        cookie_header(&twice, "relay.example", now),
        "session=v-session"
    );
    // 主机名大小写不敏感；什么都没有就是空串
    assert!(cookie_header(&cookies, "RELAY.Example", now).contains("session=v-session"));
    assert_eq!(cookie_header(&[], "relay.example", now), "");
}

/// 点开头的域名「含子域」；子域上的 Cookie 不会发回给父域之外的站点。
#[test]
fn cookie_domains_follow_the_dot_rule() {
    let now = 1_700_000_000;
    let cookies = vec![
        cookie("wide", ".relay.example", -1.0),
        cookie("narrow", "api.relay.example", -1.0),
    ];
    // 站点入口是子域：两条都适用
    assert_eq!(
        cookie_header(&cookies, "api.relay.example", now),
        "wide=v-wide; narrow=v-narrow"
    );
    // 站点入口是主域：子域那条不适用
    assert_eq!(cookie_header(&cookies, "relay.example", now), "wide=v-wide");
}

#[test]
fn api_urls_cover_both_interfaces_without_duplicates() {
    assert_eq!(
        api_urls(
            "https://relay.example",
            "/api/user/self",
            "/api/user/checkin"
        ),
        [
            "https://relay.example/api/user/self",
            "https://relay.example/api/user/checkin"
        ]
    );
    assert_eq!(
        api_urls("https://relay.example", "/api/user/self", "/api/user/self"),
        ["https://relay.example/api/user/self"]
    );
    assert_eq!(host_of("https://[::1]:8443"), "::1");
}

/// 断开云端连接时：由云端执行的任务全部改回本地，用到的凭据各收一次；
/// 没有任务在云端执行时什么都不做。
#[test]
fn unpairing_takes_every_delegated_task_back_and_collects_its_credentials() {
    let mut cfg = site_cfg();
    let mut a = site_task("c1");
    a.cloud = true;
    let mut b = site_task("c1");
    b.id = "site-checkin-2".into();
    b.cloud = true;
    let mut c = site_task("c2");
    c.id = "site-checkin-3".into();
    c.cloud = true;
    // 刷步任务由云端执行；另一个站点任务本来就是本地的
    cfg.tasks = vec![zepp_task(true), a, b, site_task("c1"), c];

    for id in [cfg.tasks[0].id.clone(), "removed".into()] {
        cfg.handoffs.insert(
            id,
            config::Handoff {
                id: "old".into(),
                version: 1,
                pending: true,
                cloud: true,
                last: Default::default(),
                claim_day: None,
            },
        );
    }
    let st = CloudState::default();
    let (keys, flipped) = take_back(&mut cfg, &st);
    assert!(cfg.handoffs.is_empty());
    assert!(!cfg.tasks[0].enabled);

    assert_eq!(flipped, 4, "三个站点任务加一个刷步任务");
    assert_eq!(
        keys,
        [
            CredentialKey {
                kind: KIND_ZEPP,
                subject: "default".into()
            },
            CredentialKey {
                kind: KIND_SITE,
                subject: "c1".into()
            },
            CredentialKey {
                kind: KIND_SITE,
                subject: "c2".into()
            },
        ],
        "同一个授权下的两个任务共用一份凭据，只收一次"
    );
    assert!(
        cfg.tasks.iter().all(|t| !t.cloud),
        "断开之后没有任务留在云端"
    );
    // 再断一次：无事可做
    assert_eq!(
        take_back(&mut cfg, &CloudState::default()),
        (Vec::<CredentialKey>::new(), 0)
    );
}

/// 凭据按「用途 + 主体」寻址：站点任务是授权引用；刷步旧云端共用 `default`，
/// 新云端按任务绑定的账号 ID 分主体。
#[test]
fn credentials_are_addressed_by_kind_and_subject() {
    let old = CloudState::default();
    assert_eq!(
        CredentialKey::of(&zepp_task(false), &old),
        CredentialKey {
            kind: KIND_ZEPP,
            subject: "default".into()
        }
    );
    assert_eq!(
        CredentialKey::of(&site_task("c1"), &old),
        CredentialKey {
            kind: KIND_SITE,
            subject: "c1".into()
        }
    );

    let mut bound = zepp_task(false);
    if let TaskSpec::ZeppStep { account_id, .. } = &mut bound.spec {
        *account_id = "acc-alice".into();
    }
    // 旧云端还不认账号主体
    assert_eq!(
        CredentialKey::of(&bound, &old),
        CredentialKey {
            kind: KIND_ZEPP,
            subject: "default".into()
        }
    );
    // 新云端且迁移完成：按绑定的账号分主体
    let new = CloudState {
        server_snapshot_schema: 3,
        zepp_accounts_migrated: true,
        ..CloudState::default()
    };
    assert_eq!(
        CredentialKey::of(&bound, &new),
        CredentialKey {
            kind: KIND_ZEPP,
            subject: "acc-alice".into()
        }
    );
    // 新云端但还没迁移完：继续走旧的 default
    let unmigrated = CloudState {
        server_snapshot_schema: 3,
        zepp_accounts_migrated: false,
        ..CloudState::default()
    };
    assert_eq!(CredentialKey::of(&bound, &unmigrated).subject, "default");
}

/// 凭据按授权存，不按任务存：关掉其中一个任务时，同一授权下还有任务在用就不能删。
#[test]
fn a_credential_stays_while_another_task_still_uses_it() {
    let mut cfg = site_cfg();
    let mut a = site_task("c1");
    a.id = "site-checkin".into();
    a.cloud = true;
    let mut b = site_task("c1");
    b.id = "site-checkin-2".into();
    b.cloud = true;
    cfg.tasks = vec![a, b];
    let st = CloudState::default();
    let key = CredentialKey::of(&cfg.tasks[0], &st);
    assert_eq!(
        key.tasks_using(&cfg, &st),
        ["site-checkin", "site-checkin-2"]
    );

    cfg.tasks[1].cloud = false;
    assert_eq!(key.tasks_using(&cfg, &st), ["site-checkin"]);

    // 换了一个授权就是另一份凭据；没开云端执行的任务也不算在用
    let mut other = site_task("c2");
    other.cloud = true;
    cfg.tasks[1] = other;
    assert_eq!(key.tasks_using(&cfg, &st), ["site-checkin"]);
    cfg.tasks[1].cloud = false;
    assert_eq!(key.tasks_using(&cfg, &st), ["site-checkin"]);
}

/// 旧云端只认得一份 `default` 刷步凭据：多账号能力到位前只放行一条云端刷步任务。
#[test]
fn old_cloud_refuses_a_second_zepp_task_in_the_cloud() {
    let cfg = AppConfig {
        accounts: vec![account("a@b.c", true), account("c@d.e", true)],
        tasks: vec![
            zepp_task(true),
            TaskConfig {
                id: "zepp-step-2".into(),
                ..zepp_task(true)
            },
        ],
        ..AppConfig::with_step_fixture()
    };
    let old = CloudState {
        server_snapshot_schema: 2,
        ..CloudState::default()
    };
    let why = legacy_multi_zepp_blocker(&cfg, &cfg.tasks[1], &old).unwrap();
    assert!(why.contains("升级云端"), "{why}");

    let new = CloudState {
        server_snapshot_schema: 3,
        zepp_accounts_migrated: true,
        ..CloudState::default()
    };
    assert_eq!(legacy_multi_zepp_blocker(&cfg, &cfg.tasks[1], &new), None);

    // 只有一条云端刷步任务时旧云端可以正常开启
    let mut single = cfg.clone();
    single.tasks.truncate(1);
    assert_eq!(
        legacy_multi_zepp_blocker(&single, &single.tasks[0], &old),
        None
    );
}

/// 站点凭据在开浏览器之前先过一遍前提。这些用例都到不了浏览器那一步。
#[test]
fn site_payload_checks_its_preconditions_before_touching_a_browser() {
    let cfg = site_cfg();
    let err = site_payload(Path::new("."), &cfg, &zepp_task(false)).unwrap_err();
    assert_eq!(err, "这不是站点签到任务");

    let gone = site_task("gone");
    assert_eq!(
        site_payload(Path::new("."), &cfg, &gone).unwrap_err(),
        "这个任务还没有绑定站点账号，先绑定再开启云端执行"
    );

    let mut cfg = cfg;
    cfg.site_connections[0].account_id = "not-a-number".into();
    assert!(
        site_payload(Path::new("."), &cfg, &site_task("c1"))
            .unwrap_err()
            .contains("站点账号标识不是数字")
    );

    // 模板找不到：解析不出接口与字段，无从拼凭据
    let mut cfg = site_cfg();
    cfg.site_templates.clear();
    assert!(
        site_payload(Path::new("."), &cfg, &site_task("c1"))
            .unwrap_err()
            .contains("找不到签到模板")
    );
}

/// 前提都满足时确实走到了「开浏览器」那一步 —— 而测试里浏览器一律拒绝启动，
/// 所以这里既证明了路径对，又证明没有真的开出浏览器（被拒绝的启动不留任何文件）。
#[test]
fn site_payload_opens_the_browser_exactly_as_a_checkin_run_would() {
    if browser::browser_tests_enabled() {
        eprintln!("跳过：本进程启用了浏览器端到端测试");
        return;
    }
    let dir = std::env::temp_dir().join(format!("timerbox_creds_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let err = site_payload(&dir, &site_cfg(), &site_task("c1")).unwrap_err();
    assert!(err.starts_with("无法启动浏览器"), "{err}");
    assert!(err.contains("TIMERBOX_BROWSER_TESTS"), "{err}");
    assert!(
        !dir.join("browser").exists(),
        "被拒绝的启动不应创建浏览器配置目录"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
