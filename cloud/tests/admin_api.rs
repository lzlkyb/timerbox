//! 桌面 App 管理员 JSON 接口：权限、动作、审计，以及网页管理端共用校验的回归。

mod common;
use common::*;

async fn body_json(res: Response<Body>) -> Value {
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

async fn app_login(app: &Router, email: &str, password: &str) -> (String, Value) {
    let res = send(
        app,
        Request::builder()
            .method("POST")
            .uri("/api/app/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"email": email, "password": password}).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK, "App 登录应成功");
    let body = body_json(res).await;
    (body["token"].as_str().unwrap().to_string(), body)
}

fn api(method: &str, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}

async fn web_login(app: &Router, email: &str, password: &str) -> String {
    let res = send(
        app,
        Request::builder()
            .uri("/login")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let csrf = cookie_value(&res, "tb_csrf").unwrap();
    let res = send(
        app,
        Request::builder()
            .method("POST")
            .uri("/login")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, format!("tb_csrf={csrf}"))
            .body(Body::from(format!(
                "email={email}&password={password}&_csrf={csrf}"
            )))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::SEE_OTHER);
    cookie_value(&res, "tb_session").unwrap()
}

async fn web_ops_csrf(app: &Router, session: &str) -> (String, String, String) {
    let res = send(
        app,
        Request::builder()
            .uri("/admin/ops")
            .header(header::COOKIE, format!("tb_session={session}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let cookie = cookie_value(&res, "tb_csrf").unwrap();
    let html = body_text(res).await;
    let needle = "name=\"_csrf\" value=\"";
    let start = html.find(needle).expect("页面应带 CSRF 表单") + needle.len();
    let end = html[start..].find('"').unwrap() + start;
    (cookie, html[start..end].to_string(), html)
}

#[tokio::test]
async fn admin_api_requires_admin_and_exposes_no_secrets() {
    let t = setup().await;
    let admin = auth::create_tenant(&t.pool, "admin@example.com", "password-123", true)
        .await
        .unwrap();
    let user = auth::create_tenant(&t.pool, "user@example.com", "password-123", false)
        .await
        .unwrap();

    let res = send(&t.app, api("GET", "/api/app/admin/overview", None, None)).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(body_json(res).await["error"], "请先登录云端账号");

    let (user_token, user_login) = app_login(&t.app, "user@example.com", "password-123").await;
    assert_eq!(user_login["is_admin"], false);
    let res = send(
        &t.app,
        api("GET", "/api/app/admin/overview", Some(&user_token), None),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(body_json(res).await["error"], "需要管理员权限");

    let res = send(
        &t.app,
        api("POST", "/api/app/admin/invites", Some(&user_token), None),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let (admin_token, admin_login) = app_login(&t.app, "admin@example.com", "password-123").await;
    assert_eq!(admin_login["is_admin"], true);
    let res = send(
        &t.app,
        api("GET", "/api/app/admin/overview", Some(&admin_token), None),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let overview = body_json(res).await;
    assert_eq!(overview["registration"], "invite");
    assert_eq!(overview["smtp_configured"], false);
    assert_eq!(overview["key_version"], 1);
    assert_eq!(overview["stats"]["tenants"], 3);
    assert_eq!(overview["stats"]["active_tenants"], 3);
    assert_eq!(overview["stats"]["runs_today"], 0);
    assert_eq!(overview["stats"]["installs"]["active"], 0);
    assert_eq!(
        overview["stats"]["installs"]["days"]
            .as_array()
            .unwrap()
            .len(),
        30
    );
    let session = web_login(&t.app, "admin@example.com", "password-123").await;
    let res = send(
        &t.app,
        Request::get("/admin")
            .header(header::COOKIE, format!("tb_session={session}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    let html = body_text(res).await;
    assert!(html.contains("桌面活跃安装") && html.contains("今日暂无数据"));
    assert_eq!(overview["trends"].as_array().unwrap().len(), 14);
    let tenants = overview["tenants"].as_array().unwrap();
    assert_eq!(tenants.len(), 3);
    assert_eq!(
        tenants.iter().find(|row| row["id"] == admin.0).unwrap()["is_admin"],
        true
    );
    assert_eq!(
        tenants.iter().find(|row| row["id"] == user.0).unwrap()["is_admin"],
        false
    );
    // 租户摘要带注册来源（编码 + 中文 label）
    let admin_row = tenants.iter().find(|row| row["id"] == admin.0).unwrap();
    assert_eq!(admin_row["source"], "admin");
    assert_eq!(admin_row["source_label"], "管理员创建");
    assert!(overview["sites"].as_array().unwrap().is_empty());
    assert!(overview["audit"].as_array().unwrap().is_empty());
    let raw = overview.to_string();
    for secret in ["password_hash", "password-123", "ciphertext", "token_hash"] {
        assert!(!raw.contains(secret), "管理概览不应包含 {secret}");
    }

    // 桌面端据此判断是否展示管理分区
    let res = send(
        &t.app,
        api("GET", "/api/app/dashboard", Some(&admin_token), None),
    )
    .await;
    let dashboard = body_json(res).await;
    assert_eq!(dashboard["is_admin"], true);
    assert_eq!(dashboard["admin_api"], true);
}

#[tokio::test]
async fn admin_invite_tenant_registration_and_site_actions_are_audited() {
    let t = setup().await;
    let admin = auth::create_tenant(&t.pool, "admin@example.com", "password-123", true)
        .await
        .unwrap();
    let (token, _) = app_login(&t.app, "admin@example.com", "password-123").await;

    // 邀请码：只返回一次，可用一次，链接带 /join?code=
    let res = send(
        &t.app,
        api("POST", "/api/app/admin/invites", Some(&token), None),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let invite = body_json(res).await;
    let code = invite["code"].as_str().unwrap().to_string();
    assert_eq!(code.len(), 8);
    assert_eq!(invite["expires_in_days"], 7);
    assert_eq!(invite["url"], format!("http://127.0.0.1/join?code={code}"));
    let invited = auth::join_with_invite(&t.pool, &code, "new@example.com", "password-123")
        .await
        .unwrap();
    assert!(
        auth::join_with_invite(&t.pool, &code, "again@example.com", "password-123")
            .await
            .is_err()
    );

    // 封禁：被禁租户已有会话立即失效，解封后可重新登录
    let (invited_token, _) = app_login(&t.app, "new@example.com", "password-123").await;
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/tenants/{}/status", invited.0),
            Some(&token),
            Some(json!({"status": "disabled"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["ok"], true);
    let res = send(
        &t.app,
        api("GET", "/api/app/me", Some(&invited_token), None),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "封禁应清掉旧会话");
    let status: (String,) = sqlx::query_as("SELECT status FROM tenants WHERE id = ?")
        .bind(invited.0)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(status.0, "disabled");

    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/tenants/{}/status", invited.0),
            Some(&token),
            Some(json!({"status": "active"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let _ = app_login(&t.app, "new@example.com", "password-123").await;

    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/tenants/{}/status", admin.0),
            Some(&token),
            Some(json!({"status": "disabled"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(body_json(res).await["error"], "不能封禁管理员");

    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/tenants/99999/status",
            Some(&token),
            Some(json!({"status": "disabled"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/tenants/{}/status", invited.0),
            Some(&token),
            Some(json!({"status": "nope"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(res).await["error"], "状态不对");

    // 注册方式：未配 SMTP 不允许开放注册
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/registration",
            Some(&token),
            Some(json!({"mode": "open"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("SMTP")
    );
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/registration",
            Some(&token),
            Some(json!({"mode": "bogus"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(res).await["error"], "注册方式不对");
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/registration",
            Some(&token),
            Some(json!({"mode": "closed"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(
        settings::registration_mode(&t.pool, "invite")
            .await
            .unwrap(),
        "closed"
    );
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/registration",
            Some(&token),
            Some(json!({"mode": "invite"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);

    // 站点配额：域名/状态校验、上限截断、缺省值
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/sites",
            Some(&token),
            Some(json!({"site": " localhost ", "daily_cap": 200, "status": "open"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(res).await["error"], "站点域名不对");
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/sites",
            Some(&token),
            Some(json!({"site": "api.example.com", "daily_cap": 50, "status": "weird"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(res).await["error"], "站点状态不对");
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/sites",
            Some(&token),
            Some(json!({"site": " API.Example.com ", "daily_cap": 999999, "status": "paused"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["site"]["site"], "api.example.com");
    assert_eq!(body["site"]["daily_cap"], 100_000);
    assert_eq!(body["site"]["status"], "paused");
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/sites",
            Some(&token),
            Some(json!({"site": "api.example.com", "status": "open"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["site"]["daily_cap"], 200);

    // 概览里的站点合并了配额记录与今日用量
    let res = send(
        &t.app,
        api("GET", "/api/app/admin/overview", Some(&token), None),
    )
    .await;
    let overview = body_json(res).await;
    let sites = overview["sites"].as_array().unwrap();
    assert_eq!(sites.len(), 1);
    assert_eq!(sites[0]["site"], "api.example.com");
    assert_eq!(sites[0]["daily_cap"], 200);
    assert_eq!(sites[0]["status"], "open");
    assert_eq!(sites[0]["used_today"], 0);

    // 审计记录写入了动作、操作者与脱敏详情
    let actions: Vec<String> = overview["audit"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["action"].as_str().unwrap().to_string())
        .collect();
    for expected in ["tenant.status", "registration.mode", "site.limit"] {
        assert!(
            actions.iter().any(|a| a == expected),
            "缺少审计动作 {expected}"
        );
    }
    let audit = overview["audit"].to_string();
    assert!(audit.contains("admin@example.com"));
    assert!(!audit.contains("password-123"));

    // 概览额外附带中文 label（原编码不变），桌面端直接展示
    assert_eq!(overview["registration_label"], "邀请制");
    assert_eq!(sites[0]["status_label"], "正常");
    let rows = overview["audit"].as_array().unwrap();
    let status_rows: Vec<_> = rows
        .iter()
        .filter(|row| row["action"] == "tenant.status")
        .collect();
    assert!(status_rows.len() >= 2);
    assert!(
        status_rows
            .iter()
            .all(|row| row["action_label"] == "修改账号状态")
    );
    let details: Vec<&str> = status_rows
        .iter()
        .map(|row| row["detail_label"].as_str().unwrap())
        .collect();
    assert!(details.iter().any(|d| d.contains("已封禁")), "{details:?}");
    assert!(details.iter().any(|d| d.contains("正常")), "{details:?}");
    let reg_rows: Vec<_> = rows
        .iter()
        .filter(|row| row["action"] == "registration.mode")
        .collect();
    assert!(reg_rows.len() >= 2);
    assert!(
        reg_rows
            .iter()
            .all(|row| row["action_label"] == "修改注册方式")
    );
    let reg_details: Vec<&str> = reg_rows
        .iter()
        .map(|row| row["detail_label"].as_str().unwrap())
        .collect();
    assert!(
        reg_details.iter().any(|d| d.contains("关闭注册")),
        "{reg_details:?}"
    );
    assert!(
        reg_details.iter().any(|d| d.contains("邀请制")),
        "{reg_details:?}"
    );
    assert!(rows.iter().all(|row| row["action_label"].is_string()));
}

#[tokio::test]
async fn admin_rotate_keys_requires_admin_and_is_audited() {
    let t = setup().await;
    let admin = auth::create_tenant(&t.pool, "admin@example.com", "password-123", true)
        .await
        .unwrap();
    let _ = admin;
    let (admin_token, _) = app_login(&t.app, "admin@example.com", "password-123").await;
    let (user_token, _) = app_login(&t.app, "a@example.com", "password-123").await;

    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/rotate-keys",
            Some(&user_token),
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(settings::current_key_version(&t.pool).await.unwrap(), 1);

    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/rotate-keys",
            Some(&admin_token),
            None,
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["ok"], true);
    assert_eq!(body["rotated"], 0);
    assert_eq!(body["key_version"], 2);
    assert_eq!(settings::current_key_version(&t.pool).await.unwrap(), 2);

    let res = send(
        &t.app,
        api("GET", "/api/app/admin/overview", Some(&admin_token), None),
    )
    .await;
    let overview = body_json(res).await;
    assert_eq!(overview["key_version"], 2);
    let audit = overview["audit"].as_array().unwrap();
    assert!(
        audit
            .iter()
            .any(|row| row["action"] == "keys.rotate" && row["actor"] == "admin@example.com")
    );
}

/// 抽出共享逻辑后，网页运维页仍按原语义工作：管理员可改注册方式，非法输入只提示不落库。
#[tokio::test]
async fn web_admin_ops_keep_working_after_shared_logic_extraction() {
    let t = setup().await;
    let _admin = auth::create_tenant(&t.pool, "admin@example.com", "password-123", true)
        .await
        .unwrap();
    let user_session = web_login(&t.app, "a@example.com", "password-123").await;
    let res = send(
        &t.app,
        Request::builder()
            .uri("/admin/ops")
            .header(header::COOKIE, format!("tb_session={user_session}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let admin_session = web_login(&t.app, "admin@example.com", "password-123").await;
    let (csrf_cookie, csrf, html) = web_ops_csrf(&t.app, &admin_session).await;
    assert!(html.contains("云端运维"));
    assert!(html.contains("注册方式"));

    let res = send(
        &t.app,
        Request::builder()
            .method("POST")
            .uri("/admin/registration")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(
                header::COOKIE,
                format!("tb_session={admin_session}; tb_csrf={csrf_cookie}"),
            )
            .body(Body::from(format!("mode=closed&_csrf={csrf}")))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(body_text(res).await.contains("注册方式已改为「关闭注册」"));
    assert_eq!(
        settings::registration_mode(&t.pool, "invite")
            .await
            .unwrap(),
        "closed"
    );

    let res = send(
        &t.app,
        Request::builder()
            .method("POST")
            .uri("/admin/sites")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(
                header::COOKIE,
                format!("tb_session={admin_session}; tb_csrf={csrf_cookie}"),
            )
            .body(Body::from(format!(
                "site=bad&daily_cap=10&status=open&_csrf={csrf}"
            )))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(body_text(res).await.contains("站点域名不对"));
    let count: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM site_limits")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(count.0, 0, "非法站点不应落库");
}

#[tokio::test]
async fn admin_can_set_or_reset_user_password_but_not_its_own() {
    let t = setup().await;
    let admin = auth::create_tenant(&t.pool, "admin@example.com", "password-123", true)
        .await
        .unwrap();
    let user = auth::create_tenant(&t.pool, "user@example.com", "password-123", false)
        .await
        .unwrap();
    let (admin_token, _) = app_login(&t.app, "admin@example.com", "password-123").await;
    let (old_session, _) = app_login(&t.app, "user@example.com", "password-123").await;

    // 指定新密码：不回显明文，旧会话失效，只有新密码能登录
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/tenants/{}/password", user.0),
            Some(&admin_token),
            Some(json!({"mode": "set", "password": "new-password-123"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    assert_eq!(body["ok"], true);
    assert!(body["temporary_password"].is_null(), "set 模式不该回显密码");
    assert_eq!(
        send(&t.app, api("GET", "/api/app/me", Some(&old_session), None))
            .await
            .status(),
        StatusCode::UNAUTHORIZED,
        "改密必须吊销旧会话"
    );
    assert!(
        auth::login_tenant(&t.pool, "user@example.com", "password-123")
            .await
            .unwrap()
            .is_none(),
        "旧密码不该还能登录"
    );
    assert!(
        auth::login_tenant(&t.pool, "user@example.com", "new-password-123")
            .await
            .unwrap()
            .is_some()
    );

    // 重置：服务端生成临时密码，只在这一次响应里返回
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/tenants/{}/password", user.0),
            Some(&admin_token),
            Some(json!({"mode": "reset", "password": ""})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    let temp = body["temporary_password"]
        .as_str()
        .expect("reset 模式应回显临时密码")
        .to_string();
    assert!(temp.len() >= 10);
    assert!(
        auth::login_tenant(&t.pool, "user@example.com", &temp)
            .await
            .unwrap()
            .is_some()
    );

    // 管理员账号受保护：只能走「账号安全」里验旧密码的流程
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/tenants/{}/password", admin.0),
            Some(&admin_token),
            Some(json!({"mode": "reset"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    // 普通用户不能拿自己的 token 改别人密码
    let (user_token, _) = app_login(&t.app, "user@example.com", &temp).await;
    let res = send(
        &t.app,
        api(
            "POST",
            &format!("/api/app/admin/tenants/{}/password", admin.0),
            Some(&user_token),
            Some(json!({"mode": "reset"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    // 审计只记动作，不记任何明文密码
    let details: Vec<(String,)> = sqlx::query_as("SELECT detail FROM audit")
        .fetch_all(&t.pool)
        .await
        .unwrap();
    let raw = format!("{details:?}");
    for secret in ["new-password-123", &temp] {
        assert!(!raw.contains(secret), "审计里不该出现密码明文");
    }
}

#[tokio::test]
async fn admin_own_password_change_and_recovery_code_reset() {
    let t = setup().await;
    let admin = auth::create_tenant(&t.pool, "admin@example.com", "password-123", true)
        .await
        .unwrap();
    let (token, _) = app_login(&t.app, "admin@example.com", "password-123").await;

    // 旧密码错了要拒绝，且不能把会话弄坏
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/account/password",
            Some(&token),
            Some(json!({"old_password": "wrong-password", "new_password": "brand-new-password"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(res).await["error"], "当前密码不正确");

    // 正确旧密码：改完所有会话失效
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/admin/account/password",
            Some(&token),
            Some(json!({"old_password": "password-123", "new_password": "brand-new-password"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["session_expired"], true);
    assert_eq!(
        send(&t.app, api("GET", "/api/app/me", Some(&token), None))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert!(
        auth::login_tenant(&t.pool, "admin@example.com", "brand-new-password")
            .await
            .unwrap()
            .is_some()
    );

    // 线上没配 SMTP：恢复码由管理员在运维页生成，服务端只存 hash
    let state = AppState::new(t.pool.clone(), Keyring::new([7u8; 32]), t.cfg.clone());
    let code = timerbox_cloud::admin::generate_recovery_code(&state, admin, "admin@example.com")
        .await
        .unwrap();
    let stored: (String,) = sqlx::query_as("SELECT value FROM settings WHERE key = ?")
        .bind(settings::ADMIN_RECOVERY_HASH)
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_ne!(stored.0, code, "库里只能存 hash");
    assert_eq!(stored.0, auth::token_hash(&code));

    // 走 /forgot 用恢复码重置
    let res = send(
        &t.app,
        Request::builder()
            .uri("/forgot")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let csrf = cookie_value(&res, "tb_csrf").unwrap();
    let submit = |body: String, csrf: String| {
        let req = Request::builder()
            .method("POST")
            .uri("/forgot")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(header::COOKIE, format!("tb_csrf={csrf}"))
            .body(Body::from(body))
            .unwrap();
        send(&t.app, req)
    };
    let res = submit(
        format!(
            "email=admin%40example.com&code={code}&password=recovered-password-123&_csrf={csrf}"
        ),
        csrf.clone(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(body_text(res).await.contains("密码已重置"));
    assert!(
        auth::login_tenant(&t.pool, "admin@example.com", "recovered-password-123")
            .await
            .unwrap()
            .is_some()
    );

    // 恢复码用掉即作废，错误邮箱也不能重置
    let res = submit(
        format!("email=admin%40example.com&code={code}&password=another-password-123&_csrf={csrf}"),
        csrf.clone(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(body_text(res).await.contains("邮箱或恢复码不正确"));
    assert!(
        auth::login_tenant(&t.pool, "admin@example.com", "another-password-123")
            .await
            .unwrap()
            .is_none()
    );
}
