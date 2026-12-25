mod device_common;
use device_common::*;

async fn push(t: &TestApp, token: &str, tasks: Value) {
    let res = send_device(t, token, snapshot(tasks)).await;
    assert_eq!(res.status(), StatusCode::OK, "{:?}", body_json(res).await);
}

async fn fixture() -> (TestApp, String, String, Value, Value) {
    let t = setup().await;
    let (paired, token) = pair(&t, "pc").await;
    let (session, csrf) = login(&t).await;
    let cookie = format!("tb_session={session}; tb_csrf={csrf}");
    let mut task = cloud_task("a", "zepp-step", None);
    task["timezone"] = json!("America/New_York");
    task["schedule"]["extra"] = json!({"keep":true});
    push(&t, &token, json!([task])).await;
    let edit = json!({"device":paired["device_id"],"task":"a","_csrf":csrf,"expected":1,
                      "times":["23:59","08:15","08:15"],"weekdays":[6,0,0]});
    (t, token, cookie, task, edit)
}

async fn post(t: &TestApp, cookie: &str, edit: &Value) -> (StatusCode, Value) {
    let res = send(
        &t.app,
        Request::post("/web/schedule")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, cookie)
            .body(Body::from(edit.to_string()))
            .unwrap(),
    )
    .await;
    let status = res.status();
    let body = body_json(res).await;
    if status.is_success() {
        assert_eq!(body["ok"], true);
    } else {
        assert!(
            body["error"].as_str().is_some_and(|s| !s.is_ascii()),
            "{status} {body}"
        );
    }
    (status, body)
}

async fn row(t: &TestApp) -> (Value, Option<Value>, i64) {
    let (schedule, source, version): (String, Option<String>, i64) = sqlx::query_as(
        "SELECT schedule_json,web_source_schedule,schedule_version FROM tasks WHERE local_id='a'",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    (
        serde_json::from_str(&schedule).unwrap(),
        source.map(|s| serde_json::from_str(&s).unwrap()),
        version,
    )
}

#[tokio::test]
async fn schema_one_replay_preserves_web_times_and_reset_uses_latest_client_fields() {
    let (t, token, cookie, mut task, mut edit) = fixture().await;
    let (status, body) = post(&t, &cookie, &edit).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["schedule_version"], 2);
    assert_eq!(body["overridden"], true);
    let mut effective = task["schedule"].clone();
    effective["times"] = json!(["08:15", "23:59"]);
    effective["weekdays"] = json!([0, 6]);
    assert_eq!(body["schedule"]["times"], effective["times"]);
    assert_eq!(body["schedule"]["weekdays"], effective["weekdays"]);
    push(&t, &token, json!([task])).await;
    assert_eq!(
        row(&t).await,
        (effective.clone(), Some(task["schedule"].clone()), 2)
    );
    let metadata: (String, i64) = sqlx::query_as("SELECT timezone,updated_at FROM tasks")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(metadata, ("America/New_York".into(), 100));

    edit["times"] = json!(["12:05"]);
    edit["expected"] = json!(2);
    assert_eq!(post(&t, &cookie, &edit).await.0, StatusCode::OK);
    task["name"] = json!("重命名");
    task["schedule"]["weekdays"] = json!([1, 2, 3, 4, 5, 6, 0]);
    task["schedule"]["jitter_mins"] = json!(5);
    task.as_object_mut().unwrap().remove("updated_at");
    push(&t, &token, json!([task])).await;
    effective["times"] = edit["times"].clone();
    effective["jitter_mins"] = json!(5);
    assert_eq!(
        row(&t).await,
        (effective, Some(task["schedule"].clone()), 4)
    );
    edit["reset"] = json!(true);
    assert_eq!(post(&t, &cookie, &edit).await.0, StatusCode::CONFLICT);
    edit["expected"] = json!(4);
    assert_eq!(post(&t, &cookie, &edit).await.1["overridden"], false);
    assert_eq!(row(&t).await, (task["schedule"].clone(), None, 5));
}

