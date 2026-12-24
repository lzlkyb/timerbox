//! 云端异常忽略确认（P1）：POST /api/app/issues/ack 幂等落库、按租户校验归属，
//! dashboard / runs / jobs 的每项追加 `acked_at`（旧服务端无该键，旧客户端忽略）。

mod device_common;
use device_common::*;

async fn post_json(t: &TestApp, token: &str, path: &str, body: Value) -> Response<Body> {
    let req = Request::builder()
        .method("POST")
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    send_device(t, token, req).await
}

async fn get_json(t: &TestApp, token: &str, path: &str) -> Value {
    let req = Request::builder().uri(path).body(Body::empty()).unwrap();
    let res = send_device(t, token, req).await;
    assert_eq!(res.status(), StatusCode::OK);
    body_json(res).await
}

async fn seed_run(t: &TestApp, tenant: TenantId, id: &str, outcome: &str) {
    sqlx::query(
        "INSERT INTO runs (id, tenant_id, device_id, task_local_id, business_day, outcome, detail, trigger, created_at) \
         VALUES (?, ?, NULL, 'zepp-step', '2026-12-24', ?, '测试异常', 'schedule', 1800000000)",
    )
    .bind(id)
    .bind(tenant.0)
    .bind(outcome)
    .execute(&t.pool)
    .await
    .unwrap();
}

async fn seed_job(t: &TestApp, tenant: TenantId, id: &str, status: &str) {
    sqlx::query(
        "INSERT INTO cloud_jobs (id, tenant_id, device_id, task_local_id, kind, business_day, status, attempts, run_at, trigger, detail, updated_at) \
         VALUES (?, ?, NULL, 'zepp-step', 'zepp-step', '2026-12-24', ?, 3, 1800000000, 'schedule', '重试耗尽', 1800000000)",
    )
    .bind(id)
    .bind(tenant.0)
    .bind(status)
    .execute(&t.pool)
    .await
    .unwrap();
}

fn item(kind: &str, id: &str) -> Value {
    json!({ "kind": kind, "id": id })
}

#[tokio::test]
async fn issue_ack_persists_and_shows_up_in_dashboard_and_lists() {
    let t = setup().await;
    let session = auth::create_session(&t.pool, t.tenant, "test")
        .await
        .unwrap();
    seed_run(&t, t.tenant, "r1", "failed").await;
    seed_run(&t, t.tenant, "r2", "needs-auth").await;
    seed_run(&t, t.tenant, "r-ok", "checked-in").await;
    seed_job(&t, t.tenant, "j1", "failed").await;
    seed_job(&t, t.tenant, "j-ok", "done").await;

    // 初始：每条都带 acked_at 键且为 null（旧服务端没有该键）
    let dash = get_json(&t, &session, "/api/app/dashboard").await;
    for key in ["runs", "jobs"] {
        assert!(
            dash[key]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row.get("acked_at").is_some())
        );
        assert!(
            dash[key]
                .as_array()
                .unwrap()
                .iter()
                .all(|row| row["acked_at"].is_null())
        );
    }

    let res = post_json(
        &t,
        &session,
        "/api/app/issues/ack",
        json!({ "items": [item("run", "r1"), item("run", "r1"), item("job", "j1")] }),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["acked"], 2);

    let dash = get_json(&t, &session, "/api/app/dashboard").await;
    let acked_of = |rows: &Value, id: &str| {
        rows.as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap()["acked_at"]
            .clone()
    };
    let r1_at = acked_of(&dash["runs"], "r1");
    assert!(r1_at.as_i64().unwrap() > 0);
    assert!(acked_of(&dash["runs"], "r2").is_null());
    assert!(acked_of(&dash["runs"], "r-ok").is_null());
    assert!(acked_of(&dash["jobs"], "j1").as_i64().unwrap() > 0);
    assert!(acked_of(&dash["jobs"], "j-ok").is_null());

    // 执行记录与调度诊断列表与 dashboard 保持一致（都带 acked_at）
    for key in ["runs", "jobs"] {
        assert_eq!(
            dash[key],
            get_json(&t, &session, &format!("/api/app/{key}")).await
        );
    }

    // 幂等：重复确认不报错、不改变首次确认时间
    let res = post_json(
        &t,
        &session,
        "/api/app/issues/ack",
        json!({ "items": [item("run", "r1"), item("job", "j1")] }),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["acked"], 0);
    let dash = get_json(&t, &session, "/api/app/dashboard").await;
    assert_eq!(acked_of(&dash["runs"], "r1"), r1_at);
}

#[tokio::test]
async fn issue_ack_rejects_bad_requests_and_foreign_records() {
    let t = setup().await;
    let session = auth::create_session(&t.pool, t.tenant, "test")
        .await
        .unwrap();
    seed_run(&t, t.tenant, "r1", "failed").await;
    let other = auth::create_tenant(&t.pool, "b@example.com", "password-123", false)
        .await
        .unwrap();
    seed_run(&t, other, "other-run", "failed").await;
    seed_job(&t, other, "other-job", "failed").await;

    // 未登录
    let res = send(
        &t.app,
        Request::builder()
            .method("POST")
            .uri("/api/app/issues/ack")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({ "items": [item("run", "r1")] }).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 空列表、超上限、非法类型
    for body in [
        json!({ "items": [] }),
        json!({ "items": (0..201).map(|i| item("run", &format!("r{i}"))).collect::<Vec<_>>() }),
        json!({ "items": [item("other", "r1")] }),
    ] {
        let res = post_json(&t, &session, "/api/app/issues/ack", body).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }

    // 其他租户的 run / job：不报错、不落库
    let res = post_json(
        &t,
        &session,
        "/api/app/issues/ack",
        json!({ "items": [item("run", "other-run"), item("job", "other-job"), item("run", "missing")] }),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["acked"], 0);
    let count: (i64,) = sqlx::query_as(
        "SELECT COUNT(*) FROM issue_acks WHERE ref_id IN ('other-run', 'other-job', 'missing')",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(count.0, 0);

    // 本租户的记录照常确认，且不会误伤其他租户数据
    let res = post_json(
        &t,
        &session,
        "/api/app/issues/ack",
        json!({ "items": [item("run", "r1")] }),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["acked"], 1);
    let other_session = auth::create_session(&t.pool, other, "test").await.unwrap();
    let other_dash = get_json(&t, &other_session, "/api/app/dashboard").await;
    assert!(other_dash["runs"][0]["acked_at"].is_null());
    assert!(other_dash["jobs"][0]["acked_at"].is_null());
}
