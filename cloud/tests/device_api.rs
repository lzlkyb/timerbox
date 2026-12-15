//! 设备链路：配对、令牌隔离、快照替换、网页触发（脚手架见 device_common）。

mod device_common;
use device_common::*;

#[tokio::test]
async fn pair_code_is_single_use_and_token_is_hashed() {
    let t = setup().await;
    let code = device::new_pairing_code(&t.pool, t.tenant).await.unwrap();
    let form = |c: &str| {
        Request::builder()
            .method("POST")
            .uri("/api/device/pair")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"code": c, "name": "测试机"}).to_string()))
            .unwrap()
    };
    let res = send(&t.app, form(&code)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    let token = body["token"].as_str().unwrap();
    assert_eq!(token.len(), 64);
    assert_eq!(body["device_id"].as_i64(), Some(1));

    // 同一个码不能用第二次
    let res = send(&t.app, form(&code)).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let row: (String,) = sqlx::query_as("SELECT token_hash FROM devices")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_ne!(row.0, token);
    assert_eq!(row.0.len(), 64);
}

/// 设备令牌只能看自己租户：B 的结果与命令，A 一概读不到。
#[tokio::test]
async fn device_token_cannot_cross_tenants() {
    let t = setup().await;
    let b = auth::create_tenant(&t.pool, "b@example.com", "password-123", false)
        .await
        .unwrap();
    let (_, token_a) = pair(&t, "A 的电脑").await;

    sqlx::query(
        "INSERT INTO runs (id, tenant_id, task_local_id, business_day, outcome, detail, trigger, \
         elapsed_ms, created_at) VALUES ('run-b', ?, 'b-task', '2026-12-12', 'checked-in', '', \
         'manual', 1, 1)",
    )
    .bind(b.0)
    .execute(&t.pool)
    .await
    .unwrap();
    let device_b: (i64,) = sqlx::query_as(
        "INSERT INTO devices (tenant_id, name, token_hash, created_at) \
         VALUES (?, 'B 的电脑', 'b-token-hash', 1) RETURNING id",
    )
    .bind(b.0)
    .fetch_one(&t.pool)
    .await
    .unwrap();
    device::enqueue(&t.pool, b, device_b.0, "b-task")
        .await
        .unwrap();

    let res = send_device(
        &t,
        &token_a,
        Request::builder()
            .uri("/api/device/runs")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await, json!([]));

    // 心跳只取自己的命令（B 的命令不属于 A 的设备）
    let res = send_device(
        &t,
        &token_a,
        Request::builder()
            .method("POST")
            .uri("/api/device/heartbeat")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let body = body_json(res).await;
    assert_eq!(body["commands"].as_array().unwrap().len(), 0);

    // 伪造别人的命令 id 也回执不了
    let res = send_device(
        &t,
        &token_a,
        Request::builder()
            .method("POST")
            .uri("/api/device/commands/b-task")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"status": "done"}).to_string()))
            .unwrap(),
    )
    .await;
    let body = body_json(res).await;
    assert_eq!(body["ok"], json!(false));
}

#[tokio::test]
async fn snapshot_replaces_deletes_and_respects_updated_at() {
    let t = setup().await;
    let (paired, token) = pair(&t, "A 的电脑").await;
    let device_id = paired["device_id"].as_i64().unwrap();

    let res = send_device(&t, &token, snapshot(json!([task("旧名字", 100)]))).await;
    assert_eq!(res.status(), StatusCode::OK);

    // 更新：更新的 updated_at 覆盖名字，同时删掉快照里没有的任务
    let res = send_device(&t, &token, snapshot(json!([task("新名字", 200)]))).await;
    assert_eq!(res.status(), StatusCode::OK);

    let rows: Vec<(String, i64)> =
        sqlx::query_as("SELECT name, updated_at FROM tasks WHERE tenant_id = ? AND device_id = ?")
            .bind(t.tenant.0)
            .bind(device_id)
            .fetch_all(&t.pool)
            .await
            .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "新名字");

    // 更旧的快照不能把名字改回去
    let res = send_device(&t, &token, snapshot(json!([task("更旧", 50)]))).await;
    assert_eq!(res.status(), StatusCode::OK);
    let name: (String,) = sqlx::query_as("SELECT name FROM tasks WHERE tenant_id = ?")
        .bind(t.tenant.0)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(name.0, "新名字");

    // 空快照 = 清空这台设备的任务
    let res = send_device(&t, &token, snapshot(json!([]))).await;
    assert_eq!(res.status(), StatusCode::OK);
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tasks WHERE tenant_id = ?")
        .bind(t.tenant.0)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(count.0, 0);
}

#[tokio::test]
async fn cloud_executor_requires_cloud_capable() {
    let t = setup().await;
    let (_, token) = pair(&t, "A 的电脑").await;
    let mut body = task("需要浏览器", 100);
    body["executor"] = json!("cloud");
    body["cloud_capable"] = json!(false);

    let res = send_device(&t, &token, snapshot(json!([body]))).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let detail = body_json(res).await;
    assert!(detail["error"].as_str().unwrap().contains("不能由云端执行"));
}

