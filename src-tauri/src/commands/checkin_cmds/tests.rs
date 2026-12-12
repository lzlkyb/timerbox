use super::*;
use crate::checkin::CheckinOutcome;

fn tmp() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("timerbox_bindcmd_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn bound(id: &str, account: &str, paused: Vec<String>) -> crate::config::SiteConnection {
    crate::config::SiteConnection {
        id: id.into(),
        template: "agentrouter.daily-login".into(),
        origin: String::new(),
        login_method: "github".into(),
        account_id: account.into(),
        account_label: "ab***wxyz".into(),
        auth_state: crate::config::AUTH_NEEDS_REAUTH.into(),
        user_agent: "UA".into(),
        ua_ch: None,
        bound_at: 1,
        paused_tasks: paused,
    }
}

fn checkin_task(id: &str, connection: &str, enabled: bool) -> config::TaskConfig {
    config::TaskConfig {
        id: id.into(),
        name: id.into(),
        enabled,
        cloud: false,
        schedule: config::Schedule::default_checkin(),
        spec: TaskSpec::SiteCheckin {
            template: "agentrouter.daily-login".into(),
            connection: connection.into(),
        },
    }
}

fn success(account: &str) -> BindSuccess {
    BindSuccess {
        login_method: "github".into(),
        account_id: account.into(),
        account_label: "ab***wxyz".into(),
        user_agent: "UA/1".into(),
        ua_ch: None,
        receipt: CheckinOutcome::Unconfirmed {
            detail: String::new(),
        },
        captured: true,
    }
}

/// 一个绑定请求：主入口，不建任务；重新授权与「从任务进来」按需再改
fn job(
    tpl: &SiteTemplate,
    reauth: Option<config::SiteConnection>,
    task: Option<&str>,
    create_task: bool,
) -> BindJob {
    BindJob {
        tpl: tpl.clone(),
        method: "github".into(),
        origin: tpl.origin.clone(),
        reauth,
        task: task.map(str::to_string),
        create_task,
    }
}

