use super::*;
use crate::config::{Schedule, TaskConfig};

fn cfg() -> AppConfig {
    AppConfig {
        tasks: vec![
            TaskConfig {
                id: "zepp-step".into(),
                name: "刷步".into(),
                enabled: true,
                cloud: false,
                schedule: Schedule {
                    times: vec!["08:30".into()],
                    weekdays: vec![1],
                    jitter_mins: 0,
                },
                spec: TaskSpec::ZeppStep {
                    account_id: String::new(),
                    step: crate::config::StepSettings {
                        min_step: 100,
                        max_step: 200,
                        ..Default::default()
                    },
                },
            },
            TaskConfig {
                id: "site-checkin".into(),
                name: "站点签到".into(),
                enabled: true,
                cloud: false,
                schedule: Schedule {
                    times: vec!["09:00".into()],
                    weekdays: vec![1],
                    jitter_mins: 0,
                },
                spec: TaskSpec::SiteCheckin {
                    template: "agentrouter.daily-login".into(),
                    connection: "c1".into(),
                },
            },
        ],
        ..Default::default()
    }
}

/// 加了一个靠接口签到的站点（New API 一族）与它的签到任务。
fn cfg_with_api_site(mut c: AppConfig) -> AppConfig {
    c.site_templates = vec![crate::checkin::template::test_registry::api_checkin_site(
        "/api/user/checkin",
    )];
    c.tasks.push(TaskConfig {
        id: "relay-checkin".into(),
        name: "Relay 签到".into(),
        enabled: true,
        cloud: false,
        schedule: Schedule {
            times: vec!["10:00".into()],
            weekdays: vec![1],
            jitter_mins: 0,
        },
        spec: TaskSpec::SiteCheckin {
            template: "custom:relay.example".into(),
            connection: "c2".into(),
        },
    });
    c
}

fn task_of<'a>(snap: &'a Value, id: &str) -> &'a Value {
    snap["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["local_id"] == id)
        .unwrap_or_else(|| panic!("快照里没有 {id}"))
}

