use super::*;
use crate::checkin::CheckinOutcome;
use crate::config::TaskConfig;

fn result(outcome: CheckinOutcome) -> CheckinResult {
    CheckinResult {
        site: "AgentRouter".into(),
        template_id: "agentrouter.daily-login".into(),
        template_version: 1,
        adapter_version: "browser-v1".into(),
        login_method: "github".into(),
        account: "ghi***jklm".into(),
        business_day: "2026-12-11".into(),
        outcome,
        elapsed_ms: 1234,
        balance: Default::default(),
        receipt_account_key: None,
        retry_after: None,
    }
}

fn tmp() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("timerbox_runlog_{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn cloud_system_event_roundtrips_without_task_results() {
    let dir = tmp();
    append_cloud_event(&dir, "连接失败", "请求超时").unwrap();
    let record = load(&dir).pop().unwrap();
    assert_eq!(record.trigger, "云端系统");
    assert!(record.results.is_empty());
    assert_eq!(record.system_event.unwrap().detail, "请求超时");
    let _ = fs::remove_dir_all(dir);
}

/// 多个线程同时追加日志：写锁下沉到函数内部后，一批都不能丢。
#[test]
fn concurrent_appends_keep_every_batch() {
    let dir = tmp();
    let threads: Vec<_> = (0..8)
        .map(|i| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                for j in 0..5 {
                    let mut record = make_record("task", "任务", "测试", vec![]);
                    record.id = format!("t{i}-{j}");
                    append(&dir, record).unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let ids: std::collections::HashSet<_> = load(&dir).into_iter().map(|r| r.id).collect();
    assert_eq!(ids.len(), 40, "并发写入不能丢记录");
    let _ = fs::remove_dir_all(&dir);
}

/// 加签到之前的日志文件（没有 checkin 字段）必须照常读出来。
#[test]
fn pre_checkin_logs_still_load() {
    let dir = tmp();
    fs::write(
            data_file(&dir),
            r#"[{"id":"a1","time":"2026-12-10 08:30:01","trigger":"定时","task_id":"zepp-step",
                "task_name":"刷步","results":[],"success":2,"failed":0},
               {"id":"a0","time":"2026-12-09 08:30:01","trigger":"定时","results":[],"success":1,"failed":1}]"#,
        )
        .unwrap();
    let logs = load(&dir);
    assert_eq!(logs.len(), 2);
    assert!(logs.iter().all(|r| r.checkin.is_none()));
    assert_eq!(logs[0].task_id, "zepp-step");
    let _ = fs::remove_dir_all(&dir);
}

