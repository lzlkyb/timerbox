//! 账号密码登录与换长期令牌：请求形状必须在「真的发出 HTTP 请求」这层验证。
//!
//! 要守住的两件事：
//!
//! 1. 登录只发 `{username, password}`，密码不出现在别的地方；
//! 2. 换长期令牌必须带 `Authorization: Bearer <短期令牌>` 和 `New-Api-User: <uid>`。
//!    New API 缺了后者会按未登录处理，回到「明明刚登录，却申不到令牌」的死路 ——
//!    这正是本地代码看着对、真站点上却失败的那类问题。

use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

use timerbox_cloud::newapi_login::{self, LoginAuth, Strategy};

/// 一次请求的记录：路径 + 头 + body。
#[derive(Clone, Debug)]
struct Seen {
    path: String,
    headers: HeaderMap,
    body: Value,
}

type Log = Arc<Mutex<Vec<Seen>>>;

async fn recorder() -> (String, Log) {
    let seen: Log = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route(
            "/api/user/login",
            post(
                |State(seen): State<Log>, headers: HeaderMap, Json(body): Json<Value>| async move {
                    seen.lock().unwrap().push(Seen {
                        path: "/api/user/login".into(),
                        headers,
                        body: body.clone(),
                    });
                    Json(json!({
                        "success": true,
                        "data": {
                            "access_token": "short-lived-token",
                            "user": { "id": 42, "username": "me@example.org" }
                        }
                    }))
                },
            ),
        )
        .route(
            "/api/user/token",
            get(|State(seen): State<Log>, headers: HeaderMap| async move {
                seen.lock().unwrap().push(Seen {
                    path: "/api/user/token".into(),
                    headers,
                    body: Value::Null,
                });
                Json(json!({"success": true, "data": "long-lived-token"}))
            }),
        )
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (origin, seen)
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

fn header<'a>(seen: &'a Seen, name: &str) -> &'a str {
    seen.headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

#[tokio::test]
async fn token_strategy_logs_in_then_issues_long_lived_token() {
    let (origin, seen) = recorder().await;
    let auth = newapi_login::bind_at(
        &client(),
        &origin,
        "me@example.org",
        "pw-123",
        Strategy::Token,
    )
    .await
    .expect("绑定应当成功");

    assert_eq!(auth.strategy(), Some(Strategy::Token));
    assert_eq!(auth.token, "long-lived-token");
    assert_eq!(auth.user_id, 42);
    assert!(auth.secret.is_empty(), "token 策略不该留下密码");
    assert_eq!(auth.login, "me@example.org");

    let log = seen.lock().unwrap();
    assert_eq!(log.len(), 2, "应当恰好两次请求：登录 + 换令牌");

    // ① 登录：只有账号密码两个字段
    let login = &log[0];
    assert_eq!(login.path, "/api/user/login");
    assert_eq!(login.body["username"], json!("me@example.org"));
    assert_eq!(login.body["password"], json!("pw-123"));

    // ② 换令牌：两个身份头缺一不可
    let issue = &log[1];
    assert_eq!(issue.path, "/api/user/token");
    assert_eq!(
        header(issue, "authorization"),
        "Bearer short-lived-token",
        "换令牌必须带短期令牌"
    );
    assert_eq!(
        header(issue, "new-api-user"),
        "42",
        "缺 New-Api-User 会被上游按未登录处理"
    );
}

#[tokio::test]
async fn password_strategy_keeps_no_token_and_returns_identity() {
    let (origin, saw) = recorder().await;
    let auth = newapi_login::bind_at(
        &client(),
        &origin,
        "me@example.org",
        "pw-123",
        Strategy::Password,
    )
    .await
    .expect("绑定应当成功");

    assert_eq!(auth.strategy(), Some(Strategy::Password));
    assert!(auth.token.is_empty(), "password 策略不该存长期令牌");
    assert_eq!(auth.user_id, 42);
    // 密码由上层填进 secret，这里必须是空的，避免明文混进结构体被误存
    assert!(auth.secret.is_empty());

    // 只登录了一次，没有去申请长期令牌
    let log = saw.lock().unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].path, "/api/user/login");
}

#[tokio::test]
async fn password_strategy_can_log_in_again_for_each_run() {
    let (origin, seen) = recorder().await;
    let fresh = newapi_login::refresh_at(&client(), &origin, "me@example.org", "pw-123")
        .await
        .expect("应当能重新登录");
    assert_eq!(fresh, "short-lived-token");
    assert_eq!(seen.lock().unwrap().len(), 1);
}

/// 守卫：登录接口被人机验证挡住时，必须给出「改用浏览器授权」这种可操作的提示，
/// 而不是把 400 当成网络失败让用户反复重试。
#[tokio::test]
async fn captcha_blocked_login_reports_actionable_error() {
    let app = Router::new().route(
        "/api/user/login",
        post(|| async {
            (
                axum::http::StatusCode::BAD_REQUEST,
                Json(json!({"success": false, "message": "turnstile verification failed"})),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let err = newapi_login::bind_at(&client(), &origin, "a@b.c", "pw", Strategy::Token)
        .await
        .expect_err("应当失败");
    let text = format!("{err:#}");
    assert!(
        text.contains("人机验证"),
        "应当提示改走浏览器授权，实际是：{text}"
    );
}

#[tokio::test]
async fn wrong_password_reports_business_error() {
    let app = Router::new().route(
        "/api/user/login",
        post(|| async {
            Json(json!({"success": false, "message": "用户名或密码错误，或用户已被封禁"}))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let err = newapi_login::bind_at(&client(), &origin, "a@b.c", "wrong", Strategy::Token)
        .await
        .expect_err("应当失败");
    assert!(format!("{err:#}").contains("账号或密码不正确"));
}

/// 老格式凭据（`uid:令牌` 挤在一个字段里）也要能直接执行，否则升级后老账号全部失效。
#[test]
fn legacy_payload_still_resolves_bearer() {
    let auth = LoginAuth::from_payload(&json!({"token": "42:abcdef"}));
    assert_eq!(auth.user_id, 0, "老格式没有单独存 uid");
    assert_eq!(auth.bearer(), "abcdef");
}
