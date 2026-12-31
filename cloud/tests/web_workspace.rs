//! 工作台会话、跨设备关联、触发与异常确认。
mod device_common;
use device_common::*;

async fn request(
    t: &TestApp,
    cookie: &str,
    path: &str,
    payload: Value,
    expected: StatusCode,
) -> Value {
    let req = Request::builder().uri(path).header(header::COOKIE, cookie);
    let req = if payload.is_null() {
        req.body(Body::empty())
    } else {
        req.method("POST")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(payload.to_string()))
    };
    let res = send(&t.app, req.unwrap()).await;
    let status = res.status();
    let value = body_json(res).await;
    assert_eq!(status, expected, "{path} {value}");
    if !status.is_success() {
        assert!(value["error"].is_string());
    }
    value
}

async fn session(t: &TestApp) -> (String, String) {
    let token = auth::create_session(&t.pool, t.tenant, "test")
        .await
        .unwrap();
    let csrf = auth::random_token(16);
    (format!("tb_session={token}; tb_csrf={csrf}"), csrf)
}

#[tokio::test]
async fn workspace_exposes_trial_only_after_policy_is_enabled() {
    use timerbox_cloud::{membership, settings, trial};

    let t = setup().await;
    let (cookie, _) = session(&t).await;
    let path = "/web/workspace";
    let old = request(&t, &cookie, path, Value::Null, StatusCode::OK).await;
    assert!(old["membership"]["trial"].is_null());
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    trial::configure(&t.pool, "admin", trial::Policy::default(), now)
        .await
        .unwrap();
    let value = request(&t, &cookie, path, Value::Null, StatusCode::OK).await;
    assert_eq!(value["membership"]["trial"]["state"], "eligible");
    assert_eq!(value["membership"]["entitlements"]["cloud_tasks"], 0);
}

