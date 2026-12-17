//! 隔离测试：租户 A 绝不能看到租户 B 的任何业务数据。
//!
//! 这类测试的价值在「以后」：多租户代码最怕的是某次改动少写了一个
//! `WHERE tenant_id = ?`。这里把每个读接口都交叉验证一遍。

use axum::Router;
use axum::body::Body;
use axum::http::{Request, Response, StatusCode, header};
use http_body_util::BodyExt;
use sqlx::SqlitePool;
use tower::ServiceExt;

use timerbox_cloud::models::TenantId;
use timerbox_cloud::repo::TenantRepo;
use timerbox_cloud::{auth, config, crypto::Keyring, db, state::AppState, web};

struct TestApp {
    app: Router,
    pool: SqlitePool,
    _dir: tempfile::TempDir,
}

async fn setup() -> TestApp {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("timerbox.db");
    let pool = db::connect(&db_path).await.unwrap();
    let cfg = config::for_tests(db_path, dir.path().join("master.key"));
    let state = AppState::new(pool.clone(), Keyring::random(), cfg);
    let app = web::router(state);
    TestApp {
        app,
        pool,
        _dir: dir,
    }
}

fn request(method: &str, uri: &str) -> axum::http::request::Builder {
    Request::builder().method(method).uri(uri)
}

async fn send(app: &Router, req: Request<Body>) -> Response<Body> {
    app.clone().oneshot(req).await.unwrap()
}

fn cookie_value(res: &Response<Body>, name: &str) -> Option<String> {
    res.headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|s| s.split(';').next())
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

async fn body_text(res: Response<Body>) -> String {
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    String::from_utf8_lossy(&bytes).to_string()
}

async fn login(app: &Router, email: &str, password: &str) -> String {
    let res = send(app, request("GET", "/login").body(Body::empty()).unwrap()).await;
    let csrf = cookie_value(&res, "tb_csrf").expect("GET /login 应下发 CSRF Cookie");
    let form = format!("email={email}&password={password}&_csrf={csrf}");
    let res = send(
        app,
        request("POST", "/login")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, format!("tb_csrf={csrf}"))
            .body(Body::from(form))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER, "登录应重定向");
    cookie_value(&res, "tb_session").expect("登录成功应下发会话 Cookie")
}

