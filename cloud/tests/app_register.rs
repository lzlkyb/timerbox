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

    let res = send(
        &t.app,
        post_json(
            "/api/app/register",
            json!({
                "email": "New@Example.com",
                "code": "112233",
                "password": "password-123",
                "password_confirm": "password-123",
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
