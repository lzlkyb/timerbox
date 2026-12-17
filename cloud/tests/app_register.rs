//! 桌面端自助注册：`/api/meta` 能力标识、App 发码与建号 JSON 接口。

mod common;
use common::*;

async fn body_json(res: Response<Body>) -> Value {
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap_or(Value::Null)
}

fn post_json(uri: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

async fn meta(app: &Router) -> Value {
    let res = send(
        app,
        Request::builder()
            .uri("/api/meta")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    body_json(res).await
}

#[tokio::test]
async fn meta_reports_the_live_registration_mode() {
    let t = setup().await;
    let m = meta(&t.app).await;
    assert_eq!(m["registration"], "invite");
    assert_eq!(m["register_open"], false);

    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    let m = meta(&t.app).await;
    assert_eq!(m["registration"], "open");
    assert_eq!(m["register_open"], true);

    settings::set(&t.pool, settings::REGISTRATION, "closed")
        .await
        .unwrap();
    let m = meta(&t.app).await;
    assert_eq!(m["registration"], "closed");
    assert_eq!(m["register_open"], false);
}

#[tokio::test]
async fn app_register_code_is_gated_and_checks_the_email() {
    let t = setup().await;
    // 默认邀请制：发码直接拒绝
    let res = send(
        &t.app,
        post_json(
            "/api/app/register/code",
            json!({"email": "new@example.com"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("没有开放注册")
    );

    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    let res = send(
        &t.app,
        post_json("/api/app/register/code", json!({"email": "not-an-email"})),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(res).await["error"], "邮箱格式不对");

    // 测试配置没有 SMTP：发信失败要如实报错，且不留下占用的配额或验证码
    let res = send(
        &t.app,
        post_json(
            "/api/app/register/code",
            json!({"email": "new@example.com"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("没能发出去")
    );
    let codes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM email_codes")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(codes, 0);
    let reserved: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM registration_mail_sends")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(reserved, 0, "发送失败必须归还全站发信配额");
}

#[tokio::test]
async fn app_register_creates_a_free_account_and_returns_a_usable_session() {
    let t = setup().await;
    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
         VALUES ('new@example.com', ?, ?, ?, 0)",
    )
    .bind(auth::token_hash("112233"))
    .bind(chrono::Utc::now().timestamp() + 600)
    .bind(chrono::Utc::now().timestamp())
    .execute(&t.pool)
    .await
    .unwrap();

    // 桌面端注册不传确认密码（界面只留一个密码框），服务端仍要能建号。
    let res = send(
        &t.app,
        post_json(
            "/api/app/register",
            json!({
                "email": "New@Example.com",
                "code": "112233",
                "password": "password-123",
                "terms": true,
            }),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    let token = body["token"].as_str().expect("注册成功应返回会话令牌");
    assert_eq!(body["email"], "new@example.com");
    assert_eq!(body["is_admin"], false);

    let (plan,): (String,) =
        sqlx::query_as("SELECT plan FROM tenants WHERE email = 'new@example.com'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(plan, "free");
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM email_codes")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "验证码用掉即删");

    // 返回的令牌能直接访问需要登录的 App 接口
    let res = send(
        &t.app,
        Request::builder()
            .uri("/api/app/me")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["email"], "new@example.com");

    let registered: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE action = 'tenant.register' AND actor = 'new@example.com'",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(registered, 1);
}

#[tokio::test]
async fn app_register_validates_terms_password_and_code_attempts() {
    let t = setup().await;
    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();

    // 未同意条款
    let res = send(
        &t.app,
        post_json(
            "/api/app/register",
            json!({"email": "v@example.com", "code": "123456", "password": "password-123", "password_confirm": "password-123", "terms": false}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("服务条款")
    );

    // 两次密码不一致：不建号、不消耗验证码
    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
         VALUES ('v@example.com', ?, ?, ?, 0)",
    )
    .bind(auth::token_hash("654321"))
    .bind(chrono::Utc::now().timestamp() + 600)
    .bind(chrono::Utc::now().timestamp())
    .execute(&t.pool)
    .await
    .unwrap();
    let res = send(
        &t.app,
        post_json(
            "/api/app/register",
            json!({"email": "v@example.com", "code": "654321", "password": "password-123", "password_confirm": "password-456", "terms": true}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(res).await["error"], "两次输入的密码不一致");
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM email_codes WHERE email = 'v@example.com'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(left, 1);

    // 连错 5 次作废
    let wrong = || {
        post_json(
            "/api/app/register",
            json!({"email": "v@example.com", "code": "000000", "password": "password-123", "password_confirm": "password-123", "terms": true}),
        )
    };
    for attempt in 0..4 {
        let res = send(&t.app, wrong()).await;
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
        let err = body_json(res).await["error"].as_str().unwrap().to_string();
        assert!(
            err.contains(&format!("还可以再试 {}", 4 - attempt)),
            "第 {} 次错误提示不对: {err}",
            attempt + 1
        );
    }
    let res = send(&t.app, wrong()).await;
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("已作废")
    );
    let left: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM email_codes WHERE email = 'v@example.com'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(left, 0, "错满 5 次后验证码记录应删除");

    // 已注册邮箱：正确验证码也不能重复建号
    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
         VALUES ('a@example.com', ?, ?, ?, 0)",
    )
    .bind(auth::token_hash("777777"))
    .bind(chrono::Utc::now().timestamp() + 600)
    .bind(chrono::Utc::now().timestamp())
    .execute(&t.pool)
    .await
    .unwrap();
    let res = send(
        &t.app,
        post_json(
            "/api/app/register",
            json!({"email": "a@example.com", "code": "777777", "password": "password-123", "password_confirm": "password-123", "terms": true}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(body_json(res).await["error"], "这个邮箱已经注册过了");
}

#[tokio::test]
async fn app_register_site_quota_is_daily_not_hourly() {
    let t = setup().await;
    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    let now = chrono::Utc::now().timestamp();
    // 80 封在 2 小时前发走、10 封刚发走：按旧的小时窗口只算到 10 封，
    // 新的 24 小时窗口已经到 90（Resend 免费额度留了余量），必须拒绝。
    for i in 0..90 {
        let at = if i < 80 { now - 7200 } else { now };
        sqlx::query("INSERT INTO registration_mail_sends(reserved_at) VALUES(?)")
            .bind(at)
            .execute(&t.pool)
            .await
            .unwrap();
    }
    let res = send(
        &t.app,
        post_json(
            "/api/app/register/code",
            json!({"email": "quota@example.com"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("太频繁")
    );

    // 把窗口里较早的那批挪到 24 小时之外，只剩 10 封：不再被全站配额拦，
    // 走到发信（测试无 SMTP）才以 500 结束，且过期的配额记录被清掉。
    sqlx::query("UPDATE registration_mail_sends SET reserved_at = ? WHERE reserved_at < ?")
        .bind(now - 25 * 3600)
        .bind(now - 3600)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = send(
        &t.app,
        post_json(
            "/api/app/register/code",
            json!({"email": "quota@example.com"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM registration_mail_sends")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(left, 10, "窗口外的旧配额记录应被清理，发信失败也不占新配额");
}

#[tokio::test]
async fn app_password_reset_uses_email_code_and_revokes_old_sessions() {
    let t = setup().await;
    // 默认邀请制（没有开放注册）：找回密码也不该被注册开关拦住
    assert_eq!(meta(&t.app).await["register_open"], false);

    // 未注册邮箱发码：返回成功但不写码、不报发信失败（不泄露账号是否存在）
    let res = send(
        &t.app,
        post_json(
            "/api/app/password/code",
            json!({"email": "nobody@example.com"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM email_codes")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(left, 0);

    // 已注册邮箱发码：测试没有 SMTP，发信失败要如实报错且不留码/配额
    let tenant =
        auth::create_tenant_with_plan(&t.pool, "old@example.com", "old-password-1", false, "free")
            .await
            .unwrap();
    let res = send(
        &t.app,
        post_json(
            "/api/app/password/code",
            json!({"email": "old@example.com"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("没能发出去")
    );
    let codes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM email_codes")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(codes, 0);
    let reserved: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM registration_mail_sends")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(reserved, 0, "找回密码发信失败也要归还全站配额");

    // 塞一枚有效验证码和一条旧会话
    sqlx::query(
        "INSERT INTO email_codes (email, code_hash, expires_at, created_at, attempts) \
         VALUES ('old@example.com', ?, ?, ?, 0)",
    )
    .bind(auth::token_hash("445566"))
    .bind(chrono::Utc::now().timestamp() + 600)
    .bind(chrono::Utc::now().timestamp())
    .execute(&t.pool)
    .await
    .unwrap();
    let old_token = auth::create_session(&t.pool, tenant, "csrf").await.unwrap();

    // 未注册邮箱重置：和没先发码同一个提示，不泄露账号是否存在
    let res = send(
        &t.app,
        post_json(
            "/api/app/password/reset",
            json!({"email": "nobody@example.com", "code": "445566", "password": "new-password-1"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(res).await["error"], "请先获取邮箱验证码");

    // 新密码太短
    let res = send(
        &t.app,
        post_json(
            "/api/app/password/reset",
            json!({"email": "old@example.com", "code": "445566", "password": "short"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(body_json(res).await["error"], "密码至少 10 位");

    // 验证码不对：不消耗验证码
    let res = send(
        &t.app,
        post_json(
            "/api/app/password/reset",
            json!({"email": "old@example.com", "code": "000000", "password": "new-password-1"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert!(
        body_json(res).await["error"]
            .as_str()
            .unwrap()
            .contains("验证码不对")
    );
    let kept: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM email_codes WHERE email = 'old@example.com'")
            .fetch_one(&t.pool)
            .await
            .unwrap();
    assert_eq!(kept, 1);

    // 正确验证码：改密、吊销旧会话、返回可用的新会话
    let res = send(
        &t.app,
        post_json(
            "/api/app/password/reset",
            json!({"email": "Old@Example.com", "code": "445566", "password": "new-password-1"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let body = body_json(res).await;
    let token = body["token"].as_str().expect("重置成功应返回新会话");
    assert_eq!(body["email"], "old@example.com");

    let old_still: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE token_hash = ?")
        .bind(auth::token_hash(&old_token))
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(old_still, 0, "重置密码必须吊销该账号全部旧会话");

    assert!(
        auth::login_tenant(&t.pool, "old@example.com", "old-password-1")
            .await
            .unwrap()
            .is_none(),
        "旧密码必须失效"
    );
    assert!(
        auth::login_tenant(&t.pool, "old@example.com", "new-password-1")
            .await
            .unwrap()
            .is_some(),
        "新密码必须能登录"
    );

    // 返回的令牌直接可用
    let res = send(
        &t.app,
        Request::builder()
            .uri("/api/app/me")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(body_json(res).await["email"], "old@example.com");

    // 验证码用掉即删，审计留痕
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM email_codes")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "验证码用掉即删");
    let audited: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM audit WHERE action = 'tenant.password.reset' AND actor = 'old@example.com'",
    )
    .fetch_one(&t.pool)
    .await
    .unwrap();
    assert_eq!(audited, 1);
}

/// 已封禁账号的邮箱：注册码不该再发（邮箱唯一，发出去也建不了号），找回密码也不给发。
#[tokio::test]
async fn disabled_account_email_gets_neither_register_nor_reset_code() {
    let t = setup().await;
    settings::set(&t.pool, settings::REGISTRATION, "open")
        .await
        .unwrap();
    let tenant = auth::create_tenant_with_plan(
        &t.pool,
        "banned@example.com",
        "old-password-1",
        false,
        "free",
    )
    .await
    .unwrap();
    sqlx::query("UPDATE tenants SET status = 'disabled' WHERE id = ?")
        .bind(tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();

    // 没有 SMTP：真发信会 500 且留下配额/验证码记录；「不该发」应返回 200 且什么都没写。
    let res = send(
        &t.app,
        post_json(
            "/api/app/register/code",
            json!({"email": "banned@example.com"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = send(
        &t.app,
        post_json(
            "/api/app/password/code",
            json!({"email": "banned@example.com"}),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let codes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM email_codes")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(codes, 0);
    let reserved: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM registration_mail_sends")
        .fetch_one(&t.pool)
        .await
        .unwrap();
    assert_eq!(reserved, 0, "不该发的邮箱不能占全站发信配额");
}