/// 「授权后继续定时执行」：重新授权成功后，因授权问题被暂停的任务原样恢复，
/// 授权状态回到 ok，暂停清单清空。
#[test]
fn reauth_restores_tasks_paused_for_auth() {
    let dir = tmp();
    let state = AppState::new(
        dir.clone(),
        config::AppConfig {
            site_connections: vec![bound("c1", "42", vec!["t1".into(), "t2".into()])],
            tasks: vec![
                checkin_task("t1", "c1", false),
                checkin_task("t2", "c1", false),
            ],
            ..Default::default()
        },
    );
    let tpl = template::find("agentrouter.daily-login").unwrap();
    let (conn, _) = save_connection(
        &state,
        &job(tpl, Some(bound("c1", "42", Vec::new())), None, false),
        &success("42"),
        "c1",
    )
    .unwrap();

    assert_eq!(conn.auth_state, AUTH_OK);
    let saved = config::load(&dir);
    assert_eq!(saved.site_connections[0].auth_state, AUTH_OK);
    assert!(saved.site_connections[0].paused_tasks.is_empty());
    assert!(saved.tasks.iter().all(|t| t.enabled), "被暂停的任务应恢复");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 绑定要等用户最多十分钟，这期间配置可能已经被改过。写授权记录必须读
/// **此刻**的配置 —— 曾经是拿绑定开始时的快照整体写回，把这期间的改动一并抹掉。
#[test]
fn saving_a_binding_keeps_changes_made_while_it_ran() {
    let dir = tmp();
    let state = AppState::new(dir.clone(), config::AppConfig::default());
    let tpl = template::find("agentrouter.daily-login").unwrap();

    // 绑定开始之后，用户改了东西：改任务名、加账号
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.tasks[0].name = "绑定期间改的名字".into();
        cfg.accounts.push(config::Account {
            user: "13800138000".into(),
            password: "pw".into(),
            enabled: true,
        });
    }
    save_connection(&state, &job(tpl, None, None, false), &success("7"), "c9").unwrap();

    let saved = config::load(&dir);
    assert_eq!(
        saved.tasks[0].name, "绑定期间改的名字",
        "绑定期间的改动不能被抹掉"
    );
    assert_eq!(saved.accounts.len(), 1, "绑定期间加的账号不能丢");
    assert_eq!(saved.site_connections.len(), 1, "新授权要写进去");
    // 内存里的配置是同一份：界面读的是它
    let live = state.config.lock().unwrap().clone();
    assert_eq!(live.site_connections.len(), 1);
    assert_eq!(live.tasks[0].name, "绑定期间改的名字");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 「新建签到任务」：任务随授权记录同一次落盘。以前由界面收到绑定完成的事件后
/// 再建 —— 主窗口在绑定期间被关掉时事件没人收，授权建好了却没有任务。
#[test]
fn a_binding_can_land_its_new_task_in_the_same_save() {
    let dir = tmp();
    let state = AppState::new(dir.clone(), config::AppConfig::default());
    let tpl = template::find("agentrouter.daily-login").unwrap();

    let (conn, created) =
        save_connection(&state, &job(tpl, None, None, true), &success("7"), "c9").unwrap();

    assert_eq!(created.as_deref(), Some("site-checkin"));
    let saved = config::load(&dir);
    let task = saved
        .tasks
        .iter()
        .find(|t| t.id == "site-checkin")
        .expect("新任务要落盘");
    assert!(task.enabled);
    assert_eq!(
        task.spec.checkin_ref(),
        Some(("agentrouter.daily-login", conn.id.as_str()))
    );
    assert_eq!(saved.site_connections[0].id, "c9");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 首次绑定到同一个站点账号：旧连接让位，引用它的任务改指向新连接。
#[test]
fn rebinding_the_same_account_repoints_its_tasks() {
    let dir = tmp();
    let state = AppState::new(
        dir.clone(),
        config::AppConfig {
            site_connections: vec![bound("old", "42", Vec::new())],
            tasks: vec![checkin_task("t1", "old", true)],
            ..Default::default()
        },
    );
    let tpl = template::find("agentrouter.daily-login").unwrap();
    save_connection(&state, &job(tpl, None, None, false), &success("42"), "new").unwrap();

    let saved = config::load(&dir);
    assert_eq!(saved.site_connections.len(), 1, "同一账号只保留一条授权");
    assert_eq!(saved.site_connections[0].id, "new");
    assert_eq!(
        saved.tasks[0].spec.checkin_ref(),
        Some(("agentrouter.daily-login", "new"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 同一个账号重新登录成功，就是授权恢复了：旧连接上因授权问题暂停的任务
/// 也要回来，不能因为换了个连接 id 就一直停着。
#[test]
fn rebinding_the_same_account_restores_tasks_paused_on_the_old_connection() {
    let dir = tmp();
    let state = AppState::new(
        dir.clone(),
        config::AppConfig {
            site_connections: vec![bound("old", "42", vec!["t1".into()])],
            tasks: vec![checkin_task("t1", "old", false)],
            ..Default::default()
        },
    );
    let tpl = template::find("agentrouter.daily-login").unwrap();
    save_connection(&state, &job(tpl, None, None, false), &success("42"), "new").unwrap();

    let saved = config::load(&dir);
    assert!(saved.tasks[0].enabled, "被应用暂停的任务应随授权恢复");
    assert_eq!(
        saved.tasks[0].spec.checkin_ref(),
        Some(("agentrouter.daily-login", "new"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 从任务的「绑定账号」入口进来：任务指向新的授权，开关**不动**。
/// 用户自己关掉的任务，绑定账号不等于同意它定时执行 —— 以前会被悄悄打开。
#[test]
fn bind_started_from_a_task_repoints_it_without_flipping_its_switch() {
    let tpl = template::find("agentrouter.daily-login").unwrap();
    for enabled in [false, true] {
        let dir = tmp();
        let state = AppState::new(
            dir.clone(),
            config::AppConfig {
                tasks: vec![checkin_task("t1", "gone", enabled)],
                ..Default::default()
            },
        );
        save_connection(
            &state,
            &job(tpl, None, Some("t1"), false),
            &success("7"),
            "c9",
        )
        .unwrap();

        let saved = config::load(&dir);
        assert_eq!(
            saved.tasks[0].enabled, enabled,
            "开关应保持用户设的样子（原值 {enabled}）"
        );
        assert_eq!(
            saved.tasks[0].spec.checkin_ref(),
            Some(("agentrouter.daily-login", "c9"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 因授权问题被应用暂停的任务，从它的卡片重新授权后要恢复。
#[test]
fn reauth_started_from_a_paused_task_reenables_it() {
    let dir = tmp();
    let state = AppState::new(
        dir.clone(),
        config::AppConfig {
            site_connections: vec![bound("c1", "42", vec!["t1".into()])],
            tasks: vec![checkin_task("t1", "c1", false)],
            ..Default::default()
        },
    );
    let tpl = template::find("agentrouter.daily-login").unwrap();
    save_connection(
        &state,
        &job(tpl, Some(bound("c1", "42", Vec::new())), Some("t1"), false),
        &success("42"),
        "c1",
    )
    .unwrap();

    let saved = config::load(&dir);
    assert!(saved.tasks[0].enabled, "被应用暂停的任务应在重新授权后恢复");
    assert_eq!(
        saved.tasks[0].spec.checkin_ref(),
        Some(("agentrouter.daily-login", "c1"))
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 解绑不动任务的开关，但任务不再进调度：解绑后它跑不了，
/// 留在时间表上只会在到点时白跑一趟、还顺手把任务停掉。
#[test]
fn unbinding_keeps_the_task_switch_but_drops_it_from_the_schedule() {
    let dir = tmp();
    let state = AppState::new(
        dir.clone(),
        config::AppConfig {
            site_connections: vec![bound("c1", "42", Vec::new())],
            tasks: vec![checkin_task("t1", "c1", true)],
            ..Default::default()
        },
    );
    {
        let cfg = state.config.lock().unwrap().clone();
        assert_eq!(
            crate::app_state::tracks_of(&cfg).len(),
            1,
            "有授权时任务在调度里"
        );
    }
    let tpl = template::find("agentrouter.daily-login").unwrap();

    detach_connection(&state, "c1").unwrap();

    let cfg = state.config.lock().unwrap().clone();
    assert!(cfg.site_connections.is_empty());
    assert!(cfg.tasks[0].enabled, "开关是用户的意图，解绑不该动它");
    assert!(
        crate::app_state::tracks_of(&cfg).is_empty(),
        "没有授权的签到任务不进调度"
    );
    assert!(
        config::load(&dir).tasks[0].enabled,
        "落盘的配置里开关也没动"
    );

    // 重新绑定后不用再去动开关，任务自己回到调度里
    save_connection(
        &state,
        &job(tpl, None, Some("t1"), false),
        &success("42"),
        "c9",
    )
    .unwrap();
    let cfg = state.config.lock().unwrap().clone();
    assert_eq!(
        crate::app_state::tracks_of(&cfg).len(),
        1,
        "绑定后任务回到调度"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