#[test]
fn app_pairing_syncs_only_selected_tasks_even_when_paused() {
    let mut c = cfg();
    assert_eq!(snapshot_json(&c, true)["tasks"], json!([]));
    c.tasks[0].cloud = true;
    c.tasks[0].enabled = false;
    let snap = snapshot_json(&c, true);
    assert_eq!(snap["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(task_of(&snap, "zepp-step")["enabled"], false);
    assert_eq!(
        snapshot_json(&c, false)["tasks"].as_array().unwrap().len(),
        2
    );
    c.tasks[0].cloud = false;
    assert_eq!(snapshot_json(&c, true)["tasks"], json!([]));
}

#[test]
fn local_reminders_do_not_block_legacy_device_snapshots() {
    let mut c = cfg();
    c.tasks[1].spec = TaskSpec::ManualCheckin {
        site: "workbuddy".into(),
        confirmed_day: None,
    };
    let snap = snapshot_json(&c, false);
    assert_eq!(snap["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(snap["tasks"][0]["local_id"], "zepp-step");
}

#[test]
fn daily_tasks_sync_only_delegated_accounts() {
    let mut c = cfg();
    for (i, site) in [crate::daily::Site::Workbuddy, crate::daily::Site::Xingchi]
        .into_iter()
        .enumerate()
    {
        c.tasks[i].spec = TaskSpec::DailyCheckin { site };
        c.tasks[i].cloud = true;
        let binding = uuid::Uuid::new_v4().to_string();
        c.daily_bindings
            .insert(c.tasks[i].id.clone(), binding.clone());
        assert!(!crate::app_state::is_schedulable(&c, &c.tasks[i]));
        let snap = snapshot_json(&c, true);
        let t = task_of(&snap, &c.tasks[i].id);
        assert_eq!(t["kind"], site.kind());
        assert_eq!(t["connection_local_id"], binding);
        assert_eq!(t["timezone"], "Asia/Shanghai");
        assert_eq!(t["executor"], "cloud");
        assert!(!snap.to_string().contains("token"));
    }
    c.tasks[0].cloud = false;
    assert_eq!(
        snapshot_json(&c, false)["tasks"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn snapshot_has_no_secrets_and_marks_cloud_capability() {
    let snap = snapshot_json(&cfg(), false);
    let tasks = snap["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    let zepp = &tasks[0];
    assert_eq!(zepp["kind"], "zepp-step");
    assert!(zepp.get("updated_at").is_none(), "心跳时间不能改变快照摘要");
    assert_eq!(zepp["cloud_capable"], true);
    assert_eq!(zepp["executor"], "local");
    let site = &tasks[1];
    assert_eq!(site["kind"], "site-checkin");
    assert_eq!(site["cloud_capable"], false, "靠重新登录签到的站点不能上云");
    assert_eq!(site["template_id"], "agentrouter.daily-login");

    let text = serde_json::to_string(&snap).unwrap();
    for forbidden in ["password", "token", "cookie", "secret"] {
        assert!(!text.contains(forbidden), "快照里不该出现 {forbidden}");
    }
}

/// 执行位置跟着「由云端执行」走；站点任务还要模板本身能上云才算数。
#[test]
fn executor_follows_the_cloud_flag_and_the_sites_capability() {
    let mut c = cfg_with_api_site(cfg());
    // 都没开：一律本地
    let snap = snapshot_json(&c, false);
    for id in ["zepp-step", "site-checkin", "relay-checkin"] {
        assert_eq!(task_of(&snap, id)["executor"], "local", "{id}");
    }
    assert_eq!(
        task_of(&snap, "relay-checkin")["cloud_capable"],
        false,
        "未验收的站点不能新开云端"
    );

    // 全都打开
    for t in &mut c.tasks {
        t.cloud = true;
    }
    let snap = snapshot_json(&c, false);
    assert_eq!(task_of(&snap, "zepp-step")["executor"], "cloud");
    assert_eq!(task_of(&snap, "relay-checkin")["executor"], "cloud");
    // AgentRouter 靠重新登录签到，云端做不了。哪怕这一位被别的途径置上，也按本地上报：
    // 服务器会拒收「由云端执行却不能上云」的快照，整份连同其它任务一起收不下。
    let agentrouter = task_of(&snap, "site-checkin");
    assert_eq!(agentrouter["executor"], "local");
    assert_eq!(agentrouter["cloud_capable"], false);
}

/// 快照里带着这台电脑的时区：云端按它算「到点」与业务日。
#[test]
fn every_task_carries_the_local_timezone() {
    let expected = match iana_time_zone::get_timezone() {
        // 系统认得出时区就用它的；认不出也不能是空的（云端会把空值当成默认的北京时间）
        Ok(tz) => tz,
        Err(_) => FALLBACK_TIMEZONE.to_string(),
    };
    assert!(!expected.is_empty());
    assert_eq!(local_timezone(), expected);
    let snap = snapshot_json(&cfg(), false);
    for task in snap["tasks"].as_array().unwrap() {
        assert_eq!(task["timezone"], expected);
    }
}

#[test]
fn hash_changes_when_a_schedule_changes() {
    let a = snapshot_json(&cfg(), false)["tasks"].clone();
    let mut c = cfg();
    c.tasks[0].schedule.times = vec!["07:00".into()];
    let b = snapshot_json(&c, false)["tasks"].clone();
    assert_ne!(hash_json(&a), hash_json(&b));
}

#[test]
fn device_name_is_never_empty() {
    assert!(!default_device_name().trim().is_empty());
}

/// 同步用的 HTTP 客户端按 (地址, 令牌) 复用：每 30 秒重建一次会白白起线程、重连 TLS。
#[test]
fn sync_client_is_reused_until_origin_or_token_changes() {
    let a = cached_client("http://127.0.0.1:9", "token-a").unwrap();
    let b = cached_client("http://127.0.0.1:9", "token-a").unwrap();
    assert!(Arc::ptr_eq(&a, &b), "地址与令牌都没变时必须复用");

    let other_token = cached_client("http://127.0.0.1:9", "token-b").unwrap();
    assert!(!Arc::ptr_eq(&a, &other_token), "换了令牌要重建");

    let other_origin = cached_client("http://127.0.0.1:10", "token-a").unwrap();
    assert!(!Arc::ptr_eq(&a, &other_origin), "换了地址要重建");
}

/// 同步线程靠写盘代号判断手里的 CloudState 还新不新：存过盘就该换代号。
#[test]
fn cloud_state_generation_moves_on_every_successful_save() {
    let dir = tmp();
    let before = store::generation();
    store::save(&dir, &CloudState::default()).unwrap();
    let saved = store::generation();
    assert!(saved > before);
    store::note_error(&dir, "连不上云端");
    assert!(
        store::generation() > saved,
        "别的线程改过状态也要让缓存失效"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------- 云端执行的结果 ----------

fn run(id: &str, task: &str, outcome: &str, at: i64) -> Value {
    json!({ "id": id, "task_local_id": task, "outcome": outcome, "created_at": at })
}

fn tmp() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("timerbox_syncruns_{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 记过的不再记：比游标早的、游标那一秒里已经记过 id 的。
#[test]
fn a_run_is_new_only_after_the_cursor_or_unlisted_in_its_second() {
    let edge = vec!["seen".to_string()];
    assert!(is_unseen(&run("later", "t", "checked-in", 101), 100, &edge));
    assert!(is_unseen(&run("seen", "t", "checked-in", 100), 100, &[]));
    assert!(!is_unseen(&run("seen", "t", "checked-in", 100), 100, &edge));
    // 同一秒里晚写入的一条：严格大于的查询漏掉它，回看一秒才读得到
    assert!(is_unseen(&run("late", "t", "checked-in", 100), 100, &edge));
    assert!(!is_unseen(&run("early", "t", "checked-in", 99), 100, &edge));
    // 没有 id 的条目记了也没法去重
    assert!(!is_unseen(&run("", "t", "checked-in", 105), 100, &edge));
    assert!(!is_unseen(
        &json!({ "task_local_id": "t", "created_at": 105 }),
        100,
        &edge
    ));
}

/// 一次读回来一批：只留本机托付给云端的任务，按发生的先后排好。
#[test]
fn fresh_runs_are_filtered_to_delegated_tasks_and_oldest_first() {
    let mut c = cfg();
    c.tasks[0].cloud = true;
    let st = CloudState {
        cloud_runs_since: 100,
        cloud_run_edge: vec!["seen".into()],
        ..Default::default()
    };
    // 服务器给的顺序是新的在前
    let runs = vec![
        run("r3", "zepp-step", "failed", 103),
        run("r2", "zepp-step", "checked-in", 102),
        run("r1", "zepp-step", "checked-in", 100), // 游标那一秒，但没记过
        run("seen", "zepp-step", "checked-in", 100),
        run("x", "site-checkin", "checked-in", 104), // 没开云端执行
        run("y", "other-device", "checked-in", 104), // 不是这台设备的任务
    ];
    let fresh = cloud_records(&runs, &st, &c);
    assert_eq!(
        fresh.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["cloud-r1", "cloud-r2", "cloud-r3"]
    );
}

/// 游标推进到最新的一秒，那一秒里的 id 进名单；没变化不写盘。
#[test]
fn the_cursor_moves_to_the_latest_second_and_remembers_its_ids() {
    let dir = tmp();
    let mut st = CloudState {
        cloud_runs_since: 100,
        cloud_run_edge: vec!["seen".into()],
        ..Default::default()
    };
    // 只读回游标那一秒里记过的：什么都没变，不该写盘
    store::save(&dir, &st).unwrap();
    let before = std::fs::metadata(store::file(&dir))
        .unwrap()
        .modified()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(30));
    advance_cursor(&dir, &mut st, &[run("seen", "t", "checked-in", 100)]).unwrap();
    assert_eq!(
        std::fs::metadata(store::file(&dir))
            .unwrap()
            .modified()
            .unwrap(),
        before
    );

    let runs = vec![
        run("r1", "t", "checked-in", 100),
        run("seen", "t", "checked-in", 100),
        run("r2", "t", "failed", 101),
        run("r3", "t", "checked-in", 102),
        run("r4", "t", "checked-in", 102),
    ];
    advance_cursor(&dir, &mut st, &runs).unwrap();
    assert_eq!(st.cloud_runs_since, 102);
    let mut edge = st.cloud_run_edge.clone();
    edge.sort();
    assert_eq!(edge, ["r3", "r4"]);
    // 落了盘：重启后从这一秒接着读
    let back = store::load(&dir);
    assert_eq!(
        (back.cloud_runs_since, back.cloud_run_edge),
        (102, st.cloud_run_edge)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 回看的那一秒里，记过的靠名单认出来；名单认不出的（比如游标没存上就退出了）
/// 靠记录里的 id 在日志里查重。两条合起来，重启前后都不会记成两遍。
#[test]
fn the_same_run_never_lands_in_the_log_twice() {
    let dir = tmp();
    let mut c = cfg();
    c.tasks[0].cloud = true;
    let mut st = CloudState {
        cloud_runs_since: 100,
        cloud_run_edge: Vec::new(),
        ..Default::default()
    };
    let runs = vec![
        run("r1", "zepp-step", "checked-in", 100),
        run("r2", "zepp-step", "failed", 101),
    ];

    // 第一轮：记下了，但游标没保存（这里模拟的是保存失败后的下一轮）
    let fresh = cloud_records(&runs, &st, &c);
    assert_eq!(run_log::append_new(&dir, fresh).unwrap(), 2);
    // 第二轮：游标还在原处，同一段被重新读出来 —— 日志里一条都不该多
    let again = cloud_records(&runs, &st, &c);
    assert_eq!(again.len(), 2, "游标没动，这一段会被重新读出来");
    assert_eq!(
        run_log::append_new(&dir, again).unwrap(),
        0,
        "按 id 认出已经记过"
    );
    assert_eq!(run_log::load(&dir).len(), 2);

    // 游标正常推进之后：那一秒里记过的进名单，不再被当成新的
    advance_cursor(&dir, &mut st, &runs).unwrap();
    assert!(cloud_records(&runs, &st, &c).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// 撞上 401 的是不是现在这只令牌：用户已经手动断开，或者刚重新配了对，这一次就不作数。
#[test]
fn a_rejected_token_only_counts_while_it_is_the_current_one() {
    let paired = CloudState {
        token: "t1".into(),
        ..Default::default()
    };
    assert!(revocation_still_applies(&paired, "t1"));
    assert!(
        !revocation_still_applies(&paired, "t2"),
        "已经换了新令牌：不能把新的配对清掉"
    );
    assert!(!revocation_still_applies(&CloudState::default(), ""));
}

/// 留给面板的话要把「任务怎么样了」说清楚：一个都没改、都改回来了、改了却没存上。
#[test]
fn the_notice_says_what_happened_to_the_tasks() {
    let none = revoked_notice(0, None);
    assert!(none.starts_with("云端不再认这台电脑"));
    assert!(!none.contains("任务"), "没有任务由云端执行时不提任务");

    let back = revoked_notice(2, None);
    assert!(back.contains("2 个任务已切回本机"));
    assert!(back.contains("交接结果"));

    let unsaved = revoked_notice(2, Some("只读"));
    assert!(unsaved.contains("2 个任务没能改回本地执行"));
    assert!(unsaved.contains("手动关闭「由云端执行」"));
}

#[test]
fn zepp_account_id_is_sent_only_when_the_cloud_supports_it() {
    let mut c = cfg();
    if let TaskSpec::ZeppStep { account_id, .. } = &mut c.tasks[0].spec {
        *account_id = "acc-alice".into();
    }
    // 旧云端是 deny_unknown_fields：多一个字段整份快照会被拒收
    let legacy = snapshot_with_capability(&c, false, false);
    assert!(
        task_of(&legacy, "zepp-step")
            .get("zepp_account_id")
            .is_none()
    );
    let new = snapshot_with_capability(&c, false, true);
    assert_eq!(task_of(&new, "zepp-step")["zepp_account_id"], "acc-alice");

    // 没绑定账号的任务不带这个字段
    c.tasks[0].spec = TaskSpec::ZeppStep {
        account_id: String::new(),
        step: crate::config::StepSettings {
            min_step: 100,
            max_step: 200,
            ..Default::default()
        },
    };
    let unbound = snapshot_with_capability(&c, false, true);
    assert!(
        task_of(&unbound, "zepp-step")
            .get("zepp_account_id")
            .is_none()
    );
}

#[test]
fn manual_push_updates_background_baseline_even_when_user_reverts() {
    let mut st = CloudState::default();
    let mut config = cfg();
    config.tasks[0].cloud = true;
    config.tasks[0].enabled = false;
    let paused = snapshot_json(&config, true);
    config.tasks[0].enabled = true;
    let enabled = snapshot_json(&config, true);
    let mut last = None;
    push_and_remember(&mut last, &st, &paused, || Ok(1)).unwrap();
    assert!(!should_push(last.as_ref(), &st, &paused));
    push_and_remember(&mut last, &st, &enabled, || Ok(1)).unwrap();
    assert!(should_push(last.as_ref(), &st, &paused));
    assert!(!should_push(last.as_ref(), &st, &enabled));
    st.device_id += 1;
    assert!(should_push(last.as_ref(), &st, &enabled));
    st.device_id -= 1;
    assert!(push_and_remember(&mut last, &st, &paused, || Err("断网".into())).is_err());
    assert!(should_push(last.as_ref(), &st, &enabled));
}