#[tokio::test]
async fn workspace_matches_execution_binding_without_returning_its_id() {
    let t = setup().await;
    let (cookie, _) = session(&t).await;
    let (device, token) = pair(&t, "甲").await;
    let id = device["device_id"].as_i64().unwrap();
    let mut row = task("同名", 1);
    row["kind"] = json!("xingchi-checkin");
    row["connection_local_id"] = json!("current-binding");
    assert_eq!(
        send_device(&t, &token, snapshot(json!([row])))
            .await
            .status(),
        StatusCode::OK
    );
    for key in ["current-binding", "old-binding"] {
        sqlx::query("INSERT INTO runs(id,tenant_id,device_id,task_local_id,business_day,outcome,trigger,created_at,balance_json)
            VALUES(?,?,?,'task-1','2026-12-20','checked-in','web',123,?)")
            .bind(if key == "current-binding" { "new" } else { "old" }).bind(t.tenant.0).bind(id)
            .bind(json!({"binding_id":key,"balance":{"remaining_quota":5}}).to_string())
            .execute(&t.pool).await.unwrap();
    }
    let data = request(&t, &cookie, "/web/workspace", Value::Null, StatusCode::OK).await;
    assert!(!data.to_string().contains("-binding"));
    assert_eq!(data["runs"].as_array().unwrap().len(), 2);
    for run in data["runs"].as_array().unwrap() {
        assert_eq!(run["current_binding"], run["id"] == "new");
    }
}

#[tokio::test]
async fn workspace_receipts_are_scoped_and_ack_is_idempotent() {
    let t = setup().await;
    let (cookie, csrf) = session(&t).await;
    request(
        &t,
        "",
        "/web/workspace",
        Value::Null,
        StatusCode::UNAUTHORIZED,
    )
    .await;
    let other = auth::create_tenant(&t.pool, "b@example.com", "password-123", false)
        .await
        .unwrap();
    for name in ["甲", "乙"] {
        let (device, token) = pair(&t, name).await;
        let id = device["device_id"].as_i64().unwrap();
        if name == "甲" {
            let input = json!({"kind":credentials::KIND_ZEPP,"subject":credentials::ZEPP_SUBJECT,
                "label":"甲账号","payload":{"username":"a@example.com","password":"hidden-value"}});
            let req = Request::builder()
                .method("POST")
                .uri("/api/device/credentials")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(input.to_string()))
                .unwrap();
            assert_eq!(send_device(&t, &token, req).await.status(), StatusCode::OK);
        }
        let mut row = task(name, 1);
        row["schedule"]["extra"] = json!("hidden-value");
        assert_eq!(
            send_device(&t, &token, snapshot(json!([row])))
                .await
                .status(),
            StatusCode::OK
        );
        sqlx::query("INSERT INTO runs(id,tenant_id,device_id,task_local_id,business_day,outcome,detail,trigger,created_at,balance_json)
            VALUES(?,?,?,'task-1','2026-12-20','failed','Bearer hidden-value','web',123,?)")
            .bind(name).bind(t.tenant.0).bind(id)
            .bind(json!({"balance":{"credits":{"remaining":0,"at":"hidden-value"}},"secret":"hidden-value"}).to_string())
            .execute(&t.pool).await.unwrap();
        sqlx::query("INSERT INTO cloud_jobs(id,tenant_id,device_id,task_local_id,kind,business_day,status,run_at,trigger,updated_at)
            VALUES(?,?,?,'task-1','zepp-step','2026-12-20','failed',123,'web',123)")
            .bind(name).bind(t.tenant.0).bind(id).execute(&t.pool).await.unwrap();
    }
    sqlx::query(
        "UPDATE tasks SET web_source_schedule='hidden-value',schedule_version=9 WHERE name='甲'",
    )
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO runs(id,tenant_id,task_local_id,business_day,outcome,trigger,created_at) VALUES('hidden-value',?,'task-1','2026-12-20','failed','web',124)").bind(other.0).execute(&t.pool).await.unwrap();
    let ack = json!({"_csrf":csrf,"items":[{"kind":"run","id":"甲"},{"kind":"job","id":"乙"},{"kind":"run","id":"hidden-value"}]});
    for count in [2, 0] {
        assert_eq!(
            request(&t, &cookie, "/web/issues/ack", ack.clone(), StatusCode::OK).await["acked"],
            count
        );
    }
    let data = request(&t, &cookie, "/web/workspace", Value::Null, StatusCode::OK).await;
    assert!(!data.to_string().contains("hidden-value"));
    for k in ["runs", "jobs"] {
        let list = data[k].as_array().unwrap();
        assert_eq!(list.len(), 2);
        for row in list {
            assert_eq!(row["name"], row["id"]);
            assert_eq!(
                row["acked_at"].is_number(),
                row["id"] == if k == "runs" { "甲" } else { "乙" }
            );
        }
    }
    assert_eq!(data["runs"][0]["balance"]["credits"]["remaining"], 0.0);
    assert_eq!(data["runs"][0]["outcome"], "失败");
    assert_eq!(data["runs"][0]["cloud"], true);
    for task in data["tasks"].as_array().unwrap() {
        if task["name"] == "甲" {
            assert_eq!(task["credential_index"], 0);
            assert_eq!(task["device"], data["creds"][0]["device"]);
            assert!(!data["creds"][0]["fingerprint"].as_str().unwrap().is_empty());
        } else {
            assert_eq!(task.get("credential_index"), Some(&Value::Null));
        }
    }
    let first = data["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["name"] == "甲")
        .unwrap();
    assert_eq!(first["expected"], 9);
    assert_eq!(first["overridden"], true);
    assert_eq!(first["times"], json!(["08:30"]));
    assert_eq!(first["weekdays"], json!([1]));
    assert!(first["next_run_at"].as_i64().unwrap() > chrono::Utc::now().timestamp());
    assert!(data["membership"]["tier"].is_string());
    assert_eq!(data["bindings"]["devices"], 2);
}

#[tokio::test]
async fn trigger_deduplicates_and_command_belongs_to_session() {
    let t = setup().await;
    let (cookie, csrf) = session(&t).await;
    let (device, token) = pair(&t, "设备").await;
    let id = &device["device_id"];
    let mut cloud = task("云端", 1);
    cloud["executor"] = json!("cloud");
    cloud["local_id"] = json!("remote");
    assert_eq!(
        send_device(&t, &token, snapshot(json!([task("本机", 1), cloud])))
            .await
            .status(),
        StatusCode::OK
    );
    let payload = json!({"_csrf":csrf,"device":id,"task":"task-1"});
    let mut bad = payload.clone();
    bad["_csrf"] = json!("bad");
    request(&t, &cookie, "/web/trigger", bad, StatusCode::FORBIDDEN).await;
    let post = || request(&t, &cookie, "/web/trigger", payload.clone(), StatusCode::OK);
    let (a, b) = tokio::join!(post(), post());
    assert_eq!(a["command_id"], b["command_id"]);
    assert_ne!(a["status"], b["status"]);
    let path = format!("/web/commands/{}", a["command_id"].as_str().unwrap());
    let command = request(&t, &cookie, &path, Value::Null, StatusCode::OK).await;
    assert_eq!(command["status"], "pending");
    let data = request(&t, &cookie, "/web/workspace", Value::Null, StatusCode::OK).await;
    assert_eq!(data["commands"], json!([command]));
    let other = auth::create_tenant(&t.pool, "b@example.com", "password-123", false)
        .await
        .unwrap();
    let other_cookie = format!(
        "tb_session={}; tb_csrf={csrf}",
        auth::create_session(&t.pool, other, "test").await.unwrap()
    );
    request(&t, &other_cookie, &path, Value::Null, StatusCode::NOT_FOUND).await;
    request(
        &t,
        &other_cookie,
        "/web/trigger",
        payload.clone(),
        StatusCode::NOT_FOUND,
    )
    .await;
    let result = request(
        &t,
        &cookie,
        "/web/trigger",
        json!({"_csrf":csrf,"device":id,"task":"remote"}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(result["kind"], "cloud");
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM commands")
            .fetch_one(&t.pool)
            .await
            .unwrap(),
        1
    );
}
