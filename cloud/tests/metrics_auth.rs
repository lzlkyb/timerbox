//! `/metrics` 的访问控制。
//!
//! 三条约束，任何一条被改回去都等于把租户数、设备数、凭据数与失败率公开：
//! 1. 没配 `TIMERBOX_METRICS_TOKEN` → 404（不是 401，也不是放行）；
//! 2. 配了但没带 Bearer → 401；
//! 3. 带错的口令 → 401；只有完全一致才 200。

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use tower::ServiceExt;

mod common;

use timerbox_cloud::{crypto::Keyring, db, state::AppState, web};

/// 造一个只改了 metrics 口令的应用：其余配置走测试默认。
async fn app_with_token(token: Option<&str>) -> (axum::Router, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("timerbox.db");
    let pool = db::connect(&db_path).await.unwrap();
    let mut cfg = timerbox_cloud::config::for_tests(db_path, dir.path().join("master.key"));
    cfg.metrics_token = token.map(str::to_string);
    let app = web::router(AppState::new(pool, Keyring::new([7u8; 32]), cfg));
    (app, dir)
}

fn get(uri: &str, bearer: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().uri(uri);
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    builder.body(Body::empty()).unwrap()
}

async fn status_of(app: &axum::Router, req: Request<Body>) -> (StatusCode, String) {
    let res = app.clone().oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (status, String::from_utf8_lossy(&bytes).to_string())
}

/// 没配口令时不提供端点：回 404，而不是带着数据返回 200，也不是 401 暗示存在。
#[tokio::test]
async fn without_a_token_the_endpoint_does_not_exist() {
    let (app, _dir) = app_with_token(None).await;
    let (status, _) = status_of(&app, get("/metrics", None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // 带上任何口令也一样：端点根本没有注册
    let (status, _) = status_of(&app, get("/metrics", Some("x"))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// 配了口令：不带 → 401；带错 → 401；带对 → 200 且是 Prometheus 文本。
#[tokio::test]
async fn a_configured_token_is_required() {
    let (app, _dir) = app_with_token(Some("metrics-secret")).await;

    let (status, _) = status_of(&app, get("/metrics", None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, _) = status_of(&app, get("/metrics", Some("wrong"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // 前缀正确、长度不同的也要拒掉
    let (status, _) = status_of(&app, get("/metrics", Some("metrics-secr"))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = status_of(&app, get("/metrics", Some("metrics-secret"))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("timerbox_tenants"),
        "期望 Prometheus 文本: {body}"
    );
}

/// 健康检查不能跟着一起被挡：编排器的健康探针不带任何凭据。
#[tokio::test]
async fn healthz_stays_public() {
    let (app, _dir) = app_with_token(Some("metrics-secret")).await;
    let (status, body) = status_of(&app, get("/healthz", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("timerbox-cloud"));
}
