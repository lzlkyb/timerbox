//! 云端执行链路测试：New API 签到、Zepp 刷步、账本去重、站点配额、
//! 通知投递、凭据隔离与密钥轮换、注册与账号删除。
//!
//! 上游全部用本机 mock（axum 监听 127.0.0.1 随机端口），测试不碰任何真实站点。

#![allow(dead_code, unused_imports)]

pub use axum::body::Body;
pub use axum::extract::State;
pub use axum::http::{Request, Response, StatusCode, header};
pub use axum::response::IntoResponse;
pub use axum::routing::{get, post};
pub use axum::{Json, Router};
pub use chrono::Timelike;
pub use http_body_util::BodyExt;
pub use serde_json::{Value, json};
pub use sqlx::SqlitePool;
pub use std::sync::{Arc, Mutex};
pub use tower::ServiceExt;

pub use timerbox_cloud::config::{Config, ZeppEndpoints};
pub use timerbox_cloud::crypto::Keyring;
pub use timerbox_cloud::models::TenantId;
pub use timerbox_cloud::{
    auth, credentials, db, device, executor, notify, rotation, settings, state::AppState, web,
};

// ---------- mock 上游 ----------

#[derive(Default)]
pub struct Mock {
    pub checked_in: bool,
    /// 0 表示正常，401 表示登录失效
    pub status_code: u16,
    /// ok | rate | err500 | reject | already
    pub post_mode: String,
    pub posts: u32,
    pub gets: u32,
    pub fake_device: bool,
    pub steps: Option<u64>,
    /// 每个 Zepp 用户各自的步数。多条刷步任务并发执行时，共用一个 `steps`
    /// 会互相覆盖，导致回读校验随机失败。
    pub steps_by_user: std::collections::HashMap<String, u64>,
    /// 登录时分配的 Zepp 用户 ID；首个是 42，之后每个账号递增。
    pub next_user_id: u64,
    /// 模拟「从未绑定过任何设备」的新账号：设备列表为空
    pub no_device: bool,
    /// 已为这个账号绑定了虚拟设备
    pub bound: bool,
    /// 收到过几次绑定虚拟设备的 POST
    pub binds: u32,
}

pub type Shared = Arc<Mutex<Mock>>;

pub fn upstream(shared: Shared) -> Router {
    Router::new()
        .route("/api/user/checkin", get(na_status).post(na_submit))
        .route("/api/user/self", get(na_self))
        .route("/v2/registrations/tokens", post(zp_code))
        .route("/v2/client/login", post(zp_login))
        .route("/v1/device/lists.json", get(zp_devices))
        .route(
            "/users/{id}/devices",
            get(zp_user_devices).post(zp_bind_device),
        )
        .route("/v1/data/band_data.json", get(zp_read).post(zp_write))
        .with_state(shared)
}

pub async fn na_status(State(m): State<Shared>) -> axum::response::Response {
    let mut g = m.lock().unwrap();
    g.gets += 1;
    if g.post_mode == "missing_status" {
        return Json(json!({"success": true, "data": {"quota": 42}})).into_response();
    }
    if g.status_code == 401 {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({"success": false, "message": "未登录且未提供 access token"})),
        )
            .into_response();
    }
    Json(json!({"success": true, "data": {"stats": {"checked_in_today": g.checked_in}}}))
        .into_response()
}

pub async fn na_submit(State(m): State<Shared>) -> axum::response::Response {
    let mut g = m.lock().unwrap();
    g.posts += 1;
    match g.post_mode.as_str() {
        "rate" => (
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, "120")],
            "",
        )
            .into_response(),
        "err500" => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        "reject" => Json(json!({"success": false, "message": "签到已关闭"})).into_response(),
        "already" => Json(json!({"success": false, "message": "今日已签到"})).into_response(),
        _ => {
            g.checked_in = g.post_mode != "delayed";
            Json(json!({
                "success": true,
                "data": {"quota_awarded": 42, "stats": {"checked_in_today": true}}
            }))
            .into_response()
        }
    }
}

pub async fn na_self() -> Json<Value> {
    Json(json!({"success": true, "data": {"quota": 1_000_000, "quota_per_unit": 500_000}}))
}

pub async fn zp_code() -> axum::response::Response {
    (
        StatusCode::SEE_OTHER,
        [(
            header::LOCATION,
            "https://s3-us-west-2.amazonaws.com/hm-registration/successsignin.html?access=abc",
        )],
        "",
    )
        .into_response()
}

pub async fn zp_login(State(m): State<Shared>) -> Json<Value> {
    let mut g = m.lock().unwrap();
    g.next_user_id = if g.next_user_id == 0 {
        42
    } else {
        g.next_user_id + 1
    };
    let uid = g.next_user_id;
    Json(
        json!({"result": "ok", "token_info": {"login_token": "l", "app_token": "app", "user_id": uid}}),
    )
}