async fn get_with_session(app: &Router, uri: &str, session: &str) -> Response<Body> {
    send(
        app,
        request("GET", uri)
            .header(header::COOKIE, format!("tb_session={session}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await
}

async fn seed_task(pool: &SqlitePool, tenant: TenantId, local_id: &str, name: &str) {
    sqlx::query(
        "INSERT INTO tasks (tenant_id, local_id, kind, name, schedule_json, executor, enabled, \
         created_at, updated_at) VALUES (?, ?, 'zepp-step', ?, '{}', 'cloud', 1, 1, 1)",
    )
    .bind(tenant.0)
    .bind(local_id)
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
}

async fn seed_run(pool: &SqlitePool, tenant: TenantId, id: &str, site: &str) {
    sqlx::query(
        "INSERT INTO runs (id, tenant_id, task_local_id, site, account, business_day, outcome, \
         detail, trigger, elapsed_ms, created_at) \
         VALUES (?, ?, 't1', ?, 'a***z', '2026-12-12', 'checked-in', '', 'manual', 10, 1)",
    )
    .bind(id)
    .bind(tenant.0)
    .bind(site)
    .execute(pool)
    .await
    .unwrap();
}

/// 数据层：每个读方法都带租户条件。
#[tokio::test]
async fn repository_never_crosses_tenants() {
    let t = setup().await;
    let a = auth::create_tenant(&t.pool, "a@example.com", "password-123", false)
        .await
        .unwrap();
    let b = auth::create_tenant(&t.pool, "b@example.com", "password-123", false)
        .await
        .unwrap();

    seed_task(&t.pool, b, "b-task", "B 的任务").await;
    seed_run(&t.pool, b, "run-b", "b.example").await;
    sqlx::query(
        "INSERT INTO credentials (tenant_id, kind, subject, ciphertext, fingerprint, created_at) \
         VALUES (?, 'newapi-token', 'b.example', X'00', 'deadbeef', 1)",
    )
    .bind(b.0)
    .execute(&t.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO claims (tenant_id, site, account, item, day, state, updated_at) \
         VALUES (?, 'b.example', 'a***z', 'checkin', '2026-12-12', 'settled', 1)",
    )
    .bind(b.0)
    .execute(&t.pool)
    .await
    .unwrap();

    let ra = TenantRepo::new(&t.pool, a);
    let rb = TenantRepo::new(&t.pool, b);

    assert!(ra.tasks().await.unwrap().is_empty(), "A 看不到 B 的任务");
    assert!(ra.runs(50).await.unwrap().is_empty(), "A 看不到 B 的结果");
    assert!(
        ra.credential_ciphertext("newapi-token", "b.example")
            .await
            .unwrap()
            .is_none(),
        "A 拿不到 B 的凭据"
    );
    assert!(
        !ra.has_claim("b.example", "a***z", "checkin", "2026-12-12")
            .await
            .unwrap(),
        "A 看不到 B 的去重账本"
    );
    let ca = ra.counts().await.unwrap();
    assert_eq!((ca.tasks, ca.runs_today, ca.runs_total), (0, 0, 0));

    assert_eq!(rb.tasks().await.unwrap().len(), 1, "B 自己看得到");
    assert_eq!(rb.runs(50).await.unwrap().len(), 1);
    assert!(
        rb.credential_ciphertext("newapi-token", "b.example")
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        rb.has_claim("b.example", "a***z", "checkin", "2026-12-12")
            .await
            .unwrap()
    );
    assert_eq!(rb.counts().await.unwrap().tasks, 1);
}

/// 接口层：拿 A 的会话读不到 B 的结果，看板也只统计自己的。
#[tokio::test]
async fn http_endpoints_are_tenant_scoped() {
    let t = setup().await;
    auth::create_tenant(&t.pool, "a@example.com", "password-123", false)
        .await
        .unwrap();
    let b = auth::create_tenant(&t.pool, "b@example.com", "password-123", false)
        .await
        .unwrap();
    seed_run(&t.pool, b, "run-b", "b.example").await;

    let session = login(&t.app, "a@example.com", "password-123").await;

    let res = get_with_session(&t.app, "/api/runs", &session).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_text(res).await, "[]", "A 的接口里不能出现 B 的结果");

    let res = get_with_session(&t.app, "/api/me", &session).await;
    let me = body_text(res).await;
    assert!(me.contains("a@example.com"));
    assert!(!me.contains("b@example.com"));

    let res = get_with_session(&t.app, "/", &session).await;
    assert_eq!(res.status(), StatusCode::OK);
    let html = body_text(res).await;
    assert!(html.contains("还没有执行记录"), "看板只统计自己的数据");
    assert!(!html.contains("b.example"));
}

/// 看板结论列和任务列显示中文，不把编码值或本地 ID 直接给用户看。
#[tokio::test]
async fn dashboard_shows_chinese_outcome_and_task_name() {
    let t = setup().await;
    let a = auth::create_tenant(&t.pool, "a@example.com", "password-123", false)
        .await
        .unwrap();
    seed_task(&t.pool, a, "t1", "A 的刷步").await;
    seed_run(&t.pool, a, "run-a", "a.example").await;

    let session = login(&t.app, "a@example.com", "password-123").await;
    let html = body_text(get_with_session(&t.app, "/", &session).await).await;
    assert!(html.contains("签到成功"), "结论列应显示中文");
    assert!(!html.contains("checked-in"), "不应露出英文枚举");
    assert!(html.contains("A 的刷步"), "任务列应显示任务中文名");
}

/// 未登录一律回登录页；表单缺 CSRF 一律 400。
#[tokio::test]
async fn auth_and_csrf_are_enforced() {
    let t = setup().await;
    auth::create_tenant(&t.pool, "a@example.com", "password-123", false)
        .await
        .unwrap();

    let res = send(&t.app, request("GET", "/").body(Body::empty()).unwrap()).await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    assert_eq!(res.headers().get(header::LOCATION).unwrap(), "/login");

    let res = send(
        &t.app,
        request("POST", "/login")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from(
                "email=a@example.com&password=password-123&_csrf=forged",
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST, "CSRF 不对必须拒绝");

    // 密码错误
    let res = send(
        &t.app,
        request("GET", "/login").body(Body::empty()).unwrap(),
    )
    .await;
    let csrf = cookie_value(&res, "tb_csrf").unwrap();
    let res = send(
        &t.app,
        request("POST", "/login")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, format!("tb_csrf={csrf}"))
            .body(Body::from(format!(
                "email=a@example.com&password=wrong-password&_csrf={csrf}"
            )))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

/// 管理端：非管理员 403；管理员能发邀请码；邀请码只能注册一次。
#[tokio::test]
async fn admin_invites_and_single_use_join() {
    let t = setup().await;
    let admin = auth::create_tenant(&t.pool, "admin@example.com", "password-123", true)
        .await
        .unwrap();
    let user = auth::create_tenant(&t.pool, "user@example.com", "password-123", false)
        .await
        .unwrap();
    assert_eq!(admin.0, 1);
    assert_eq!(user.0, 2);
    let inserted_device = sqlx::query(
        "INSERT INTO devices (tenant_id, name, token_hash, created_at) VALUES (?, '测试设备', ?, 1)",
    )
    .bind(admin.0)
    .bind("admin-report-device-token")
    .execute(&t.pool)
    .await
    .unwrap();
    let device_id = inserted_device.last_insert_rowid();
    sqlx::query(
        "INSERT INTO tasks (tenant_id, device_id, local_id, kind, name, schedule_json, executor, enabled, created_at, updated_at) \
         VALUES (?, ?, 'weird&task#id', 'zepp-step', '特殊 ID 任务', '{}', 'cloud', 1, 1, 1)",
    )
    .bind(admin.0)
    .bind(device_id)
    .execute(&t.pool)
    .await
    .unwrap();

    let user_session = login(&t.app, "user@example.com", "password-123").await;
    let res = get_with_session(&t.app, "/admin", &user_session).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let res = get_with_session(&t.app, "/admin/report?section=runs", &user_session).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let admin_session = login(&t.app, "admin@example.com", "password-123").await;
    let html = body_text(get_with_session(&t.app, "/admin", &admin_session).await).await;
    assert!(html.contains("云端运营总览"));
    assert!(html.contains("近 7 天新增用户"));
    assert!(html.contains("后台循环状态"));
    assert!(html.contains(concat!("云端服务 v", env!("CARGO_PKG_VERSION"))));
    assert!(html.contains("数据库迁移"));
    assert!(html.contains("云端更新记录"));
    // 后台循环名、租户状态、时间口径都应是中文/北京时间
    assert!(html.contains("任务调度"), "后台循环名应显示中文");
    assert!(!html.contains(">scheduler<"));
    assert!(html.contains("北京时间"));
    let report =
        body_text(get_with_session(&t.app, "/admin/report?section=users", &admin_session).await)
            .await;
    assert!(report.contains("用户与设备"));
    assert!(report.contains("设备数"));
    let task_report =
        body_text(get_with_session(&t.app, "/admin/report?section=tasks", &admin_session).await)
            .await;
    assert!(task_report.contains(&format!("device={device_id}&amp;task_id=weird%26task%23id")));
    assert!(report.contains("注册来源"), "用户报表应显示注册来源列");
    assert!(report.contains("管理员创建"));
    // 报表单元格翻译成中文，表头不再标 UTC
    assert!(task_report.contains("刷步"), "任务类型应显示中文");
    assert!(!task_report.contains("zepp-step"));
    assert!(!task_report.contains("· UTC"));
    let encoded_task = format!(
        "/admin/report?section=tasks&tenant={}&device={device_id}&task_id=weird%26task%23id",
        admin.0
    );
    let filtered_task =
        body_text(get_with_session(&t.app, &encoded_task, &admin_session).await).await;
    assert!(filtered_task.contains("特殊 ID 任务"));
    let audit =
        body_text(get_with_session(&t.app, "/admin/report?section=audit", &admin_session).await)
            .await;
    assert!(audit.contains("安全审计"));
    assert!(audit.contains("操作者"));
    assert!(!audit.contains("· UTC"));
    assert!(audit.contains("修改注册方式"), "审计筛选应为中文动作选项");
    for (section, heading) in [
        ("devices", "设备"),
        ("tasks", "任务"),
        ("runs", "执行记录"),
        ("jobs", "作业队列"),
        ("notifications", "通知投递"),
    ] {
        let uri = format!("/admin/report?section={section}");
        let page = body_text(get_with_session(&t.app, &uri, &admin_session).await).await;
        assert!(page.contains(heading), "{section} 报表应正常呈现");
    }
    let invalid_date = get_with_session(
        &t.app,
        "/admin/report?section=runs&day=not-a-date",
        &admin_session,
    )
    .await;
    assert_eq!(invalid_date.status(), StatusCode::BAD_REQUEST);
    // CSRF 是双提交：GET 拿 Cookie + 页面里的隐藏字段，POST 两样都要带上
    let (csrf, csrf_cookie) = csrf_from_dashboard(&t.app, &admin_session).await;
    let res = send(
        &t.app,
        request("POST", "/admin/invite")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(
                header::COOKIE,
                format!("tb_session={admin_session}; tb_csrf={csrf_cookie}"),
            )
            .body(Body::from(format!("_csrf={csrf}")))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let html = body_text(res).await;
    let invite_section = html.find("id=\"new-invite\"").expect("页面应显示邀请码区");
    let start = html[invite_section..]
        .find("<b>")
        .expect("页面应显示邀请码")
        + invite_section
        + 3;
    let end = html[start..].find("</b>").unwrap() + start;
    let code = html[start..end].to_string();
    assert_eq!(code.len(), 8);

    // 第一次注册成功
    let csrf = cookie_value(
        &send(&t.app, request("GET", "/join").body(Body::empty()).unwrap()).await,
        "tb_csrf",
    )
    .unwrap();
    let res = send(
        &t.app,
        request("POST", "/join")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, format!("tb_csrf={csrf}"))
            .body(Body::from(format!(
                "code={code}&email=new@example.com&password=password-123&password_confirm=password-123&_csrf={csrf}"
            )))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER, "邀请码应可用");

    // 第二次不行
    let csrf = cookie_value(
        &send(&t.app, request("GET", "/join").body(Body::empty()).unwrap()).await,
        "tb_csrf",
    )
    .unwrap();
    let res = send(
        &t.app,
        request("POST", "/join")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, format!("tb_csrf={csrf}"))
            .body(Body::from(format!(
                "code={code}&email=other@example.com&password=password-123&password_confirm=password-123&_csrf={csrf}"
            )))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST, "邀请码只能用一次");

    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM tenants")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(count.0, 3, "只多了一个注册用户");

    // 邀请注册补了审计：动作可筛选，详情带脱敏邀请码前缀与邀请人
    let joined: Vec<(String, String)> = sqlx::query_as(
        "SELECT action, detail FROM audit WHERE tenant_id = (SELECT id FROM tenants WHERE email = 'new@example.com')",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let join_row = joined
        .iter()
        .find(|(action, _)| action == "tenant.join")
        .expect("邀请注册应写 tenant.join 审计");
    assert!(join_row.1.contains("邀请码"), "{}", join_row.1);
    assert!(join_row.1.contains("admin@example.com"), "{}", join_row.1);
    assert!(!join_row.1.contains(&code), "审计详情不能留存完整邀请码");

    // 管理页租户表带「注册来源」列，分别标出管理员创建与邀请注册
    let html = body_text(get_with_session(&t.app, "/admin", &admin_session).await).await;
    assert!(html.contains("注册来源"), "管理页应显示注册来源列");
    assert!(html.contains("管理员创建"), "管理员账号来源应为管理员创建");
    assert!(html.contains("邀请注册"), "邀请码注册账号来源应为邀请注册");
}

/// 从看板拿 CSRF：页面里的隐藏字段与 `tb_csrf` Cookie 是同一个值。
async fn csrf_from_dashboard(app: &Router, session: &str) -> (String, String) {
    let res = get_with_session(app, "/", session).await;
    let cookie = cookie_value(&res, "tb_csrf").expect("页面应下发 CSRF Cookie");
    let html = body_text(res).await;
    let needle = "name=\"_csrf\" value=\"";
    let start = html.find(needle).expect("表单应带 CSRF") + needle.len();
    let end = html[start..].find('"').unwrap() + start;
    (html[start..end].to_string(), cookie)
}

/// 会话密文入库：库里只有令牌的哈希，拿数据库也登录不了。
#[tokio::test]
async fn session_tokens_are_not_stored_in_plaintext() {
    let t = setup().await;
    auth::create_tenant(&t.pool, "a@example.com", "password-123", false)
        .await
        .unwrap();
    let token = login(&t.app, "a@example.com", "password-123").await;

    let rows: Vec<(String,)> = sqlx::query_as("SELECT token_hash FROM sessions")
        .fetch_all(&t.pool)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_ne!(rows[0].0, token);
    assert_eq!(rows[0].0.len(), 64);
}
