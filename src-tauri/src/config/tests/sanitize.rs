use super::*;

#[test]
pub(super) fn sanitize_swaps_reversed_range_and_clamps() {
    let mut c = AppConfig {
        sleep_gap_secs: 99_999,
        ..Default::default()
    };
    // 默认配置的第一个任务一定是刷步，所以这里用解构直接取出来；
    // 将来默认配置变了，这个断言会先于测试失败。
    let TaskSpec::ZeppStep { step, .. } = &mut c.tasks[0].spec else {
        panic!("默认配置的第一个任务应是刷步");
    };
    step.min_step = 30_000;
    step.max_step = 25_000;
    sanitize(&mut c).unwrap();
    assert_eq!(c.sleep_gap_secs, MAX_GAP_SECS);
    let step = c.tasks[0].spec.step_settings().unwrap();
    assert_eq!((step.min_step, step.max_step), (25_000, 30_000));
    assert!(step.verify && step.auto_bind);
}

#[test]
pub(super) fn sanitize_rejects_all_invalid_times() {
    let mut c = AppConfig::default();
    c.tasks[0].schedule.times = vec!["abc".into(), "25:00".into()];
    assert!(sanitize(&mut c).is_err(), "全非法时间应报错而不是静默清空");
}

#[test]
pub(super) fn sanitize_drops_only_invalid_times_and_dedups_accounts() {
    let mut c = AppConfig::default();
    c.tasks[0].schedule.times = vec!["08:30".into(), "abc".into(), "08:30".into()];
    c.accounts = vec![
        Account {
            id: "acc-1".into(),
            user: "13800138000".into(),
            password: "a".into(),
            enabled: true,
        },
        Account {
            id: "acc-2".into(),
            user: "+8613800138000".into(),
            password: "b".into(),
            enabled: true,
        },
    ];
    sanitize(&mut c).unwrap();
    assert_eq!(c.tasks[0].schedule.times, vec!["08:30".to_string()]);
    assert_eq!(c.accounts.len(), 1, "同一手机号的不同写法应去重");
    assert_eq!(c.accounts[0].user, "+8613800138000");
}

#[test]
pub(super) fn sanitize_clamps_jitter_and_falls_back_to_all_weekdays() {
    // 抖动超过上限会越过下一个执行点；星期全非法会让调度永久不触发，
    // 两者都必须在保存这一层被挡住，不能指望前端。
    let mut c = AppConfig::default();
    c.tasks[0].schedule.jitter_mins = 9_999;
    c.tasks[0].schedule.weekdays = vec![9, 42];
    sanitize(&mut c).unwrap();
    assert_eq!(c.tasks[0].schedule.jitter_mins, MAX_JITTER_MINS);
    assert_eq!(c.tasks[0].schedule.weekdays, vec![0, 1, 2, 3, 4, 5, 6]);
}

#[test]
pub(super) fn sanitize_dedups_weekdays_and_task_ids() {
    let mut c = AppConfig::default();
    c.tasks[0].schedule.weekdays = vec![5, 1, 5, 3];
    let mut dup = c.tasks[0].clone();
    dup.name = "重复任务".into();
    c.tasks.push(dup);
    sanitize(&mut c).unwrap();
    assert_eq!(c.tasks[0].schedule.weekdays, vec![1, 3, 5]);
    assert_eq!(c.tasks.len(), 1, "同 id 任务必须去重，否则 marker 互相覆盖");
}

#[test]
pub(super) fn sanitize_fills_blank_name_and_id() {
    let mut c = AppConfig::default();
    c.tasks[0].id = "  ".into();
    c.tasks[0].name = "  ".into();
    sanitize(&mut c).unwrap();
    assert_eq!(c.tasks[0].id, ZEPP_STEP_ID);
    assert_eq!(c.tasks[0].name, "刷步");
}