pub async fn zp_devices(State(m): State<Shared>) -> Json<Value> {
    let g = m.lock().unwrap();
    if g.no_device {
        return Json(json!({"code": 1, "data": []}));
    }
    let deviceid = if g.bound {
        "DAA1D0C6E83F0273"
    } else if g.fake_device {
        "DA932FFFFE8816E7"
    } else {
        "aa:bb:cc:dd:ee:ff:11"
    };
    let display = if g.bound { "小米手环 2" } else { "手环" };
    Json(json!({"code": 1, "data": [{
        "device_type": 0,
        "deviceid": deviceid,
        "displayName": display
    }]}))
}

/// 绑定虚拟设备：只接受带 apptoken 的 POST，记一次绑定
pub async fn zp_bind_device(
    State(m): State<Shared>,
    axum::extract::Path(_id): axum::extract::Path<String>,
    axum::extract::Json(body): axum::extract::Json<Value>,
) -> Json<Value> {
    let mut g = m.lock().unwrap();
    g.binds += 1;
    assert_eq!(body["deviceType"], 0, "必须是手环类型: {body}");
    if body["deviceId"].as_str() == Some("DAA1D0C6E83F0273") || g.no_device {
        g.bound = true;
    }
    Json(json!({"code": 1}))
}

/// 回读已启用的设备
pub async fn zp_user_devices(State(m): State<Shared>) -> Json<Value> {
    let g = m.lock().unwrap();
    if !g.bound {
        return Json(json!({"items": []}));
    }
    Json(json!({"items": [{
        "deviceId": "DAA1D0C6E83F0273",
        "activeStatus": 1,
        "priority": 1
    }]}))
}

pub async fn zp_write(State(m): State<Shared>, body: String) -> Json<Value> {
    if let Some(pos) = body.find("ttl%5C%22%3A") {
        let rest = &body[pos + 12..];
        if let Some(end) = rest.find("%2C")
            && let Ok(n) = rest[..end].parse::<u64>()
        {
            let mut g = m.lock().unwrap();
            if let Some(uid) = body
                .find("userid=")
                .and_then(|pos| body[pos + 7..].split('&').next())
            {
                g.steps_by_user.insert(uid.to_string(), n);
            }
            g.steps = Some(n);
        }
    }
    Json(json!({"message": "success"}))
}

pub async fn zp_read(
    State(m): State<Shared>,
    axum::extract::Query(q): axum::extract::Query<std::collections::HashMap<String, String>>,
) -> Json<Value> {
    use base64::Engine;
    let g = m.lock().unwrap();
    let steps = q
        .get("userid")
        .and_then(|uid| g.steps_by_user.get(uid))
        .copied()
        .or(g.steps)
        .unwrap_or(0);
    let summary = base64::engine::general_purpose::STANDARD
        .encode(json!({"stp": {"ttl": steps}}).to_string());
    Json(json!({"data": [{"summary": summary}]}))
}

pub async fn spawn(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("http://{addr}")
}

// ---------- 测试脚手架 ----------

pub struct T {
    pub app: Router,
    pub pool: SqlitePool,
    pub tenant: TenantId,
    pub keys: Arc<Keyring>,
    pub cfg: Config,
    pub _dir: tempfile::TempDir,
}

pub async fn setup() -> T {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("timerbox.db");
    let pool = db::connect(&db_path).await.unwrap();
    let tenant = auth::create_tenant(&pool, "a@example.com", "password-123", false)
        .await
        .unwrap();
    // 直接调用与走 HTTP 用同一把主密钥，两边的密文才能互相解开
    let keys = Arc::new(Keyring::new([7u8; 32]));
    let cfg = timerbox_cloud::config::for_tests(db_path, dir.path().join("master.key"));
    let app = web::router(AppState::new(
        pool.clone(),
        Keyring::new([7u8; 32]),
        cfg.clone(),
    ));
    T {
        app,
        pool,
        tenant,
        keys,
        cfg,
        _dir: dir,
    }
}

pub async fn send(app: &Router, req: Request<Body>) -> Response<Body> {
    app.clone().oneshot(req).await.unwrap()
}

pub async fn body_text(res: Response<Body>) -> String {
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).to_string()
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

pub async fn login(t: &T) -> (String, String) {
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
    (cookie_value(&res, "tb_session").unwrap(), csrf)
}

pub fn web_form(session: &str, csrf: &str, uri: &str, body: String) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(
            header::COOKIE,
            format!("tb_session={session}; tb_csrf={csrf}"),
        )
        .body(Body::from(body))
        .unwrap()
}

