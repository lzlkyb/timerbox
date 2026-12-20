use super::*;

fn write_raw(dir: &std::path::Path, json: &str) {
    let enc = crate::store::encrypt(json.as_bytes()).unwrap();
    std::fs::write(data_file(dir), enc).unwrap();
}

fn fresh_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("timerbox_retired_{tag}_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 旧配置：含简直了后台签到、简直了人工核对授权与任务、SeekAI 模板任务与提醒、
/// 以及一条应该保留的正常任务和一条刷步任务。清理后只剩后两类，且不会因为
/// `site: "jianzhile"` 这个已删枚举变体导致整份配置反序列化失败。
#[test]
pub(super) fn retired_sites_are_removed_and_other_tasks_survive() {
    let json = r#"{
        "schema": 3,
        "tasks": [
            {"id": "jz-daily", "name": "简直了签到", "kind": "daily-checkin", "site": "jianzhile", "schedule": {"times": ["09:00"]}},
            {"id": "jz-remind", "name": "简直了提醒", "kind": "manual-checkin", "site": "jianzhile", "schedule": {"times": ["09:00"]}},
            {"id": "seek-remind", "name": "SeekAI 提醒", "kind": "manual-checkin", "site": "seekai", "schedule": {"times": ["09:00"]}},
            {"id": "jz-site", "name": "简直了核对", "kind": "site-checkin", "template": "jianzhile.assisted", "connection": "c-jz", "schedule": {"times": ["09:00"]}},
            {"id": "seek-site", "name": "SeekAI 试用", "kind": "site-checkin", "template": "seekai.daily-checkin", "connection": "", "schedule": {"times": ["09:00"]}},
            {"id": "wb-daily", "name": "WorkBuddy 签到", "kind": "daily-checkin", "site": "workbuddy", "schedule": {"times": ["09:00"]}},
            {"id": "ar-site", "name": "AgentRouter 签到", "kind": "site-checkin", "template": "agentrouter.daily-login", "connection": "c-ar", "schedule": {"times": ["09:00"]}},
            {"id": "zepp-step", "name": "刷步", "kind": "zepp-step", "account_id": "", "schedule": {"times": ["08:00"]}}
        ],
        "site_connections": [
            {"id": "c-jz", "template": "jianzhile.assisted", "login_method": "password", "account_id": "1", "account_label": "j***", "bound_at": 1},
            {"id": "c-ar", "template": "agentrouter.daily-login", "login_method": "github", "account_id": "42", "account_label": "a***", "bound_at": 1}
        ],
        "handoffs": {
            "jz-site": {"id": "h1", "version": 1, "cloud": true, "pending": false, "last": {"date": "", "slot": ""}},
            "ar-site": {"id": "h2", "version": 1, "cloud": true, "pending": false, "last": {"date": "", "slot": ""}}
        },
        "daily_bindings": {"jz-daily": "b1", "wb-daily": "b2"}
    }"#;
    let cfg = load_from_json(json);
    let ids: Vec<&str> = cfg.tasks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["wb-daily", "ar-site", "zepp-step"]);
    let conns: Vec<&str> = cfg.site_connections.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(conns, vec!["c-ar"]);
    assert!(cfg.handoffs.contains_key("ar-site"));
    assert!(!cfg.handoffs.contains_key("jz-site"));
    assert_eq!(
        cfg.daily_bindings.get("wb-daily").map(String::as_str),
        Some("b2")
    );
    assert!(!cfg.daily_bindings.contains_key("jz-daily"));
}

/// 幂等：已经清理过的配置不会再被判成改动（避免每次启动都重写 config.dat）。
#[test]
pub(super) fn retired_migration_is_idempotent() {
    let json = r#"{
        "schema": 3,
        "tasks": [
            {"id": "wb-daily", "name": "WorkBuddy 签到", "kind": "daily-checkin", "site": "workbuddy", "schedule": {"times": ["09:00"]}}
        ]
    }"#;
    let mut val: serde_json::Value = serde_json::from_str(json).unwrap();
    assert!(!migrate_retired_sites(&mut val));
    let again = load_from_json(json);
    assert_eq!(again.tasks.len(), 1);
}

