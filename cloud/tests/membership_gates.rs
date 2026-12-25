//! 权益门控（方案 §3.2 / §3.9）：设备数上限、Webhook 渠道按档位、日志保留按档位清理。

mod common;

use common::*;
use serde_json::json;
use timerbox_cloud::membership;
use timerbox_cloud::settings;

async fn body_json(res: Response<Body>) -> Value {
    let text = body_text(res).await;
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("不是合法 JSON: {text}"))
}

fn api(method: &str, uri: &str, token: &str, body: Option<Value>) -> Request<Body> {
    let b = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    match body {
        Some(v) => b
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(v.to_string()))
            .unwrap(),
        None => b.body(Body::empty()).unwrap(),
    }
}

async fn app_login(app: &Router, email: &str, password: &str) -> String {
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
    assert_eq!(res.status(), StatusCode::OK, "登录失败 {email}");
    body_json(res).await["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn device_limit_is_enforced_when_membership_is_on() {
    let t = setup().await;
    let token = app_login(&t.app, "a@example.com", "password-123").await;
    // 开关关闭（灰度前）：不限制设备数
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/devices",
            &token,
            Some(json!({"name": "一号机"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/devices",
            &token,
            Some(json!({"name": "二号机"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);

    // 开关打开：Free 只有 1 台设备名额，第二台应被 403 结构化拒绝
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    // 先清掉已有设备，只留 0 台
    sqlx::query("DELETE FROM devices WHERE tenant_id = ?")
        .bind(t.tenant.0)
        .execute(&t.pool)
        .await
        .unwrap();
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/devices",
            &token,
            Some(json!({"name": "一号机"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    let res = send(
        &t.app,
        api(
            "POST",
            "/api/app/devices",
            &token,
            Some(json!({"name": "二号机"})),
        ),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let body = body_json(res).await;
    assert_eq!(body["code"], "cloud_device_limit_reached");
    assert_eq!(body["used"], 1);
    assert_eq!(body["limit"], 1);
    assert_eq!(body["required_tier"], "starter");

    // 配对码路径同样拦：达到上限后新配对码应被拒
    let code = device::new_pairing_code(&t.pool, t.tenant).await.unwrap();
    let res = send(
        &t.app,
        Request::builder()
            .method("POST")
            .uri("/api/device/pair")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"code": code, "name": "第三台"}).to_string(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(body_json(res).await["code"], "cloud_device_limit_reached");
}

#[tokio::test]
async fn webhook_channel_requires_paid_tier_for_free() {
    let t = setup().await;
    let token = app_login(&t.app, "a@example.com", "password-123").await;
    // 开关关闭：旧行为允许（灰度前不拦）
    assert!(
        membership::webhook_allowed(&t.pool, t.tenant)
            .await
            .unwrap()
    );
    settings::set(&t.pool, membership::ENABLED, "1")
        .await
        .unwrap();
    // 开关打开：Free 不允许 Webhook；通知列表返回 webhook=false
    assert!(
        !membership::webhook_allowed(&t.pool, t.tenant)
            .await
            .unwrap()
    );
    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    let body = body_json(res).await;
    assert_eq!(body["entitlements"]["webhook"], false);
    // 人工支持已废弃：字段保留给旧客户端，始终为 0；Free 的云端 AI 每日 30 次
    assert_eq!(body["entitlements"]["support_hours"], 0);
    assert_eq!(body["entitlements"]["ai_daily_limit"], 30);

    // 升级到 Plus：webhook 放开、批量创建放开、云端 AI 每日 200 次
    let now = chrono::Utc::now().timestamp();
    let admin = auth::create_tenant(&t.pool, "adm@example.com", "password-123", true)
        .await
        .unwrap();
    let _ = timerbox_cloud::membership_ops::grant_batch(
        &t.pool,
        timerbox_cloud::membership_ops::GrantBatch {
            operator: "adm@example.com",
            batch_key: "gate-test-plus",
            tier: timerbox_cloud::membership::Tier::Plus,
            months: 1,
            days: 0,
            tenant_ids: &[t.tenant.0],
            reason: "门控测试",
        },
    )
    .await
    .unwrap();
    let _ = admin;
    let _ = now;
    assert!(
        membership::webhook_allowed(&t.pool, t.tenant)
            .await
            .unwrap()
    );
    assert!(
        membership::batch_create_allowed(&t.pool, t.tenant)
            .await
            .unwrap()
    );
    let res = send(&t.app, api("GET", "/api/app/membership", &token, None)).await;
    let body = body_json(res).await;
    assert_eq!(body["entitlements"]["webhook"], true);
    assert_eq!(body["entitlements"]["batch_create"], true);
    assert_eq!(body["entitlements"]["ai_daily_limit"], 200);
    assert_eq!(body["entitlements"]["support_hours"], 0);
}

#[tokio::test]
async fn runs_retention_follows_tier_when_membership_is_on() {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::connect(&dir.path().join("g.db")).await.unwrap();
    let reg: i64 = sqlx::query_scalar(
        "INSERT INTO tenants (email, password_hash, plan, created_at) VALUES ('reg@example.com', 'x', 'free', 0) RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let pro: i64 = sqlx::query_scalar(
        "INSERT INTO tenants (email, password_hash, plan, created_at) VALUES ('pro@example.com', 'x', 'pro', 0) RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    settings::set(&pool, membership::ENABLED, "1")
        .await
        .unwrap();
    let now = 1_800_000_000i64;
    let day = 86_400i64;
    sqlx::query(
        "INSERT INTO subscriptions (tenant_id,tier,status,source,source_ref,starts_at,ends_at,created_at) \
         VALUES (?, 'pro','active','purchase','order',1,2000000000,1)",
    )
    .bind(pro).execute(&pool).await.unwrap();
    // Free（7 天）：10 天前应删、5 天前保留；Pro（60 天）：40 天前保留
    for (id, tid, age) in [
        ("r-free-old", reg, 10 * day),
        ("r-free-new", reg, 5 * day),
        ("r-pro-40d", pro, 40 * day),
        ("r-pro-70d", pro, 70 * day),
    ] {
        sqlx::query(
            "INSERT INTO runs (id, tenant_id, task_local_id, business_day, outcome, trigger, created_at) \
             VALUES (?, ?, 't', '2026-01-01', 'done', 'schedule', ?)",
        )
        .bind(id)
        .bind(tid)
        .bind(now - age)
        .execute(&pool)
        .await
        .unwrap();
    }
    timerbox_cloud::retention::prune(&pool, now).await.unwrap();
    let left: Vec<String> = sqlx::query_scalar("SELECT id FROM runs ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        left,
        vec!["r-free-new".to_string(), "r-pro-40d".to_string()],
        "Free 保留 7 天、Pro 保留 60 天"
    );
}
