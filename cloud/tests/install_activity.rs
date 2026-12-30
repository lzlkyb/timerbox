mod common;
use common::*;
use timerbox_cloud::{bjtime, install_activity::summary};

fn event() -> Value {
    json!({"batch":uuid::Uuid::new_v4().to_string(),"day":bjtime::today().to_string(),
        "first":{"platform":"windows","version":"0.9.0","week":true,"month":true},
        "login":"guest","automatic":false})
}
async fn submit(app: &Router, event: &Value) -> StatusCode {
    let r = send(
        app,
        Request::post("/api/installation/activity")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(event.to_string()))
            .unwrap(),
    )
    .await;
    assert!(r.headers().get(header::SET_COOKIE).is_none());
    r.status()
}
#[tokio::test]
async fn no_session_retries_and_login_upgrades_count_once() {
    let t = setup().await;
    let a = event();
    for _ in 0..3 {
        assert_eq!(submit(&t.app, &a).await, 204);
    }
    assert_eq!(submit(&t.app, &event()).await, 204);
    let mut change = event();
    change["first"] = Value::Null;
    change["previous"] = json!("guest");
    change["login"] = json!("unknown");
    assert_eq!(submit(&t.app, &change).await, 204);
    let s = summary(&t.pool, true).await.unwrap();
    assert_eq!(
        (s.active, s.guest, s.unknown, s.ratio.as_str()),
        (2, 1, 1, "0.0%")
    );
    change["batch"] = event()["batch"].clone();
    change["previous"] = json!("unknown");
    change["login"] = json!("signed");
    change["automatic"] = json!(true);
    for _ in 0..2 {
        assert_eq!(submit(&t.app, &change).await, 204);
    }
    let s = summary(&t.pool, true).await.unwrap();
    assert_eq!(
        (s.active, s.guest, s.automatic, s.unknown, s.week, s.month),
        (2, 1, 1, 0, 2, 2)
    );
    assert_eq!(s.ratio, "50.0%");
    assert_eq!(s.platforms, "windows 2");
    assert_eq!(s.versions, "0.9.0 2");
    assert_eq!(s.days.len(), 30);
    assert_eq!(s.days[29].active, 2);
    assert_eq!(s.days[28].height, 0);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM install_receipts WHERE length(digest)=32")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(count, 4);
    let now = chrono::Utc::now().timestamp();
    for (hours, expected) in [(71, 4_i64), (73, 0)] {
        timerbox_cloud::retention::prune(&t.pool, now + hours * 3600)
            .await
            .unwrap();
        let receipts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM install_receipts")
            .fetch_one(&t.pool)
            .await
            .unwrap();
        assert_eq!(receipts, expected);
        assert_eq!(summary(&t.pool, true).await.unwrap().active, 2);
    }
}
#[tokio::test]
async fn rejects_out_of_order_malformed_oversize_and_disabled() {
    let t = setup().await;
    let mut e = event();
    e["first"] = Value::Null;
    e["previous"] = json!("guest");
    e["login"] = json!("signed");
    assert_eq!(submit(&t.app, &e).await, 409);
    e["previous"] = json!("signed");
    e["login"] = json!("guest");
    assert_eq!(submit(&t.app, &e).await, 400);
    for (key, v) in [
        ("day", "2000-01-01"),
        ("day", "2222-01-01"),
        ("batch", "bad"),
    ] {
        let mut e = event();
        e[key] = json!(v);
        assert_eq!(submit(&t.app, &e).await, 400);
    }
    let mut e = event();
    e["first"]["version"] = json!("bad");
    assert_eq!(submit(&t.app, &e).await, 400);
    e["email"] = json!("unexpected");
    assert_eq!(submit(&t.app, &e).await, 422);
    e["batch"] = json!("x".repeat(513));
    assert_eq!(submit(&t.app, &e).await, 413);
    let mut state = AppState::new(t.pool.clone(), Keyring::new([7u8; 32]), t.cfg.clone());
    state.install_counts = false;
    assert_eq!(submit(&web::router(state), &event()).await, 404);
    assert_eq!(summary(&t.pool, false).await.unwrap().active, 0);
}
