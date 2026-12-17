use super::*;

/// 站点签到任务与刷步任务并存时，落盘再读回必须一字不差：
/// `kind` 判别字段、授权引用都不能丢，否则重启后任务变成别的东西或找不授权。
#[test]
pub(super) fn site_checkin_and_zepp_tasks_roundtrip_together() {
    let mut c = AppConfig::default();
    c.tasks
        .push(checkin_task("agentrouter.daily-login", "conn-1"));
    c.site_connections = vec![SiteConnection {
        id: "conn-1".into(),
        template: "agentrouter.daily-login".into(),
        origin: String::new(),
        login_method: "github".into(),
        account_id: "42".into(),
        account_label: "ghi***jklm".into(),
        auth_state: AUTH_OK.into(),
        user_agent: "Mozilla/5.0 Edg/158".into(),
        ua_ch: None,
        bound_at: 1,
        paused_tasks: Vec::new(),
        verification: Default::default(),
    }];
    let json = serde_json::to_string(&c).unwrap();
    assert!(json.contains("\"kind\":\"zepp-step\""));
    assert!(json.contains("\"kind\":\"site-checkin\""));
    let back: AppConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(
        serde_json::to_value(&back).unwrap(),
        serde_json::to_value(&c).unwrap(),
        "读回的配置应与写出的逐字段一致"
    );
    assert_eq!(
        back.tasks[1].spec.checkin_ref(),
        Some(("agentrouter.daily-login", "conn-1"))
    );
    assert_eq!(back.tasks[1].spec.kind_id(), SITE_CHECKIN_ID);
    assert_eq!(back.tasks[1].spec.label(), "签到");
    assert!(back.tasks[1].spec.step_range().is_none());
    // 任务只持有引用：配置里不出现任何会话或令牌字段
    assert!(!json.contains("cookie") && !json.contains("token"));
}

/// 只有站点账号、没有 Zepp 账号：签到任务照样合法且不依赖刷步账号。
#[test]
pub(super) fn checkin_task_does_not_require_zepp_account() {
    assert!(!checkin_task("t", "c").spec.needs_zepp_account());
    assert!(TaskConfig::default_zepp_step().spec.needs_zepp_account());
}

