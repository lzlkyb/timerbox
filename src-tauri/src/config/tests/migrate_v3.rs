use super::*;

fn write_v2(dir: &std::path::Path, json: &str) {
    let enc = crate::store::encrypt(json.as_bytes()).unwrap();
    std::fs::write(data_file(dir), enc).unwrap();
}

fn fresh_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("timerbox_v3_{tag}_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn v2_with() -> &'static str {
    r#"{
            "schema": 2,
            "accounts": [
                {"user": "13800138000", "password": "p1", "enabled": true},
                {"user": "stop@example.com", "password": "p2", "enabled": false},
                {"user": "alice@example.com", "password": "p3", "enabled": true}
            ],
            "tasks": [{
                "id": "zepp-step",
                "name": "早晚刷步",
                "enabled": true,
                "cloud": false,
                "schedule": {"times": ["08:30", "22:00"], "weekdays": [1, 2], "jitter_mins": 5},
                "kind": "zepp-step",
                "min_step": 19000,
                "max_step": 24000,
                "verify": false
            }],
            "sleep_gap_secs": 15,
            "autostart": true
        }"#
}

/// v2 里两个启用账号：旧刷步任务拆成两条单账号任务，原 ID 留给第一个账号。
#[test]
pub(super) fn v2_with_two_enabled_accounts_splits_into_one_task_per_account() {
    let json = v2_with();
    let enc = crate::store::encrypt(json.as_bytes()).unwrap();
    let (cfg, migrated) = decode_migrated(enc.as_bytes()).unwrap();
    assert!(migrated);
    assert_eq!(cfg.schema, SCHEMA_VERSION);

    let ids: Vec<&str> = cfg.accounts.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids.len(), 3, "停用的账号也要拿到稳定 ID");
    assert!(ids.iter().all(|id| !id.is_empty()));
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), 3, "账号 ID 不能重复");

    let enabled: Vec<&Account> = cfg.accounts.iter().filter(|a| a.enabled).collect();
    assert_eq!(enabled.len(), 2);
    assert_eq!(cfg.tasks.len(), 2, "拆成两条任务");

    let original = cfg.tasks.iter().find(|t| t.id == "zepp-step").unwrap();
    let extra = cfg.tasks.iter().find(|t| t.id != "zepp-step").unwrap();
    assert!(extra.id.starts_with("zepp-step-"), "{}", extra.id);
    assert_eq!(
        original.name,
        format!("早晚刷步 · {}", mask_user("13800138000"))
    );
    assert_eq!(
        extra.name,
        format!("早晚刷步 · {}", mask_user("alice@example.com"))
    );
    for (task, account) in [(original, enabled[0]), (extra, enabled[1])] {
        assert_eq!(
            task.spec,
            TaskSpec::ZeppStep {
                account_id: account.id.clone(),
                step: StepSettings {
                    min_step: 19_000,
                    max_step: 24_000,
                    verify: false,
                    auto_bind: true,
                    ..Default::default()
                },
            }
        );
        assert_eq!(task.schedule.times, ["08:30", "22:00"]);
        assert_eq!(task.schedule.weekdays, [1, 2]);
        assert_eq!(task.schedule.jitter_mins, 5);
        assert!(task.enabled);
        assert!(!task.cloud);
    }
}

/// 只有一个启用账号：原地绑定，名字不变、不拆分。
#[test]
pub(super) fn v2_with_one_enabled_account_binds_without_renaming() {
    let json = r#"{
        "schema": 2,
        "accounts": [
            {"user": "13800138000", "password": "p1", "enabled": true},
            {"user": "stop@example.com", "password": "p2", "enabled": false}
        ],
        "tasks": [{
            "id": "zepp-step", "name": "早晚刷步", "enabled": true, "cloud": false,
            "schedule": {"times": ["08:30"], "weekdays": [1], "jitter_mins": 0},
            "kind": "zepp-step", "min_step": 19000, "max_step": 24000, "verify": true
        }]
    }"#;
    let enc = crate::store::encrypt(json.as_bytes()).unwrap();
    let (cfg, migrated) = decode_migrated(enc.as_bytes()).unwrap();
    assert!(migrated);
    assert_eq!(cfg.tasks.len(), 1);
    assert_eq!(cfg.tasks[0].name, "早晚刷步");
    let enabled_id = cfg.accounts.iter().find(|a| a.enabled).unwrap().id.clone();
    assert!(matches!(
        &cfg.tasks[0].spec,
        TaskSpec::ZeppStep { account_id, .. } if account_id == &enabled_id
    ));
}