/// 真实加载路径：加密的旧配置读出来会清理并立即落盘，返回一条 Retired 提示，
/// 再次加载时不再重复提示、内容也不再变。
#[test]
pub(super) fn load_reported_cleans_retired_sites_and_persists_once() {
    let dir = fresh_dir("load");
    let json = r#"{
        "schema": 3,
        "tasks": [
            {"id": "jz-daily", "name": "简直了签到", "kind": "daily-checkin", "site": "jianzhile", "schedule": {"times": ["09:00"]}},
            {"id": "wb-daily", "name": "WorkBuddy 签到", "kind": "daily-checkin", "site": "workbuddy", "schedule": {"times": ["09:00"]}}
        ],
        "handoffs": {"jz-daily": {"id": "h1", "version": 1, "cloud": true, "pending": false, "last": {"date": "", "slot": ""}}}
    }"#;
    write_raw(&dir, json);

    let (cfg, notes) = load_reported(&dir);
    assert_eq!(cfg.tasks.len(), 1, "已下线任务被清掉");
    assert_eq!(cfg.tasks[0].id, "wb-daily");
    assert!(cfg.handoffs.is_empty());
    assert!(
        matches!(
            notes.as_slice(),
            [LoadNote::Retired {
                tasks: 1,
                connections: 0
            }]
        ),
        "{notes:?}"
    );
    assert!(
        notes[0].describe().contains("简直了 / SeekAI"),
        "{}",
        notes[0].describe()
    );
    // 清理不可恢复：清理前的原配置（密文）另存了一份备份，用户想找回时还能还原
    let backup = dir.join("config.pre-retired.bak");
    assert!(backup.exists(), "清理前应备份原配置");
    let backup_text = String::from_utf8(std::fs::read(&backup).unwrap()).unwrap();
    let plain = crate::store::decrypt(&backup_text).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&plain),
        json,
        "备份内容应是清理前的完整配置"
    );

    // 立刻落盘了：用普通 load 再读一次不再有清理提示
    let (cfg2, notes2) = load_reported(&dir);
    assert!(notes2.is_empty(), "{notes2:?}");
    assert_eq!(cfg2.tasks.len(), 1);
    std::fs::remove_dir_all(&dir).ok();
}

/// 清理时一并删掉本机的已下线站点数据：daily-credentials.dat 的条目与浏览器配置目录，
/// 但同一数据目录里其它任务的凭据和授权目录不受影响。
#[test]
pub(super) fn purge_removes_credentials_marker_and_browser_profile() {
    let dir = fresh_dir("purge");
    let marker = crate::commands::daily_marker(&dir, "jz-daily");
    std::fs::write(&marker, b"2026-12-19").unwrap();
    crate::daily_store::save(&dir, "jz-daily", "secret-1").unwrap();
    crate::daily_store::save(&dir, "wb-daily", "secret-2").unwrap();
    let profile = crate::checkin::browser::profile_dir(&dir, "c-jz");
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::write(profile.join("Cookies"), b"x").unwrap();

    purge_retired_sites(&dir, &["jz-daily".into()], &["c-jz".into()]);

    assert!(!marker.exists(), "当日标记文件应删除");
    assert!(
        crate::daily_store::load(&dir, "jz-daily").is_err(),
        "已下线任务凭据应删除"
    );
    assert_eq!(
        crate::daily_store::load(&dir, "wb-daily").unwrap(),
        "secret-2",
        "其它任务的凭据要保留"
    );
    assert!(!profile.exists(), "已下线授权的浏览器配置目录应删除");
    std::fs::remove_dir_all(&dir).ok();
}
