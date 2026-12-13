use super::*;

#[test]
fn installation_failure_is_retryable_error_not_installing() {
    let state = failed_state("安装器被拒绝", "install", None);
    assert_eq!(state.phase, "error");
    assert_eq!(state.error_kind.as_deref(), Some("install"));
    assert_eq!(state.error.as_deref(), Some("安装器被拒绝"));
}

#[test]
fn update_commands_are_registered() {
    let lib = include_str!("../lib.rs");
    let registered = lib
        .split(".invoke_handler(tauri::generate_handler![")
        .nth(1)
        .expect("必须注册 Tauri 命令")
        .split("])")
        .next()
        .unwrap();
    for name in [
        "check_update",
        "download_update",
        "install_update",
        "cancel_download",
        "get_update_state",
        // 前端靠它「点之前」就知道有没有任务在跑；漏注册会静默退化成永远读不到状态
        "update_activity",
        "update_policy_verdict",
        "quit_app",
    ] {
        assert!(
            registered
                .lines()
                .any(|line| line.trim() == format!("update::{name},")),
            "更新命令漏注册: {name}"
        );
    }
}

#[test]
fn default_state_is_idle() {
    let s = UpdateState::default();
    assert_eq!(s.phase, "idle");
    assert!(s.info.is_none());
    assert_eq!(s.downloaded, 0);
    assert!(!s.cached);
}

#[test]
fn serializes_with_camel_case_for_frontend() {
    // 字段名必须与前端 TS 接口一致，否则前端读不到（会静默变成 undefined）
    let s = UpdateState {
        phase: "staged".into(),
        info: None,
        downloaded: 100,
        total: 200,
        cached: true,
        error: None,
        error_kind: Some("x".into()),
    };
    let json = serde_json::to_value(&s).unwrap();
    assert!(json.get("errorKind").is_some(), "应为 camelCase");
    assert!(json.get("error_kind").is_none(), "不应出现 snake_case");
    assert_eq!(json.get("cached").and_then(|v| v.as_bool()), Some(true));
}

/// 单飞闸必须在任何退出路径上释放。这是本次修的核心问题：
/// 原实现手动 `store(false)`，中途 panic 就永久锁死，重启软件才能恢复。
#[test]
fn single_flight_is_released_on_panic() {
    static FLAG: AtomicBool = AtomicBool::new(false);
    let result = std::panic::catch_unwind(|| {
        let _flight = SingleFlight::acquire(&FLAG).expect("首次应拿到闸");
        panic!("模拟检查更新时 panic");
    });
    assert!(result.is_err(), "闭包应当 panic");
    assert!(
        !FLAG.load(Ordering::SeqCst),
        "panic 之后闸必须已释放，否则检查更新永久失效"
    );
    // 释放后可再次获取
    assert!(SingleFlight::acquire(&FLAG).is_some(), "闸应可再次获取");
}

#[test]
fn single_flight_blocks_the_second_acquire() {
    static FLAG: AtomicBool = AtomicBool::new(false);
    let first = SingleFlight::acquire(&FLAG);
    assert!(first.is_some());
    assert!(SingleFlight::acquire(&FLAG).is_none(), "并发第二次必须被拦");
    drop(first);
    assert!(SingleFlight::acquire(&FLAG).is_some(), "释放后可再拿");
}