/// 没有启用账号（或者没有账号）：任务保持未绑定，等用户添加账号后再绑定。
#[test]
pub(super) fn v2_without_enabled_accounts_leaves_the_task_unbound() {
    let json = r#"{
        "schema": 2,
        "accounts": [{"user": "stop@example.com", "password": "p2", "enabled": false}],
        "tasks": [{
            "id": "zepp-step", "name": "刷步", "enabled": true, "cloud": false,
            "schedule": {"times": ["08:30"], "weekdays": [1], "jitter_mins": 0},
            "kind": "zepp-step", "min_step": 1, "max_step": 2, "verify": true
        }]
    }"#;
    let enc = crate::store::encrypt(json.as_bytes()).unwrap();
    let (cfg, migrated) = decode_migrated(enc.as_bytes()).unwrap();
    assert!(migrated);
    assert_eq!(cfg.tasks.len(), 1);
    assert_eq!(cfg.tasks[0].name, "刷步");
    assert!(matches!(
        &cfg.tasks[0].spec,
        TaskSpec::ZeppStep { account_id, .. } if account_id.is_empty()
    ));
    assert!(!cfg.accounts[0].id.is_empty(), "停用账号也有稳定 ID");
}

/// 迁移结果必须立即落盘且只执行一次：第二次读回来 ID 与任务数都不变；
/// 已经是 v3 的配置即使任务没绑定账号也不会再被自动绑定或拆分。
#[test]
pub(super) fn migration_is_persisted_once_and_does_not_rerun_on_v3() {
    let dir = fresh_dir("persist");
    write_v2(&dir, v2_with());
    let (first, notes) = load_reported(&dir);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(first.schema, 3);
    assert_eq!(first.tasks.len(), 2);

    let plain =
        crate::store::decrypt(std::fs::read_to_string(data_file(&dir)).unwrap().trim()).unwrap();
    let on_disk: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    assert_eq!(on_disk["schema"], 3, "迁移结果已写回磁盘");
    assert!(
        on_disk["accounts"][0]["id"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    );

    let (second, _) = load_reported(&dir);
    let first_ids: Vec<&str> = first.tasks.iter().map(|t| t.id.as_str()).collect();
    let second_ids: Vec<&str> = second.tasks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(first_ids, second_ids, "再次读取不能换 ID 或再拆一次");
    assert_eq!(
        first
            .accounts
            .iter()
            .map(|a| a.id.clone())
            .collect::<Vec<_>>(),
        second
            .accounts
            .iter()
            .map(|a| a.id.clone())
            .collect::<Vec<_>>()
    );

    // 已经是 v3、任务故意未绑定：不得再自动绑定或拆分
    let mut manual = second.clone();
    if let TaskSpec::ZeppStep { account_id, .. } = &mut manual.tasks[0].spec {
        *account_id = String::new();
    }
    save(&dir, &manual).unwrap();
    let (reloaded, notes) = load_reported(&dir);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(reloaded.tasks, manual.tasks);
    assert!(matches!(
        &reloaded.tasks[0].spec,
        TaskSpec::ZeppStep { account_id, .. } if account_id.is_empty()
    ));

    std::fs::remove_dir_all(dir).ok();
}

/// 迁移结果写盘失败（这里是只读模式）：不采用迁移结果，退回未迁移的 v2 配置，
/// 避免运行时用的 ID 与磁盘上的不一致。
#[test]
pub(super) fn failed_migration_write_falls_back_to_the_unmigrated_v2_config() {
    let dir = fresh_dir("readonly");
    write_v2(&dir, v2_with());
    let path = data_file(&dir);
    crate::config::WRITE_BLOCKED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(path.clone());

    let (cfg, _) = load_reported(&dir);
    assert_eq!(cfg.schema, 2, "写盘失败时不采用迁移结果");
    assert_eq!(cfg.tasks.len(), 1, "没有拆分");
    assert!(matches!(
        &cfg.tasks[0].spec,
        TaskSpec::ZeppStep { account_id, .. } if account_id.is_empty()
    ));
    assert!(cfg.accounts.iter().all(|a| a.id.is_empty()));

    // 磁盘上仍是未迁移的 v2
    let plain = crate::store::decrypt(std::fs::read_to_string(&path).unwrap().trim()).unwrap();
    let on_disk: serde_json::Value = serde_json::from_slice(&plain).unwrap();
    assert_eq!(on_disk["schema"], 2);

    crate::config::WRITE_BLOCKED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&path);
    std::fs::remove_dir_all(dir).ok();
}

