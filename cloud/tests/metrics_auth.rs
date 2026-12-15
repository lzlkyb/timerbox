//! `/metrics` 的访问控制。
//!
//! 三条约束，任何一条被改回去都等于把租户数、设备数、凭据数与失败率公开：
//! 1. 没配 `TIMERBOX_METRICS_TOKEN` → 404（不是 401，也不是放行）；
//! 2. 配了但没带 Bearer → 401；
//! 3. 带错的口令 → 401；只有完全一致才 200。

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use sqlx::SqlitePool;
use tower::ServiceExt;

mod common;

use timerbox_cloud::{crypto::Keyring, db, state::AppState, web};

/// 造一个只改了 metrics 口令的应用：其余配置走测试默认。
async fn app_with_token(token: Option<&str>) -> (axum::Router, SqlitePool, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("timerbox.db");
    let pool = db::connect(&db_path).await.unwrap();
    let mut cfg = timerbox_cloud::config::for_tests(db_path, dir.path().join("master.key"));
    cfg.metrics_token = token.map(str::to_string);
    let app = web::router(AppState::new(pool.clone(), Keyring::new([7u8; 32]), cfg));
    (app, pool, dir)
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
    let (app, _pool, _dir) = app_with_token(None).await;
    let (status, _) = status_of(&app, get("/metrics", None)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // 带上任何口令也一样：端点根本没有注册
    let (status, _) = status_of(&app, get("/metrics", Some("x"))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// 配了口令：不带 → 401；带错 → 401；带对 → 200 且是 Prometheus 文本。
#[tokio::test]
async fn a_configured_token_is_required() {
    let (app, _pool, _dir) = app_with_token(Some("metrics-secret")).await;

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
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = timerbox_cloud::config::for_tests(dir.path().join("db"), dir.path().join("key"));
    cfg.metrics_token = Some("metrics-secret".into());
    let pool = db::connect(&cfg.db).await.unwrap();
    let state = std::sync::Arc::new(AppState::new(pool, Keyring::new([7; 32]), cfg));
    let app = web::router(AppState::clone(&state));
    // 数据库已连接但没有执行器时必须报警。
    assert_eq!(
        status_of(&app, get("/healthz", None)).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
    let metrics = || status_of(&app, get("/metrics", Some("metrics-secret")));
    assert!(
        metrics()
            .await
            .1
            .contains(r#"timerbox_worker_up{worker="scheduler"} 0"#)
    );
    let service = tokio::spawn(timerbox_cloud::workers::run(state.clone()));
    let limit = std::time::Duration::from_secs(5);
    tokio::time::timeout(limit, async {
        while status_of(&app, get("/healthz", None)).await.0 != StatusCode::OK {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let (status, body) = status_of(&app, get("/healthz", None)).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("timerbox-cloud"));
    assert!(!body.contains("scheduler"));
    assert!(
        metrics()
            .await
            .1
            .contains(r#"timerbox_worker_up{worker="scheduler"} 1"#)
    );
    state.workers.stop();
    tokio::time::timeout(limit, service).await.unwrap().unwrap();
    assert_eq!(
        status_of(&app, get("/healthz", None)).await.0,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test]
async fn scheduler_metrics_count_due_jobs_and_first_attempt_delays() {
    let (app, pool, _dir) = app_with_token(Some("metrics-secret")).await;
    sqlx::raw_sql(
        "INSERT INTO tenants(email,password_hash,created_at) VALUES('t','x',0);
        INSERT INTO devices(tenant_id,name,token_hash,created_at) VALUES(1,'d','x',0);
        WITH RECURSIVE seq(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM seq WHERE i<21)
        INSERT INTO cloud_jobs(id,tenant_id,device_id,task_local_id,kind,business_day,run_at,
            updated_at,scheduled_at,started_at,attempts,status)
        SELECT i,1,1,i,'zepp-step',date('now'),unixepoch()-i,unixepoch(),
            unixepoch()-i,unixepoch(),CASE WHEN i=21 THEN 2 ELSE 1 END,
            CASE WHEN i=21 THEN 'queued' ELSE 'done' END FROM seq;",
    )
    .execute(&pool)
    .await
    .unwrap();
    let (_, text) = status_of(&app, get("/metrics", Some("metrics-secret"))).await;
    assert!(text.lines().any(|line| line == "timerbox_jobs_due 1"));
    assert!(
        text.lines()
            .any(|line| line == "timerbox_start_delay_p95_seconds 19")
    );
    assert!(text.contains("timerbox_oldest_due_seconds "));
}

/// 抓取很频繁时不该每次都跑整表聚合：短 TTL 内复用上一份文本。
#[tokio::test]
async fn metrics_are_cached_within_the_ttl() {
    let (app, pool, _dir) = app_with_token(Some("metrics-secret")).await;
    let (status, first) = status_of(&app, get("/metrics", Some("metrics-secret"))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(first.contains("timerbox_tenants 0"), "{first}");

    sqlx::query(
        "INSERT INTO tenants (email, password_hash, is_admin, plan, created_at) \
         VALUES ('new@example.com', 'x', 0, 'invite', 0)",
    )
    .execute(&pool)
    .await
    .unwrap();

    let (status, second) = status_of(&app, get("/metrics", Some("metrics-secret"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(second, first, "TTL 内应返回缓存的同一份文本");
    assert!(second.contains("timerbox_tenants 0"));
}
