use super::*;
use crate::{credentials::CredentialInput, daily::Site, device};
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::{get, post},
};
use serde_json::json;
use std::sync::Mutex;

#[tokio::test]
async fn scheduled_accounts_run_independently_and_recheck_only() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = crate::config::for_tests(dir.path().join("db"), dir.path().join("key"));
    let pool = crate::db::connect(&cfg.db).await.unwrap();
    let tenant = auth::create_tenant(&pool, "test@example.org", "password-123", false)
        .await
        .unwrap();
    let keys = Keyring::new([1; 32]);
    let code = device::new_pairing_code(&pool, tenant).await.unwrap();
    let dev = device::pair(&pool, &code, "测试机")
        .await
        .unwrap()
        .unwrap()
        .auth;
    let writes = Arc::new(Mutex::new(Vec::<String>::new()));
    let mut app = Router::new();
    let mut tasks = Vec::new();
    for site in [Site::Workbuddy, Site::Xingchi] {
        let reads = writes.clone();
        let status = move |headers: HeaderMap| async move {
            let token = headers["authorization"].to_str().unwrap();
            if token.ends_with("expired") {
                return (StatusCode::UNAUTHORIZED, Json(json!({})));
            }
            let done = token.ends_with("good") && reads.lock().unwrap().iter().any(|s| s == token);
            let data = match site {
                Site::Workbuddy => json!({"active":true,"today_checked_in":done}),
                Site::Xingchi => json!({"enabled":true,"claimed_today":done}),
            };
            (StatusCode::OK, Json(json!({"code":0,"data":data})))
        };
        let count = writes.clone();
        let claim = move |headers: HeaderMap| async move {
            let token = headers["authorization"].to_str().unwrap();
            assert!(token.contains(site.id()));
            count.lock().unwrap().push(token.into());
            Json(json!({"code":0}))
        };
        app = match site {
            Site::Workbuddy => app
                .route("/v2/billing/meter/checkin-activity-status", post(status))
                .route("/v2/billing/meter/daily-checkin", post(claim)),
            Site::Xingchi => app.route("/api/v1/user/checkin", get(status).post(claim)),
        };
        for alias in ["good", "expired", "pending"] {
            let id = format!("{}-{alias}", site.id());
            let input = CredentialInput {
                kind: site.credential().into(),
                subject: id.clone(),
                label: alias.into(),
                origin: site.origin().into(),
                payload: json!({"token":format!("mock-{id}")}),
            };
            credentials::upsert(&pool, &keys, tenant, dev.device_id, "test", &input)
                .await
                .unwrap();
            tasks.push(device::SnapshotTask {
                local_id: id,
                kind: site.kind().into(),
                name: alias.into(),
                executor: "cloud".into(),
                enabled: true,
                schedule: json!({"times":["00:00"]}),
                template_id: None,
                connection_local_id: None,
                cloud_capable: true,
                updated_at: 0,
                timezone: "Asia/Shanghai".into(),
            });
        }
    }
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    cfg.daily_mock = Some(format!("http://{}", socket.local_addr().unwrap()));
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    device::replace_snapshot(&pool, &dev, &tasks).await.unwrap();
    assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 6);
    assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 0);
    for job in recent_jobs(&pool, tenant, 10).await.unwrap() {
        assert!(!job.detail.contains("mock-"));
        let expected = if job.task_local_id.ends_with("good") {
            "done"
        } else if job.task_local_id.ends_with("expired") {
            "needs_auth"
        } else {
            "uncertain"
        };
        assert_eq!(job.status, expected, "{} {}", job.task_local_id, job.detail);
    }
    assert_eq!(writes.lock().unwrap().len(), 4);
    sqlx::query("DELETE FROM cloud_jobs")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(tick(&pool, &keys, &cfg).await.unwrap(), 6);
    assert_eq!(writes.lock().unwrap().len(), 4);
}
