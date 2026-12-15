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
        assert_eq!(job["attempts"], 2);
        assert_eq!(job["run_at"], 1797300120);
        assert!(job.get("tenant_id").is_none());
        let run = find("runs");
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