/// 旧配置允许同一账号下开着多条云端刷步任务（共用一份 default 凭据）。
/// 迁移后同一账号只能留一条云端任务（凭据按账号存，含该任务的步数区间），
/// 其余退回本机，否则迁移出的配置过不了保存校验。
#[test]
pub(super) fn v2_duplicate_cloud_step_tasks_leave_one_on_the_cloud_per_account() {
    let json = r#"{
        "schema": 2,
        "accounts": [{"user": "13800138000", "password": "p1", "enabled": true}],
        "tasks": [
            {"id": "zepp-a", "name": "刷步 A", "enabled": true, "cloud": true,
             "schedule": {"times": ["08:30"], "weekdays": [1], "jitter_mins": 0},
             "kind": "zepp-step", "min_step": 10000, "max_step": 12000, "verify": true},
            {"id": "zepp-b", "name": "刷步 B", "enabled": true, "cloud": true,
             "schedule": {"times": ["20:30"], "weekdays": [1], "jitter_mins": 0},
             "kind": "zepp-step", "min_step": 20000, "max_step": 22000, "verify": true},
            {"id": "zepp-c", "name": "刷步 C", "enabled": true, "cloud": false,
             "schedule": {"times": ["09:30"], "weekdays": [1], "jitter_mins": 0},
             "kind": "zepp-step", "min_step": 18000, "max_step": 25000, "verify": true}
        ]
    }"#;
    let enc = crate::store::encrypt(json.as_bytes()).unwrap();
    let (mut cfg, migrated) = decode_migrated(enc.as_bytes()).unwrap();
    assert!(migrated);
    assert_eq!(cfg.accounts.len(), 1);
    let account_id = cfg.accounts[0].id.clone();
    let by_id = |cfg: &AppConfig, id: &str| cfg.tasks.iter().find(|t| t.id == id).cloned();
    assert!(by_id(&cfg, "zepp-a").unwrap().cloud, "第一条云端任务保留");
    assert!(
        !by_id(&cfg, "zepp-b").unwrap().cloud,
        "同账号的重复云端任务退回本机"
    );
    assert!(!by_id(&cfg, "zepp-c").unwrap().cloud);
    for id in ["zepp-a", "zepp-b", "zepp-c"] {
        let task = by_id(&cfg, id).unwrap();
        assert!(matches!(
            &task.spec,
            TaskSpec::ZeppStep { account_id: bound, .. } if bound == &account_id
        ));
    }
    sanitize(&mut cfg).expect("迁移后的配置必须能通过保存校验");
}

/// 云端刷步任务却没有任何启用账号可绑：不能留成「云端执行但未绑定」的非法状态。
#[test]
pub(super) fn v2_cloud_step_task_without_an_enabled_account_returns_to_local() {
    let json = r#"{
        "schema": 2,
        "accounts": [{"user": "stop@example.com", "password": "p1", "enabled": false}],
        "tasks": [{
            "id": "zepp-step", "name": "刷步", "enabled": true, "cloud": true,
            "schedule": {"times": ["08:30"], "weekdays": [1], "jitter_mins": 0},
            "kind": "zepp-step", "min_step": 18000, "max_step": 25000, "verify": true
        }]
    }"#;
    let enc = crate::store::encrypt(json.as_bytes()).unwrap();
    let (mut cfg, _) = decode_migrated(enc.as_bytes()).unwrap();
    assert!(!cfg.tasks[0].cloud, "没有可绑定账号时退回本机");
    assert!(matches!(
        &cfg.tasks[0].spec,
        TaskSpec::ZeppStep { account_id, .. } if account_id.is_empty()
    ));
    sanitize(&mut cfg).expect("退回本机的未绑定任务仍能保存");
}

/// 多个账号时给任务名追加「· 脱敏账号」，不能因此超过 100 字上限。
#[test]
pub(super) fn split_task_names_stay_within_the_name_limit() {
    let base = "长".repeat(100);
    let shown = zepp_split_name(&base, "13800138000");
    assert!(shown.chars().count() <= 100, "{}", shown.chars().count());
    assert!(shown.ends_with(&format!(" · {}", mask_user("13800138000"))));
}