#[test]
pub(super) fn merge_missing_passwords_keeps_saved_secret() {
    // get_config 不再下发密码，前端回传的 password 恒为空。
    // 如果没有补回逻辑，改一次步数就会把密码抹成空，token 失效后无法自动重登。
    let source = AppConfig {
        accounts: vec![
            Account {
                id: "acc-1".into(),
                user: "user1234@example.com".into(),
                password: "saved-pwd".into(),
                enabled: true,
            },
            Account {
                id: "acc-2".into(),
                user: "+8613800138000".into(),
                password: "other-pwd".into(),
                enabled: true,
            },
        ],
        ..Default::default()
    };
    let mut target = AppConfig {
        accounts: vec![
            Account {
                id: "acc-1".into(),
                user: "user1234@example.com".into(),
                password: String::new(),
                enabled: true,
            },
            Account {
                id: "acc-2".into(),
                user: "+8613800138000".into(),
                password: "user-typed-new".into(),
                enabled: true,
            },
        ],
        ..Default::default()
    };

    merge_missing_passwords(&mut target, &source);

    assert_eq!(
        target.accounts[0].password, "saved-pwd",
        "空密码应补回磁盘上的旧值"
    );
    assert_eq!(
        target.accounts[1].password, "user-typed-new",
        "用户新输入的密码不能被覆盖"
    );
}

#[test]
pub(super) fn merge_missing_passwords_ignores_unknown_account() {
    let source = AppConfig {
        accounts: vec![],
        ..Default::default()
    };
    let mut target = AppConfig {
        accounts: vec![Account {
            id: "acc-1".into(),
            user: "new@x.com".into(),
            password: String::new(),
            enabled: true,
        }],
        ..Default::default()
    };
    merge_missing_passwords(&mut target, &source);
    assert_eq!(
        target.accounts[0].password, "",
        "新账号没有旧值可补，保持空"
    );
}

#[test]
pub(super) fn sanitize_clamps_window_geometry() {
    // 存了 0 或超小值会让窗口缩成一个点 —— 而设置界面本身在窗口里，
    // 用户没有任何手段把它调回来。这道钳制必须在写盘之前生效。
    let mut c = AppConfig::default();
    c.window.width = 0;
    c.window.height = 99_999;
    sanitize(&mut c).unwrap();
    assert_eq!(c.window.width, MIN_WIN_W);
    assert_eq!(c.window.height, MAX_WIN_H);
}

#[test]
pub(super) fn sanitize_trims_checkin_refs_and_rejects_blank_ones() {
    let mut c = AppConfig::default();
    c.tasks
        .push(checkin_task("  agentrouter.daily-login ", " conn-1 "));
    sanitize(&mut c).unwrap();
    assert_eq!(
        c.tasks[1].spec.checkin_ref(),
        Some(("agentrouter.daily-login", "conn-1"))
    );

    // 引用可以悬空（解绑之后），但不能是空的
    let mut c = AppConfig::default();
    c.tasks.push(checkin_task("agentrouter.daily-login", "  "));
    assert!(sanitize(&mut c).is_err(), "空的授权引用应报错");
}

#[test]
pub(super) fn sanitize_dedups_connections_by_id() {
    let mut c = AppConfig::default();
    let conn = SiteConnection {
        id: "conn-1".into(),
        template: "t".into(),
        origin: String::new(),
        login_method: "github".into(),
        account_id: "1".into(),
        account_label: "***".into(),
        auth_state: AUTH_OK.into(),
        user_agent: String::new(),
        ua_ch: None,
        bound_at: 0,
        paused_tasks: Vec::new(),
        verification: Default::default(),
    };
    c.site_connections = vec![
        conn.clone(),
        conn.clone(),
        SiteConnection {
            id: "  ".into(),
            ..conn.clone()
        },
    ];
    sanitize(&mut c).unwrap();
    assert_eq!(c.site_connections.len(), 1);
    assert!(!conn.needs_auth());
    assert!(
        SiteConnection {
            auth_state: AUTH_NEEDS_REAUTH.into(),
            ..conn
        }
        .needs_auth()
    );
}

// ---------- 由云端执行 ----------
