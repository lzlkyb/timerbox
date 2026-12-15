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
        "restart_update",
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
        error_kind: Some("x".into()),
        ..Default::default()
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

#[test]
fn retry_step_is_independent_of_error_category() {
    let install = serde_json::to_value(failed_state("安装失败", "install", None)).unwrap();
    assert_eq!(install["errorSource"], "install");
    let damaged = serde_json::to_value(failed_state("验签失败", "signature", None)).unwrap();
    assert_eq!(damaged["errorSource"], "download");
}

fn candidate(version: &str, signature: &str) -> UpdateInfo {
    UpdateInfo {
        package_id: package_id(version, signature),
        version: version.into(),
        current_version: "0.2.4".into(),
        body: None,
        date: None,
    }
}

#[test]
fn a_refresh_cannot_replace_ready_or_hide_restart_failure() {
    let ready = UpdateState {
        phase: "ready".into(),
        error: Some("重启超时".into()),
        ..Default::default()
    };
    for phase in [
        "checking",
        "downloading",
        "verifying",
        "staged",
        "idle",
        "error",
    ] {
        assert!(!ready.accepts(&UpdateState {
            phase: phase.into(),
            ..Default::default()
        }));
    }
    assert!(ready.accepts(&ready));
}

#[test]
fn package_id_is_stable_and_the_download_requires_the_displayed_package() {
    let old = candidate("0.2.5", "old");
    let request = Request {
        version: Some("0.2.5"),
        expected: Some(&old),
    };
    assert!(request.matches(&candidate("0.2.5", "old")));
    assert!(!request.matches(&candidate("0.2.5", "new")));
    assert!(!request.matches(&candidate("0.2.6", "old")));
    assert!(
        !Request {
            version: Some("0.2.4"),
            expected: None
        }
        .matches(&old)
    );
    let state = verifying(old.clone(), 4123);
    assert_eq!(state.phase, "verifying");
    assert_eq!((state.downloaded, state.total), (4123, 4123));
    assert_eq!(
        serde_json::to_value(state).unwrap()["info"]["packageId"],
        old.package_id
    );
}

#[test]
fn withdrawal_and_replacement_override_both_caches() {
    let old = Some("old");
    assert_eq!(target_of(Ok(None), old, old), Ok(None));
    assert_eq!(target_of(Ok(Some("new")), old, old), Ok(Some("new")));
    assert_eq!(target_of(Err("network"), old, None), Ok(old));
    assert_eq!(target_of(Err("timeout"), None, old), Ok(old));
    assert_eq!(
        target_of(Err("network"), None::<&str>, None),
        Err("network")
    );
    assert_eq!(target_of(Err("signature"), old, old), Err("signature"));
    assert_eq!(target_of(Err("manifest"), old, old), Err("manifest"));
}

#[test]
fn policy_invalidation_stops_only_ineligible_packages_in_each_phase() {
    let dir = std::env::temp_dir().join(format!("timerbox-policy-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = cache::package_path(&dir);
    let partial = cache::partial_path(&dir);
    let allowed = |v: &str| policy::requirement_reachable("0.2.6", Some(v));
    for phase in ["downloading", "verifying", "staged", "ready", "installing"] {
        let cancel = AtomicBool::new(false);
        let mut session = Session {
            latest: Some(candidate("0.2.5", "sig")),
            ..Default::default()
        };
        cache::persist_package(&path, "0.2.5", "sig", b"payload").unwrap();
        std::fs::write(
            dir.join("update-package.manifest.json"),
            r#"{"version":"0.2.5"}"#,
        )
        .unwrap();
        let result = invalidate(&mut session, &dir, phase, allowed, &cancel);
        assert!(!path.exists());
        assert!(!session.active(), "失效后不得接收迟到的进度与完成事件");
        assert_eq!(
            cancel.load(Ordering::SeqCst),
            matches!(phase, "downloading" | "verifying")
        );
        if matches!(phase, "installing" | "ready") {
            assert!(result.is_none());
        } else {
            assert_eq!(result.unwrap().error_source.as_deref(), Some("check"));
        }
    }
    // 旧包在磁盘中，新包正在续传。淘汰旧包不允许破坏新包的进度。
    let cancel = AtomicBool::new(false);
    let mut session = Session {
        latest: Some(candidate("0.2.6", "sig")),
        ..Default::default()
    };
    std::fs::write(&partial, b"new bytes").unwrap();
    cache::persist_package(&path, "0.2.5", "sig", b"payload").unwrap();
    std::fs::write(
        dir.join("update-package.manifest.json"),
        r#"{"version":"0.2.5"}"#,
    )
    .unwrap();
    assert!(invalidate(&mut session, &dir, "downloading", allowed, &cancel).is_none());
    assert!(!cancel.load(Ordering::SeqCst));
    assert!(!path.exists());
    assert!(partial.exists());
    assert_eq!(session.latest.unwrap().version, "0.2.6");
    std::fs::remove_dir_all(dir).unwrap();
}
