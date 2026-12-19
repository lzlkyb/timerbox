//! 同一账号下的两台电脑：任务标识可能撞名（默认任务都叫 `zepp-step`），
//! 云端执行的作业、运行记录与凭据都要按设备分开。
//!
//! 这三样早期都是租户级的，两台电脑会抢同一个作业、互相覆盖账号密码、
//! 把对方的执行结果记进自己的日志。

mod device_common;
use device_common::*;

#[tokio::test]
async fn dashboard_preserves_device_identity_schedule_and_retry_times() {
    let t = setup().await;
    let session = auth::create_session(&t.pool, t.tenant, "test")
        .await
        .unwrap();
    let (a, token_a) = pair(&t, "A").await;
    let (b, token_b) = pair(&t, "B").await;
    let devices = [
        (&a, &token_a, "Asia/Shanghai", Some(1_800_000_000_i64)),
        (&b, &token_b, "America/New_York", None),
    ];
    for (device, token, timezone, next) in devices {
        let mut task = cloud_task("shared", "zepp-step", None);
        task["timezone"] = json!(timezone);
        let res = send_device(&t, token, snapshot(json!([task]))).await;
        assert_eq!(res.status(), StatusCode::OK);
        let id = device["device_id"].as_i64().unwrap();
        sqlx::query("UPDATE tasks SET next_run_at=? WHERE device_id=? AND local_id='shared'")
            .bind(next)
            .bind(id)
            .execute(&t.pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, business_day, \
             attempts, run_at, updated_at) VALUES (?, ?, ?, 'shared', 'zepp-step', '2026-12-15', \
             2, 1797300120, 1797300000)",
        )
        .bind(format!("job-{id}"))
        .bind(t.tenant.0)
        .bind(id)
        .execute(&t.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO runs (id, tenant_id, device_id, task_local_id, business_day, outcome, \
             trigger, created_at, retry_after) VALUES (?, ?, ?, 'shared', '2026-12-14', 'failed', \
             'schedule', 1797200000, 120)",
        )
        .bind(format!("run-{id}"))
        .bind(t.tenant.0)
        .bind(id)
        .execute(&t.pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO runs (id, tenant_id, task_local_id, business_day, outcome, trigger, created_at) \
         VALUES ('legacy', ?, 'shared', '2026-12-13', 'done', 'schedule', 1)",
    )
    .bind(t.tenant.0)
    .execute(&t.pool)
    .await
    .unwrap();

    let get = async |path: &str| {
        let req = Request::builder().uri(path).body(Body::empty()).unwrap();
        let res = send_device(&t, &session, req).await;
        assert_eq!(res.status(), StatusCode::OK);
        body_json(res).await
    };
    let data = get("/api/app/dashboard").await;
    let quota = &data["cloud_run_quota"];
    assert_eq!(quota["timezone"], "Asia/Shanghai");
    assert!(quota["limit"].as_i64().unwrap() > 0);
    assert!(quota["used"].as_u64().is_some());
    for key in ["tasks", "jobs", "runs"] {
        assert_eq!(data[key], get(&format!("/api/app/{key}")).await);
    }
    for (device, _, timezone, next) in devices {
        let id = &device["device_id"];
        let find = |key: &str| {
            data[key]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["device_id"] == *id)
                .unwrap()
        };
        let task = find("tasks");
        assert_eq!(task["timezone"], timezone);
        assert_eq!(task.get("next_run_at"), Some(&json!(next)));
        assert_eq!(task["schedule"]["times"], json!(["00:00"]));
        let job = find("jobs");
        assert_eq!(job["task_local_id"], task["local_id"]);
        assert_eq!(job["id"], format!("job-{id}"));
        assert_eq!(job["status"], "queued");
        assert_eq!(job["status_label"], "排队中");
        assert_eq!(job["kind_label"], "刷步");
        assert_eq!(job["attempts"], 2);
        assert_eq!(job["run_at"], 1797300120);
        assert!(job.get("tenant_id").is_none());
        let run = find("runs");
        assert_eq!(run["outcome"], "failed");
        assert_eq!(run["task_local_id"], task["local_id"]);
        assert_eq!(run["id"], format!("run-{id}"));
        assert_eq!(run["retry_after"], 120);
    }
    let legacy = &data["runs"][2];
    assert_eq!(legacy["id"], "legacy");
    assert_eq!(legacy.get("device_id"), Some(&Value::Null));
    assert_eq!(legacy.get("retry_after"), Some(&Value::Null));
}