pub fn device_req(token: &str, req: Request<Body>) -> Request<Body> {
    let (mut parts, body) = req.into_parts();
    parts.headers.insert(
        header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    Request::from_parts(parts, body)
}

pub fn snapshot_task(kind: &str, connection: Option<&str>) -> device::SnapshotTask {
    device::SnapshotTask {
        local_id: format!("{kind}-1"),
        kind: kind.into(),
        name: "测试任务".into(),
        executor: "cloud".into(),
        enabled: true,
        // 00:00 且不限星期：任何时候都算到点
        schedule: json!({"times": ["00:00"], "weekdays": [], "jitter_mins": 0}),
        template_id: None,
        connection_local_id: connection.map(str::to_string),
        cloud_capable: true,
        updated_at: 0,
        timezone: "Asia/Shanghai".into(),
        zepp_account_id: None,
    }
}

/// 这个租户下第一台设备的 id。测试里一般只配一台，够用。
pub async fn device_id_of(t: &T) -> i64 {
    sqlx::query_scalar("SELECT id FROM devices WHERE tenant_id = ? ORDER BY id LIMIT 1")
        .bind(t.tenant.0)
        .fetch_one(&t.pool)
        .await
        .unwrap()
}

pub async fn cloud_device(t: &T, kind: &str, connection: Option<&str>) -> device::DeviceAuth {
    let code = device::new_pairing_code(&t.pool, t.tenant).await.unwrap();
    let paired = device::pair(&t.pool, &code, "测试机")
        .await
        .unwrap()
        .unwrap();
    device::replace_snapshot(&t.pool, &paired.auth, &[snapshot_task(kind, connection)])
        .await
        .unwrap();
    paired.auth
}

pub fn newapi_input(origin: &str) -> credentials::CredentialInput {
    credentials::CredentialInput {
        kind: credentials::KIND_NEWAPI.into(),
        subject: "conn-1".into(),
        label: "主账号".into(),
        origin: origin.into(),
        payload: json!({"token": "tok", "user_id": 7, "identity": "alice"}),
    }
}

pub async fn run_outcomes(t: &T) -> Vec<String> {
    sqlx::query_scalar::<_, String>(
        // 同一秒内的多条记录按写入顺序排，断言才稳定
        "SELECT outcome FROM runs WHERE tenant_id = ? ORDER BY created_at, rowid",
    )
    .bind(t.tenant.0)
    .fetch_all(&t.pool)
    .await
    .unwrap()
}

pub async fn job(t: &T, task: &str) -> (String, String) {
    sqlx::query_as::<_, (String, String)>(
        "SELECT status, detail FROM cloud_jobs WHERE tenant_id = ? AND task_local_id = ?",
    )
    .bind(t.tenant.0)
    .bind(task)
    .fetch_one(&t.pool)
    .await
    .unwrap()
}

pub async fn claim_state(t: &T) -> Option<String> {
    sqlx::query_scalar::<_, String>(
        "SELECT state FROM claims WHERE tenant_id = ? AND item = 'checkin'",
    )
    .bind(t.tenant.0)
    .fetch_optional(&t.pool)
    .await
    .unwrap()
}

pub async fn drop_job(t: &T, task: &str) {
    sqlx::query("DELETE FROM cloud_jobs WHERE tenant_id = ? AND task_local_id = ?")
        .bind(t.tenant.0)
        .bind(task)
        .execute(&t.pool)
        .await
        .unwrap();
}

// ---------- 各链路共用的快速起站 ----------

pub async fn newapi_ready() -> (T, Shared) {
    let t = setup().await;
    let shared: Shared = Arc::new(Mutex::new(Mock::default()));
    let origin = spawn(upstream(shared.clone())).await;
    let dev = cloud_device(&t, "site-checkin", Some("conn-1")).await;
    credentials::upsert(
        &t.pool,
        &t.keys,
        t.tenant,
        dev.device_id,
        "测试机",
        &newapi_input(&origin),
    )
    .await
    .unwrap();
    (t, shared)
}

pub async fn zepp_ready() -> (T, Shared) {
    let mut t = setup().await;
    let shared: Shared = Arc::new(Mutex::new(Mock::default()));
    let origin = spawn(upstream(shared.clone())).await;
    t.cfg.zepp = ZeppEndpoints {
        api_user: origin.clone(),
        account: origin.clone(),
        mifit: origin,
    };
    let dev = cloud_device(&t, "zepp-step", None).await;
    credentials::upsert(
        &t.pool,
        &t.keys,
        t.tenant,
        dev.device_id,
        "测试机",
        &credentials::CredentialInput {
            kind: credentials::KIND_ZEPP.into(),
            subject: executor::ZEPP_SUBJECT.into(),
            label: "zepp@example.com".into(),
            origin: String::new(),
            payload: json!({
                "username": "zepp@example.com",
                "password": "pw",
                "min_step": 5000,
                "max_step": 6000,
                "verify": true
            }),
        },
    )
    .await
    .unwrap();
    (t, shared)
}