/// 刷步与签到的记录写进同一份日志，读回后各自保持原样。
#[test]
fn checkin_and_step_records_coexist() {
    let dir = tmp();
    let step = make_record(
        "zepp-step",
        "刷步",
        "定时",
        vec![AccountResult {
            user: "a***b.c".into(),
            success: true,
            step: Some(100),
            cloud_step: Some(100),
            reading: None,
            device: "d".into(),
            message: "ok".into(),
            elapsed_ms: 1,
            from_cache: false,
            skipped: false,
        }],
    );
    let checkin = make_checkin_record(
        "site-checkin",
        "AgentRouter 签到",
        "手动",
        &result(CheckinOutcome::CheckedIn {
            receipt: "checked_in=true".into(),
        }),
    );
    append(&dir, step).unwrap();
    append(&dir, checkin).unwrap();

    let logs = load(&dir);
    assert_eq!(logs.len(), 2);
    let (c, s) = (&logs[0], &logs[1]);
    assert_eq!(c.success, 1);
    assert!(c.results.is_empty());
    assert_eq!(c.checkin.as_ref().unwrap().site, "AgentRouter");
    assert_eq!(c.checkin.as_ref().unwrap().account, "ghi***jklm");
    assert!(s.checkin.is_none());
    assert_eq!(s.results.len(), 1);

    // 落盘的刷步记录不带 checkin 字段，旧版本照样能读
    let raw = fs::read_to_string(data_file(&dir)).unwrap();
    assert!(!raw.contains("\"checkin\": null"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn record_counts_follow_the_outcome() {
    let ok = make_checkin_record(
        "t",
        "n",
        "手动",
        &result(CheckinOutcome::CheckedIn {
            receipt: String::new(),
        }),
    );
    assert_eq!((ok.success, ok.failed), (1, 0));
    let pending = make_checkin_record(
        "t",
        "n",
        "手动",
        &result(CheckinOutcome::Unconfirmed {
            detail: String::new(),
        }),
    );
    assert_eq!(
        (pending.success, pending.failed),
        (0, 0),
        "待确认既不算成功也不算失败"
    );
    let lost = make_checkin_record(
        "t",
        "n",
        "手动",
        &result(CheckinOutcome::NeedsVerification {
            detail: String::new(),
        }),
    );
    assert_eq!((lost.success, lost.failed), (0, 1), "待核实需要用户注意");
}

// ---------- 云端执行的结果 ----------

fn cloud_cfg() -> AppConfig {
    let mut zepp = TaskConfig {
        cloud: true,
        ..TaskConfig::default_zepp_step()
    };
    if let TaskSpec::ZeppStep { account_id, .. } = &mut zepp.spec {
        *account_id = "acc-runlog".into();
    }
    AppConfig {
        accounts: vec![crate::config::Account {
            id: "acc-runlog".into(),
            user: "a@b.c".into(),
            password: String::new(),
            enabled: true,
        }],
        site_connections: vec![crate::config::SiteConnection {
            id: "c1".into(),
            template: "agentrouter.daily-login".into(),
            origin: String::new(),
            login_method: "github".into(),
            account_id: "42".into(),
            account_label: "ab***wxyz".into(),
            auth_state: crate::config::AUTH_OK.into(),
            user_agent: String::new(),
            ua_ch: None,
            bound_at: 0,
            paused_tasks: Vec::new(),
            verification: Default::default(),
        }],
        tasks: vec![
            zepp,
            TaskConfig {
                id: "site-checkin".into(),
                name: "AgentRouter 签到".into(),
                enabled: true,
                cloud: true,
                schedule: crate::config::Schedule::default_checkin(),
                spec: TaskSpec::SiteCheckin {
                    template: "agentrouter.daily-login".into(),
                    connection: "c1".into(),
                },
            },
            TaskConfig {
                id: "zepp-step-2".into(),
                name: "本机的刷步".into(),
                cloud: false,
                ..TaskConfig::default_zepp_step()
            },
        ],
        ..Default::default()
    }
}

fn cloud_run(id: &str, task: &str, outcome: &str, at: i64) -> serde_json::Value {
    serde_json::json!({ "id": id, "task_local_id": task, "outcome": outcome, "created_at": at })
}

/// 签到任务：结论换成桌面端已有的说法，标签与色调跟本地执行完全一致。
#[test]
fn a_cloud_checkin_run_reads_like_a_local_one() {
    let cfg = cloud_cfg();
    let at = 1_765_491_605;
    let cases = [
        ("checked-in", "签到成功"),
        ("already-checked-in", "已签到"),
        ("needs-auth", "需要重新授权"),
        ("failed", "站点异常"),
        ("uncertain", "结果待核实"),
        ("something-new", "签到待确认"),
    ];
    for (outcome, label) in cases {
        let record = make_cloud_record(&cfg, &cloud_run("r", "site-checkin", outcome, at))
            .unwrap_or_else(|| panic!("{outcome} 应能记下来"));
        assert_eq!(record.trigger, "云端");
        assert_eq!(record.task_name, "AgentRouter 签到");
        assert!(record.results.is_empty(), "签到记录没有逐账号的列表");
        let checkin = record
            .checkin
            .unwrap_or_else(|| panic!("{outcome} 应带签到结论"));
        assert_eq!(checkin.outcome.label(), label);
        assert_eq!(checkin.site, "AgentRouter");
        assert_eq!(checkin.account, "ab***wxyz");
        assert_eq!(checkin.adapter_version, "cloud");
        assert_eq!(checkin.outcome.is_success(), record.success == 1);
        assert_eq!(checkin.outcome.is_failure(), record.failed == 1);
    }
    // 失败要说清楚是在云端失败的；成功不说「稍后重试」
    let failed = make_cloud_record(&cfg, &cloud_run("r", "site-checkin", "failed", at)).unwrap();
    assert!(
        failed
            .checkin
            .unwrap()
            .outcome
            .detail()
            .contains("云端执行失败")
    );
}

/// 刷步任务：一行结果，写成在哪执行的、成没成。
#[test]
fn a_cloud_step_run_is_one_result_row() {
    let cfg = cloud_cfg();
    let at = 1_765_491_605;
    let ok = make_cloud_record(&cfg, &cloud_run("r", "zepp-step", "checked-in", at)).unwrap();
    assert_eq!((ok.success, ok.failed), (1, 0));
    assert_eq!(
        ok.results[0].user, "a***c",
        "账号标签与本地执行的一样是脱敏的"
    );
    assert_eq!(ok.results[0].device, "云端");
    assert!(ok.results[0].message.contains("云端"));
    assert!(ok.checkin.is_none());
    // 时间是这条记录发生的时间，不是读到它的时间
    assert_eq!(
        ok.time,
        chrono::Local
            .timestamp_opt(at, 0)
            .single()
            .unwrap()
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    );

    let failed = make_cloud_record(&cfg, &cloud_run("r", "zepp-step", "failed", at)).unwrap();
    assert_eq!((failed.success, failed.failed), (0, 1));
    assert!(!failed.results[0].success);
    let uncertain = make_cloud_record(&cfg, &cloud_run("r", "zepp-step", "uncertain", at)).unwrap();
    assert_eq!(
        uncertain.results[0].message,
        "结果待核实：云端写入后没有拿到明确的回读，请打开 Zepp Life 核对当天的步数"
    );
}

/// 新云端在 `/api/device/runs` 里带了真实原因：桌面端直接显示它，不再让人「见云端网页」。
#[test]
fn a_cloud_step_failure_shows_the_real_reason() {
    let cfg = cloud_cfg();
    let at = 1_765_491_605;
    let mut run = cloud_run("r", "zepp-step", "failed", at);
    run["detail"] = serde_json::json!(
        "重试次数用尽：Zepp 登录没成功：登录被上游限流（HTTP 429），稍后按冷却时间自动重试"
    );
    let failed = make_cloud_record(&cfg, &run).unwrap();
    assert_eq!((failed.success, failed.failed), (0, 1));
    assert!(
        failed.results[0].message.contains("被上游限流"),
        "{}",
        failed.results[0].message
    );
    assert!(
        !failed.results[0].message.contains("云端网页"),
        "有原因时不能再让人去网页看：{}",
        failed.results[0].message
    );

    // 需要重新授权：真实原因保留，动作指引尾巴照旧
    let mut denied = cloud_run("r2", "zepp-step", "needs-auth", at);
    denied["detail"] = serde_json::json!("Zepp 登录被拒绝：邮箱或密码错误");
    let msg = make_cloud_record(&cfg, &denied).unwrap().results[0]
        .message
        .clone();
    assert!(msg.contains("邮箱或密码错误"), "{msg}");
    assert!(msg.contains("请更新账号密码"), "{msg}");
    assert!(msg.contains("需要重新授权"), "{msg}");

    // 结果待核实：带着服务端说明，仍提示去 Zepp Life 核对
    let mut pending = cloud_run("r3", "zepp-step", "uncertain", at);
    pending["detail"] = serde_json::json!("结果待核实，今天不重复提交");
    let msg = make_cloud_record(&cfg, &pending).unwrap().results[0]
        .message
        .clone();
    assert_eq!(
        msg,
        "结果待核实：今天不重复提交。请打开 Zepp Life 核对当天的步数"
    );
}

/// 云端按规则跳过（已达单日上限 / 今日目标已达成 / 最小间隔未到）不是失败，重试也不是。
#[test]
fn a_cloud_skipped_step_is_neither_success_nor_failure() {
    let cfg = cloud_cfg();
    let at = 1_765_491_605;
    let mut run = cloud_run("r", "zepp-step", "skipped", at);
    run["detail"] = serde_json::json!("今日目标已达成");
    let record = make_cloud_record(&cfg, &run).unwrap();
    assert_eq!((record.success, record.failed), (0, 0));
    assert!(record.results[0].skipped, "要标成跳过，日志筛选才不算失败");
    assert!(!record.results[0].success);
    assert_eq!(record.results[0].message, "已跳过：今日目标已达成");

    // 站点签到同样按规则的跳过映射为 Skipped，不计失败
    let mut site = cloud_run("s", "site-checkin", "skipped", at);
    site["detail"] = serde_json::json!("今天已处理过");
    let record = make_cloud_record(&cfg, &site).unwrap();
    assert_eq!((record.success, record.failed), (0, 0));
    assert_eq!(
        record.checkin.as_ref().unwrap().outcome,
        CheckinOutcome::Skipped {
            reason: "今天已处理过".into()
        }
    );
}

/// 签到失败：服务端原因进 detail，不再只说「具体原因见云端网页」。
#[test]
fn a_cloud_checkin_failure_carries_the_server_reason() {
    let cfg = cloud_cfg();
    let at = 1_765_491_605;
    let mut run = cloud_run("r", "site-checkin", "failed", at);
    run["detail"] = serde_json::json!("站点已被暂停云端访问");
    let record = make_cloud_record(&cfg, &run).unwrap();
    let checkin = record.checkin.unwrap();
    assert_eq!(checkin.outcome.label(), "站点异常");
    assert_eq!(
        checkin.outcome.detail(),
        "云端执行失败：站点已被暂停云端访问"
    );

    // 旧云端没有 detail：退回原来的通用说明，不空着
    let legacy = make_cloud_record(&cfg, &cloud_run("r2", "site-checkin", "failed", at)).unwrap();
    assert_eq!(
        legacy.checkin.unwrap().outcome.detail(),
        "云端执行失败，具体原因见云端网页"
    );
}

/// 账号标签：新云端放在顶层 account，旧云端只有 readings.account，两处都认。
#[test]
fn an_account_label_from_the_new_server_is_used() {
    let cfg = cloud_cfg();
    let at = 1_765_491_605;
    let mut run = cloud_run("r", "zepp-step", "failed", at);
    run["account"] = serde_json::json!("138****0000");
    let record = make_cloud_record(&cfg, &run).unwrap();
    assert_eq!(record.results[0].user, "138****0000");
}

/// 历史回填：只改写落成套话的旧记录，已经带真实原因的、其它记录一律不动。
#[test]
fn backfill_rewrites_only_legacy_boilerplate_records() {
    let dir = tmp();
    let cfg = cloud_cfg();
    let at = 1_765_491_605;

    // 旧版本落盘的失败记录：只有套话
    let legacy =
        make_cloud_record(&cfg, &cloud_run("old-failed", "zepp-step", "failed", at)).unwrap();
    assert!(legacy.results[0].message.contains("云端网页"));
    // 另一条旧记录：需要重新授权的套话
    let legacy_auth =
        make_cloud_record(&cfg, &cloud_run("old-auth", "zepp-step", "needs-auth", at)).unwrap();
    // 已经带真实原因的记录：回填不能动它（不能把新文案覆盖成同一份或改坏）
    let mut fresh_run = cloud_run("fresh", "zepp-step", "failed", at + 1);
    fresh_run["detail"] = serde_json::json!("站点已暂停");
    let fresh = make_cloud_record(&cfg, &fresh_run).unwrap();
    append_all(&dir, [legacy, legacy_auth, fresh]).unwrap();

    // 服务端补发的原因
    let mut run_old = cloud_run("old-failed", "zepp-step", "failed", at);
    run_old["detail"] = serde_json::json!("Zepp 登录没成功：登录被上游限流（HTTP 429）");
    let mut run_auth = cloud_run("old-auth", "zepp-step", "needs-auth", at);
    run_auth["detail"] = serde_json::json!("Zepp 登录被拒绝：邮箱或密码错误");
    let mut run_fresh = cloud_run("fresh", "zepp-step", "failed", at + 1);
    run_fresh["detail"] = serde_json::json!("这是另一份原因，不该覆盖已有真实原因");
    let changed = backfill_details(&dir, &[run_old, run_auth, run_fresh], &cfg).unwrap();
    assert_eq!(changed, 2, "只应改写两条套话记录");

    let logs = load(&dir);
    let by_id = |id: &str| logs.iter().find(|r| r.id == id).unwrap();
    assert!(
        by_id("cloud-old-failed").results[0]
            .message
            .contains("被上游限流"),
        "{}",
        by_id("cloud-old-failed").results[0].message
    );
    assert!(
        by_id("cloud-old-auth").results[0]
            .message
            .contains("邮箱或密码错误")
    );
    assert!(
        by_id("cloud-fresh").results[0]
            .message
            .contains("站点已暂停"),
        "已有真实原因的记录不该被回填改写：{}",
        by_id("cloud-fresh").results[0].message
    );
    assert!(
        !by_id("cloud-fresh").results[0]
            .message
            .contains("这是另一份原因"),
        "回填不能覆盖已经带真实原因的记录"
    );
    // 幂等：再跑一遍没有可改的了
    let mut again = cloud_run("old-failed", "zepp-step", "failed", at);
    again["detail"] = serde_json::json!("Zepp 登录没成功：登录被上游限流（HTTP 429）");
    assert_eq!(backfill_details(&dir, &[again], &cfg).unwrap(), 0);
    let _ = fs::remove_dir_all(&dir);
}

/// 云端回执缺账号标签时，也要按任务绑定的账号写，不能因为启用了多个账号就退化成泛称。
#[test]
fn a_cloud_step_run_without_a_server_label_uses_the_bound_account() {
    let mut cfg = cloud_cfg();
    cfg.accounts.push(crate::config::Account {
        id: "acc-extra".into(),
        user: "b@b.c".into(),
        password: String::new(),
        enabled: true,
    });
    let at = 1_765_491_605;
    let ok = make_cloud_record(&cfg, &cloud_run("r", "zepp-step", "checked-in", at)).unwrap();
    assert_eq!(ok.results[0].user, "a***c");
}

/// 只认这台电脑仍托付给云端的任务：别的设备同名的、已经删掉的、改回本地的都不记。
#[test]
fn only_tasks_still_delegated_to_the_cloud_are_recorded() {
    let cfg = cloud_cfg();
    let at = 1_765_491_605;
    assert!(make_cloud_record(&cfg, &cloud_run("r", "zepp-step-2", "checked-in", at)).is_none());
    assert!(make_cloud_record(&cfg, &cloud_run("r", "gone", "checked-in", at)).is_none());
    // 认不出是哪一刻的记录不记：没法排序，也没法保证不重复
    assert!(make_cloud_record(&cfg, &cloud_run("r", "zepp-step", "checked-in", 0)).is_none());
    let broken =
        serde_json::json!({ "id": "r", "task_local_id": "zepp-step", "outcome": "failed" });
    assert!(make_cloud_record(&cfg, &broken).is_none());
}

#[test]
fn cloud_balance_preserves_fractional_quota_and_signed_magicubes() {
    use crate::daily::Site;
    use serde_json::json;
    let mut cfg = cloud_cfg();
    for site in [Site::Xingchi, Site::Modelscope] {
        cfg.tasks.push(TaskConfig {
            id: site.id().into(),
            name: site.label().into(),
            enabled: true,
            cloud: true,
            schedule: crate::config::Schedule::default_checkin(),
            spec: TaskSpec::DailyCheckin { site },
        });
    }
    let mut run = cloud_run("star", "xingchi", "checked-in", 1_765_491_605);
    run["readings"] = json!({"balance":{"remaining_quota":3292.0557516}});
    let b = make_cloud_record(&cfg, &run)
        .unwrap()
        .checkin
        .unwrap()
        .balance;
    assert_eq!(b.remaining_quota, Some(3292.0557516));
    let mut run = cloud_run("ms", "modelscope", "already-checked-in", 1_765_491_605);
    run["readings"] =
        json!({"balance":{"available_magicubes":0,"reward":{"amount":200,"unit":"魔粒"}}});
    let b = make_cloud_record(&cfg, &run)
        .unwrap()
        .checkin
        .unwrap()
        .balance;
    assert_eq!(b.available_magicubes, Some(0.0));
    assert_eq!(b.reward.unwrap().amount.as_u64(), Some(200));
}

#[test]
fn daily_cloud_receipt_uses_the_binding_at_execution_even_after_rebinding() {
    let mut cfg = cloud_cfg();
    cfg.tasks.push(TaskConfig {
        id: "star".into(),
        name: "星驰".into(),
        enabled: true,
        cloud: true,
        schedule: crate::config::Schedule::default_checkin(),
        spec: TaskSpec::DailyCheckin {
            site: crate::daily::Site::Xingchi,
        },
    });
    let old = uuid::Uuid::new_v4().to_string();
    cfg.daily_bindings
        .insert("star".into(), uuid::Uuid::new_v4().to_string());
    let mut run = cloud_run("r", "star", "checked-in", 1_765_491_605);
    assert!(make_cloud_record(&cfg, &run).unwrap().binding_id.is_none());
    run["readings"] = serde_json::json!({"binding_id": old, "balance": {"remaining_quota": 3.5}});
    cfg.tasks.last_mut().unwrap().cloud = false;
    let record = make_cloud_record(&cfg, &run).unwrap();
    assert_eq!(record.binding_id.as_ref(), Some(&old));
    assert_eq!(record.checkin.unwrap().balance.remaining_quota, Some(3.5));
    run["readings"]["binding_id"] = serde_json::json!("invalid");
    assert!(make_cloud_record(&cfg, &run).is_none());
}

#[test]
fn workbuddy_receipts_keep_the_execution_identity_across_handoffs() {
    use crate::daily::Site;
    use serde_json::json;

    for site in [Site::Workbuddy, Site::WorkbuddyAi] {
        let mut cfg = cloud_cfg();
        let task_id = "work";
        cfg.tasks.push(TaskConfig {
            id: task_id.into(),
            name: "同名账号".into(),
            enabled: true,
            cloud: true,
            schedule: crate::config::Schedule::default_checkin(),
            spec: TaskSpec::DailyCheckin { site },
        });
        cfg.daily_bindings
            .insert(task_id.into(), "new-binding".into());
        let mut run = cloud_run("wb", task_id, "already-checked-in", 1_765_491_605);
        let legacy = make_cloud_record(&cfg, &run).unwrap();
        assert!(legacy.binding_id.is_none());
        assert!(legacy.checkin.unwrap().receipt_account_key.is_none());

        cfg.tasks.last_mut().unwrap().cloud = false;
        assert!(make_cloud_record(&cfg, &run).is_none());
        for invalid in [
            format!("xingchi:{}", "a".repeat(64)),
            format!("{}:{}", site.id(), "A".repeat(64)),
            format!("{}:abc", site.id()),
        ] {
            run["readings"] = json!({"receipt_account_key": invalid});
            assert!(make_cloud_record(&cfg, &run).is_none());
        }

        let key = format!("{}:{}", site.id(), "a".repeat(64));
        run["readings"] = json!({"receipt_account_key": key, "balance": {"credits": {"remaining": 0, "at": "2026-12-17 09:00:00"}}});
        let received = make_cloud_record(&cfg, &run).unwrap();
        assert!(received.binding_id.is_none());
        let result = received.checkin.unwrap();
        assert_eq!(result.receipt_account_key.as_deref(), Some(key.as_str()));
        assert_eq!(result.balance.credits.unwrap().remaining, 0.0);
    }
}

/// 整批一次落盘：给出的是旧的在前，写进去后新的在最上面。
#[test]
fn a_batch_lands_newest_first() {
    let dir = tmp();
    let cfg = cloud_cfg();
    let batch: Vec<RunRecord> = [(1, "checked-in"), (2, "failed"), (3, "checked-in")]
        .iter()
        .map(|(i, outcome)| {
            make_cloud_record(
                &cfg,
                &cloud_run("r", "zepp-step", outcome, 1_765_491_600 + i),
            )
            .unwrap()
        })
        .collect();
    append_all(&dir, batch).unwrap();
    let logs = load(&dir);
    assert_eq!(logs.len(), 3);
    assert_eq!(
        [logs[0].success, logs[1].success, logs[2].success],
        [1, 0, 1],
        "最新的一次（第三条）排在最上面"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cloud_readings_keep_original_account_and_survive_restarts() {
    let cfg = cloud_cfg();
    let mut run = cloud_run("a", "site-checkin", "checked-in", 1765491605);
    run["readings"] = serde_json::json!({"account":"旧***号", "balance":{
        "before":{"quota":2000,"per_unit":1},"after":{"quota":2400,"per_unit":1},
        "reward":{"amount":500,"unit":"额度"}}});
    let r = make_cloud_record(&cfg, &run).unwrap();
    let dir = tmp();
    assert_eq!(append_new(&dir, [r.clone(), r]).unwrap(), 1);
    let log = load(&dir).pop().unwrap().checkin.unwrap();
    assert_eq!(log.account, "旧***号");
    assert_eq!(log.balance.reward.unwrap().amount.as_u64(), Some(500));
    assert_eq!(log.balance.after.unwrap().quota, 2400);
    run["outcome"] = serde_json::json!("already-checked-in");
    assert!(
        make_cloud_record(&cfg, &run)
            .unwrap()
            .checkin
            .unwrap()
            .balance
            .reward
            .is_none()
    );
    run["task_local_id"] = serde_json::json!("zepp-step");
    run["readings"] = serde_json::json!({"step":12000,"steps":11500,"reading":{"before":8400}});
    run["outcome"] = serde_json::json!("failed");
    let row = make_cloud_record(&cfg, &run)
        .unwrap()
        .results
        .pop()
        .unwrap();
    assert!(!row.success);
    assert_eq!(
        (row.step, row.cloud_step, row.reading.unwrap().before),
        (Some(12000), Some(11500), Some(8400))
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn legacy_daily_receipt_uses_beijing_midnight_but_explicit_day_wins() {
    let mut cfg = cloud_cfg();
    cfg.tasks[0].spec = TaskSpec::DailyCheckin {
        site: crate::daily::Site::Workbuddy,
    };
    let at = chrono::Utc
        .with_ymd_and_hms(2026, 12, 13, 16, 0, 0)
        .unwrap()
        .timestamp();
    let mut run = cloud_run("old", &cfg.tasks[0].id, "checked-in", at);
    let day = |row: &serde_json::Value| {
        make_cloud_record(&cfg, row)
            .unwrap()
            .checkin
            .unwrap()
            .business_day
    };
    assert_eq!(day(&run), "2026-12-14");
    run["created_at"] = (at - 1).into();
    assert_eq!(day(&run), "2026-12-13");
    run["business_day"] = "2026-12-12".into();
    assert_eq!(day(&run), "2026-12-12");
}
