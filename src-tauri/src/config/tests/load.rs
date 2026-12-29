use super::*;

/// 配置文件被别的程序占着：以前任何读失败都当成「文件不存在」，拿出默认配置
/// 继续跑，下一次保存就把真实配置覆盖了。现在重试几次仍读不到就禁止写入，
/// 文件原样不动。
#[cfg(windows)]
#[test]
pub(super) fn unreadable_config_blocks_writes_instead_of_overwriting() {
    use std::os::windows::fs::OpenOptionsExt;

    let dir = std::env::temp_dir().join(format!("timerbox_cfglock_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = AppConfig::default();
    cfg.accounts.push(Account {
        id: "acc-1".into(),
        user: "13800138000".into(),
        password: "secret".into(),
        enabled: true,
    });
    save(&dir, &cfg).unwrap();
    let before = std::fs::read(data_file(&dir)).unwrap();

    // 以「不许别人读」的方式占住文件
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(data_file(&dir))
        .unwrap();
    let (loaded, notes) = load_reported(&dir);
    assert!(
        matches!(notes.as_slice(), [LoadNote::Unreadable(_)]),
        "{notes:?}"
    );
    assert!(loaded.accounts.is_empty(), "读不出来时用的是替身配置");
    assert!(readonly(&dir));

    // 替身配置不能落盘：保存被拒绝，文件一个字节都没变
    let error = save(&dir, &loaded).expect_err("读不出来时不许覆盖");
    assert!(error.to_string().contains("不会保存修改"), "{error}");
    drop(held);
    assert_eq!(std::fs::read(data_file(&dir)).unwrap(), before);
    // 重新读得到之后，真实配置还在
    assert_eq!(load(&dir).accounts.len(), 1);
    std::fs::remove_dir_all(&dir).ok();
}

/// 配置真的坏了：原样留档，并且把「留在哪」告诉用户。
#[test]
pub(super) fn corrupt_config_is_kept_and_reported() {
    let dir = std::env::temp_dir().join(format!("timerbox_cfgbad_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(data_file(&dir), b"not a config at all").unwrap();

    let (loaded, notes) = load_reported(&dir);
    assert!(loaded.accounts.is_empty());
    let [LoadNote::Corrupt(kept)] = notes.as_slice() else {
        panic!("应报告留档: {notes:?}");
    };
    assert!(kept.exists(), "原文件要原样留着");
    assert!(!data_file(&dir).exists());
    assert!(
        LoadNote::Corrupt(kept.clone())
            .describe()
            .contains(&kept.display().to_string())
    );
    // 留档不是「旧版本读不懂的配置」：读不出来就不会被找回
    assert!(notes.is_empty() || !matches!(notes[0], LoadNote::Recovered(_)));
    std::fs::remove_dir_all(&dir).ok();
}

/// 装了带站点签到的新版本之后降级回旧版本：旧版本读不懂配置，把它当成
/// 损坏留档，然后从默认配置重来。回到新版本时要能找回来。
#[test]
pub(super) fn config_misjudged_by_an_older_version_is_reclaimed() {
    let dir = std::env::temp_dir().join(format!("timerbox_cfgrecl_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let real = AppConfig {
        accounts: vec![Account {
            id: "acc-1".into(),
            user: "13800138000".into(),
            password: "secret".into(),
            enabled: true,
        }],
        site_connections: vec![SiteConnection {
            id: "c1".into(),
            template: "agentrouter.daily-login".into(),
            origin: String::new(),
            login_method: "github".into(),
            account_id: "42".into(),
            account_label: "ab***wxyz".into(),
            auth_state: AUTH_OK.into(),
            user_agent: "UA".into(),
            ua_ch: None,
            bound_at: 1,
            paused_tasks: Vec::new(),
            verification: Default::default(),
        }],
        tasks: vec![TaskConfig {
            id: "site-checkin".into(),
            name: "每日签到".into(),
            enabled: true,
            cloud: false,
            schedule: Schedule::default_checkin(),
            spec: TaskSpec::SiteCheckin {
                template: "agentrouter.daily-login".into(),
                connection: "c1".into(),
            },
        }],
        ..Default::default()
    };
    save(&dir, &real).unwrap();
    // 旧版本做过的事：读不懂 → 留档 → 写了一份默认配置
    let kept = dir.join("config.corrupt-1700000000");
    std::fs::rename(data_file(&dir), &kept).unwrap();
    let mut shell = AppConfig::with_step_fixture();
    shell.window.width = 1234;
    save(&dir, &shell).unwrap();

    let (loaded, notes) = load_reported(&dir);
    assert_eq!(
        notes,
        vec![LoadNote::Recovered(kept.clone())],
        "空壳配置应被留档的那份换回来"
    );
    assert_eq!(loaded.accounts.len(), 1, "账号要回来");
    assert_eq!(loaded.site_connections.len(), 1, "站点授权要回来");
    assert_eq!(
        loaded.tasks[0].spec.checkin_ref(),
        Some(("agentrouter.daily-login", "c1"))
    );
    assert_eq!(loaded.window.width, 1234, "窗口几何用现在的");
    assert!(kept.exists(), "留档原样保留，不删");
    assert_eq!(load(&dir).accounts.len(), 1, "找回的结果已经落盘");
    std::fs::remove_dir_all(&dir).ok();
}

/// 现在的配置里有用户的数据，就不动它；留档里没有站点签到数据的也不找回
/// （那种留档是别的缘由留下的，不是「旧版本读不懂」）。
#[test]
pub(super) fn nothing_is_reclaimed_over_user_data_or_without_checkin_data() {
    let dir = std::env::temp_dir().join(format!("timerbox_cfgkeep_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut real = AppConfig::default();
    real.accounts.push(Account {
        id: "acc-1".into(),
        user: "13800138000".into(),
        password: "secret".into(),
        enabled: true,
    });
    save(&dir, &real).unwrap();
    fs::rename(data_file(&dir), dir.join("config.corrupt-1700000000")).unwrap();

    // 用户在旧版本里重新填了账号：以他现在的为准
    let mut edited = AppConfig::default();
    edited.accounts.push(Account {
        id: "acc-2".into(),
        user: "13900139000".into(),
        password: "new".into(),
        enabled: true,
    });
    save(&dir, &edited).unwrap();
    let (_, notes) = load_reported(&dir);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(load(&dir).accounts[0].user, "13900139000");

    // 空壳配置 + 一份只有刷步账号的留档：旧版本读得懂它，不会是误判
    save(&dir, &AppConfig::default()).unwrap();
    let (_, notes) = load_reported(&dir);
    assert!(notes.is_empty(), "{notes:?}");
    assert!(load(&dir).accounts.is_empty());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
pub(super) fn legacy_config_migrates_to_one_zepp_task_with_exact_times() {
    // v1 落盘的真实形状：没有 schema，时间表在顶层。
    // 迁移必须一字不差地把时间/星期/抖动/步数带进新任务，
    // 否则升级后第一件事就是「执行时间变了、步数区间变了」。
    let json = r#"{"accounts":[{"user":"a@b.c","password":"p"}],
        "min_step":20000,"max_step":26000,"run_times":["07:15","21:05"],
        "sleep_gap_secs":20,"verify":false,"autostart":false,
        "jitter_mins":25,"weekdays":[1,3,5]}"#;
    let c = load_from_json(json);

    assert_eq!(c.schema, SCHEMA_VERSION);
    assert_eq!(c.tasks.len(), 1, "旧配置应恰好迁移出一条任务");
    let t = &c.tasks[0];
    assert_eq!(t.id, ZEPP_STEP_ID);
    assert_eq!(
        t.schedule.times,
        vec!["07:15".to_string(), "21:05".to_string()]
    );
    assert_eq!(t.schedule.weekdays, vec![1, 3, 5]);
    assert_eq!(t.schedule.jitter_mins, 25);
    let step = t.spec.step_settings().unwrap();
    assert_eq!((step.min_step, step.max_step), (20000, 26000));
    assert!(!step.verify);
    assert!(step.auto_bind);
    assert!(!c.autostart, "自启开关不能因为迁移而丢");
    assert_eq!(c.sleep_gap_secs, 20);
    assert_eq!(c.accounts.len(), 1, "账号不能因为迁移而丢");
}

#[test]
pub(super) fn legacy_config_without_times_gets_defaults() {
    let c = load_from_json(r#"{"accounts":[]}"#);
    assert_eq!(c.tasks.len(), 1);
    assert_eq!(c.tasks[0].schedule.times.len(), 3);
}

#[test]
pub(super) fn new_config_with_no_tasks_does_not_resurrect_one() {
    // 关键回归：用户主动删光任务后保存，重启不能凭空多出一条刷步任务。
    // 判定依据必须是 schema 版本，不能是「tasks 为空」。
    let json = r#"{"schema":2,"accounts":[],"tasks":[],"sleep_gap_secs":15,"autostart":true}"#;
    let c = load_from_json(json);
    assert!(c.tasks.is_empty(), "删光的任务不能被迁移逻辑复活");
}

#[test]
pub(super) fn legacy_migration_keeps_existing_tasks() {
    // 手工改过的旧文件里可能已经有 tasks；迁移只能"补"，不能覆盖
    let json = r#"{"run_times":["09:00"],"tasks":[{"id":"custom","name":"签到","enabled":true,
        "schedule":{"times":["10:00"],"weekdays":[1],"jitter_mins":0},
        "kind":"zepp-step","min_step":1,"max_step":2,"verify":true}]}"#;
    let c = load_from_json(json);
    assert_eq!(c.tasks.len(), 2, "原有任务要保留");
    assert!(c.tasks.iter().any(|t| t.id == "custom"));
    assert!(c.tasks.iter().any(|t| t.id == ZEPP_STEP_ID));
}

#[test]
pub(super) fn corrupt_config_is_quarantined_not_silently_kept() {
    let dir = std::env::temp_dir().join(format!("stepbot_cfg_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("config.dat");
    std::fs::write(&p, b"not-a-valid-ciphertext").unwrap();

    let cfg = load(&dir);
    assert!(cfg.accounts.is_empty());
    assert!(!p.exists(), "损坏文件应被移走留档");
    let kept = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("config.corrupt-")
        });
    assert!(kept, "应留下 config.corrupt-* 留档");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 升级兼容：0.2.2 写出的配置没有 site_connections 字段，也全是刷步任务。
/// 读进来连接列表为空、任务照旧 —— 不能因为加了新类型就让旧配置被判为损坏。
#[test]
pub(super) fn pre_checkin_config_loads_unchanged() {
    let c = load_from_json(
        r#"{"schema":2,"accounts":[{"user":"a@b.c","password":"p"}],
           "tasks":[{"id":"zepp-step","name":"刷步","enabled":true,
             "schedule":{"times":["08:30"],"weekdays":[0],"jitter_mins":5},
             "kind":"zepp-step","min_step":1,"max_step":2,"verify":true}]}"#,
    );
    assert!(c.site_connections.is_empty(), "旧配置没有站点授权");
    assert_eq!(c.tasks.len(), 1);
    let step = c.tasks[0].spec.step_settings().unwrap();
    assert_eq!((step.min_step, step.max_step), (1, 2));
    assert!(step.verify && step.auto_bind);
    assert!(c.tasks[0].spec.needs_zepp_account());
}

#[test]
fn fresh_install_stays_empty_without_removing_saved_tasks() {
    let dir = std::env::temp_dir().join(format!("timerbox_empty_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    assert!(load(&dir).tasks.is_empty());
    let mut cfg = AppConfig::with_step_fixture();
    save(&dir, &cfg).unwrap();
    assert_eq!(load(&dir).tasks.len(), 1);
    cfg.tasks.clear();
    save(&dir, &cfg).unwrap();
    assert!(load(&dir).tasks.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}