/// 网页触发 → 桌面端心跳取走 → 回执；同一任务一分钟内不重复排队。
#[tokio::test]
async fn web_trigger_reaches_the_device_once() {
    let t = setup().await;
    let (paired, token) = pair(&t, "A 的电脑").await;
    let device_id = paired["device_id"].as_i64().unwrap();
    send_device(&t, &token, snapshot(json!([task("刷步", 100)]))).await;

    let (session, csrf) = login(&t).await;
    let trigger = |task_id: &str| {
        Request::builder()
            .method("POST")
            .uri("/trigger")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(
                header::COOKIE,
                format!("tb_session={session}; tb_csrf={csrf}"),
            )
            .body(Body::from(format!(
                "device={device_id}&task={task_id}&_csrf={csrf}"
            )))
            .unwrap()
    };
    let res = send(&t.app, trigger("task-1")).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    // 立刻再点一次：不重复排队
    let res = send(&t.app, trigger("task-1")).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);

    let res = send_device(
        &t,
        &token,
        Request::builder()
            .method("POST")
            .uri("/api/device/heartbeat")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let body = body_json(res).await;
    let commands = body["commands"].as_array().unwrap();
    assert_eq!(commands.len(), 1);
    let id = commands[0]["id"].as_str().unwrap();
    assert_eq!(commands[0]["task"], "task-1");

    let res = send_device(
        &t,
        &token,
        Request::builder()
            .method("POST")
            .uri(format!("/api/device/commands/{id}"))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"status": "done", "detail": "成功 1 个"}).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(body_json(res).await["ok"], json!(true));

    // 再心跳：没有待执行的了
    let res = send_device(
        &t,
        &token,
        Request::builder()
            .method("POST")
            .uri("/api/device/heartbeat")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        body_json(res).await["commands"].as_array().unwrap().len(),
        0
    );

    // 刚执行完又点一次：60 秒窗口内仍不重复排队，避免同一业务日跑两遍
    let res = send(&t.app, trigger("task-1")).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    let res = send_device(
        &t,
        &token,
        Request::builder()
            .method("POST")
            .uri("/api/device/heartbeat")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        body_json(res).await["commands"].as_array().unwrap().len(),
        0
    );
}

#[tokio::test]
async fn revoked_device_is_rejected_immediately() {
    let t = setup().await;
    let (paired, token) = pair(&t, "A 的电脑").await;
    let device_id = paired["device_id"].as_i64().unwrap();

    assert!(
        device::revoke(&t.pool, t.tenant, device_id, "a@example.com")
            .await
            .unwrap()
    );
    let res = send_device(
        &t,
        &token,
        Request::builder()
            .uri("/api/device/runs")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    // 原因要回 JSON：桌面端只读 `error` 字段，用户才知道是这台电脑被吊销了
    assert_eq!(
        body_json(res).await,
        json!({"error": "设备令牌无效或已吊销"})
    );
}

/// 设备鉴权的 `last_seen_at` 写节流：60 秒内的重复心跳只读，超过阈值才刷新。
#[tokio::test]
async fn last_seen_at_is_throttled_but_refreshed_after_a_minute() {
    let t = setup().await;
    let (paired, token) = pair(&t, "节流机").await;
    let device_id = paired["device_id"].as_i64().unwrap();

    let before: Option<i64> = sqlx::query_scalar("SELECT last_seen_at FROM devices WHERE id = ?")
        .bind(device_id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(before, None);

    assert!(
        device::authenticate(&t.pool, &token)
            .await
            .unwrap()
            .is_some()
    );
    let first: Option<i64> = sqlx::query_scalar("SELECT last_seen_at FROM devices WHERE id = ?")
        .bind(device_id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    let first = first.expect("首次鉴权应写入 last_seen_at");

    // 立刻再来一次：60 秒内不该重复写
    assert!(
        device::authenticate(&t.pool, &token)
            .await
            .unwrap()
            .is_some()
    );
    let again: Option<i64> = sqlx::query_scalar("SELECT last_seen_at FROM devices WHERE id = ?")
        .bind(device_id)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(again, Some(first), "60 秒内不该重复写 last_seen_at");

    // 把时间拨旧超过阈值：下一次鉴权要刷新
    sqlx::query("UPDATE devices SET last_seen_at = ? WHERE id = ?")
        .bind(first - 61)
        .bind(device_id)
        .execute(&t.pool)
        .await
        .unwrap();
    assert!(
        device::authenticate(&t.pool, &token)
            .await
            .unwrap()
            .is_some()
    );
    let refreshed: Option<i64> =
        sqlx::query_scalar("SELECT last_seen_at FROM devices WHERE id = ?")
            .bind(device_id)
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert!(refreshed.unwrap() > first - 61, "超过 60 秒应刷新");
}

/// 心跳遇到只有过期命令时：仍要把它标成 expired，且不投给设备。
#[tokio::test]
async fn heartbeat_expires_stale_commands_and_delivers_nothing() {
    let t = setup().await;
    let (paired, token) = pair(&t, "过期命令机").await;
    let device_id = paired["device_id"].as_i64().unwrap();
    let old = chrono::Utc::now().timestamp() - 700;
    sqlx::query(
        "INSERT INTO commands (id, tenant_id, device_id, task_local_id, created_at) \
         VALUES ('c-expired', ?, ?, 't', ?)",
    )
    .bind(t.tenant.0)
    .bind(device_id)
    .bind(old)
    .execute(&t.pool)
    .await
    .unwrap();

    let auth = device::authenticate(&t.pool, &token)
        .await
        .unwrap()
        .unwrap();
    assert!(
        device::take_commands(&t.pool, &auth)
            .await
            .unwrap()
            .is_empty()
    );
    let status: String = sqlx::query_scalar("SELECT status FROM commands WHERE id = 'c-expired'")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(status, "expired");
}
