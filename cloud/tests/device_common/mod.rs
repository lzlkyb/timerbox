//! 设备链路测试：配对、令牌隔离、快照替换、网页触发、吊销。

#![allow(dead_code, unused_imports)]

pub use axum::Router;
pub use axum::body::Body;
pub use axum::http::{Request, Response, StatusCode, header};
pub use http_body_util::BodyExt;
pub use serde_json::{Value, json};
pub use sqlx::SqlitePool;
pub use tower::ServiceExt;

pub use timerbox_cloud::models::TenantId;
pub use timerbox_cloud::{
    auth, config, credentials, crypto::Keyring, db, device, state::AppState, web,
};

pub struct TestApp {
    pub app: Router,
    pub pool: SqlitePool,
    pub tenant: TenantId,
    /// 与线上那台共用的主密钥：解密凭据的用例要它
    pub keys: Keyring,
    pub _dir: tempfile::TempDir,
}

pub async fn setup() -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("timerbox.db");
    let pool = db::connect(&db_path).await.unwrap();
    let tenant = auth::create_tenant(&pool, "a@example.com", "password-123", false)
        .await
        .unwrap();
    let cfg = config::for_tests(db_path, dir.path().join("master.key"));
    let keys = Keyring::new([7u8; 32]);
    let app = web::router(AppState::new(pool.clone(), Keyring::new([7u8; 32]), cfg));
    TestApp {
        app,
        pool,
        tenant,
        keys,
        _dir: dir,
    }
}

pub async fn send(app: &Router, req: Request<Body>) -> Response<Body> {
    app.clone().oneshot(req).await.unwrap()
}

pub fn cookie_value(res: &Response<Body>, name: &str) -> Option<String> {
    res.headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|s| s.split(';').next())
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

pub async fn body_json(res: Response<Body>) -> Value {
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

pub async fn pair(t: &TestApp, name: &str) -> (Value, String) {
    let code = device::new_pairing_code(&t.pool, t.tenant).await.unwrap();
    let res = send(
        &t.app,
        Request::builder()
            .method("POST")
            .uri("/api/device/pair")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({"code": code, "name": name}).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    let token = body["token"].as_str().unwrap().to_string();
    (body, token)
}

pub fn snapshot(tasks: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri("/api/device/snapshot")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json!({"schema": 1, "tasks": tasks}).to_string()))
        .unwrap()
}

pub async fn send_device(t: &TestApp, token: &str, req: Request<Body>) -> Response<Body> {
    let req = {
        let (mut parts, body) = req.into_parts();
        parts.headers.insert(
            header::AUTHORIZATION,
            format!("Bearer {token}").parse().unwrap(),
        );
        Request::from_parts(parts, body)
    };
    send(&t.app, req).await
}

pub async fn login(t: &TestApp) -> (String, String) {
    let res = send(
        &t.app,
        Request::builder()
            .uri("/login")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let csrf = cookie_value(&res, "tb_csrf").unwrap();
    let res = send(
        &t.app,
        Request::builder()
            .method("POST")
            .uri("/login")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, format!("tb_csrf={csrf}"))
            .body(Body::from(format!(
                "email=a@example.com&password=password-123&_csrf={csrf}"
            )))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    let session = cookie_value(&res, "tb_session").unwrap();
    (session, csrf)
}

pub fn task(name: &str, updated_at: i64) -> Value {
    json!({
        "local_id": "task-1",
        "kind": "zepp-step",
        "name": name,
        "executor": "local",
        "enabled": true,
        "schedule": {"times": ["08:30"], "weekdays": [1], "jitter_mins": 0},
        "cloud_capable": true,
        "updated_at": updated_at,
    })
}

/// 云端任务：00:00 且不限星期。
pub fn cloud_task(local_id: &str, kind: &str, connection: Option<&str>) -> Value {
    json!({
        "local_id": local_id,
        "kind": kind,
        "name": local_id,
        "executor": "cloud",
        "enabled": true,
        "schedule": {"times": ["00:00"], "weekdays": [], "jitter_mins": 0},
        "connection_local_id": connection,
        "cloud_capable": true,
        "updated_at": 100,
    })
}

pub async fn upload_credential(t: &TestApp, token: &str, kind: &str, subject: &str) {
    let payload = if kind == credentials::KIND_ZEPP {
        json!({"username": "a", "password": "p"})
    } else {
        json!({"token": "tok", "user_id": 7})
    };
    let res = send_device(
        t,
        token,
        Request::builder()
            .method("POST")
            .uri("/api/device/credentials")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({
                    "kind": kind,
                    "subject": subject,
                    "label": "测试",
                    "origin": "https://127.0.0.1:1",
                    "payload": payload,
                })
                .to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK, "{}", body_json(res).await);
}
