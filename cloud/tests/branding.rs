//! 品牌资源：网页端要跟桌面端用同一个标，而且路由真的挂上了。
//!
//! 单独开一个测试文件而不是塞进 isolation：那里测的是租户隔离，
//! 把「浏览器标签有没有图标」混进去会让失败信号变糊。

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use tower::ServiceExt;

use timerbox_cloud::{config, crypto::Keyring, db, state::AppState, web};

async fn app() -> axum::Router {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("timerbox.db");
    let pool = db::connect(&db_path).await.unwrap();
    let cfg = config::for_tests(db_path, dir.path().join("master.key"));
    // dir 在函数返回时会被删：favicon 不查库，先建后删不影响本次请求
    web::router(AppState::new(pool, Keyring::random(), cfg))
}

#[tokio::test]
async fn favicon_route_serves_the_svg() {
    let res = app()
        .await
        .oneshot(
            Request::builder()
                .uri("/favicon.svg")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK, "路由没挂上或中间件拦了");
    assert_eq!(
        res.headers()[header::CONTENT_TYPE],
        "image/svg+xml; charset=utf-8",
        "Content-Type 不对，浏览器会拒绝渲染"
    );
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert!(body.starts_with(b"<svg"), "返回的不是 svg");
    assert!(
        String::from_utf8_lossy(&body).contains("TimerBox — 回环 T"),
        "返回的不是品牌标"
    );
}

#[tokio::test]
async fn pairing_copy_script_is_served_as_same_origin_javascript() {
    let res = app()
        .await
        .oneshot(
            Request::builder()
                .uri("/pairing-copy.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        res.headers()[header::CONTENT_TYPE],
        "text/javascript; charset=utf-8"
    );
    let csp = res.headers()[header::CONTENT_SECURITY_POLICY]
        .to_str()
        .unwrap();
    assert!(csp.contains("script-src 'self'"));
    let body = res.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&body).contains("navigator.clipboard.writeText"));
}

#[test]
fn devices_template_references_the_pairing_copy_script() {
    let template = include_str!("../templates/devices.html");
    assert!(
        template.contains(r#"src="/pairing-copy.js""#),
        "设备页没有加载配对码复制脚本"
    );
}