/// 「由云端执行」这一位要能原样落盘再读回；加这个字段之前的配置读进来是关着的。
#[test]
pub(super) fn cloud_flag_roundtrips_and_old_configs_default_to_off() {
    let json = serde_json::to_string(&zepp_task(true)).unwrap();
    assert!(json.contains("\"cloud\":true"));
    let back: TaskConfig = serde_json::from_str(&json).unwrap();
    assert!(back.cloud);
    assert!(
        !load_from_json(
            r#"{"schema":2,"accounts":[],"tasks":[{"id":"zepp-step","name":"刷步","enabled":true,
             "schedule":{"times":["08:30"],"weekdays":[0],"jitter_mins":5},
             "kind":"zepp-step","min_step":1,"max_step":2,"verify":true}]}"#,
        )
        .tasks[0]
            .cloud
    );

    // 走一遍真实的加密落盘
    let dir = std::env::temp_dir().join(format!("timerbox_cfgcloud_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut cfg = AppConfig::default();
    cfg.tasks[0].cloud = true;
    save(&dir, &cfg).unwrap();
    assert!(load(&dir).tasks[0].cloud, "重启后仍由云端执行");
    let _ = std::fs::remove_dir_all(&dir);
}

/// AgentRouter 这类站点靠「退出后重新登录」签到，要走浏览器里的授权流程，
/// 云端没有浏览器，做不了。
#[test]
pub(super) fn relogin_sites_cannot_run_in_the_cloud() {
    use crate::checkin::template::find;
    let agentrouter = find("agentrouter.daily-login").unwrap();
    assert!(!template_cloud_capable(agentrouter));

    let mut cfg = AppConfig::default();
    cfg.tasks
        .push(checkin_task("agentrouter.daily-login", "c1"));
    cfg.tasks[1].cloud = true;
    let reason = cfg.cloud_blocker(&cfg.tasks[1]).unwrap();
    assert!(reason.contains("必须在浏览器里完成"), "{reason}");
    assert!(reason.contains("暂不支持由云端执行"), "{reason}");
    assert!(check_cloud(&cfg).is_err(), "这样的配置不能落盘");
}

/// 有独立签到接口、能回查状态的站点（New API 一族）可以由云端执行。
#[test]
pub(super) fn api_checkin_sites_can_run_in_the_cloud() {
    let (cfg, task) = site_cfg();
    assert!(template_cloud_capable(&click_site()));
    assert_eq!(cfg.cloud_blocker(&task), None);
    // 模板解析不出来（站点被移走）时说清楚原因，而不是放行
    let gone = AppConfig::default();
    assert!(gone.cloud_blocker(&task).unwrap().contains("找不到"));
}

/// 内置站点里只有「独立签到接口」的能上云。AnyRouter 以前按登录触发处理，
/// 2026-12-14 实测它有独立签到活动（`/api/status` 的 `checkin_enabled=true`，
/// 且阿里云盾能由云端纯计算绕开），模板已改成 click —— 这条断言防止被悄悄改回去。
#[test]
pub(super) fn builtin_sites_are_cloud_capable_only_when_they_have_a_checkin_api() {
    let anyrouter =
        crate::checkin::registry::find("anyrouter.daily-checkin").expect("内置 AnyRouter 模板");
    assert!(
        template_cloud_capable(anyrouter),
        "AnyRouter 有独立签到接口，应该能上云"
    );
    assert!(
        anyrouter
            .action
            .status_query()
            .is_some_and(|s| s.api == "/api/user/checkin"),
        "云端靠这个接口确认当日结果"
    );

    let agentrouter =
        crate::checkin::registry::find("agentrouter.daily-login").expect("内置 AgentRouter 模板");
    assert!(
        !template_cloud_capable(agentrouter),
        "登录触发型模板没有可回查的签到接口，不能上云"
    );
}

/// 状态接口为空：云端无从确认这一天的结果，同样不能上云。
#[test]
pub(super) fn a_click_site_without_a_status_api_is_not_cloud_capable() {
    for api in ["", "  "] {
        assert!(
            !template_cloud_capable(&click_site_with(api)),
            "状态接口「{api}」不能上云"
        );
    }
}

/// 云端刷步任务必须绑定一个存在、启用且有密码的账号；同一账号只能有一条云端刷步任务。
#[test]
pub(super) fn zepp_needs_a_bound_enabled_account_and_one_cloud_task_per_account() {
    let mut cfg = AppConfig::default();
    let why = cfg.cloud_blocker(&cfg.tasks[0]).unwrap();
    assert!(why.contains("还没有绑定账号"), "{why}");

    cfg.accounts = vec![account("a@b.c", true), account("+8613800138000", true)];
    cfg.tasks[0].spec = TaskSpec::ZeppStep {
        account_id: cfg.accounts[0].id.clone(),
        min_step: 18_000,
        max_step: 25_000,
        verify: true,
        auto_bind: true,
    };
    assert_eq!(cfg.cloud_blocker(&cfg.tasks[0]), None);
    // 同一账号再来一条云端刷步任务：拒绝
    cfg.tasks[0].cloud = true;
    let mut second = cfg.tasks[0].clone();
    second.id = "zepp-step-2".into();
    second.cloud = false;
    cfg.tasks.push(second);
    let why = cfg.cloud_blocker(&cfg.tasks[1]).unwrap();
    assert!(why.contains("已经有一条"), "{why}");
    // 停用绑定的账号：不能上云
    cfg.tasks.pop();
    cfg.accounts[0].enabled = false;
    let why = cfg.cloud_blocker(&cfg.tasks[0]).unwrap();
    assert!(why.contains("已停用"), "{why}");
    // 缺少密码：不能上云
    cfg.accounts[0].enabled = true;
    cfg.accounts[0].password.clear();
    let why = cfg.cloud_blocker(&cfg.tasks[0]).unwrap();
    assert!(why.contains("缺少密码"), "{why}");
}

/// 已经上云的任务，在其它修改破坏了它的前提时不能跟着落盘：拒绝这次保存，
/// 并告诉用户先去关掉云端执行。关掉之后同一份配置就能存了。
#[test]
pub(super) fn saving_refuses_to_keep_a_task_in_the_cloud_once_its_precondition_breaks() {
    let mut cfg = AppConfig {
        accounts: vec![account("a@b.c", true)],
        ..AppConfig::default()
    };
    cfg.tasks[0].spec = TaskSpec::ZeppStep {
        account_id: cfg.accounts[0].id.clone(),
        min_step: 18_000,
        max_step: 25_000,
        verify: true,
        auto_bind: true,
    };
    cfg.tasks[0].cloud = true;
    sanitize(&mut cfg).expect("绑定的账号启用且有密码 + 云端刷步：合法");

    // 再加一个账号不影响已绑定的云端任务
    cfg.accounts.push(account("+8613800138000", true));
    sanitize(&mut cfg).expect("多加一个账号不破坏已绑定任务的前提");

    // 停用绑定的账号：前提没了
    cfg.accounts[0].enabled = false;
    let err = sanitize(&mut cfg).expect_err("绑定账号停用后，云端刷步的前提没了");
    assert!(err.contains("已停用"), "{err}");
    assert!(err.contains("请先关闭"), "{err}");

    cfg.tasks[0].cloud = false;
    sanitize(&mut cfg).expect("关掉云端执行之后，停用的账号照常");
}

#[test]
pub(super) fn a_cloud_site_task_needs_its_template() {
    let (mut cfg, mut task) = site_cfg();
    task.cloud = true;
    cfg.tasks = vec![task.clone()];
    sanitize(&mut cfg).expect("模板在：合法");

    cfg.site_templates.clear();
    let err = sanitize(&mut cfg).expect_err("模板没了就不能再由云端执行");
    assert!(err.contains("找不到"), "{err}");
}
