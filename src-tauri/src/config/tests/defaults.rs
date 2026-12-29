use super::*;

#[test]
fn task_notifications_default_on_and_preserve_opt_out() {
    let mut cfg: AppConfig = serde_json::from_str("{}").unwrap();
    assert!(cfg.task_notifications);
    cfg.task_notifications = false;
    let saved = serde_json::to_string(&cfg).unwrap();
    let restored: AppConfig = serde_json::from_str(&saved).unwrap();
    assert!(!restored.task_notifications);
}

#[test]
pub(super) fn defaults_are_reasonable() {
    assert!(AppConfig::default().tasks.is_empty());
    let c = AppConfig::with_step_fixture();
    assert_eq!(c.tasks.len(), 1);
    let step = c.tasks[0].spec.step_settings().unwrap();
    assert_eq!((step.min_step, step.max_step), (18000, 25000));
    assert!(step.verify);
    assert!(step.auto_bind, "默认开启自动绑设备");
    assert_eq!(step.step_mode, crate::zepp::StepMode::Range);
    assert_eq!(step.ramp_floor_pct, 60);
    assert_eq!(step.ramp_end, "22:00");
    assert!(step.keep_higher);
    assert!(!step.needs_schema4(), "默认设置不该要求云端 schema 4");
    assert!(c.autostart);
    assert_eq!(c.tasks[0].schedule.times.len(), 3);
}

#[test]
pub(super) fn mask_user_handles_non_ascii_without_panic() {
    // 历史上按字节切片，中文账号会落在字符中间直接 panic
    assert_eq!(mask_user("张三丰"), "***");
    assert_eq!(mask_user("user1234@example.com"), "use***.com");
}

/// 短昵称不能等于原样显示。以前固定露「前 3 后 4」，六七个字符的昵称
/// 整个都露在外面 —— 而站点账号恰恰多半是这种短昵称。
#[test]
pub(super) fn mask_user_never_reveals_a_short_name() {
    for name in ["alice", "bobcat", "alicexy", "测试账号甲乙"] {
        let masked = mask_user(name);
        assert!(!masked.contains(name), "{name} 不能原样出现");
        // 两端合计至少藏起一半
        let shown = masked.chars().filter(|c| *c != '*').count();
        assert!(
            shown * 2 <= name.chars().count(),
            "{name} → {masked}：露出的太多"
        );
    }
    assert_eq!(mask_user("alice"), "a***e");
    assert_eq!(mask_user("alicexy"), "a***y");
    // 手机号、邮箱这类长账号仍然认得出来
    assert_eq!(mask_user("13800138000"), "138***8000");
    assert_eq!(mask_user("user1234@example.com"), "use***.com");
    assert_eq!(mask_user("someone"), "s***e");
}

#[test]
pub(super) fn task_spec_roundtrips_through_flatten() {
    // TaskSpec 用 #[serde(flatten)] 平铺成 kind + 参数，
    // 这个组合在 serde 里容易踩坑，必须有往返测试兜住
    let t = TaskConfig::default_zepp_step();
    let json = serde_json::to_string(&t).unwrap();
    assert!(json.contains("\"kind\":\"zepp-step\""));
    let back: TaskConfig = serde_json::from_str(&json).unwrap();
    assert_eq!(back, t);
}

#[test]
pub(super) fn legacy_config_without_window_field_still_loads() {
    // 加 window 字段时刻意没有升 SCHEMA_VERSION：升版本会让 migrate_legacy
    // 对已经迁移过的配置再跑一遍 legacy 合成，凭空复活一条用户删掉的任务。
    // 这条测试锁住「只加字段不升版本」这个决定。
    let json = r#"{"schema":2,"accounts":[],"tasks":[],"sleep_gap_secs":15,"autostart":true}"#;
    let c = load_from_json(json);
    assert_eq!(c.schema, SCHEMA_VERSION, "加字段不应改变 schema 版本");
    let conf: serde_json::Value =
        serde_json::from_str(include_str!("../../../tauri.conf.json")).unwrap();
    let main = &conf["app"]["windows"][0];
    assert_eq!(main["width"], c.window.width);
    assert_eq!(main["height"], c.window.height);
    assert_eq!(c.window.x, None, "没有记忆位置时应按工作区居中");
    assert!(!c.window.maximized);
}