#[tokio::test]
async fn stale_snapshot_cannot_clear_override_but_client_edit_timezone_and_handoff_can() {
    let (t, token, cookie, mut task, mut edit) = fixture().await;
    for (field, value) in [
        ("times", json!(["16:00"])),
        ("weekdays", json!([1, 2])),
        ("timezone", json!("Asia/Shanghai")),
        ("executor", json!("local")),
    ] {
        edit["expected"] = json!(row(&t).await.2);
        assert_eq!(post(&t, &cookie, &edit).await.0, StatusCode::OK);
        if matches!(field, "times" | "weekdays") {
            task["schedule"][field] = value;
        } else {
            task[field] = value;
        }
        task["updated_at"] = json!(99);
        push(&t, &token, json!([task])).await;
        assert!(row(&t).await.1.is_some());
        task["updated_at"] = json!(100);
        push(&t, &token, json!([task])).await;
        let (current, source, _) = row(&t).await;
        assert_eq!(current, task["schedule"]);
        assert!(source.is_none());
    }
    assert_eq!(post(&t, &cookie, &edit).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn concurrent_edits_have_one_winner_and_deleted_tasks_leave_no_override() {
    let (t, token, cookie, task, edit) = fixture().await;
    let mut other = edit.clone();
    other["times"] = json!(["01:30"]);
    let (a, b) = tokio::join!(post(&t, &cookie, &edit), post(&t, &cookie, &other));
    let mut statuses = [a.0, b.0];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    push(&t, &token, json!([])).await;
    assert_eq!(post(&t, &cookie, &edit).await.0, StatusCode::NOT_FOUND);
    push(&t, &token, json!([task])).await;
    assert_eq!(row(&t).await, (task["schedule"].clone(), None, 1));
    assert_eq!(post(&t, &cookie, &edit).await.0, StatusCode::OK);
    assert!(
        device::revoke(
            &t.pool,
            t.tenant,
            edit["device"].as_i64().unwrap(),
            "a@example.com"
        )
        .await
        .unwrap()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM tasks")
            .fetch_one(&t.pool)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn rejects_invalid_and_unauthorized_requests_without_writing() {
    let (t, _, cookie, task, edit) = fixture().await;
    assert_eq!(post(&t, "", &edit).await.0, StatusCode::UNAUTHORIZED);
    for (key, value, status) in [
        ("_csrf", json!("wrong"), 403),
        ("device", json!(42), 404),
        ("expected", json!(1.2), 400),
        ("times", json!([]), 400),
        ("times", json!(["24:00"]), 400),
        ("times", json!(["09:60"]), 400),
        ("weekdays", json!([]), 400),
        ("weekdays", json!([7]), 400),
    ] {
        let mut bad = edit.clone();
        bad[key] = value;
        assert_eq!(post(&t, &cookie, &bad).await.0.as_u16(), status);
    }
    assert_eq!(row(&t).await, (task["schedule"].clone(), None, 1));
}

#[tokio::test]
async fn editing_releases_only_unstarted_jobs_and_hides_extra_fields() {
    let (t, _, cookie, _, edit) = fixture().await;
    for (id, attempts) in [("waiting", 0), ("retry", 1)] {
        sqlx::query("INSERT INTO cloud_jobs(id,tenant_id,device_id,task_local_id,kind,business_day,status,run_at,trigger,updated_at,slot,attempts)
          VALUES(?,?,?,'a','zepp-step','2026-12-20','queued',123,'schedule',123,?,?)")
            .bind(id).bind(t.tenant.0).bind(edit["device"].as_i64().unwrap()).bind(500+attempts).bind(attempts).execute(&t.pool).await.unwrap();
        sqlx::query("INSERT INTO cloud_usage_reservations(tenant_id,job_id,day_start,day_end,reserved_at) VALUES(?,?,100,200,123)")
            .bind(t.tenant.0).bind(id).execute(&t.pool).await.unwrap();
    }
    let (status, result) = post(&t, &cookie, &edit).await;
    assert_eq!(status, StatusCode::OK);
    assert!(result["schedule"].get("extra").is_none());
    let released: Vec<String> = sqlx::query_scalar(
        "SELECT job_id FROM cloud_usage_reservations WHERE released_at IS NOT NULL",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    assert_eq!(released, ["waiting"]);
}
