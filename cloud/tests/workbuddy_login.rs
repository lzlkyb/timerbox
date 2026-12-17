//! WorkBuddy 计费接口的身份头与登录协议。
//!
//! 这两件事都必须在「真的发出 HTTP 请求」这一层验证：只带 `Bearer` 的请求在本地
//! 看起来发出了，上游却会直接挡成 401 —— 而那正是用户「填了令牌还是登不上」的
//! 真实原因。所以这里起一个真的服务器，把收到的头原样断言。

use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::json;
use std::sync::{Arc, Mutex};
use timerbox_cloud::daily::{Api, Site, State as SiteState, WorkbuddyAuth};

const STATUS: &str = "/v2/billing/meter/checkin-activity-status";

/// 起一个只回签到状态的 mock 站点，并记录它收到的每个请求头。
async fn recorder() -> (String, Arc<Mutex<Vec<HeaderMap>>>) {
    let seen: Arc<Mutex<Vec<HeaderMap>>> = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route(
            STATUS,
            post(
                |State(seen): State<Arc<Mutex<Vec<HeaderMap>>>>, headers: HeaderMap| async move {
                    seen.lock().unwrap().push(headers);
                    Json(json!({"code":0,"data":{"active":true,"today_checked_in":false}}))
                },
            ),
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

/// 计费接口要 `Bearer` + `X-User-Id` + `X-Domain` + 桌面 UA，缺一个都会被挡。
/// 上游靠 `X-User-Id` 定位账号、靠 `X-Domain` 选后端，所以这不是可选头。
#[tokio::test]
async fn request_carries_user_id_domain_and_desktop_ua() {
    let (origin, seen) = recorder().await;
    let auth = WorkbuddyAuth {
        token: "tok".into(),
        uid: "27".into(),
        domain: "www.workbuddy.ai".into(),
        enterprise_id: "ent-9".into(),
        ..WorkbuddyAuth::default()
    };
    let api = Api::with_auth(Site::WorkbuddyAi, client(), "tok", auth).at_origin(&origin);
    assert_eq!(api.status().await, SiteState::Ready);

    let got = seen.lock().unwrap().pop().expect("应当收到一次请求");
    assert_eq!(got["authorization"], "Bearer tok");
    assert_eq!(got["x-user-id"], "27");
    assert_eq!(got["x-domain"], "www.workbuddy.ai");
    assert_eq!(got["x-enterprise-id"], "ent-9");
    assert_eq!(got["x-tenant-id"], "ent-9");
    assert_eq!(got["user-agent"], "WorkBuddy");
}

/// 手工填的裸令牌没有 uid / domain：`X-Domain` 退回站点登录域，
/// 且不能凭空造一个 `X-User-Id`。这样旧凭据至少打到正确后端，
/// 再由 401 告诉用户该去重新登录，而不是静默打错地方。
#[tokio::test]
async fn bare_token_falls_back_to_the_site_login_domain() {
    let (origin, seen) = recorder().await;
    let api = Api::new(Site::Workbuddy, client(), "bare-token").at_origin(&origin);
    let _ = api.status().await;

    let got = seen.lock().unwrap().pop().expect("应当收到一次请求");
    assert_eq!(got["x-domain"], "www.codebuddy.cn");
    assert!(got.get("x-user-id").is_none(), "没有 uid 就不该带这个头");
    assert!(got.get("x-enterprise-id").is_none());
}

/// 星驰走完全不同的协议：不能被塞上 WorkBuddy 的身份头。
#[tokio::test]
async fn other_sites_get_no_workbuddy_headers() {
    let seen: Arc<Mutex<Vec<HeaderMap>>> = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route(
            "/api/v1/user/checkin",
            axum::routing::get(
                |State(seen): State<Arc<Mutex<Vec<HeaderMap>>>>, headers: HeaderMap| async move {
                    seen.lock().unwrap().push(headers);
                    Json(json!({"code":0,"data":{"enabled":true,"claimed_today":false}}))
                },
            ),
        )
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let api = Api::new(Site::Xingchi, client(), "xc-token").at_origin(&origin);
    let _ = api.status().await;

    let got = seen.lock().unwrap().pop().expect("应当收到一次请求");
    assert_eq!(got["authorization"], "Bearer xc-token");
    assert!(got.get("x-user-id").is_none());
    assert!(got.get("x-domain").is_none());
    assert_ne!(
        got.get("user-agent").map(|v| v.as_bytes()),
        Some(b"WorkBuddy".as_slice())
    );
}

/// 登录地址校验：上游返回的 `authUrl` 会被交给系统浏览器打开，
/// 不校验就等于允许上游指定任意 URL。
#[test]
fn login_url_must_stay_on_the_official_origin() {
    use timerbox_cloud::workbuddy_login::validate_login_url_for_tests as check;

    let good = "https://www.workbuddy.ai/login?platform=workbuddy-ai&state=abc";
    assert!(check(good, "abc", Site::WorkbuddyAi).is_ok());

    for bad in [
        // 换域名就是钓鱼入口
        "https://evil.example.com/login?platform=workbuddy-ai&state=abc",
        // 明文
        "http://www.workbuddy.ai/login?platform=workbuddy-ai&state=abc",
        // state 对不上
        "https://www.workbuddy.ai/login?platform=workbuddy-ai&state=other",
        // 重复 state 想绕过比较
        "https://www.workbuddy.ai/login?platform=workbuddy-ai&state=abc&state=x",
        // 路径不对
        "https://www.workbuddy.ai/admin?platform=workbuddy-ai&state=abc",
        // 带端口
        "https://www.workbuddy.ai:8443/login?platform=workbuddy-ai&state=abc",
        // 带用户信息
        "https://u:p@www.workbuddy.ai/login?platform=workbuddy-ai&state=abc",
    ] {
        assert!(check(bad, "abc", Site::WorkbuddyAi).is_err(), "{bad}");
    }
}

/// 简直了（标准 New API）要 `Bearer 令牌` + `New-Api-User: uid`，两个缺一不可。
/// 少了 `New-Api-User` 上游会按未登录处理，签到请求会被直接挡成 401。
#[tokio::test]
async fn jianzhile_carries_bearer_and_new_api_user() {
    let seen: Arc<Mutex<Vec<HeaderMap>>> = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route(
            "/api/user/checkin",
            axum::routing::get(
                |State(seen): State<Arc<Mutex<Vec<HeaderMap>>>>, headers: HeaderMap| async move {
                    seen.lock().unwrap().push(headers);
                    Json(json!({"success":true,"data":{"stats":{"checked_in_today":false}}}))
                },
            ),
        )
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // 执行器传进来的是 `uid:令牌` 形式，Api 必须自己把它拆开。
    let api = Api::new(Site::Jianzhile, client(), "42:long-lived").at_origin(&origin);
    assert_eq!(api.status().await, SiteState::Ready);

    let got = seen.lock().unwrap().pop().expect("应当收到一次请求");
    assert_eq!(
        got["authorization"], "Bearer long-lived",
        "Bearer 里只能是令牌，不能带 uid"
    );
    assert_eq!(got["new-api-user"], "42", "缺 New-Api-User 会被判成未登录");
    // New API 不认 WorkBuddy 那套身份头
    assert!(got.get("x-user-id").is_none());
    assert!(got.get("x-domain").is_none());
}

/// 读积分余额：个人账号走 `/billing/meter/get-user-resource-summary`（路径不带 /v2），
/// 请求要带对身份头与桌面 UA；企业账号改走 `/v2/billing/meter/get-enterprise-user-usage`
/// 并带企业头，否则个人接口对子账号返回空 Packages，会被误报成 0。
#[tokio::test]
async fn credits_balance_reads_personal_and_enterprise_shapes() {
    type Seen = Arc<Mutex<Vec<(String, HeaderMap)>>>;
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route(
            "/billing/meter/get-user-resource-summary",
            post(|State(seen): State<Seen>, headers: HeaderMap| async move {
                seen.lock().unwrap().push(("personal".into(), headers));
                Json(json!({"code":0,"data":{"Packages":[
                    {"CycleRemainCapacity":"120.5","CapacityUnit":"credits"},
                    {"CycleRemainCapacity":"79.5","CapacityUnit":"credits"}
                ]}}))
            }),
        )
        .route(
            "/v2/billing/meter/get-enterprise-user-usage",
            post(|State(seen): State<Seen>, headers: HeaderMap| async move {
                seen.lock().unwrap().push(("enterprise".into(), headers));
                Json(json!({"code":0,"data":{"limitNum":1000,"credit":250}}))
            }),
        )
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    // 个人账号
    let auth = WorkbuddyAuth {
        token: "tok".into(),
        uid: "27".into(),
        domain: "www.workbuddy.cn".into(),
        ..WorkbuddyAuth::default()
    };
    let api = Api::with_auth(Site::Workbuddy, client(), "tok", auth).at_origin(&origin);
    assert_eq!(api.credits_left().await, Some(200.0));
    let (kind, got) = seen.lock().unwrap().pop().unwrap();
    assert_eq!(kind, "personal");
    assert_eq!(got["authorization"], "Bearer tok");
    assert_eq!(got["x-user-id"], "27");
    assert_eq!(got["x-domain"], "www.workbuddy.cn");
    assert_eq!(got["user-agent"], "WorkBuddy");

    // 企业账号：带 enterpriseId 时改调企业用量接口
    let auth = WorkbuddyAuth {
        token: "tok".into(),
        uid: "27".into(),
        domain: "www.workbuddy.cn".into(),
        enterprise_id: "ent-1".into(),
        ..WorkbuddyAuth::default()
    };
    let api = Api::with_auth(Site::Workbuddy, client(), "tok", auth).at_origin(&origin);
    assert_eq!(api.credits_left().await, Some(750.0));
    let (kind, got) = seen.lock().unwrap().pop().unwrap();
    assert_eq!(kind, "enterprise");
    assert_eq!(got["x-enterprise-id"], "ent-1");
    assert_eq!(got["x-tenant-id"], "ent-1");
}