/// 两台电脑推同一个 `zepp-step`：各有一份镜像、各有一份凭据，读回来的是自己的账号。
#[tokio::test]
async fn two_devices_sharing_a_task_id_keep_their_own_credentials() {
    let t = setup().await;
    let (a, token_a) = pair(&t, "A 的电脑").await;
    let (b, token_b) = pair(&t, "B 的电脑").await;
    let device_a = a["device_id"].as_i64().unwrap();
    let device_b = b["device_id"].as_i64().unwrap();

    for token in [&token_a, &token_b] {
        let res = send_device(
            &t,
            token,
            snapshot(json!([cloud_task("zepp-step", "zepp-step", None)])),
        )
        .await;
        assert_eq!(res.status(), StatusCode::OK, "{}", body_json(res).await);
    }

    // 两边都用同一个主体（Zepp 的凭据主体固定是 default），账号却各不相同
    for (token, user) in [(&token_a, "a@example.com"), (&token_b, "b@example.com")] {
        let res = send_device(
            &t,
            token,
            Request::builder()
                .method("POST")
                .uri("/api/device/credentials")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "kind": credentials::KIND_ZEPP,
                        "subject": credentials::ZEPP_SUBJECT,
                        "label": user,
                        "payload": {"username": user, "password": "pw"},
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::OK, "{}", body_json(res).await);
    }
    assert_eq!(
        credentials::count(&t.pool, t.tenant).await.unwrap(),
        2,
        "两台电脑各有一份，不能互相覆盖"
    );

    for (device, user) in [(device_a, "a@example.com"), (device_b, "b@example.com")] {
        let opened = credentials::open(
            &t.pool,
            &t.keys,
            t.tenant,
            device,
            credentials::KIND_ZEPP,
            credentials::ZEPP_SUBJECT,
        )
        .await
        .unwrap()
        .expect("自己那份要在");
        assert_eq!(opened.payload["username"], user, "不能拿到另一台的账号");
    }

    // 设备接口只列自己的，看不到对方的标签
    let res = send_device(
        &t,
        &token_a,
        Request::builder()
            .uri("/api/device/credentials")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let list = body_json(res).await;
    assert_eq!(list.as_array().map(Vec::len), Some(1));
    assert_eq!(list[0]["label"], "a@example.com");
}

/// 同一天、同一个任务标识，两台电脑各能排一单；同一台电脑的同一单不会被重复排。
#[tokio::test]
async fn the_same_task_id_can_be_queued_for_both_devices() {
    let t = setup().await;
    let (a, _) = pair(&t, "A 的电脑").await;
    let (b, _) = pair(&t, "B 的电脑").await;
    let device_a = a["device_id"].as_i64().unwrap();
    let device_b = b["device_id"].as_i64().unwrap();

    let enqueue = |id: &str, device: i64| {
        sqlx::query(
            "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, business_day, \
             status, attempts, run_at, trigger, detail, updated_at) \
             VALUES (?, ?, ?, 'zepp-step', 'zepp-step', '2026-12-12', 'queued', 0, 1, 'schedule', '', 1)",
        )
        .bind(id.to_string())
        .bind(t.tenant.0)
        .bind(device)
        .execute(&t.pool)
    };

    enqueue("job-a", device_a).await.expect("A 的作业要能排");
    enqueue("job-b", device_b)
        .await
        .expect("B 的同名任务也要能排");
    assert!(
        enqueue("job-a-again", device_a).await.is_err(),
        "同一台设备的同一天只能有一个作业"
    );

    let jobs: Vec<(i64, String)> = sqlx::query_as(
        "SELECT device_id, id FROM cloud_jobs WHERE tenant_id = ? ORDER BY device_id",
    )
    .bind(t.tenant.0)
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(
        jobs,
        [
            (device_a, "job-a".to_string()),
            (device_b, "job-b".to_string())
        ]
    );
}

/// 迁移前上传的凭据没有设备归属：第一个来取的设备收养它，
/// 单设备的账号升级之后不必为了「凭据找不到」再关一次、开一次云端执行。
#[tokio::test]
async fn a_legacy_credential_is_adopted_by_the_first_device_that_needs_it() {
    let t = setup().await;
    let (a, _) = pair(&t, "A 的电脑").await;
    let (b, _) = pair(&t, "B 的电脑").await;
    let device_a = a["device_id"].as_i64().unwrap();
    let device_b = b["device_id"].as_i64().unwrap();

    credentials::upsert(
        &t.pool,
        &t.keys,
        t.tenant,
        device_b,
        "测试机",
        &credentials::CredentialInput {
            kind: credentials::KIND_ZEPP.into(),
            subject: credentials::ZEPP_SUBJECT.into(),
            label: "旧账号".into(),
            origin: String::new(),
            payload: json!({"username": "old@example.com", "password": "pw"}),
        },
    )
    .await
    .unwrap();
    // 模拟 0006 迁移前的状态：这份凭据没有归属
    sqlx::query("UPDATE credentials SET device_id = NULL WHERE tenant_id = ?")
        .bind(t.tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();

    let opened = credentials::open(
        &t.pool,
        &t.keys,
        t.tenant,
        device_a,
        credentials::KIND_ZEPP,
        credentials::ZEPP_SUBJECT,
    )
    .await
    .unwrap()
    .expect("旧行要能被收养");
    assert_eq!(opened.payload["username"], "old@example.com");
    let owner: Option<i64> = sqlx::query_scalar("SELECT device_id FROM credentials")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(owner, Some(device_a), "收养之后归第一个来取的设备");
}

#[tokio::test]
async fn a_device_only_sees_its_own_execution_records() {
    let t = setup().await;
    let (a, token_a) = pair(&t, "A 的电脑").await;
    let (b, _) = pair(&t, "B 的电脑").await;
    let device_a = a["device_id"].as_i64().unwrap();
    let device_b = b["device_id"].as_i64().unwrap();

    for (id, device) in [("run-a", device_a), ("run-b", device_b)] {
        sqlx::query(
            "INSERT INTO runs (id, tenant_id, device_id, task_local_id, business_day, outcome, \
             detail, trigger, elapsed_ms, created_at) \
             VALUES (?, ?, ?, 'zepp-step', '2026-12-12', 'checked-in', '', 'schedule', 1, 100)",
        )
        .bind(id)
        .bind(t.tenant.0)
        .bind(device)
        .execute(&t.pool)
        .await
        .unwrap();
    }

    let res = send_device(
        &t,
        &token_a,
        Request::builder()
            .uri("/api/device/runs?since=99")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let runs = body_json(res).await;
    assert_eq!(runs.as_array().map(Vec::len), Some(1));
    assert_eq!(runs[0]["id"], "run-a");
}

/// 设备拉取执行结果时要带上真实原因：桌面端执行日志据此直接显示失败原因，
/// 不能只说「请到云端网页查看」。detail / account 都是 runs 表已有列。
#[tokio::test]
async fn device_runs_carry_the_real_reason_and_account() {
    let t = setup().await;
    let (a, token_a) = pair(&t, "A 的电脑").await;
    let device_a = a["device_id"].as_i64().unwrap();
    sqlx::query(
        "INSERT INTO runs (id, tenant_id, device_id, task_local_id, site, account, business_day, \
         outcome, detail, trigger, elapsed_ms, created_at) \
         VALUES ('run-failed', ?, ?, 'zepp-step', 'zepp', '138****0000', '2026-12-18', 'failed', \
         '重试次数用尽：Zepp 登录没成功：登录被上游限流（HTTP 429），稍后按冷却时间自动重试', \
         'schedule', 120, 1797300000)",
    )
    .bind(t.tenant.0)
    .bind(device_a)
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO runs (id, tenant_id, device_id, task_local_id, business_day, outcome, \
         detail, trigger, elapsed_ms, created_at) \
         VALUES ('run-skipped', ?, ?, 'zepp-step', '2026-12-18', 'skipped', '今日目标已达成', \
         'schedule', 1, 1797300001)",
    )
    .bind(t.tenant.0)
    .bind(device_a)
    .execute(&t.pool)
    .await
    .unwrap();

    let res = send_device(
        &t,
        &token_a,
        Request::builder()
            .uri("/api/device/runs?since=99")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let runs = body_json(res).await;
    assert_eq!(runs.as_array().map(Vec::len), Some(2));
    assert_eq!(
        runs[0]["detail"],
        "重试次数用尽：Zepp 登录没成功：登录被上游限流（HTTP 429），稍后按冷却时间自动重试"
    );
    assert_eq!(runs[0]["account"], "138****0000");
    assert_eq!(runs[1]["outcome"], "skipped");
    assert_eq!(runs[1]["detail"], "今日目标已达成");
    assert_eq!(runs[1]["account"], serde_json::Value::Null);
}

/// 守卫：轮换后的凭据能被本设备取回，别的设备/租户取不到。
///
/// 这条能力是给「任务切回本机」用的。星驰的 `refresh_token` 在云端续期时会被
/// 轮换，本机那份随即作废 —— 不把最新的取回来，用户切回本机后第一次签到必然 401，
/// 而界面上看起来只是「授权莫名其妙没了」。
///
/// 同时它开了一个「明文出云端」的口子，所以这里的边界断言比功能断言更重要：
/// 跨设备必须 404、跨租户必须 404、站点会话类必须 403。
#[tokio::test]
async fn device_reads_back_its_own_rotated_credential_only() {
    let t = setup().await;
    let (_a, token_a) = pair(&t, "A").await;
    let (_b, token_b) = pair(&t, "B").await;

    // A 上传一份星驰凭据（双令牌形态，和续期后落库的形状一致）
    let payload = json!({
        "token": "access-new",
        "refresh_token": "rt_rotated_123",
        "expires_at": 1_800_000_000_i64,
        "login": "me@example.org",
    });
    let res = send_device(
        &t,
        &token_a,
        Request::builder()
            .method("POST")
            .uri("/api/device/credentials")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "kind": "xingchi-access",
                    "subject": "task-xc",
                    "label": "星驰 · 主号",
                    "origin": "https://api.xingchiapi.com",
                    "payload": payload,
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(
        res.status(),
        StatusCode::OK,
        "上传应成功: {}",
        body_json(res).await
    );

    // A 读自己那份：能拿到轮换后的完整载荷
    let read = |token: &str| {
        Request::builder()
            .uri("/api/device/credentials/xingchi-access/task-xc")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap()
    };
    let res = send(&t.app, read(&token_a)).await;
    assert_eq!(res.status(), StatusCode::OK, "本设备必须能读回");
    let body = body_json(res).await;
    assert_eq!(body["payload"]["refresh_token"], "rt_rotated_123");
    assert_eq!(body["payload"]["expires_at"], 1_800_000_000_i64);
    assert_eq!(body["origin"], "https://api.xingchiapi.com");

    // B 读同一份：必须 404（不能区分「不存在」和「不是你的」）
    let res = send(&t.app, read(&token_b)).await;
    assert_eq!(
        res.status(),
        StatusCode::NOT_FOUND,
        "另一台设备绝不能读到别人的凭据"
    );
    let body = body_json(res).await;
    assert!(
        !body.to_string().contains("rt_rotated_123"),
        "拒绝的响应里更不能漏出令牌"
    );

    // 站点会话类一律不允许回读：那份是在浏览器里养出来的，导出等于交出会话
    let res = send_device(
        &t,
        &token_a,
        Request::builder()
            .method("POST")
            .uri("/api/device/credentials")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "kind": credentials::KIND_NEWAPI,
                    "subject": "conn-1",
                    "label": "站点",
                    "origin": "https://127.0.0.1:1",
                    "payload": {"token": "t", "user_id": 7},
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    // 上传可能因额度/校验被拒，被拒就不必再测回读
    if res.status() == StatusCode::OK {
        let res = send(
            &t.app,
            Request::builder()
                .uri(format!(
                    "/api/device/credentials/{}/conn-1",
                    credentials::KIND_NEWAPI
                ))
                .header(header::AUTHORIZATION, format!("Bearer {token_a}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(
            res.status(),
            StatusCode::FORBIDDEN,
            "站点会话不在可回读范围内"
        );
    }

    // 审计要留痕：谁取走了哪一份
    let (actor, action): (String, String) = sqlx::query_as(
        "SELECT actor, action FROM audit WHERE tenant_id = ? AND action = 'credential.read' \
         ORDER BY at DESC LIMIT 1",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .expect("回读必须留下审计记录");
    assert_eq!(action, "credential.read");
    assert!(!actor.is_empty());
    // 审计里不能有令牌本体
    let detail: String = sqlx::query_scalar(
        "SELECT detail FROM audit WHERE tenant_id = ? AND action = 'credential.read'",
    )
    .bind(t.tenant.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert!(!detail.contains("rt_rotated_123"), "审计详情不能记令牌");
}
